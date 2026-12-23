//! Leftover scanner. Produces candidates only; deletion lives in cleanup.

mod backup;
mod cleanup;
mod model;
mod paths;
mod reboot;
mod registrations;
mod registry;
pub use registrations::{Registration, TaskFolders};
mod selection;
pub use selection::{CleanupChoice, FolderSelection, Mark};

pub use backup::{BackupEntry, BackupManifest, RegistryBackup};
pub use cleanup::{
    CleanupEngine, CleanupOptions, CleanupReport, CleanupResult, CleanupStatus, CleanupSummary,
    ScheduledOnRebootSummary,
};
pub use model::{JunkCandidate, JunkFailure, JunkKind, JunkReport};
pub use reboot::{RebootScheduleFailure, RebootScheduleReport, RebootScheduler};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::model::AppEntry;
use crate::paths::SystemPaths;
use crate::ports::{FileSystem, RegistryReader, ShortcutResolver};
use crate::safety::{CandidateRef, ConfidenceLevel, SafetyAssessment, SafetyEngine};
use crate::util::{normalize_path_key, stable_id};

pub struct JunkScanner {
    fs: Arc<dyn FileSystem>,
    registry: Arc<dyn RegistryReader>,
    shortcuts: Arc<dyn ShortcutResolver>,
    paths: SystemPaths,
}

impl JunkScanner {
    pub fn new(
        fs: Arc<dyn FileSystem>,
        registry: Arc<dyn RegistryReader>,
        shortcuts: Arc<dyn ShortcutResolver>,
        paths: SystemPaths,
    ) -> Self {
        Self {
            fs,
            registry,
            shortcuts,
            paths,
        }
    }

    /// An app may have been removed outside RBU. Treat the input as a name,
    /// never a path, publisher, executable or uninstall command. Only direct
    /// children of the user's data roots can be offered for review.
    pub fn scan_removed_data(
        &self,
        input: &str,
        remaining: &[AppEntry],
    ) -> Result<(AppEntry, JunkReport), String> {
        self.scan_named_data(input, remaining, false, None)
    }

    /// Include dedicated launcher directories only when the caller can verify
    /// references from other startup entries, scheduled tasks and services.
    pub fn scan_related_data(
        &self,
        input: &str,
        remaining: &[AppEntry],
        user_sid: Option<&str>,
    ) -> Result<(AppEntry, JunkReport), String> {
        self.scan_named_data(input, remaining, true, user_sid)
    }

    fn scan_named_data(
        &self,
        input: &str,
        remaining: &[AppEntry],
        include_shared: bool,
        launcher_user: Option<&str>,
    ) -> Result<(AppEntry, JunkReport), String> {
        use crate::util::{app_name_variants, normalize_name_key};
        let name = input.trim();
        let key = normalize_name_key(name);
        if name.is_empty()
            || name.len() > 255
            || name.ends_with('.')
            || name
                .chars()
                .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
        {
            return Err("Enter only the app's folder name, without a path or wildcard.".into());
        }
        let compact = |s: &str| {
            s.chars()
                .filter(|ch| ch.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        };
        let search = compact(name);
        if search.is_empty() || crate::safety::shared_data_name(&key) {
            return Err("This is a shared folder name. Choose a specific removed app.".into());
        }
        if remaining.iter().any(|app| {
            app_name_variants(&app.display_name)
                .iter()
                .any(|v| compact(v) == search)
                || app.publisher.as_ref().is_some_and(|p| compact(p) == search)
                || app
                    .install_location
                    .as_deref()
                    .and_then(Path::file_name)
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| compact(n) == search)
                || app
                    .display_icon
                    .as_deref()
                    .and_then(crate::util::exe_path_from_command)
                    .as_deref()
                    .and_then(Path::file_stem)
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| compact(n) == search)
                || (search == "code" && compact(&app.display_name).contains("visualstudiocode"))
        }) {
            return Err(
                "This name matches an installed app or its publisher. Check Applications first."
                    .into(),
            );
        }
        let app = AppEntry::new(
            stable_id("removed-data", &[&key]),
            name,
            crate::model::AppSource::Orphaned,
        );
        let safety = SafetyEngine::new(self.fs.as_ref(), &self.paths, remaining);
        let mut report = JunkReport::default();
        let mut seen = std::collections::BTreeSet::new();
        let folded = name.to_lowercase();
        let roots = [
            (self.paths.appdata.clone(), false),
            (self.paths.local_appdata.clone(), false),
            (self.paths.local_low(), false),
            (self.paths.program_data.clone(), true),
            (self.paths.public_root.clone(), true),
        ];
        for (root, shared) in roots {
            let Some(root) = root else {
                continue;
            };
            if shared && (!include_shared || search.len() < 3) {
                continue;
            }
            for (path, _) in paths::child_dirs(self.fs.as_ref(), &root, &mut report.failures) {
                let Some(leaf) = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_lowercase)
                else {
                    continue;
                };
                let matches = if shared {
                    launcher_directory(&leaf, &folded, launcher_user)
                } else {
                    leaf == folded
                        || (search.len() >= 3
                            && (backup_product(&leaf) == Some(&folded)
                                || leaf == format!("{folded} app.exe")
                                || leaf == format!("{folded}.exe")))
                };
                if !matches
                    || path.parent() != Some(root.as_path())
                    || !seen.insert(normalize_path_key(&path))
                {
                    continue;
                }
                let mut contents = crate::safety::FolderPreview::default();
                let assessment = safety.assess_with_preview(
                    &app,
                    &path,
                    &crate::safety::PathRole::AppDataDirectory,
                    Some(&mut contents),
                );
                let mut candidate =
                    self.path_candidate(&app, JunkKind::AppDataDirectory, path, None, assessment);
                if candidate.file_count.is_some() && !candidate.hard_blocked {
                    candidate.contents = Some(Arc::new(contents));
                }
                if shared {
                    candidate.public_launcher = self.paths.public_root.as_ref() == Some(&root);
                    let preview = candidate.contents.as_deref();
                    if !preview.is_some_and(|tree| {
                        dedicated_launcher(tree, &folded)
                            && candidate.file_count == Some(tree.entries.len() as u64)
                    }) {
                        if leaf != folded
                            || preview.is_some_and(|tree| {
                                tree.entries.iter().any(|item| {
                                    launcher_product(&item.name).as_deref() == Some(&folded)
                                })
                            })
                        {
                            report.failures.push(JunkFailure {label:candidate.display, message:"Folder kept. It contains other items or its contents could not be verified.".into()});
                        }
                        continue;
                    }
                }
                report.candidates.push(candidate);
            }
        }
        Ok((app, report))
    }

    /// Scan leftovers from `uninstalled`, protecting anything referenced by
    /// `remaining`.
    pub fn scan(&self, uninstalled: &[AppEntry], remaining: &[AppEntry]) -> JunkReport {
        let _span = tracing::info_span!("junk_scan").entered();
        let mut report = JunkReport::default();
        let mut candidates: BTreeMap<String, JunkCandidate> = BTreeMap::new();
        let safety = SafetyEngine::new(self.fs.as_ref(), &self.paths, remaining);
        for app in uninstalled
            .iter()
            .filter(|app| app.source.skips_leftovers())
        {
            report.failures.push(JunkFailure {
                label: app.display_name.clone(),
                message: "leftover scan skipped: Windows features and updates are managed by Component Based Servicing".into(),
            });
        }
        let filtered_storage;
        let scannable = if uninstalled.iter().any(|app| app.source.skips_leftovers()) {
            filtered_storage = uninstalled
                .iter()
                .filter(|app| !app.source.skips_leftovers())
                .cloned()
                .collect::<Vec<_>>();
            filtered_storage.as_slice()
        } else {
            uninstalled
        };
        if scannable.is_empty() {
            return report;
        }

        for scanned in paths::collect(
            self.fs.as_ref(),
            self.shortcuts.as_ref(),
            &self.paths,
            scannable,
            &mut report.failures,
        ) {
            let app = &scannable[scanned.app_index];
            let mut contents = crate::safety::FolderPreview::default();
            let role = if scanned.kind == JunkKind::AppDataDirectory
                && app.install_location.as_ref().is_some_and(|path| {
                    normalize_path_key(path) == normalize_path_key(&scanned.path)
                }) {
                crate::safety::PathRole::InstallDirectory
            } else {
                scanned.role
            };
            let assessment =
                safety.assess_with_preview(app, &scanned.path, &role, Some(&mut contents));
            let mut candidate =
                self.path_candidate(app, scanned.kind, scanned.path, scanned.target, assessment);
            if candidate.file_count.is_some() && !candidate.hard_blocked {
                candidate.contents = Some(Arc::new(contents));
            }
            merge(&mut candidates, candidate);
        }

        let mut registry_scanned =
            registry::collect(self.registry.as_ref(), scannable, &mut report.failures);
        registry_scanned.extend(registry::collect_services(
            self.registry.as_ref(),
            scannable,
            &mut report.failures,
        ));
        for scanned in registry_scanned {
            let app = &scannable[scanned.app_index];
            let assessment = safety.assess_registry(app, &scanned.key, scanned.role);
            let mut candidate =
                registry_candidate(app, scanned.kind, scanned.key, scanned.target, assessment);
            candidate.manual_only = scanned.kind.is_manual_only();
            merge(&mut candidates, candidate);
        }

        report.candidates = candidates.into_values().collect();
        report.candidates.sort_by_cached_key(|candidate| {
            (
                std::cmp::Reverse(candidate.confidence),
                candidate.display.to_lowercase(),
            )
        });
        report
    }

    fn path_candidate(
        &self,
        app: &AppEntry,
        kind: JunkKind,
        path: PathBuf,
        target: Option<PathBuf>,
        assessment: SafetyAssessment,
    ) -> JunkCandidate {
        // The safety pass already walked this tree; reuse its counts instead of
        // traversing the directory a second time. The fallback only runs for
        // paths whose walk could not produce a complete count.
        let size_bytes = match assessment.stats {
            Some((bytes, _)) => Some(bytes),
            None if !assessment.hard_blocked && assessment.level >= ConfidenceLevel::Good => {
                directory_size(self.fs.as_ref(), &path)
            }
            None => None,
        };
        let display = display_for(&path);
        let reparse_point = self.fs.is_reparse_point(&path);
        let manual_only = kind.is_manual_only();
        let review_data = kind == JunkKind::AppDataDirectory
            || self.paths.local_low().is_some_and(|root| {
                crate::util::path_is_within(&normalize_path_key(&path), &normalize_path_key(&root))
            });
        let mut candidate = finalize(
            app,
            kind,
            Some(path.clone()),
            None,
            target,
            display,
            size_bytes,
            assessment,
            manual_only,
            reparse_point,
            CandidateRef::Path(path),
        );
        if review_data {
            candidate.requires_review = true;
            candidate.selected_by_default = false;
            candidate
                .reasons
                .push("May contain settings or personal data.".into());
        }
        candidate
    }
}

fn backup_product(leaf: &str) -> Option<&str> {
    let name = leaf.strip_prefix('.').unwrap_or(leaf);
    ["backups", "backup"].iter().find_map(|suffix| {
        let base = name.strip_suffix(suffix)?;
        base.strip_suffix(['.', '-', '_', ' '])
    })
}

impl JunkCandidate {
    pub fn separate_selection(&self) -> bool {
        self.public_launcher || self.is_backup_folder()
    }

    pub fn is_backup_folder(&self) -> bool {
        self.kind == JunkKind::AppDataDirectory
            && self
                .path
                .as_deref()
                .and_then(Path::file_name)
                .and_then(|n| n.to_str())
                .is_some_and(|name| backup_product(&name.to_lowercase()).is_some())
    }
}

/// Only interpret known launcher suffixes. Never strip an arbitrary word.
pub fn launcher_product(file: &str) -> Option<String> {
    let lower = file.to_lowercase();
    let stem = lower.strip_suffix(".exe")?;
    [
        "startuplauncher",
        "loginlauncher",
        "startuphelper",
        "loginhelper",
        "launcher",
        "autostart",
        "startup",
    ]
    .iter()
    .find_map(|suffix| {
        let product = stem
            .strip_suffix(suffix)?
            .trim_end_matches(['.', '-', '_', ' ']);
        (product.chars().filter(|c| c.is_alphanumeric()).count() >= 3).then(|| product.to_owned())
    })
}

pub fn launcher_directory(leaf: &str, product: &str, sid: Option<&str>) -> bool {
    if leaf.contains("-s-1-")
        && !sid.is_some_and(|s| leaf.ends_with(&format!("-{}", s.to_lowercase())))
    {
        return false;
    }
    if leaf == product {
        return true;
    }
    let Some(suffix) = leaf
        .strip_prefix(product)
        .and_then(|rest| rest.strip_prefix(['.', '-', '_', ' ']))
    else {
        return false;
    };
    matches!(
        suffix.split(['.', '-', '_', ' ']).next(),
        Some("startup" | "launcher" | "autostart" | "loginhelper")
    )
}

fn dedicated_launcher(tree: &crate::safety::FolderPreview, product: &str) -> bool {
    if tree.subfolders != 0 || tree.entries.is_empty() || tree.entries.len() > 3 {
        return false;
    }
    let Some(exe) = tree
        .entries
        .iter()
        .find(|f| launcher_product(&f.name).as_deref() == Some(product))
    else {
        return false;
    };
    let name = exe.name.to_lowercase();
    let log = format!("{}.log", name.trim_end_matches(".exe"));
    let exe_log = format!("{name}.log");
    tree.entries.iter().all(|f| {
        f.depth == 0
            && f.bytes.is_some()
            && [&name, &log, &exe_log]
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(&f.name))
    })
}

fn registry_candidate(
    app: &AppEntry,
    kind: JunkKind,
    key: crate::ports::RegistryKey,
    target: Option<PathBuf>,
    assessment: SafetyAssessment,
) -> JunkCandidate {
    let display = key.path.clone();
    let reference = CandidateRef::Registry(key.clone());
    finalize(
        app,
        kind,
        None,
        Some(key),
        target,
        display,
        None,
        assessment,
        kind.is_manual_only(),
        false,
        reference,
    )
}

#[allow(clippy::too_many_arguments)]
fn finalize(
    app: &AppEntry,
    kind: JunkKind,
    path: Option<PathBuf>,
    registry_key: Option<crate::ports::RegistryKey>,
    target: Option<PathBuf>,
    display: String,
    size_bytes: Option<u64>,
    assessment: SafetyAssessment,
    manual_only: bool,
    reparse_point: bool,
    reference: CandidateRef,
) -> JunkCandidate {
    let id = stable_id("junk", &[kind.tag(), &reference_key(&reference)]);
    JunkCandidate {
        id,
        app_ids: vec![app.id.clone()],
        kind,
        path,
        registry_key,
        target,
        display,
        size_bytes,
        contents: None,
        file_count: assessment.stats.map(|(_, count)| count),
        confidence: assessment.level,
        hard_blocked: assessment.hard_blocked,
        reasons: assessment.reasons,
        requires_review: false,
        public_launcher: false,
        registration: None,
        selected_by_default: !manual_only
            && !assessment.hard_blocked
            && assessment.level >= ConfidenceLevel::Good,
        manual_only,
        reparse_point,
    }
}

fn merge(candidates: &mut BTreeMap<String, JunkCandidate>, candidate: JunkCandidate) {
    let key = candidate
        .registry_key
        .as_ref()
        .map(|key| {
            format!(
                "reg:{}:{:?}:{}",
                hive(key.hive),
                key.view,
                normalize_path_key(Path::new(&key.path))
            )
        })
        .or_else(|| {
            candidate
                .path
                .as_ref()
                .map(|path| format!("path:{}", normalize_path_key(path)))
        })
        .unwrap_or_else(|| format!("id:{}", candidate.id));

    match candidates.get_mut(&key) {
        Some(existing) => {
            for app_id in candidate.app_ids {
                if !existing.app_ids.contains(&app_id) {
                    existing.app_ids.push(app_id);
                }
            }
            for reason in candidate.reasons {
                if !existing.reasons.contains(&reason) {
                    existing.reasons.push(reason);
                }
            }
            // A second match must never bypass a safety cap on the same path.
            existing.confidence = existing.confidence.min(candidate.confidence);
            existing.requires_review |= candidate.requires_review;
            existing.selected_by_default = !existing.requires_review
                && existing.selected_by_default
                && candidate.selected_by_default;
            if candidate.contents != existing.contents {
                existing.contents = None;
                existing.file_count = None;
                existing.size_bytes = None;
            }
            existing.manual_only = existing.manual_only || candidate.manual_only;
            existing.hard_blocked = existing.hard_blocked || candidate.hard_blocked;
            existing.reparse_point = existing.reparse_point || candidate.reparse_point;
            if existing.hard_blocked {
                existing.contents = None;
            }
        }
        None => {
            candidates.insert(key, candidate);
        }
    }
}

fn directory_size(fs: &dyn FileSystem, path: &Path) -> Option<u64> {
    directory_stats(fs, path).map(|(bytes, _)| bytes)
}

pub(crate) fn directory_stats(fs: &dyn FileSystem, path: &Path) -> Option<(u64, u64)> {
    if !fs.is_dir(path) {
        return fs.file_size(path).map(|size| (size, 1));
    }
    let mut total = 0_u64;
    let mut files = 0_u64;
    let mut budget = 20_000_usize;
    walk_stats(fs, path, 0, &mut total, &mut files, &mut budget)?;
    Some((total, files))
}

fn walk_stats(
    fs: &dyn FileSystem,
    path: &Path,
    depth: usize,
    total: &mut u64,
    files: &mut u64,
    budget: &mut usize,
) -> Option<()> {
    if depth >= 16 || *budget == 0 {
        return None;
    }
    for entry in fs.read_dir_meta(path).ok()? {
        *budget -= 1;
        if *budget == 0 {
            return None;
        }
        if entry.is_reparse_point {
            continue;
        }
        if entry.is_dir {
            walk_stats(fs, &entry.path, depth + 1, total, files, budget)?;
        } else {
            *total = total.saturating_add(entry.file_size);
            *files = files.saturating_add(1);
        }
    }
    Some(())
}

fn display_for(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string())
}

fn hive(hive: crate::ports::RegistryHive) -> &'static str {
    match hive {
        crate::ports::RegistryHive::Hklm => "hklm",
        crate::ports::RegistryHive::Hkcu => "hkcu",
    }
}

fn reference_key(reference: &CandidateRef) -> String {
    match reference {
        CandidateRef::Path(path) => normalize_path_key(path),
        CandidateRef::Registry(key) => format!(
            "{}:{:?}:{}",
            hive(key.hive),
            key.view,
            normalize_path_key(Path::new(&key.path))
        ),
    }
}
