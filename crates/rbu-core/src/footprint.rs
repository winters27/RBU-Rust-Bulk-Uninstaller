//! Single source of truth for every path and filename RBU owns on disk.
//!
//! Keep these names and locations in sync with `installer/rbu.iss` and the
//! updater helpers in `rbu-win32`. Cleanup only ever targets these exact,
//! app-owned roots or strict updater prefixes inside the user's temp folder.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

/// Directory name RBU owns under `%APPDATA%`, `%LOCALAPPDATA%`, and `%TEMP%`.
pub const APP_DIR_NAME: &str = "rbu";
pub const GUI_STATE_FILE: &str = "gui-state.json";
pub const GUI_STATE_TEMP_FILE: &str = "gui-state.json.tmp";
pub const UNINSTALL_HISTORY_FILE: &str = "uninstall-history.json";
pub const UNINSTALL_HISTORY_TEMP_FILE: &str = "uninstall-history.json.tmp";
pub const SIGNATURE_CACHE_FILE: &str = "sig-cache.v1";
pub const STAGING_DIR_NAME: &str = "staging";
pub const BACKUPS_DIR_NAME: &str = "backups";
pub const UPDATE_TEMP_PREFIX: &str = "rbu-update-";
pub const UPDATE_APPLY_PREFIX: &str = "apply-";
pub const RESTART_HANDOFF_PREFIX: &str = "restart-";

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// The base `%LOCALAPPDATA%` directory, with the same fallback as `SystemPaths`.
pub fn local_appdata_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .filter(|value| !value.is_empty())
                .map(|profile| PathBuf::from(profile).join("AppData").join("Local"))
        })
}

/// The base `%APPDATA%` directory, with the same fallback as `SystemPaths`.
pub fn roaming_appdata_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .filter(|value| !value.is_empty())
                .map(|profile| PathBuf::from(profile).join("AppData").join("Roaming"))
        })
}

/// `%TEMP%` as Windows resolves it: `TMP`, then `TEMP`, then `%LOCALAPPDATA%\Temp`.
pub fn temp_dir() -> Option<PathBuf> {
    std::env::var_os("TMP")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("TEMP").filter(|value| !value.is_empty()))
        .map(PathBuf::from)
        .or_else(|| local_appdata_dir().map(|base| base.join("Temp")))
}

/// `<base>\rbu` for any `%LOCALAPPDATA%`-style base.
pub fn local_root_in(local_appdata: &Path) -> PathBuf {
    local_appdata.join(APP_DIR_NAME)
}

/// `<base>\rbu` for any `%APPDATA%`-style base.
pub fn roaming_root_in(appdata: &Path) -> PathBuf {
    appdata.join(APP_DIR_NAME)
}

/// `%LOCALAPPDATA%\rbu`, the only per-user root RBU stages files under.
pub fn rbu_local_dir() -> Option<PathBuf> {
    local_appdata_dir().map(|base| local_root_in(&base))
}

/// `%APPDATA%\rbu`, where GUI settings and uninstall history live.
pub fn rbu_roaming_dir() -> Option<PathBuf> {
    roaming_appdata_dir().map(|base| roaming_root_in(&base))
}

/// `%APPDATA%\rbu\gui-state.json`, with the GUI's Local AppData/temp fallback.
pub fn gui_state_path() -> PathBuf {
    roaming_appdata_dir()
        .or_else(local_appdata_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join(APP_DIR_NAME)
        .join(GUI_STATE_FILE)
}

/// The uninstall history beside `gui-state.json`.
pub fn uninstall_history_path() -> PathBuf {
    gui_state_path().with_file_name(UNINSTALL_HISTORY_FILE)
}

/// `%APPDATA%\rbu\gui-state.json` for an explicit `%APPDATA%` base.
pub fn gui_state_path_in(appdata: &Path) -> PathBuf {
    roaming_root_in(appdata).join(GUI_STATE_FILE)
}

/// `%APPDATA%\rbu\uninstall-history.json` for an explicit `%APPDATA%` base.
pub fn uninstall_history_path_in(appdata: &Path) -> PathBuf {
    roaming_root_in(appdata).join(UNINSTALL_HISTORY_FILE)
}

/// `%LOCALAPPDATA%\rbu\staging` for an explicit `%LOCALAPPDATA%` base.
pub fn staging_root_in(local_appdata: &Path) -> PathBuf {
    local_root_in(local_appdata).join(STAGING_DIR_NAME)
}

/// `%LOCALAPPDATA%\rbu\staging`, private to this user.
pub fn staging_root() -> Option<PathBuf> {
    rbu_local_dir().map(|root| root.join(STAGING_DIR_NAME))
}

/// `%LOCALAPPDATA%\rbu\backups` for an explicit `%LOCALAPPDATA%` base.
pub fn backups_root_in(local_appdata: &Path) -> PathBuf {
    local_root_in(local_appdata).join(BACKUPS_DIR_NAME)
}

/// `%LOCALAPPDATA%\rbu\sig-cache.v1` for an explicit `%LOCALAPPDATA%` base.
pub fn signature_cache_path_in(local_appdata: &Path) -> PathBuf {
    local_root_in(local_appdata).join(SIGNATURE_CACHE_FILE)
}

/// `%LOCALAPPDATA%\rbu\sig-cache.v1`, the optional signature cache.
pub fn signature_cache_path() -> Option<PathBuf> {
    rbu_local_dir().map(|root| root.join(SIGNATURE_CACHE_FILE))
}

fn has_nonempty_prefix(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|rest| !rest.is_empty() && !rest.contains(['/', '\\']))
}

/// Whether a direct child of RBU's private staging folder is updater-owned.
///
/// Strict prefix match: `rbu-update-old` and `apply-1-abc.ps1` match,
/// `rbu-update`, `apply-`, and `xrbu-update-1` do not.
pub fn is_update_temp_entry(name: &str) -> bool {
    has_nonempty_prefix(name, UPDATE_TEMP_PREFIX) || has_nonempty_prefix(name, UPDATE_APPLY_PREFIX)
}

/// Whether a direct child of the user's temp folder has RBU's legacy updater prefix.
///
/// Only the RBU-specific `rbu-update-` prefix is accepted here. The generic
/// `apply-` prefix is touched only inside RBU's private staging directory.
pub fn is_legacy_update_temp_entry(name: &str) -> bool {
    has_nonempty_prefix(name, UPDATE_TEMP_PREFIX)
}

/// The root pair a cleanup run may inspect, expressed as the two user bases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupRoots {
    pub appdata: PathBuf,
    pub local_appdata: PathBuf,
    pub temp: PathBuf,
}

/// What kind of RBU-owned data a cleanup target represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FootprintCategory {
    RuntimeCache,
    TempUpdater,
    UserData,
}

/// Which lifecycle cleanup the caller requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupMode {
    CacheOnly,
    All,
}

impl CleanupMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::CacheOnly => "cache-only",
            Self::All => "all",
        }
    }
}

/// The outcome for one owned path (or one matching legacy temp entry).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CleanupEntry {
    pub path: PathBuf,
    pub category: FootprintCategory,
    pub existed: bool,
    pub removed: bool,
    pub error: Option<String>,
}

/// Summary of a cleanup run, including a dry-run preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SelfCleanReport {
    pub mode: CleanupMode,
    pub dry_run: bool,
    pub entries: Vec<CleanupEntry>,
    pub removed: usize,
    pub failed: usize,
}

impl SelfCleanReport {
    pub fn has_failures(&self) -> bool {
        self.failed > 0
    }
}

impl CleanupRoots {
    /// Resolve cleanup roots from the current process environment.
    pub fn detect() -> Option<Self> {
        Some(Self {
            appdata: roaming_appdata_dir()?,
            local_appdata: local_appdata_dir()?,
            temp: temp_dir()?,
        })
    }

    /// Remove RBU's runtime caches/temp files, or all of RBU's owned paths.
    ///
    /// A dry run previews the same target list without changing the filesystem.
    pub fn cleanup(&self, mode: CleanupMode, dry_run: bool) -> SelfCleanReport {
        let roaming_root = roaming_root_in(&self.appdata);
        let local_root = local_root_in(&self.local_appdata);
        let mut entries = Vec::new();

        match mode {
            CleanupMode::CacheOnly => {
                clean_tree(
                    &staging_root_in(&self.local_appdata),
                    &local_root,
                    FootprintCategory::TempUpdater,
                    dry_run,
                    &mut entries,
                );
                clean_file(
                    &signature_cache_path_in(&self.local_appdata),
                    &local_root,
                    FootprintCategory::RuntimeCache,
                    dry_run,
                    &mut entries,
                );
                clean_file(
                    &roaming_root.join(GUI_STATE_TEMP_FILE),
                    &roaming_root,
                    FootprintCategory::RuntimeCache,
                    dry_run,
                    &mut entries,
                );
                clean_file(
                    &roaming_root.join(UNINSTALL_HISTORY_TEMP_FILE),
                    &roaming_root,
                    FootprintCategory::RuntimeCache,
                    dry_run,
                    &mut entries,
                );
                clean_legacy_temp_entries(&self.temp, dry_run, &mut entries);
                if !dry_run {
                    // Remove only empty RBU-owned directories; never touch parents.
                    remove_dir_if_empty(&local_root);
                    remove_dir_if_empty(&roaming_root);
                }
            }
            CleanupMode::All => {
                clean_tree(
                    &roaming_root,
                    &roaming_root,
                    FootprintCategory::UserData,
                    dry_run,
                    &mut entries,
                );
                clean_tree(
                    &local_root,
                    &local_root,
                    FootprintCategory::UserData,
                    dry_run,
                    &mut entries,
                );
                clean_legacy_temp_entries(&self.temp, dry_run, &mut entries);
            }
        }

        let removed = entries.iter().filter(|entry| entry.removed).count();
        let failed = entries.iter().filter(|entry| entry.error.is_some()).count();
        SelfCleanReport {
            mode,
            dry_run,
            entries,
            removed,
            failed,
        }
    }
}

fn clean_file(
    path: &Path,
    owner_root: &Path,
    category: FootprintCategory,
    dry_run: bool,
    entries: &mut Vec<CleanupEntry>,
) {
    if !is_within_owned(path, owner_root) {
        entries.push(CleanupEntry {
            path: path.to_path_buf(),
            category,
            existed: false,
            removed: false,
            error: Some("refusing a path outside RBU's owned directory".into()),
        });
        return;
    }
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            entries.push(CleanupEntry {
                path: path.to_path_buf(),
                category,
                existed: false,
                removed: false,
                error: None,
            });
        }
        Err(error) => {
            entries.push(CleanupEntry {
                path: path.to_path_buf(),
                category,
                existed: true,
                removed: false,
                error: Some(error.to_string()),
            });
        }
        Ok(metadata) => {
            if metadata.is_dir() || is_reparse_point(&metadata) {
                entries.push(CleanupEntry {
                    path: path.to_path_buf(),
                    category,
                    existed: true,
                    removed: false,
                    error: Some("refusing a directory or reparse point at a file path".into()),
                });
                return;
            }
            let result = if dry_run {
                Ok(())
            } else {
                fs::remove_file(path)
            };
            entries.push(CleanupEntry {
                path: path.to_path_buf(),
                category,
                existed: true,
                removed: !dry_run && result.is_ok(),
                error: result.err().map(|error| error.to_string()),
            });
        }
    }
}

fn clean_tree(
    path: &Path,
    owner_root: &Path,
    category: FootprintCategory,
    dry_run: bool,
    entries: &mut Vec<CleanupEntry>,
) {
    if !is_within_owned(path, owner_root) {
        entries.push(CleanupEntry {
            path: path.to_path_buf(),
            category,
            existed: false,
            removed: false,
            error: Some("refusing a path outside RBU's owned directory".into()),
        });
        return;
    }
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            entries.push(CleanupEntry {
                path: path.to_path_buf(),
                category,
                existed: false,
                removed: false,
                error: None,
            });
        }
        Err(error) => {
            entries.push(CleanupEntry {
                path: path.to_path_buf(),
                category,
                existed: true,
                removed: false,
                error: Some(error.to_string()),
            });
        }
        Ok(metadata) => {
            if !metadata.is_dir() || is_reparse_point(&metadata) {
                entries.push(CleanupEntry {
                    path: path.to_path_buf(),
                    category,
                    existed: true,
                    removed: false,
                    error: Some("refusing a non-directory or reparse point at a tree path".into()),
                });
                return;
            }
            let result = if dry_run { Ok(()) } else { remove_tree(path) };
            entries.push(CleanupEntry {
                path: path.to_path_buf(),
                category,
                existed: true,
                removed: !dry_run && result.is_ok(),
                error: result.err().map(|error| error.to_string()),
            });
        }
    }
}

fn clean_legacy_temp_entries(temp_root: &Path, dry_run: bool, entries: &mut Vec<CleanupEntry>) {
    let Ok(dir) = fs::read_dir(temp_root) else {
        return;
    };
    let mut paths: Vec<PathBuf> = dir
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.parent() == Some(temp_root)
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(is_legacy_update_temp_entry)
        })
        .collect();
    paths.sort();
    for path in paths {
        match fs::symlink_metadata(&path) {
            Err(error) => {
                let missing = error.kind() == io::ErrorKind::NotFound;
                entries.push(CleanupEntry {
                    path,
                    category: FootprintCategory::TempUpdater,
                    existed: !missing,
                    removed: false,
                    error: if missing {
                        None
                    } else {
                        Some(error.to_string())
                    },
                });
            }
            Ok(metadata) => {
                let result = if is_reparse_point(&metadata) {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "refusing to traverse a reparse point",
                    ))
                } else if dry_run {
                    Ok(())
                } else if metadata.is_dir() {
                    remove_tree(&path)
                } else if metadata.is_file() {
                    fs::remove_file(&path)
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "unsupported filesystem entry",
                    ))
                };
                entries.push(CleanupEntry {
                    path,
                    category: FootprintCategory::TempUpdater,
                    existed: true,
                    removed: !dry_run && result.is_ok(),
                    error: result.err().map(|error| error.to_string()),
                });
            }
        }
    }
}

/// Reject paths outside the exact owned root and paths containing `..`.
fn is_within_owned(path: &Path, owner_root: &Path) -> bool {
    path.is_absolute()
        && owner_root.is_absolute()
        && path.starts_with(owner_root)
        && !path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
}

fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Recursively remove `path`, refusing to descend into symlinks or junctions.
fn remove_tree(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if is_reparse_point(&metadata) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to traverse a symlink or junction",
        ));
    }
    if !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a directory",
        ));
    }
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let child = entry.path();
        let child_metadata = fs::symlink_metadata(&child)?;
        if is_reparse_point(&child_metadata) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("refusing to traverse a reparse point: {}", child.display()),
            ));
        }
        if child_metadata.is_dir() {
            remove_tree(&child)?;
        } else if child_metadata.is_file() {
            fs::remove_file(&child)?;
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported filesystem entry",
            ));
        }
    }
    fs::remove_dir(path)
}

/// `remove_dir` only succeeds when the directory is empty.
fn remove_dir_if_empty(path: &Path) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    if metadata.is_dir() && !is_reparse_point(&metadata) {
        let _ = fs::remove_dir(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Roots {
        _dir: tempfile::TempDir,
        roots: CleanupRoots,
    }

    fn roots() -> Roots {
        let dir = tempfile::tempdir().expect("temp dir");
        let base = dir.path();
        let roots = CleanupRoots {
            appdata: base.join("Roaming"),
            local_appdata: base.join("Local"),
            temp: base.join("Temp"),
        };
        fs::create_dir_all(&roots.appdata).unwrap();
        fs::create_dir_all(&roots.local_appdata).unwrap();
        fs::create_dir_all(&roots.temp).unwrap();
        Roots { _dir: dir, roots }
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn entry_for<'a>(report: &'a SelfCleanReport, path: &Path) -> &'a CleanupEntry {
        report
            .entries
            .iter()
            .find(|entry| entry.path == path)
            .unwrap_or_else(|| panic!("missing entry for {}", path.display()))
    }

    #[test]
    fn owned_paths_match_the_installer_contract() {
        let appdata = Path::new(r"C:\Users\ana\AppData\Roaming");
        let local = Path::new(r"C:\Users\ana\AppData\Local");
        assert_eq!(
            gui_state_path_in(appdata),
            Path::new(r"C:\Users\ana\AppData\Roaming\rbu\gui-state.json")
        );
        assert_eq!(
            uninstall_history_path_in(appdata),
            Path::new(r"C:\Users\ana\AppData\Roaming\rbu\uninstall-history.json")
        );
        assert_eq!(
            staging_root_in(local),
            Path::new(r"C:\Users\ana\AppData\Local\rbu\staging")
        );
        assert_eq!(
            backups_root_in(local),
            Path::new(r"C:\Users\ana\AppData\Local\rbu\backups")
        );
        assert_eq!(
            signature_cache_path_in(local),
            Path::new(r"C:\Users\ana\AppData\Local\rbu\sig-cache.v1")
        );
    }

    #[test]
    fn updater_prefixes_are_strict() {
        for name in [
            "rbu-update-0.4.0",
            "rbu-update-apply-1234.ps1",
            "apply-1234-abcd.ps1",
        ] {
            assert!(is_update_temp_entry(name), "rejected {name:?}");
        }
        for name in [
            "rbu-update-",
            "rbu-update",
            "xrbu-update-1",
            "apply-",
            "rbu-restart-1.json",
            "unrelated.tmp",
            "",
        ] {
            assert!(!is_update_temp_entry(name), "accepted {name:?}");
        }
        assert!(is_legacy_update_temp_entry("rbu-update-old"));
        assert!(!is_legacy_update_temp_entry("apply-1234-abcd.ps1"));
        assert!(!is_legacy_update_temp_entry("rbu-update-"));
    }

    #[test]
    fn cache_only_cleanup_keeps_user_data_and_unrelated_files() {
        let roots = roots();
        let local_rbu = local_root_in(&roots.roots.local_appdata);
        let roaming_rbu = roaming_root_in(&roots.roots.appdata);
        let staging = staging_root_in(&roots.roots.local_appdata);
        let sig_cache = signature_cache_path_in(&roots.roots.local_appdata);
        let backup = backups_root_in(&roots.roots.local_appdata)
            .join("dead-1")
            .join("key.reg");
        let state = gui_state_path_in(&roots.roots.appdata);
        let history = uninstall_history_path_in(&roots.roots.appdata);
        let state_tmp = roaming_rbu.join(GUI_STATE_TEMP_FILE);
        let history_tmp = roaming_rbu.join(UNINSTALL_HISTORY_TEMP_FILE);
        let legacy = roots.roots.temp.join("rbu-update-old");
        let helper = staging.join("apply-1-abc.ps1");
        let staged = staging.join("rbu-update-1").join("payload.exe");
        let unrelated_temp = roots.roots.temp.join("keep.txt");
        let unrelated_local = roots.roots.local_appdata.join("keep.txt");

        write(&sig_cache, "cache");
        write(&helper, "helper");
        write(&staged, "payload");
        write(&backup, "backup");
        write(&state, "state");
        write(&history, "history");
        write(&state_tmp, "tmp");
        write(&history_tmp, "tmp");
        write(&legacy.join("payload"), "payload");
        write(&unrelated_temp, "keep");
        write(&unrelated_local, "keep");

        let report = roots.roots.cleanup(CleanupMode::CacheOnly, false);

        assert_eq!(report.failed, 0, "{report:?}");
        assert!(!sig_cache.exists());
        assert!(!helper.exists());
        assert!(!legacy.exists());
        assert!(!state_tmp.exists());
        assert!(!history_tmp.exists());
        assert!(backup.exists(), "backups are user data");
        assert!(state.exists(), "settings are user data");
        assert!(history.exists(), "history is user data");
        assert!(unrelated_temp.exists());
        assert!(unrelated_local.exists());
        assert!(roots.roots.temp.exists());
        assert!(roots.roots.local_appdata.exists());
        assert!(roots.roots.appdata.exists());
        assert!(local_rbu.exists(), "backups keep the local root alive");
        assert!(roaming_rbu.exists(), "config keeps the roaming root alive");
    }

    #[test]
    fn cache_only_cleanup_removes_empty_owned_roots_but_never_parents() {
        let roots = roots();
        let local_rbu = local_root_in(&roots.roots.local_appdata);
        let roaming_rbu = roaming_root_in(&roots.roots.appdata);
        write(
            &signature_cache_path_in(&roots.roots.local_appdata),
            "cache",
        );
        write(&roaming_rbu.join(GUI_STATE_TEMP_FILE), "tmp");

        let report = roots.roots.cleanup(CleanupMode::CacheOnly, false);

        assert_eq!(report.failed, 0, "{report:?}");
        assert!(!local_rbu.exists());
        assert!(!roaming_rbu.exists());
        assert!(roots.roots.local_appdata.exists(), "parent must survive");
        assert!(roots.roots.appdata.exists(), "parent must survive");
    }

    #[test]
    fn all_cleanup_removes_every_owned_root_and_legacy_temp_entry() {
        let roots = roots();
        let roaming_rbu = roaming_root_in(&roots.roots.appdata);
        let local_rbu = local_root_in(&roots.roots.local_appdata);
        let roaming_keep = roots.roots.appdata.join("keep.txt");
        let local_keep = roots.roots.local_appdata.join("keep.txt");
        let temp_keep = roots.roots.temp.join("keep.txt");
        let temp_rbu_keep = roots.roots.temp.join("rbu");
        write(&gui_state_path_in(&roots.roots.appdata), "state");
        write(&uninstall_history_path_in(&roots.roots.appdata), "history");
        write(
            &backups_root_in(&roots.roots.local_appdata).join("a.reg"),
            "reg",
        );
        write(
            &staging_root_in(&roots.roots.local_appdata).join("restart-1.json"),
            "{}",
        );
        write(
            &roots.roots.temp.join("rbu-update-1").join("payload.exe"),
            "payload",
        );
        write(
            &roots.roots.temp.join("rbu-update-").join("empty-suffix"),
            "keep",
        );
        write(&roots.roots.temp.join("apply-1-abc.ps1"), "keep");
        write(&temp_rbu_keep.join("keep.txt"), "keep");
        write(&roaming_keep, "keep");
        write(&local_keep, "keep");
        write(&temp_keep, "keep");

        let report = roots.roots.cleanup(CleanupMode::All, false);

        assert_eq!(report.failed, 0, "{report:?}");
        assert!(!roaming_rbu.exists());
        assert!(!local_rbu.exists());
        assert!(!roots.roots.temp.join("rbu-update-1").exists());
        assert!(roots.roots.temp.join("rbu-update-").exists());
        assert!(roots.roots.temp.join("apply-1-abc.ps1").exists());
        assert!(roaming_keep.exists());
        assert!(local_keep.exists());
        assert!(temp_keep.exists());
        assert!(temp_rbu_keep.exists());
        assert!(roots.roots.appdata.exists(), "parent must survive");
        assert!(roots.roots.local_appdata.exists(), "parent must survive");
        assert!(roots.roots.temp.exists(), "parent must survive");
    }

    #[test]
    fn dry_run_lists_existing_targets_without_deleting_anything() {
        let roots = roots();
        let state = gui_state_path_in(&roots.roots.appdata);
        let cache = signature_cache_path_in(&roots.roots.local_appdata);
        let legacy = roots.roots.temp.join("rbu-update-old");
        write(&state, "state");
        write(&cache, "cache");
        write(&legacy.join("payload"), "payload");

        let report = roots.roots.cleanup(CleanupMode::All, true);

        assert!(report.dry_run);
        assert_eq!(report.removed, 0);
        assert_eq!(report.failed, 0);
        assert!(entry_for(&report, &roaming_root_in(&roots.roots.appdata)).existed);
        assert!(entry_for(&report, &local_root_in(&roots.roots.local_appdata)).existed);
        assert!(entry_for(&report, &legacy).existed);
        assert!(state.exists());
        assert!(cache.exists());
        assert!(legacy.exists());
    }

    #[test]
    fn containment_rejects_parents_siblings_and_parent_components() {
        let root = Path::new(r"C:\Users\ana\AppData\Roaming\rbu");
        assert!(is_within_owned(root, root));
        assert!(is_within_owned(&root.join("gui-state.json"), root));
        assert!(!is_within_owned(
            Path::new(r"C:\Users\ana\AppData\Roaming"),
            root
        ));
        assert!(!is_within_owned(
            Path::new(r"C:\Users\ana\AppData\Roaming\rbu-evil"),
            root
        ));
        assert!(!is_within_owned(&root.join("..").join("keep.txt"), root));
        assert!(!is_within_owned(
            Path::new(r"relative\gui-state.json"),
            root
        ));
    }

    #[test]
    fn cleanup_refuses_an_out_of_tree_target() {
        let dir = tempfile::tempdir().unwrap();
        let owned = dir.path().join("rbu");
        let outside = dir.path().join("outside.txt");
        fs::create_dir_all(&owned).unwrap();
        fs::write(&outside, "keep").unwrap();
        let mut entries = Vec::new();

        clean_file(
            &outside,
            &owned,
            FootprintCategory::UserData,
            false,
            &mut entries,
        );

        assert_eq!(entries.len(), 1);
        assert!(entries[0].error.is_some());
        assert!(outside.exists());
    }
}
