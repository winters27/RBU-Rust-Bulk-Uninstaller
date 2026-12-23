//! Scanner for loose direct-child folders under the Program Files roots.
//!
//! Candidates are filtered through [`SafetyEngine`] so protected system folders,
//! paths claimed by installed apps, generic names, and reparse points never reach
//! the cleanup UI.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::model::AppEntry;
use crate::paths::SystemPaths;
use crate::ports::{DeleteMode, DirEntryMeta, FileRemover, FileSystem, RemoveOutcome};
use crate::safety::{ConfidenceLevel, SafetyEngine};
use crate::util::normalize_path_key;

/// A direct child folder of a Program Files root that no installed app claims.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramFilesCandidate {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub file_count: u64,
    pub confidence: ConfidenceLevel,
    pub reasons: Vec<String>,
    pub selected_by_default: bool,
    pub empty: bool,
}

/// A folder that could not be inspected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramFilesFailure {
    pub label: String,
    pub message: String,
}

/// Result of one Program Files cleanup scan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramFilesReport {
    pub candidates: Vec<ProgramFilesCandidate>,
    pub failures: Vec<ProgramFilesFailure>,
    pub roots: Vec<PathBuf>,
}

/// Outcome of removing one Program Files folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramFilesDeletion {
    pub path: PathBuf,
    pub outcome: Option<RemoveOutcome>,
    pub error: Option<String>,
}

impl ProgramFilesDeletion {
    pub fn failed(path: PathBuf, message: impl Into<String>) -> Self {
        Self {
            path,
            outcome: None,
            error: Some(message.into()),
        }
    }
}

/// Scans direct child folders of the Program Files roots for unclaimed leftovers.
pub struct ProgramFilesScanner {
    fs: Arc<dyn FileSystem>,
    paths: SystemPaths,
    roots: Vec<PathBuf>,
    normalized_roots: Vec<String>,
    services: Option<Arc<dyn crate::ports::RegistryReader>>,
}

impl ProgramFilesScanner {
    pub fn new(fs: Arc<dyn FileSystem>, paths: &SystemPaths) -> Self {
        let roots = [paths.program_files.clone(), paths.program_files_x86.clone()]
            .into_iter()
            .flatten()
            .collect();
        Self::with_roots(fs, paths, roots)
    }

    pub fn with_roots(fs: Arc<dyn FileSystem>, paths: &SystemPaths, roots: Vec<PathBuf>) -> Self {
        let mut seen = HashSet::new();
        let mut unique_roots = Vec::new();
        let mut normalized_roots = Vec::new();
        for root in roots {
            let key = normalize_path_key(&root);
            if seen.insert(key.clone()) {
                unique_roots.push(root);
                normalized_roots.push(key);
            }
        }
        Self {
            fs,
            paths: paths.clone(),
            roots: unique_roots,
            normalized_roots,
            services: None,
        }
    }

    pub fn with_services(mut self, registry: Arc<dyn crate::ports::RegistryReader>) -> Self {
        self.services = Some(registry);
        self
    }

    pub fn scan(&self, remaining: &[AppEntry]) -> ProgramFilesReport {
        let _scan_span = tracing::info_span!("program_files_scan").entered();
        let engine = {
            let _span = tracing::info_span!("safety_engine_setup").entered();
            SafetyEngine::new(self.fs.as_ref(), &self.paths, remaining)
        };
        let mut report = ProgramFilesReport::default();
        let Ok(mut seen) = crate::providers::orphan::service_folders(
            self.fs.as_ref(),
            self.services.as_deref(),
            &self.normalized_roots,
        ) else {
            report.failures.push(ProgramFilesFailure {
                label: "Services".into(),
                message: "Cannot verify registered services. Folder scan skipped.".into(),
            });
            return report;
        };
        let mut dir_entries: Vec<DirEntryMeta> = Vec::new();

        for root in &self.roots {
            if !self.fs.is_dir(root) {
                continue;
            }
            report.roots.push(root.clone());
            let entries = {
                let _span = tracing::info_span!("root_enumeration").entered();
                match self.fs.read_dir_meta(root) {
                    Ok(entries) => entries,
                    Err(error) => {
                        report.failures.push(ProgramFilesFailure {
                            label: display_path(root),
                            message: error.to_string(),
                        });
                        continue;
                    }
                }
            };

            for entry in entries {
                if entry.is_dir && seen.insert(normalize_path_key(&entry.path)) {
                    dir_entries.push(entry);
                }
            }
        }

        let results: Vec<Result<ProgramFilesCandidate, ProgramFilesFailure>> = dir_entries
            .into_par_iter()
            .filter_map(|entry| {
                let normalized = {
                    let _span = tracing::info_span!("cheap_pre_filters").entered();
                    if entry.is_reparse_point {
                        return None;
                    }
                    if engine.pre_filter_unclaimed(&entry.path).is_some() {
                        return None;
                    }
                    let normalized = engine.normalize(&entry.path);
                    if normalized != entry.path
                        && (self.fs.is_reparse_point(&normalized)
                            || engine.pre_filter_unclaimed(&normalized).is_some())
                    {
                        return None;
                    }
                    normalized
                };

                let _inspect_span = tracing::info_span!("directory_content_inspection").entered();
                let inspection = match engine.inspect_unclaimed_tree(&normalized) {
                    Ok(inspection) => inspection,
                    Err(error) => {
                        return Some(Err(ProgramFilesFailure {
                            label: display_path(&entry.path),
                            message: error.to_string(),
                        }));
                    }
                };
                if inspection.has_reparse_point {
                    return None;
                }

                let assessment = engine.score_unclaimed(&normalized, &inspection);
                if assessment.hard_blocked {
                    return None;
                }

                let empty = inspection.empty;
                let (size_bytes, file_count) = if empty {
                    (0, 0)
                } else {
                    inspection.stats.unwrap_or((0, 0))
                };
                let mut reasons = assessment.reasons;
                reasons.push("not claimed by any installed app".to_string());

                let confidence = if empty {
                    reasons.insert(0, "folder is empty".to_string());
                    ConfidenceLevel::VeryGood
                } else {
                    assessment.level
                };

                Some(Ok(ProgramFilesCandidate {
                    path: entry.path,
                    size_bytes,
                    file_count,
                    confidence,
                    reasons,
                    selected_by_default: empty,
                    empty,
                }))
            })
            .collect();

        for result in results {
            match result {
                Ok(candidate) => report.candidates.push(candidate),
                Err(failure) => report.failures.push(failure),
            }
        }

        // `sort_by_cached_key` normalizes each candidate path once; normalizing
        // inside a comparator re-normalized both sides on every comparison.
        report.candidates.sort_by_cached_key(|candidate| {
            (!candidate.empty, normalize_path_key(&candidate.path))
        });
        report
    }

    /// Remove folders the caller selected, after re-checking every safety rule.
    ///
    /// Each target must still be a direct child of one of the scanned roots, a
    /// real folder rather than a reparse point, and unclaimed by the installed
    /// applications that remain. A target that fails any check is reported and
    /// left on disk; nothing is deleted before its own check passes.
    pub fn delete(
        &self,
        targets: &[PathBuf],
        remaining: &[AppEntry],
        remover: &dyn FileRemover,
        mode: DeleteMode,
    ) -> Vec<ProgramFilesDeletion> {
        let engine = SafetyEngine::new(self.fs.as_ref(), &self.paths, remaining);
        let services = crate::providers::orphan::service_folders(
            self.fs.as_ref(),
            self.services.as_deref(),
            &self.normalized_roots,
        );
        targets
            .iter()
            .map(|path| {
                if !self.fs.is_dir(path) {
                    return ProgramFilesDeletion::failed(path.clone(), "folder no longer exists");
                }
                if !self.is_direct_child_of_root(path) {
                    return ProgramFilesDeletion::failed(
                        path.clone(),
                        "folder is not a direct child of Program Files",
                    );
                }
                if self.fs.is_reparse_point(path) {
                    return ProgramFilesDeletion::failed(path.clone(), "folder is a reparse point");
                }
                let Ok(services) = &services else {
                    return ProgramFilesDeletion::failed(
                        path.clone(),
                        "cannot verify registered services",
                    );
                };
                if services.contains(&normalize_path_key(path)) {
                    return ProgramFilesDeletion::failed(
                        path.clone(),
                        "folder belongs to a registered service or driver",
                    );
                }
                if engine.assess_unclaimed(path).hard_blocked {
                    return ProgramFilesDeletion::failed(
                        path.clone(),
                        "folder failed the safety review",
                    );
                }
                match remover.remove(path, mode) {
                    Ok(outcome) => ProgramFilesDeletion {
                        path: path.clone(),
                        outcome: Some(outcome),
                        error: None,
                    },
                    Err(error) => ProgramFilesDeletion::failed(path.clone(), error.message),
                }
            })
            .collect()
    }

    /// True when `path` sits immediately below one of the Program Files roots.
    fn is_direct_child_of_root(&self, path: &Path) -> bool {
        let Some(parent) = path.parent() else {
            return false;
        };
        let parent = normalize_path_key(parent);
        self.normalized_roots.iter().any(|root| root == &parent)
    }
}

fn display_path(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::Arc;

    use super::*;
    use crate::model::AppSource;
    use crate::ports::{DirEntryInfo, FileSystem, RemoveError};
    use crate::test_support::InMemoryFileSystem;
    use tempfile::TempDir;

    fn fixture() -> (TempDir, SystemPaths, PathBuf) {
        let temp = TempDir::new().expect("temp dir");
        let paths = SystemPaths::for_test(temp.path());
        let root = paths.program_files.clone().expect("program files");
        (temp, paths, root)
    }

    fn app_installed_at(path: PathBuf) -> AppEntry {
        let mut app = AppEntry::new("app", "Acme Tool", AppSource::Registry);
        app.install_location = Some(path);
        app
    }

    #[test]
    fn excludes_uninstaller_parent_when_install_location_is_missing() {
        let (_temp, paths, root) = fixture();
        let uninstaller = root.join("Vendor").join("Uninstall").join("unins000.exe");
        let fs = InMemoryFileSystem::new().with_text(&uninstaller, "");
        let mut app = AppEntry::new("app", "Acme Tool", AppSource::Registry);
        app.uninstall_string = Some(format!("\"{}\" /S", uninstaller.display()));

        let report = ProgramFilesScanner::with_roots(Arc::new(fs), &paths, vec![root]).scan(&[app]);

        assert!(report.candidates.is_empty());
    }

    #[test]
    fn excludes_folders_claimed_by_installed_apps() {
        let (_temp, paths, root) = fixture();
        let fs = InMemoryFileSystem::new()
            .with_text(root.join("Acme").join("app.exe"), "")
            .with_text(root.join("Acme").join("bin").join("helper.dll"), "");
        let app = app_installed_at(root.join("Acme"));

        let report = ProgramFilesScanner::with_roots(Arc::new(fs), &paths, vec![root]).scan(&[app]);

        assert!(report.candidates.is_empty());
    }

    #[test]
    fn excludes_claimed_parent_and_child_paths() {
        let (_temp, paths, root) = fixture();
        let fs = InMemoryFileSystem::new()
            .with_text(root.join("Container").join("Acme").join("app.exe"), "")
            .with_text(root.join("Acme").join("bin").join("app.exe"), "")
            .with_text(root.join("Acme").join("bin").join("helper.dll"), "");

        let parent_claim = app_installed_at(root.join("Container").join("Acme"));
        let child_claim = app_installed_at(root.join("Acme").join("bin"));
        let report = ProgramFilesScanner::with_roots(Arc::new(fs), &paths, vec![root])
            .scan(&[parent_claim, child_claim]);

        assert!(report.candidates.is_empty());
    }

    #[test]
    fn blocks_protected_system_folders() {
        let (_temp, paths, root) = fixture();
        let fs = InMemoryFileSystem::new()
            .with_text(root.join("Microsoft").join("app.exe"), "")
            .with_text(root.join("WindowsApps").join("app.exe"), "")
            .with_text(root.join("Common Files").join("app.exe"), "");

        let report = ProgramFilesScanner::with_roots(Arc::new(fs), &paths, vec![root]).scan(&[]);

        assert!(report.candidates.is_empty());
    }

    #[test]
    fn excludes_reparse_points() {
        let (_temp, paths, root) = fixture();
        let fs = InMemoryFileSystem::new()
            .with_text(root.join("Link").join("app.exe"), "")
            .with_reparse_point(root.join("Link"));

        let report = ProgramFilesScanner::with_roots(Arc::new(fs), &paths, vec![root]).scan(&[]);

        assert!(report.candidates.is_empty());
    }

    #[test]
    fn classifies_empty_and_non_empty_folders() {
        let (_temp, paths, root) = fixture();
        let fs = InMemoryFileSystem::new()
            .with_dir(root.join("Empty Folder"))
            .with_text(root.join("Text Leftover").join("notes.txt"), "hello")
            .with_text(root.join("Dll Leftover").join("module.dll"), "");

        let report = ProgramFilesScanner::with_roots(Arc::new(fs), &paths, vec![root]).scan(&[]);

        let empty = report
            .candidates
            .iter()
            .find(|candidate| candidate.path.ends_with("Empty Folder"))
            .expect("empty candidate");
        assert!(empty.empty);
        assert_eq!(empty.confidence, ConfidenceLevel::VeryGood);
        assert!(empty.selected_by_default);

        let text = report
            .candidates
            .iter()
            .find(|candidate| candidate.path.ends_with("Text Leftover"))
            .expect("text candidate");
        assert!(!text.empty);
        assert_eq!(text.confidence, ConfidenceLevel::Questionable);
        assert!(!text.selected_by_default);

        let dll = report
            .candidates
            .iter()
            .find(|candidate| candidate.path.ends_with("Dll Leftover"))
            .expect("dll candidate");
        assert_eq!(dll.confidence, ConfidenceLevel::Bad);
        assert!(!dll.selected_by_default);
    }

    #[test]
    fn dedupes_identical_roots_and_skips_missing_roots() {
        let (temp, paths, root) = fixture();
        let fs = InMemoryFileSystem::new().with_dir(root.join("Empty"));

        let report = ProgramFilesScanner::with_roots(
            Arc::new(fs),
            &paths,
            vec![
                root.clone(),
                root.clone(),
                temp.path().join("does-not-exist"),
            ],
        )
        .scan(&[]);

        assert_eq!(report.candidates.len(), 1);
        assert_eq!(report.roots.len(), 1);
        assert!(report.failures.is_empty());
    }

    #[test]
    fn unreadable_folder_is_never_empty_or_selectable() {
        let (_temp, paths, root) = fixture();
        let denied = root.join("Denied");
        let inner = Arc::new(
            InMemoryFileSystem::new()
                .with_dir(root.join("Empty"))
                .with_text(denied.join("secret.txt"), "hidden"),
        );
        let fs = Arc::new(DenyRead {
            inner,
            denied: denied.clone(),
        });

        let report = ProgramFilesScanner::with_roots(fs, &paths, vec![root]).scan(&[]);

        assert!(report
            .candidates
            .iter()
            .all(|candidate| candidate.path != denied));
        assert!(report
            .failures
            .iter()
            .any(|failure| failure.message.contains("denied")));
        let empty = report
            .candidates
            .iter()
            .find(|candidate| candidate.path.ends_with("Empty"))
            .expect("empty candidate");
        assert!(empty.empty && empty.selected_by_default);
    }

    struct DenyRead {
        inner: Arc<InMemoryFileSystem>,
        denied: PathBuf,
    }

    impl FileSystem for DenyRead {
        fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>> {
            if normalize_path_key(path) == normalize_path_key(&self.denied) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "access denied",
                ));
            }
            self.inner.read_dir(path)
        }

        fn read_to_string(&self, path: &Path) -> io::Result<String> {
            self.inner.read_to_string(path)
        }

        fn read_prefix(&self, path: &Path, limit: usize) -> io::Result<Vec<u8>> {
            self.inner.read_prefix(path, limit)
        }

        fn exists(&self, path: &Path) -> bool {
            self.inner.exists(path)
        }

        fn is_dir(&self, path: &Path) -> bool {
            self.inner.is_dir(path)
        }

        fn file_size(&self, path: &Path) -> Option<u64> {
            self.inner.file_size(path)
        }

        fn is_reparse_point(&self, path: &Path) -> bool {
            self.inner.is_reparse_point(path)
        }

        fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
            self.inner.canonicalize(path)
        }
    }

    struct CountingFs {
        inner: InMemoryFileSystem,
        read_dir_calls: std::sync::Mutex<std::collections::HashMap<String, usize>>,
    }

    impl CountingFs {
        fn new(inner: InMemoryFileSystem) -> Self {
            Self {
                inner,
                read_dir_calls: std::sync::Mutex::new(std::collections::HashMap::new()),
            }
        }

        fn calls_for(&self, path: &Path) -> usize {
            self.read_dir_calls
                .lock()
                .unwrap()
                .get(&normalize_path_key(path))
                .copied()
                .unwrap_or(0)
        }
    }

    impl FileSystem for CountingFs {
        fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>> {
            *self
                .read_dir_calls
                .lock()
                .unwrap()
                .entry(normalize_path_key(path))
                .or_default() += 1;
            self.inner.read_dir(path)
        }

        fn read_to_string(&self, path: &Path) -> io::Result<String> {
            self.inner.read_to_string(path)
        }

        fn read_prefix(&self, path: &Path, limit: usize) -> io::Result<Vec<u8>> {
            self.inner.read_prefix(path, limit)
        }

        fn exists(&self, path: &Path) -> bool {
            self.inner.exists(path)
        }

        fn is_dir(&self, path: &Path) -> bool {
            self.inner.is_dir(path)
        }

        fn file_size(&self, path: &Path) -> Option<u64> {
            self.inner.file_size(path)
        }

        fn is_reparse_point(&self, path: &Path) -> bool {
            self.inner.is_reparse_point(path)
        }

        fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
            self.inner.canonicalize(path)
        }
    }

    #[test]
    fn single_pass_traversal_and_cheap_guard_short_circuiting() {
        let (_temp, paths, root) = fixture();
        let protected = root.join("Microsoft");
        let generic = root.join("Setup");
        let claimed = root.join("Acme");
        let link = root.join("Link");
        let leftover = root.join("Leftover");
        let sub = leftover.join("bin");

        let inner = InMemoryFileSystem::new()
            .with_text(protected.join("a.exe"), "123")
            .with_text(generic.join("b.exe"), "456")
            .with_text(claimed.join("c.exe"), "789")
            .with_text(link.join("d.exe"), "000")
            .with_reparse_point(&link)
            .with_text(leftover.join("notes.txt"), "hello")
            .with_text(sub.join("mod.dll"), "abcd");
        let fs = Arc::new(CountingFs::new(inner));
        let app = app_installed_at(claimed.clone());

        let report =
            ProgramFilesScanner::with_roots(fs.clone(), &paths, vec![root.clone()]).scan(&[app]);

        assert_eq!(report.candidates.len(), 1);
        let cand = &report.candidates[0];
        assert_eq!(cand.path, leftover);
        assert_eq!(cand.file_count, 2);
        assert_eq!(cand.size_bytes, 9);
        assert_eq!(cand.confidence, ConfidenceLevel::Bad);

        assert_eq!(fs.calls_for(&protected), 0);
        assert_eq!(fs.calls_for(&generic), 0);
        assert_eq!(fs.calls_for(&claimed), 0);
        assert_eq!(fs.calls_for(&link), 0);
        assert_eq!(fs.calls_for(&leftover), 1);
        assert_eq!(fs.calls_for(&sub), 1);
    }

    #[test]
    fn excludes_nested_reparse_points_without_descending() {
        let (_temp, paths, root) = fixture();
        let leftover = root.join("Leftover");
        let nested_link = leftover.join("sub").join("link");
        let inner = InMemoryFileSystem::new()
            .with_text(leftover.join("readme.txt"), "hi")
            .with_text(nested_link.join("hidden.txt"), "secret")
            .with_reparse_point(&nested_link);
        let fs = Arc::new(CountingFs::new(inner));

        let report = ProgramFilesScanner::with_roots(fs.clone(), &paths, vec![root]).scan(&[]);

        assert!(report.candidates.is_empty());
        assert_eq!(fs.calls_for(&nested_link), 0);
    }

    #[derive(Debug)]
    struct RecordingRemover {
        calls: std::sync::Mutex<Vec<(PathBuf, DeleteMode)>>,
        outcome: Result<RemoveOutcome, RemoveError>,
    }

    impl RecordingRemover {
        fn new(outcome: Result<RemoveOutcome, RemoveError>) -> Self {
            Self {
                calls: std::sync::Mutex::new(Vec::new()),
                outcome,
            }
        }
    }

    impl FileRemover for RecordingRemover {
        fn remove(&self, path: &Path, mode: DeleteMode) -> Result<RemoveOutcome, RemoveError> {
            self.calls.lock().unwrap().push((path.to_path_buf(), mode));
            self.outcome.clone()
        }
    }

    #[test]
    fn deletes_a_valid_unclaimed_direct_child() {
        let (_temp, paths, root) = fixture();
        let target = root.join("Leftover");
        let fs = Arc::new(InMemoryFileSystem::new().with_dir(&target));
        let remover = RecordingRemover::new(Ok(RemoveOutcome::Recycled));
        let scanner = ProgramFilesScanner::with_roots(fs, &paths, vec![root]);

        let deletions = scanner.delete(
            std::slice::from_ref(&target),
            &[],
            &remover,
            DeleteMode::RecycleBin,
        );

        assert_eq!(deletions.len(), 1);
        assert_eq!(deletions[0].path, target);
        assert_eq!(deletions[0].outcome, Some(RemoveOutcome::Recycled));
        assert!(deletions[0].error.is_none());
        assert_eq!(
            *remover.calls.lock().unwrap(),
            [(target, DeleteMode::RecycleBin)]
        );
    }

    #[test]
    fn delete_rechecks_newly_registered_driver_before_removing_folder() {
        use crate::ports::{RegistryHive, RegistryKey, RegistryView};
        use crate::test_support::{string_value, MockRegistry};
        let (_temp, paths, root) = fixture();
        let target = root.join("Leftover");
        let driver = target.join("sample.sys");
        let fs = Arc::new(
            InMemoryFileSystem::new()
                .with_dir(&target)
                .with_file(&driver, vec![0]),
        );
        let scanner = ProgramFilesScanner::with_roots(fs, &paths, vec![root]);
        let key = RegistryKey::new(
            RegistryHive::Hklm,
            RegistryView::Native64,
            r"SYSTEM\CurrentControlSet\Services\Sample",
        );
        let registry = MockRegistry::new().with_key(
            key,
            vec![string_value(
                "ImagePath",
                &format!(r"\??\{}", driver.display()),
            )],
        );
        let scanner = scanner.with_services(Arc::new(registry));
        let remover = RecordingRemover::new(Ok(RemoveOutcome::Recycled));
        let results = scanner.delete(&[target], &[], &remover, DeleteMode::RecycleBin);
        assert!(results[0]
            .error
            .as_deref()
            .unwrap()
            .contains("registered service"));
        assert!(remover.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn unreadable_service_list_blocks_folder_removal() {
        use crate::ports::{RegistryError, RegistryHive, RegistryKey, RegistryView};
        let (_temp, paths, root) = fixture();
        let target = root.join("Leftover");
        let fs = Arc::new(InMemoryFileSystem::new().with_dir(&target));
        let key = RegistryKey::new(
            RegistryHive::Hklm,
            RegistryView::Native64,
            r"SYSTEM\CurrentControlSet\Services",
        );
        let registry = crate::test_support::MockRegistry::new()
            .with_failure(key, RegistryError::new(5, "access denied"));
        let scanner = ProgramFilesScanner::with_roots(fs, &paths, vec![root])
            .with_services(Arc::new(registry));
        assert_eq!(scanner.scan(&[]).failures.len(), 1);
        let remover = RecordingRemover::new(Ok(RemoveOutcome::Recycled));
        let results = scanner.delete(&[target], &[], &remover, DeleteMode::RecycleBin);
        assert!(results[0].error.is_some());
        assert!(remover.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn permanent_mode_is_forwarded_to_the_remover() {
        let (_temp, paths, root) = fixture();
        let target = root.join("Leftover");
        let fs = Arc::new(InMemoryFileSystem::new().with_dir(&target));
        let remover = RecordingRemover::new(Ok(RemoveOutcome::PermanentlyDeleted));
        let scanner = ProgramFilesScanner::with_roots(fs, &paths, vec![root]);

        let deletions = scanner.delete(
            std::slice::from_ref(&target),
            &[],
            &remover,
            DeleteMode::Permanent,
        );

        assert_eq!(
            deletions[0].outcome,
            Some(RemoveOutcome::PermanentlyDeleted)
        );
        assert_eq!(
            *remover.calls.lock().unwrap(),
            [(target, DeleteMode::Permanent)]
        );
    }

    #[test]
    fn refuses_a_folder_claimed_by_a_remaining_app() {
        let (_temp, paths, root) = fixture();
        let target = root.join("Acme");
        let fs = Arc::new(InMemoryFileSystem::new().with_dir(&target));
        let remover = RecordingRemover::new(Ok(RemoveOutcome::Recycled));
        let scanner = ProgramFilesScanner::with_roots(fs, &paths, vec![root]);

        let deletions = scanner.delete(
            &[target],
            &[app_installed_at(target_path(&paths, "Acme"))],
            &remover,
            DeleteMode::RecycleBin,
        );

        assert!(deletions[0].error.is_some());
        assert!(deletions[0].outcome.is_none());
        assert!(remover.calls.lock().unwrap().is_empty());
    }

    fn target_path(paths: &SystemPaths, name: &str) -> PathBuf {
        paths
            .program_files
            .as_ref()
            .expect("program files")
            .join(name)
    }

    #[test]
    fn refuses_a_folder_that_is_not_a_direct_child() {
        let (_temp, paths, root) = fixture();
        let nested = root.join("Vendor").join("Nested");
        let fs = Arc::new(InMemoryFileSystem::new().with_dir(&nested));
        let remover = RecordingRemover::new(Ok(RemoveOutcome::Recycled));
        let scanner = ProgramFilesScanner::with_roots(fs, &paths, vec![root]);

        let deletions = scanner.delete(&[nested], &[], &remover, DeleteMode::RecycleBin);

        assert!(deletions[0]
            .error
            .as_deref()
            .is_some_and(|error| error.contains("direct child")));
        assert!(remover.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn refuses_a_reparse_point_target() {
        let (_temp, paths, root) = fixture();
        let link = root.join("Link");
        let fs = Arc::new(
            InMemoryFileSystem::new()
                .with_dir(&link)
                .with_reparse_point(&link),
        );
        let remover = RecordingRemover::new(Ok(RemoveOutcome::Recycled));
        let scanner = ProgramFilesScanner::with_roots(fs, &paths, vec![root]);

        let deletions = scanner.delete(&[link], &[], &remover, DeleteMode::RecycleBin);

        assert!(deletions[0]
            .error
            .as_deref()
            .is_some_and(|error| error.contains("reparse point")));
        assert!(remover.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn refuses_a_target_that_is_already_gone() {
        let (_temp, paths, root) = fixture();
        let fs = Arc::new(InMemoryFileSystem::new());
        let remover = RecordingRemover::new(Ok(RemoveOutcome::Recycled));
        let scanner = ProgramFilesScanner::with_roots(fs, &paths, vec![root.clone()]);

        let deletions = scanner.delete(&[root.join("Gone")], &[], &remover, DeleteMode::RecycleBin);

        assert!(deletions[0]
            .error
            .as_deref()
            .is_some_and(|error| error.contains("no longer exists")));
        assert!(remover.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn reports_a_remover_failure_without_a_fake_outcome() {
        let (_temp, paths, root) = fixture();
        let target = root.join("Locked");
        let fs = Arc::new(InMemoryFileSystem::new().with_dir(&target));
        let remover = RecordingRemover::new(Err(RemoveError::new(32, "file is in use")));
        let scanner = ProgramFilesScanner::with_roots(fs, &paths, vec![root]);

        let deletions = scanner.delete(&[target], &[], &remover, DeleteMode::RecycleBin);

        assert_eq!(deletions[0].error.as_deref(), Some("file is in use"));
        assert!(deletions[0].outcome.is_none());
    }
}
