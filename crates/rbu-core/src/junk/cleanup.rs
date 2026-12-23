//! Reversible cleanup orchestration.

use super::{CleanupChoice, FolderSelection};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::junk::backup::RegistryBackup;
use crate::junk::model::{JunkCandidate, JunkKind};
use crate::junk::reboot::RebootScheduler;
use crate::model::AppEntry;
use crate::paths::SystemPaths;
use crate::ports::{
    DeleteMode, FileRemover, FileSystem, FileWriter, RebootDeleteErrorKind, RebootDeleter,
    RegistryKey, RegistryReader, RegistryWriter, RemoveOutcome,
};
use crate::safety::{ConfidenceLevel, PathRole, RegistryRole, SafetyEngine};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanupOptions {
    pub min_confidence: ConfidenceLevel,
    pub allow_questionable: bool,
    /// Opt-in for manually unlocked bad-rated candidates. Hard-blocked
    /// candidates are still rejected by the safety re-check.
    #[serde(default)]
    pub allow_risky: bool,
    /// Allow AppData folders at the selected confidence without authorizing other review-only items.
    #[serde(default)]
    pub include_app_data: bool,
    /// Only the review UI can opt in. CLI confidence is insufficient.
    #[serde(default)]
    pub reviewed_user_data: bool,
    pub delete_mode: DeleteMode,
    pub permanent_fallback: bool,
    /// Opt-in: when a delete fails because a process holds the path, register
    /// it for deletion at the next reboot. Off by default because it needs an
    /// administrator token and leaves the run pending a reboot.
    #[serde(default, alias = "schedule_reboot_delete")]
    pub delete_on_reboot: bool,
    pub backup_root: Option<PathBuf>,
    pub dry_run: bool,
}

impl Default for CleanupOptions {
    fn default() -> Self {
        Self {
            min_confidence: ConfidenceLevel::Good,
            allow_questionable: false,
            allow_risky: false,
            reviewed_user_data: false,
            include_app_data: false,
            delete_mode: DeleteMode::RecycleBin,
            permanent_fallback: false,
            delete_on_reboot: false,
            backup_root: None,
            dry_run: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupStatus {
    Cleaned,
    Recycled,
    /// Locked: registered for deletion at the next reboot, still on disk.
    #[serde(rename = "scheduled_on_reboot", alias = "scheduled_for_reboot")]
    ScheduledOnReboot,
    Skipped,
    Failed,
    DryRun,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupResult {
    pub candidate_id: String,
    pub kind: JunkKind,
    pub display: String,
    pub status: CleanupStatus,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledOnRebootSummary {
    /// Locked leftover candidates registered for boot-time removal.
    pub count: usize,
    /// Every file and directory actually queued in `PendingFileRenameOperations`.
    pub paths: Vec<PathBuf>,
    pub reboot_recommended: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupSummary {
    /// Successfully removed or recycled leftover candidates.
    pub deleted: usize,
    pub failed: usize,
    pub scheduled_on_reboot: ScheduledOnRebootSummary,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupReport {
    pub results: Vec<CleanupResult>,
    pub backup_directory: Option<PathBuf>,
    pub aborted: bool,
    /// Paths whose delete failed because a running process holds them. A
    /// reboot-scheduled delete is the only way left for these, and the GUI
    /// offers it explicitly instead of trying it on a default run.
    #[serde(default)]
    pub locked_paths: Vec<PathBuf>,
    /// Every path the platform accepted for deletion at the next reboot.
    #[serde(default)]
    pub scheduled_on_reboot_paths: Vec<PathBuf>,
}

impl CleanupReport {
    /// Items registered for deletion at the next reboot.
    pub fn scheduled_on_reboot(&self) -> usize {
        self.results
            .iter()
            .filter(|result| result.status == CleanupStatus::ScheduledOnReboot)
            .count()
    }

    /// Backwards-compatible spelling for callers that used the older name.
    pub fn scheduled_for_reboot(&self) -> usize {
        self.scheduled_on_reboot()
    }

    pub fn scheduled_on_reboot_paths(&self) -> &[PathBuf] {
        &self.scheduled_on_reboot_paths
    }

    /// The run changed the machine but needs a reboot to finish.
    pub fn reboot_recommended(&self) -> bool {
        self.scheduled_on_reboot() > 0
    }

    /// Backwards-compatible spelling for callers that used the older name.
    pub fn requires_reboot(&self) -> bool {
        self.reboot_recommended()
    }

    pub fn summary(&self) -> CleanupSummary {
        let deleted = self
            .results
            .iter()
            .filter(|result| {
                matches!(
                    result.status,
                    CleanupStatus::Cleaned | CleanupStatus::Recycled
                )
            })
            .count();
        let failed = self
            .results
            .iter()
            .filter(|result| result.status == CleanupStatus::Failed)
            .count();
        let count = self.scheduled_on_reboot();
        CleanupSummary {
            deleted,
            failed,
            scheduled_on_reboot: ScheduledOnRebootSummary {
                count,
                paths: self.scheduled_on_reboot_paths.clone(),
                reboot_recommended: count > 0,
            },
        }
    }
}

pub struct CleanupEngine {
    fs: Arc<dyn FileSystem>,
    registry: Arc<dyn RegistryReader>,
    registry_writer: Arc<dyn RegistryWriter>,
    remover: Arc<dyn FileRemover>,
    writer: Arc<dyn FileWriter>,
    paths: SystemPaths,
    options: CleanupOptions,
    /// Only set when the caller opted into reboot scheduling; without it the
    /// engine reports locked paths and deletes nothing extra.
    rebooter: Option<Arc<dyn RebootDeleter>>,
    tasks: Option<Arc<dyn super::TaskFolders>>,
}

impl CleanupEngine {
    pub fn new(
        fs: Arc<dyn FileSystem>,
        registry: Arc<dyn RegistryReader>,
        registry_writer: Arc<dyn RegistryWriter>,
        remover: Arc<dyn FileRemover>,
        writer: Arc<dyn FileWriter>,
        paths: SystemPaths,
        options: CleanupOptions,
    ) -> Self {
        Self {
            fs,
            registry,
            registry_writer,
            remover,
            writer,
            paths,
            options,
            rebooter: None,
            tasks: None,
        }
    }

    pub fn with_task_folders(mut self, tasks: Arc<dyn super::TaskFolders>) -> Self {
        self.tasks = Some(tasks);
        self
    }

    /// Opt in to registering locked leftovers for deletion at the next reboot.
    /// Ignored unless [`CleanupOptions::delete_on_reboot`] is also set.
    pub fn with_reboot_deleter(mut self, deleter: Arc<dyn RebootDeleter>) -> Self {
        self.rebooter = Some(deleter);
        self
    }

    pub fn run(
        &self,
        candidates: &[JunkCandidate],
        uninstalled: &[AppEntry],
        remaining: &[AppEntry],
    ) -> CleanupReport {
        self.run_reviewed(
            candidates,
            uninstalled,
            remaining,
            &candidates
                .iter()
                .map(|c| (c.id.clone(), CleanupChoice::Whole))
                .collect(),
        )
    }

    pub fn run_reviewed(
        &self,
        candidates: &[JunkCandidate],
        uninstalled: &[AppEntry],
        remaining: &[AppEntry],
        choices: &BTreeMap<String, CleanupChoice>,
    ) -> CleanupReport {
        let safety = SafetyEngine::new(self.fs.as_ref(), &self.paths, remaining);
        let mut report = CleanupReport::default();
        let mut selected = Vec::new();

        for candidate in candidates {
            let Some(choice) = choices.get(&candidate.id) else {
                continue;
            };
            if let Some(conflict) = selection_conflict(candidate, candidates, choices) {
                report.results.push(skip(candidate, &conflict));
                continue;
            }
            let Some(app) = uninstalled
                .iter()
                .find(|app| candidate.app_ids.iter().any(|id| id == &app.id))
            else {
                report.results.push(skip(
                    candidate,
                    "source application is not in the uninstall list",
                ));
                continue;
            };
            if app.source.skips_leftovers() {
                report.results.push(skip(
                    candidate,
                    "Windows features and updates are managed by Component Based Servicing; leftover cleanup is skipped",
                ));
                continue;
            }

            if matches!(
                candidate.kind,
                JunkKind::TaskFolder | JunkKind::RegisteredApplication | JunkKind::EmptyRegistryKey
            ) || candidate.registration.is_some()
            {
                if !self.options.reviewed_user_data
                    || !self.options.allow_questionable
                    || self.options.min_confidence > ConfidenceLevel::Questionable
                    || candidate.manual_only
                    || candidate.hard_blocked
                    || !matches!(choice, CleanupChoice::Whole)
                    || candidate.registry_key.is_some()
                    || candidate.path.is_some()
                    || !candidate.registration.as_ref().is_some_and(|r| {
                        r.matches(app, candidate, remaining)
                            && r.current(self.registry.as_ref(), self.tasks.as_deref()) == Ok(true)
                    })
                {
                    report.results.push(skip(
                        candidate,
                        "Registration changed or could not be verified. Scan again.",
                    ));
                } else {
                    selected.push(candidate.clone());
                }
                continue;
            }
            let mut fresh = crate::safety::FolderPreview::default();
            let assessment = match (&candidate.registry_key, &candidate.path) {
                (Some(key), _) if candidate.kind.is_registry() => {
                    let role = match candidate.kind {
                        JunkKind::UninstallRegistryKey => RegistryRole::UninstallKey,
                        _ => RegistryRole::AppKey,
                    };
                    safety.assess_registry(app, key, role)
                }
                (_, Some(path)) => {
                    let role = PathRole::Shortcut {
                        target: candidate.target.clone(),
                    };
                    let role = if matches!(
                        candidate.kind,
                        JunkKind::StartMenuShortcut | JunkKind::DesktopShortcut
                    ) {
                        role
                    } else if candidate.kind == JunkKind::InstallDirectory {
                        PathRole::InstallDirectory
                    } else if candidate.kind == JunkKind::PublisherDirectory {
                        PathRole::PublisherDirectory
                    } else {
                        PathRole::AppDataDirectory
                    };
                    safety.assess_with_preview(
                        app,
                        path,
                        &role,
                        candidate.contents.as_ref().map(|_| &mut fresh),
                    )
                }
                _ => {
                    report
                        .results
                        .push(skip(candidate, "candidate has no path or registry key"));
                    continue;
                }
            };
            if candidate.kind == JunkKind::AppDataDirectory
                && !self.options.reviewed_user_data
                && !self.options.include_app_data
            {
                report.results.push(skip(
                    candidate,
                    "application data requires explicit selection",
                ));
                continue;
            }
            if candidate.requires_review
                && candidate.kind != JunkKind::AppDataDirectory
                && !self.options.reviewed_user_data
            {
                report
                    .results
                    .push(skip(candidate, "saved data requires explicit selection"));
                continue;
            }
            if candidate.manual_only {
                report.results.push(skip(
                    candidate,
                    "scheduled tasks and services require manual review",
                ));
                continue;
            }
            if assessment.hard_blocked {
                report.results.push(skip(
                    candidate,
                    &format!("safety blocked: {}", assessment.reasons.join("; ")),
                ));
                continue;
            }
            if assessment.level == ConfidenceLevel::Bad && !self.options.allow_risky {
                report.results.push(skip(
                    candidate,
                    &format!(
                        "bad-rated candidate requires explicit unlock: {}",
                        assessment.reasons.join("; ")
                    ),
                ));
                continue;
            }
            if assessment.level < self.options.min_confidence {
                report.results.push(skip(
                    candidate,
                    &format!(
                        "confidence {} below minimum {}",
                        assessment.level.label(),
                        self.options.min_confidence.label()
                    ),
                ));
                continue;
            }
            if assessment.level == ConfidenceLevel::Questionable && !self.options.allow_questionable
            {
                report.results.push(skip(
                    candidate,
                    "questionable candidate requires explicit opt-in",
                ));
                continue;
            }
            if let Some(tree) = &candidate.contents {
                if tree.as_ref() != &fresh
                    || assessment.stats.is_none()
                    || candidate.file_count != assessment.stats.map(|(_, files)| files)
                    || candidate.size_bytes != assessment.stats.map(|(bytes, _)| bytes)
                {
                    report.results.push(skip(
                        candidate,
                        "Folder contents changed. Scan again before cleaning.",
                    ));
                    continue;
                }
            }
            if let CleanupChoice::Only(pick) = choice {
                if candidate.contents.as_ref() != Some(&pick.tree)
                    || candidate.registry_key.is_some()
                    || candidate.path.is_none()
                    || !self.options.reviewed_user_data
                    || self.options.delete_on_reboot
                    || pick.summary() != super::Mark::Mixed
                {
                    report.results.push(skip(
                        candidate,
                        "Invalid folder selection. Scan again before cleaning.",
                    ));
                    continue;
                }
            }
            selected.push(candidate.clone());
        }

        if self.options.dry_run {
            for candidate in &selected {
                report.results.push(CleanupResult {
                    candidate_id: candidate.id.clone(),
                    kind: candidate.kind,
                    display: candidate.display.clone(),
                    status: CleanupStatus::DryRun,
                    message: "would be cleaned".into(),
                });
            }
            return report;
        }

        let registry_keys: Vec<RegistryKey> = selected
            .iter()
            .filter_map(|candidate| candidate.registry_key.clone())
            .collect();
        let registrations: Vec<_> = selected
            .iter()
            .filter_map(|c| c.registration.as_ref()?.backup())
            .collect();
        if !registry_keys.is_empty() || !registrations.is_empty() {
            let root = self.backup_root();
            let backup = root.as_deref().map(|root| {
                RegistryBackup::build_reviewed(
                    self.registry.as_ref(),
                    self.writer.as_ref(),
                    root,
                    &registry_keys,
                    &registrations,
                )
            });
            match backup {
                Some(Ok(backup)) => {
                    report.backup_directory = Some(backup.directory.clone());
                }
                Some(Err(error)) => {
                    report.aborted = true;
                    for candidate in &selected {
                        report.results.push(CleanupResult {
                            candidate_id: candidate.id.clone(),
                            kind: candidate.kind,
                            display: candidate.display.clone(),
                            status: CleanupStatus::Failed,
                            message: format!("backup failed, nothing deleted: {error}"),
                        });
                    }
                    return report;
                }
                None => {
                    report.aborted = true;
                    for candidate in &selected {
                        report.results.push(CleanupResult {
                            candidate_id: candidate.id.clone(),
                            kind: candidate.kind,
                            display: candidate.display.clone(),
                            status: CleanupStatus::Failed,
                            message: "no backup directory available, nothing deleted".into(),
                        });
                    }
                    return report;
                }
            }
        }

        for candidate in selected
            .iter()
            .filter(|candidate| candidate.kind.is_registry())
        {
            if candidate.registration.is_some() {
                continue;
            }
            let Some(key) = &candidate.registry_key else {
                continue;
            };
            report
                .results
                .push(match self.registry_writer.delete_tree(key) {
                    Ok(()) => cleaned(candidate, "registry key deleted"),
                    Err(error) => failed(candidate, error.to_string()),
                });
        }

        for candidate in &selected {
            if let Some(registration) = &candidate.registration {
                report.results.push(
                    match registration.remove(
                        self.registry.as_ref(),
                        self.registry_writer.as_ref(),
                        self.tasks.as_deref(),
                    ) {
                        Ok(()) => cleaned(candidate, "Removed and verified"),
                        Err(message) => failed(candidate, message),
                    },
                );
            }
        }

        // A complete reviewed parent already includes its children. Recycling
        // them first would invalidate the parent's snapshot and double-count bytes.
        let mut included = BTreeMap::<String, Vec<String>>::new();
        let mut files: Vec<&JunkCandidate> = selected
            .iter()
            .filter(|candidate| !candidate.kind.is_registry() && candidate.registration.is_none())
            .collect();
        files.sort_by_key(|candidate| {
            std::cmp::Reverse(
                candidate
                    .path
                    .as_deref()
                    .map(|path| path.components().count())
                    .unwrap_or(0),
            )
        });
        for candidate in files {
            if let Some(parent) = candidates
                .iter()
                .filter(|other| {
                    other.contents.is_some()
                        && matches!(choices.get(&other.id), Some(CleanupChoice::Whole))
                        && contains_candidate(other, candidate)
                })
                .min_by_key(|other| other.path.as_ref().map(|p| p.components().count()))
            {
                included
                    .entry(parent.id.clone())
                    .or_default()
                    .push(candidate.display.clone());
                continue;
            }
            if candidates.iter().any(|other| {
                contains_candidate(candidate, other) && !selected.iter().any(|s| s.id == other.id)
            }) {
                report.results.push(skip(
                    candidate,
                    "An inner selection could not be verified. Scan again.",
                ));
                continue;
            }
            let Some(path) = &candidate.path else {
                continue;
            };
            if self.fs.is_reparse_point(path) {
                report
                    .results
                    .push(skip(candidate, "candidate became a reparse point"));
                continue;
            }
            if !self.fs.exists(path) {
                report
                    .results
                    .push(skip(candidate, "path no longer exists"));
                continue;
            }
            if candidate.kind == JunkKind::PublisherDirectory
                && !self
                    .fs
                    .read_dir(path)
                    .is_ok_and(|entries| entries.is_empty())
            {
                report
                    .results
                    .push(skip(candidate, "publisher folder is no longer empty"));
                continue;
            }
            if let Some(CleanupChoice::Only(pick)) = choices.get(&candidate.id) {
                self.recycle_selected(candidate, path, pick, &mut report);
                continue;
            }
            if let Some(tree) = &candidate.contents {
                let mut now = crate::safety::FolderPreview::default();
                if path.ancestors().any(|p| self.fs.is_reparse_point(p))
                    || !self.fs.is_dir(path)
                    || !crate::safety::inspect_directory_tree(
                        self.fs.as_ref(),
                        path,
                        &PathRole::AppDataDirectory,
                        Some(&mut now),
                    )
                    .is_ok_and(|check| check.block_reason().is_none() && now == **tree)
                {
                    report.results.push(skip(
                        candidate,
                        "Folder changed. Scan again before cleaning.",
                    ));
                    continue;
                }
            }
            let outcome = match self.remover.remove(path, self.options.delete_mode) {
                Ok(RemoveOutcome::Recycled) => {
                    report.results.push(CleanupResult {
                        candidate_id: candidate.id.clone(),
                        kind: candidate.kind,
                        display: candidate.display.clone(),
                        status: CleanupStatus::Recycled,
                        message: "moved to Recycle Bin".into(),
                    });
                    continue;
                }
                Ok(RemoveOutcome::PermanentlyDeleted) => {
                    report
                        .results
                        .push(cleaned(candidate, "deleted permanently"));
                    continue;
                }
                Err(error) => error,
            };

            // Finish the ordinary deletion strategy before considering the
            // reboot fallback: a permanent retry may still remove the item.
            let mut final_error = outcome.clone();
            let mut failure_message = outcome.to_string();
            if self.options.delete_mode == DeleteMode::RecycleBin && self.options.permanent_fallback
            {
                match self.remover.remove(path, DeleteMode::Permanent) {
                    Ok(RemoveOutcome::PermanentlyDeleted) => {
                        report.results.push(cleaned(
                            candidate,
                            "Recycle Bin failed; deleted permanently",
                        ));
                        continue;
                    }
                    Ok(RemoveOutcome::Recycled) => {
                        report
                            .results
                            .push(cleaned(candidate, "Recycle Bin failed; removed"));
                        continue;
                    }
                    Err(retry) => {
                        failure_message = format!("{outcome}; permanent retry failed: {retry}");
                        final_error = retry;
                    }
                }
            }

            // A locked path is recorded even when the caller did not opt in:
            // the GUI counts them to offer the reboot action.
            if final_error.is_sharing_violation() {
                report.locked_paths.push(path.clone());
            }
            if let Some((result, scheduled_paths)) =
                self.schedule_reboot(candidate, path, &final_error, &failure_message)
            {
                for scheduled in scheduled_paths {
                    if !report.scheduled_on_reboot_paths.contains(&scheduled) {
                        report.scheduled_on_reboot_paths.push(scheduled);
                    }
                }
                report.results.push(result);
            } else {
                report.results.push(failed(candidate, failure_message));
            }
        }

        for result in &mut report.results {
            if let Some(children) = included.remove(&result.candidate_id) {
                result
                    .display
                    .push_str(&format!(" (including {})", children.join(", ")));
            }
        }
        report
    }

    fn recycle_selected(
        &self,
        candidate: &JunkCandidate,
        root: &std::path::Path,
        pick: &FolderSelection,
        report: &mut CleanupReport,
    ) {
        let Some(targets) = pick.targets(root) else {
            report.results.push(skip(
                candidate,
                "Invalid folder selection. Rescan before cleanup.",
            ));
            return;
        };
        for (path, index) in targets {
            let mut result = CleanupResult {
                candidate_id: candidate.id.clone(),
                kind: candidate.kind,
                display: path.display().to_string(),
                status: CleanupStatus::Skipped,
                message: "Path changed. Scan again before cleaning.".into(),
            };
            if path.starts_with(root)
                && path != root
                && !path.ancestors().any(|p| self.fs.is_reparse_point(p))
                && pick.unchanged(self.fs.as_ref(), &path, index)
            {
                match self.remover.remove(&path, DeleteMode::RecycleBin) {
                    Ok(RemoveOutcome::Recycled) => {
                        result.status = CleanupStatus::Recycled;
                        result.message = "moved to Recycle Bin".into();
                    }
                    Ok(RemoveOutcome::PermanentlyDeleted) => {
                        result.status = CleanupStatus::Cleaned;
                        result.message = "deleted permanently".into();
                    }
                    Err(error) => {
                        result.status = CleanupStatus::Failed;
                        result.message = error.to_string();
                    }
                }
            } else {
                result.message = "Path changed. Stopped cleaning this folder. Scan again.".into();
                report.results.push(result);
                break;
            }
            report.results.push(result);
        }
    }

    /// Opt-in reboot fallback for one locked path.
    ///
    /// Returns `None` when the caller did not ask for it or the failure was not
    /// a sharing/lock error, so the ordinary failure path keeps its message.
    fn schedule_reboot(
        &self,
        candidate: &JunkCandidate,
        path: &std::path::Path,
        error: &crate::ports::RemoveError,
        failure_message: &str,
    ) -> Option<(CleanupResult, Vec<PathBuf>)> {
        if !self.options.delete_on_reboot || !error.is_sharing_violation() {
            return None;
        }
        let Some(deleter) = self.rebooter.as_ref() else {
            return Some((
                failed(
                    candidate,
                    format!(
                        "{failure_message}; deletion on reboot not scheduled: no scheduler configured"
                    ),
                ),
                Vec::new(),
            ));
        };
        let report = RebootScheduler::new(self.fs.clone(), deleter.clone()).schedule(path);
        if report.scheduled.is_empty() {
            if report
                .failures
                .iter()
                .any(|failure| failure.kind == RebootDeleteErrorKind::RequiresElevation)
            {
                return Some((
                    failed(
                        candidate,
                        "Locked by another process — restart RBU as Administrator to schedule removal on next reboot"
                            .into(),
                    ),
                    Vec::new(),
                ));
            }
            let reason = report
                .failures
                .first()
                .map(|failure| failure.message.clone())
                .unwrap_or_else(|| "no path could be scheduled".into());
            return Some((
                failed(
                    candidate,
                    format!("{failure_message}; deletion on reboot not scheduled: {reason}"),
                ),
                Vec::new(),
            ));
        }
        let mut message = format!(
            "locked; {} path(s) scheduled for deletion on reboot",
            report.scheduled.len()
        );
        if !report.failures.is_empty() {
            message.push_str(&format!(", {} not scheduled", report.failures.len()));
        }
        Some((
            CleanupResult {
                candidate_id: candidate.id.clone(),
                kind: candidate.kind,
                display: candidate.display.clone(),
                status: CleanupStatus::ScheduledOnReboot,
                message,
            },
            report.scheduled,
        ))
    }

    fn backup_root(&self) -> Option<PathBuf> {
        if let Some(root) = &self.options.backup_root {
            return Some(root.clone());
        }
        let base = crate::footprint::backups_root_in(self.paths.local_appdata.as_ref()?);
        Some(base.join(time::OffsetDateTime::now_utc().unix_timestamp().to_string()))
    }
}

fn contains_candidate(parent: &JunkCandidate, child: &JunkCandidate) -> bool {
    use crate::util::{is_path_child, normalize_path_key};
    parent.id != child.id
        && parent
            .path
            .as_ref()
            .zip(child.path.as_ref())
            .is_some_and(|(outer, inner)| {
                is_path_child(&normalize_path_key(inner), &normalize_path_key(outer))
            })
}

fn selection_conflict(
    candidate: &JunkCandidate,
    candidates: &[JunkCandidate],
    choices: &BTreeMap<String, CleanupChoice>,
) -> Option<String> {
    use crate::util::{normalize_path_key, path_is_within};
    let path = candidate.path.as_ref()?;
    let key = normalize_path_key(path);
    for other in candidates {
        if other.id == candidate.id {
            continue;
        }
        let Some(other_path) = &other.path else {
            continue;
        };
        let other_key = normalize_path_key(other_path);
        let inner = path_is_within(&other_key, &key);
        let outer = path_is_within(&key, &other_key);
        if (inner
            && (!matches!(choices.get(&other.id), Some(CleanupChoice::Whole))
                || matches!(choices.get(&candidate.id), Some(CleanupChoice::Only(_)))))
            || (outer && matches!(choices.get(&other.id), Some(CleanupChoice::Only(_))))
        {
            let (parent, child) = if inner {
                (path, other_path)
            } else {
                (other_path, path)
            };
            return Some(format!(
                "{} contains {}. Uncheck the outer folder and review the inner folder separately.",
                parent.display(),
                child.display()
            ));
        }
    }
    None
}

fn cleaned(candidate: &JunkCandidate, message: &str) -> CleanupResult {
    CleanupResult {
        candidate_id: candidate.id.clone(),
        kind: candidate.kind,
        display: candidate.display.clone(),
        status: CleanupStatus::Cleaned,
        message: message.into(),
    }
}

fn failed(candidate: &JunkCandidate, message: String) -> CleanupResult {
    CleanupResult {
        candidate_id: candidate.id.clone(),
        kind: candidate.kind,
        display: candidate.display.clone(),
        status: CleanupStatus::Failed,
        message,
    }
}

fn skip(candidate: &JunkCandidate, message: &str) -> CleanupResult {
    CleanupResult {
        candidate_id: candidate.id.clone(),
        kind: candidate.kind,
        display: candidate.display.clone(),
        status: CleanupStatus::Skipped,
        message: message.into(),
    }
}
