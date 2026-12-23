//! Evidence scoring and content caps.

use std::io;
use std::path::Path;

use crate::model::AppEntry;
use crate::ports::{DirEntryMeta, FileSystem, RegistryKey};
use crate::safety::{
    ConfidenceLevel, FolderPreview, PathRole, PreviewEntry, RegistryRole, SafetyAssessment,
};
use crate::util::{normalize_name_key, normalize_path_key, path_is_within};

const USER_DATA_EXTENSIONS: &[&str] = &[
    "doc", "docx", "xls", "xlsx", "ppt", "pptx", "pdf", "sqlite", "sqlite3", "db", "save", "json",
    "psd", "odt", "ods", "odp",
];

/// Score a path against the removed app.
///
/// `key` is the caller's [`normalize_path_key`] of `path`; passing it in avoids
/// re-normalizing a candidate that the safety engine already keyed.
pub fn score_path_with_key(
    app: &AppEntry,
    path: &Path,
    key: &str,
    role: &PathRole,
) -> SafetyAssessment {
    let (level, reason) = match role {
        PathRole::InstallDirectory => {
            let install = app
                .install_location
                .as_deref()
                .map(normalize_path_key)
                .unwrap_or_default();
            if !install.is_empty() && key == install.as_str() {
                (
                    ConfidenceLevel::VeryGood,
                    "exact install location of removed app",
                )
            } else {
                (
                    ConfidenceLevel::Questionable,
                    "install directory does not exactly match the removed app",
                )
            }
        }
        PathRole::PublisherDirectory => (
            ConfidenceLevel::Good,
            "empty publisher folder after removing the app subfolder",
        ),
        PathRole::AppDataDirectory => {
            let leaf = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(normalize_name_key)
                .unwrap_or_default();
            let app_name = normalize_name_key(&app.display_name);
            let publisher = app
                .publisher
                .as_deref()
                .map(normalize_name_key)
                .unwrap_or_default();
            if !app_name.is_empty() && leaf == app_name {
                (
                    ConfidenceLevel::Good,
                    if app.source == crate::model::AppSource::Orphaned {
                        "Folder name matches your search."
                    } else {
                        "Folder name matches the app."
                    },
                )
            } else if !publisher.is_empty() && leaf == publisher {
                (
                    ConfidenceLevel::Good,
                    "Folder name matches the publisher. Other apps may share it.",
                )
            } else {
                (
                    ConfidenceLevel::Questionable,
                    "Folder name only partially matches the app.",
                )
            }
        }
        PathRole::Shortcut { target } => {
            let install = app
                .install_location
                .as_deref()
                .map(normalize_path_key)
                .filter(|install| !install.is_empty());
            let inside_install = target
                .as_deref()
                .map(normalize_path_key)
                .zip(install)
                .is_some_and(|(target, install)| path_is_within(&target, &install));
            if inside_install {
                (
                    ConfidenceLevel::Good,
                    "shortcut target is inside the removed install location",
                )
            } else {
                (
                    ConfidenceLevel::Questionable,
                    "shortcut target is not provably inside the removed install location",
                )
            }
        }
        PathRole::Other => (ConfidenceLevel::Questionable, "path requires manual review"),
    };

    SafetyAssessment {
        level,
        hard_blocked: false,
        reasons: vec![reason.into()],
        stats: None,
    }
}

pub fn score_registry(app: &AppEntry, key: &RegistryKey, role: RegistryRole) -> SafetyAssessment {
    let (level, reason) = match role {
        RegistryRole::UninstallKey if app.registry_key.as_ref() == Some(key) => (
            ConfidenceLevel::VeryGood,
            "exact uninstall registry key of removed app",
        ),
        RegistryRole::UninstallKey => (
            ConfidenceLevel::Questionable,
            "uninstall key does not exactly match the removed app",
        ),
        RegistryRole::AppKey => (
            ConfidenceLevel::Good,
            "registry key name matches the removed app",
        ),
        RegistryRole::Other => (
            ConfidenceLevel::Questionable,
            "registry key requires manual review",
        ),
    };
    SafetyAssessment {
        level,
        hard_blocked: false,
        reasons: vec![reason.into()],
        stats: None,
    }
}

/// Result of a single-pass bounded directory tree inspection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TreeInspection {
    pub empty: bool,
    pub has_reparse_point: bool,
    /// A single folder listed more than [`MAX_DIRECTORY_ENTRIES`] entries, so
    /// the walk stopped before the tree was fully reviewed.
    pub oversized: bool,
    risk: ContentRisk,
    pub stats: Option<(u64, u64)>,
}

/// Entries in one directory beyond which the bounded walk gives up.
pub(crate) const MAX_DIRECTORY_ENTRIES: usize = 10_000;

impl TreeInspection {
    /// Why a candidate tree cannot be reviewed automatically, if anything
    /// stopped the walk. The reasons stay distinct: a large plain directory is
    /// not evidence of a symlink or junction.
    pub(crate) fn block_reason(self) -> Option<&'static str> {
        if self.has_reparse_point {
            return Some("candidate tree contains a symlink or junction; manual review required");
        }
        if self.oversized {
            return Some(
                "candidate tree holds more than 10,000 entries in one folder; manual review required",
            );
        }
        if !self.empty && self.stats.is_none() {
            return Some("RBU could not check all contents. The folder was unreadable or exceeded the scan limit.");
        }
        None
    }

    pub(crate) fn content_cap(self, exact_data_match: bool) -> Option<(ConfidenceLevel, String)> {
        self.risk.cap(exact_data_match && self.stats.is_some())
    }
}

/// Inspect a directory tree in a single bounded pass, collecting reparse-point
/// presence, content risk flags, and `(size_bytes, file_count)` without
/// following reparse points.
pub(crate) fn inspect_directory_tree(
    fs: &dyn FileSystem,
    path: &Path,
    role: &PathRole,
    preview: Option<&mut FolderPreview>,
) -> io::Result<TreeInspection> {
    let entries = fs.read_dir_meta(path)?;
    if entries.is_empty() {
        return Ok(TreeInspection {
            empty: true,
            stats: Some((0, 0)),
            ..Default::default()
        });
    }

    let mut state = TreeWalkState {
        preview,
        budget: 20_000,
        stats_valid: true,
        ..Default::default()
    };
    walk_tree_entries(fs, entries, role, 0, &mut state);

    Ok(TreeInspection {
        empty: false,
        has_reparse_point: state.has_reparse_point,
        oversized: state.oversized,
        risk: state.risk,
        stats: (state.stats_valid && !state.has_reparse_point && !state.oversized)
            .then_some((state.total_bytes, state.file_count)),
    })
}

#[derive(Default)]
struct TreeWalkState<'a> {
    preview: Option<&'a mut FolderPreview>,
    budget: usize,
    stats_valid: bool,
    total_bytes: u64,
    file_count: u64,
    has_reparse_point: bool,
    oversized: bool,
    risk: ContentRisk,
}

fn walk_tree_entries(
    fs: &dyn FileSystem,
    mut entries: Vec<DirEntryMeta>,
    role: &PathRole,
    depth: usize,
    state: &mut TreeWalkState<'_>,
) {
    if entries.len() > MAX_DIRECTORY_ENTRIES {
        state.oversized = true;
        return;
    }

    if state.preview.is_some() {
        entries.sort_unstable_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.path.cmp(&b.path)));
    }
    for entry in entries {
        if state.budget == 0 {
            state.stats_valid = false;
            return;
        }
        state.budget -= 1;
        if entry.is_reparse_point {
            state.has_reparse_point = true;
            return;
        }
        if let Some(preview) = &mut state.preview {
            preview.subfolders += u64::from(entry.is_dir);
            // Every selectable descendant must have an exact, round-trippable name.
            let Some(name) = entry.path.file_name().and_then(|n| n.to_str()) else {
                state.stats_valid = false;
                return;
            };
            preview.entries.push(PreviewEntry {
                // Directory timestamps can lag behind the Windows listing. Compare
                // their complete child lists and the file timestamps instead.
                modified: if entry.is_dir { None } else { entry.modified },
                depth,
                name: name.to_owned(),
                bytes: (!entry.is_dir).then_some(entry.file_size),
            });
        }
        if entry.is_dir {
            if depth + 1 >= 16 {
                state.stats_valid = false;
                return;
            }
            let Ok(children) = fs.read_dir_meta(&entry.path) else {
                state.stats_valid = false;
                return;
            };
            walk_tree_entries(fs, children, role, depth + 1, state);
            if state.has_reparse_point || state.oversized || !state.stats_valid {
                return;
            }
        } else {
            inspect_entry(&entry.path, role, &mut state.risk);
            state.total_bytes = state.total_bytes.saturating_add(entry.file_size);
            state.file_count += 1;
        }
    }
}

pub(super) fn file_risk(path: &Path, role: &PathRole) -> Option<(ConfidenceLevel, String)> {
    let mut risk = ContentRisk::default();
    inspect_entry(path, role, &mut risk);
    risk.cap(false)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ContentRisk {
    user_data: bool,
    dlls: usize,
    drivers: usize,
}

impl ContentRisk {
    fn cap(self, exact_data_match: bool) -> Option<(ConfidenceLevel, String)> {
        if self.dlls + self.drivers > 0 {
            let mut files = Vec::new();
            if self.dlls > 0 {
                files.push(format!(
                    "{} DLL{}",
                    self.dlls,
                    if self.dlls == 1 { "" } else { "s" }
                ));
            }
            if self.drivers > 0 {
                files.push(format!(
                    "{} SYS file{}",
                    self.drivers,
                    if self.drivers == 1 { "" } else { "s" }
                ));
            }
            // App-local DLLs are common. An exact AppData match still
            // requires individual data review, but no separate risk override.
            if exact_data_match && self.drivers == 0 {
                return Some((
                    ConfidenceLevel::Questionable,
                    format!("Includes {}.", files.join(" and ")),
                ));
            }
            return Some((
                ConfidenceLevel::Bad,
                format!(
                    "Found {}. Another installation may need these files.",
                    files.join(" and ")
                ),
            ));
        }
        self.user_data.then(|| {
            (
                ConfidenceLevel::Questionable,
                "File types suggest this folder may contain saved data.".into(),
            )
        })
    }
}

fn inspect_entry(path: &Path, role: &PathRole, risk: &mut ContentRisk) {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_lowercase();
    if USER_DATA_EXTENSIONS.contains(&extension.as_str())
        && !matches!(role, PathRole::Shortcut { .. })
    {
        risk.user_data = true;
    }
    if !matches!(role, PathRole::InstallDirectory) {
        match extension.as_str() {
            "dll" => risk.dlls += 1,
            "sys" => risk.drivers += 1,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::InMemoryFileSystem;
    use std::path::PathBuf;

    fn file(path: String) -> DirEntryMeta {
        DirEntryMeta {
            modified: None,
            path: PathBuf::from(path),
            is_dir: false,
            is_file: true,
            is_reparse_point: false,
            file_size: 0,
        }
    }

    #[test]
    fn preview_and_content_checks_cover_the_same_tree() {
        let root = Path::new(r"C:\Example");
        let nested = root.join(r"a\b\c\d\e\f\g\h\i");
        let fs = InMemoryFileSystem::new()
            .with_file(root.join("Example.exe"), b"exe")
            .with_file(nested.join("helper.DLL"), b"hi")
            .with_file(nested.join("other.dll"), b"hi")
            .with_file(nested.join("driver.Sys"), b"x");
        let mut preview = FolderPreview::default();
        let inspection =
            inspect_directory_tree(&fs, root, &PathRole::AppDataDirectory, Some(&mut preview))
                .unwrap();
        assert_eq!(inspection.stats, Some((8, 4)));
        assert_eq!(preview.subfolders, 9);
        assert_eq!(preview.entries.len(), 13);
        assert_eq!(preview.entries.last().unwrap().name, "Example.exe");
        let (level, reason) = inspection.content_cap(false).unwrap();
        assert_eq!(level, ConfidenceLevel::Bad);
        assert!(reason.contains("2 DLLs and 1 SYS file"));
        let without_preview =
            inspect_directory_tree(&fs, root, &PathRole::AppDataDirectory, None).unwrap();
        assert_eq!(inspection, without_preview);
        let install = inspect_directory_tree(&fs, root, &PathRole::InstallDirectory, None).unwrap();
        assert!(install.content_cap(false).is_none());
        let fs = fs.with_reparse_point(nested.join("link"));
        let blocked = inspect_directory_tree(&fs, root, &PathRole::AppDataDirectory, None).unwrap();
        assert!(blocked.block_reason().unwrap().contains("junction"));
        assert!(blocked.stats.is_none());
    }

    #[test]
    fn incomplete_walk_cannot_look_like_a_checked_empty_folder() {
        let root = Path::new(r"C:\Example");
        let fs = InMemoryFileSystem::new().with_dir(root.join(r"a\b\c\d\e\f\g\h\i\j\k\l\m\n\o\p"));
        let tree = inspect_directory_tree(&fs, root, &PathRole::InstallDirectory, None).unwrap();
        assert!(tree.stats.is_none());
        assert!(tree.block_reason().unwrap().contains("could not check"));
        let mut state = TreeWalkState {
            budget: 20,
            stats_valid: true,
            ..Default::default()
        };
        let missing = DirEntryMeta {
            is_dir: true,
            is_file: false,
            ..file(r"C:\Example\missing".into())
        };
        walk_tree_entries(
            &fs,
            vec![missing],
            &PathRole::InstallDirectory,
            0,
            &mut state,
        );
        assert!(!state.stats_valid);
    }

    #[test]
    fn nested_names_are_retained_through_the_scan_budget() {
        let mut preview = FolderPreview::default();
        let mut state = TreeWalkState {
            preview: Some(&mut preview),
            budget: 20_000,
            stats_valid: true,
            ..Default::default()
        };
        let mut entries: Vec<_> = (0..1100).map(|n| file(format!("{n}.txt"))).collect();
        entries.push(file("z.dll".into()));
        walk_tree_entries(
            &InMemoryFileSystem::new(),
            entries,
            &PathRole::AppDataDirectory,
            2,
            &mut state,
        );
        assert_eq!(state.file_count, 1101);
        assert_eq!(state.risk.dlls, 1);
        assert_eq!(preview.entries.len(), 1101);
    }

    #[test]
    fn oversized_listing_is_not_reported_as_a_reparse_point() {
        let entries: Vec<DirEntryMeta> = (0..10_001)
            .map(|index| file(format!(r"C:\Demo\{index}.dll")))
            .collect();
        let mut state = TreeWalkState {
            budget: 20_000,
            stats_valid: true,
            ..Default::default()
        };
        walk_tree_entries(
            &InMemoryFileSystem::new(),
            entries,
            &PathRole::InstallDirectory,
            0,
            &mut state,
        );
        assert!(
            state.oversized,
            "a >10k listing must set the oversized flag"
        );
        assert!(
            !state.has_reparse_point,
            "a large plain directory is not a symlink"
        );
    }

    #[test]
    fn oversized_and_reparse_reasons_are_distinct() {
        let oversized = TreeInspection {
            oversized: true,
            ..Default::default()
        };
        let reason = oversized.block_reason().expect("oversized blocks");
        assert!(reason.contains("10,000"), "{reason}");
        assert!(!reason.contains("symlink"), "{reason}");

        let reparse = TreeInspection {
            has_reparse_point: true,
            ..Default::default()
        };
        let reason = reparse.block_reason().expect("reparse blocks");
        assert!(reason.contains("symlink or junction"), "{reason}");

        assert!(TreeInspection {
            stats: Some((0, 0)),
            ..Default::default()
        }
        .block_reason()
        .is_none());
    }
}
