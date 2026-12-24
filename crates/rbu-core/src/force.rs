//! Force-uninstall eligibility and cancellable removal orchestration.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::hooks::{run_hook_cancellable, validate_hook, HookConfig, HookPhase};
use crate::junk::RegistryBackup;
use crate::model::{AppEntry, AppSource, InstallerType};
use crate::paths::SystemPaths;
use crate::ports::{
    DeleteMode, FileRemover, FileSystem, FileWriter, RegistryReader, RegistryWriter,
};
use crate::runner::{
    CancelSignal, CancellationToken, ProcessControl, ProcessLauncher, QueueControl, QueueEvent,
    QueueEvents, QueueItemStatus, QueueResult, QueueSummary,
};
use crate::safety::{ConfidenceLevel, PathRole, SafetyEngine};
use crate::startup::StartupManager;

/// Reason a discovered app cannot be force-uninstalled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForceIneligibility {
    Protected,
    WindowsComponent,
    SystemComponent,
    StoreAppX,
    LauncherGame,
    MsiRegistration,
    NoInstallLocation,
    SharedSystemLocation,
}

impl ForceIneligibility {
    pub fn label(self) -> &'static str {
        match self {
            Self::Protected => "protected apps cannot be force-uninstalled",
            Self::WindowsComponent => {
                "Windows features and updates are managed by Windows and cannot be force-uninstalled"
            }
            Self::SystemComponent => "system components are blocked",
            Self::StoreAppX => "Store/AppX apps need the native uninstaller",
            Self::LauncherGame => "game launcher-managed apps need their launcher",
            Self::MsiRegistration => {
                "MSI installs need the native Windows Installer uninstaller"
            }
            Self::NoInstallLocation => "no install location is known",
            Self::SharedSystemLocation => "shared or system install roots cannot be removed",
        }
    }
}

/// Check whether an app is eligible for force (manual) uninstall.
///
/// Pure: never touches the filesystem; only metadata on `app` and the caller's
/// protected-id set decides. Ordering is deliberate so the most specific safety
/// reason wins.
pub fn force_eligibility(app: &AppEntry, is_protected: bool) -> Result<(), ForceIneligibility> {
    if is_protected {
        return Err(ForceIneligibility::Protected);
    }
    if app.source.is_windows_component() {
        return Err(ForceIneligibility::WindowsComponent);
    }
    if app.is_system_component {
        return Err(ForceIneligibility::SystemComponent);
    }
    if app.source == AppSource::AppX || app.installer_type == InstallerType::AppX {
        return Err(ForceIneligibility::StoreAppX);
    }
    if app.source.is_game() {
        return Err(ForceIneligibility::LauncherGame);
    }
    if app.installer_type == InstallerType::Msi || app.source == AppSource::Msi {
        return Err(ForceIneligibility::MsiRegistration);
    }
    if app
        .install_location
        .as_ref()
        .is_none_or(|path| path.as_os_str().is_empty() || path.to_string_lossy().trim().is_empty())
    {
        return Err(ForceIneligibility::NoInstallLocation);
    }
    if app.install_location.as_deref().is_some_and(|path| {
        let key = crate::util::normalize_path_key(path);
        is_shared_or_system_root(&key)
    }) {
        return Err(ForceIneligibility::SharedSystemLocation);
    }
    Ok(())
}

/// Exact shared/system roots must never be fed to the leftover cleaner as an
/// app install directory: removing one could wipe unrelated software or Windows.
fn is_shared_or_system_root(normalized_key: &str) -> bool {
    let bytes = normalized_key.as_bytes();
    let drive_root =
        bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    drive_root
        || matches!(
            normalized_key,
            r"c:\program files"
                | r"c:\program files (x86)"
                | r"c:\windows"
                | r"c:\programdata"
                | r"c:\program files\common files"
        )
}

/// Options controlling one Force Uninstall run.
#[derive(Debug, Clone)]
pub struct ForceOptions {
    pub dry_run: bool,
    pub timeout: Duration,
    pub hooks: HookConfig,
    pub backup_root: Option<PathBuf>,
    pub delete_mode: DeleteMode,
    pub auto_kill_locking_processes: bool,
    pub protected_ids: BTreeSet<String>,
}

impl Default for ForceOptions {
    fn default() -> Self {
        Self {
            dry_run: false,
            timeout: Duration::from_secs(15 * 60),
            hooks: HookConfig::default(),
            backup_root: None,
            delete_mode: DeleteMode::RecycleBin,
            auto_kill_locking_processes: false,
            protected_ids: BTreeSet::new(),
        }
    }
}

/// Platform ports used by Force removal.
pub struct ForceDeps {
    pub launcher: Arc<dyn ProcessLauncher>,
    pub process_control: Arc<dyn ProcessControl>,
    pub registry: Arc<dyn RegistryReader>,
    pub registry_writer: Arc<dyn RegistryWriter>,
    pub fs: Arc<dyn FileSystem>,
    pub remover: Arc<dyn FileRemover>,
    pub writer: Arc<dyn FileWriter>,
    pub startup: Option<StartupManager>,
    pub paths: SystemPaths,
}

/// Sequential Force Uninstall state machine. Force never runs a vendor
/// uninstaller; hooks and removal stages are still cooperatively cancellable.
pub struct ForceQueue {
    apps: Vec<AppEntry>,
    options: ForceOptions,
    deps: ForceDeps,
    control_rx: Receiver<QueueControl>,
    event_tx: Sender<QueueEvent>,
}

impl ForceQueue {
    pub fn new(
        apps: Vec<AppEntry>,
        mut options: ForceOptions,
        deps: ForceDeps,
    ) -> (Self, QueueEvents) {
        if options.backup_root.is_none() {
            options.backup_root = deps.paths.local_appdata.as_ref().map(|root| {
                crate::footprint::backups_root_in(root).join(format!(
                    "force-uninstall-{}",
                    time::OffsetDateTime::now_utc().unix_timestamp()
                ))
            });
        }
        let (event_tx, events) = mpsc::channel();
        let (control_tx, control_rx) = mpsc::channel();
        (
            Self {
                apps,
                options,
                deps,
                control_rx,
                event_tx,
            },
            QueueEvents {
                events,
                control: control_tx,
            },
        )
    }

    pub fn run(self) -> QueueSummary {
        let Self {
            apps,
            options,
            deps,
            control_rx,
            event_tx,
        } = self;
        let shared = Arc::new(ForceShared {
            events: Mutex::new(event_tx),
            controls: Mutex::new(control_rx),
            cancellation: CancellationToken::new(),
            skip_current: AtomicBool::new(false),
            skipped: Mutex::new(HashSet::new()),
            active_tokens: Mutex::new(HashMap::new()),
            terminate_requests: Mutex::new(HashSet::new()),
            results: Mutex::new((0..apps.len()).map(|_| None).collect()),
            options,
            deps,
        });
        shared.emit(QueueEvent::Started {
            total: apps.len(),
            dry_run: shared.options.dry_run,
        });

        if shared.options.dry_run {
            for (index, app) in apps.iter().enumerate() {
                let mut result = if let Err(reason) =
                    force_eligibility(app, shared.options.protected_ids.contains(&app.id))
                {
                    result_for(
                        app,
                        QueueItemStatus::Skipped,
                        0,
                        Some(format!("Force Uninstall blocked: {}", reason.label())),
                    )
                } else {
                    result_for(app, QueueItemStatus::DryRun, 0, None)
                };
                if result.status == QueueItemStatus::DryRun {
                    result.message = Some(format!(
                        "Force Uninstall would remove {}",
                        app.install_location
                            .as_deref()
                            .map_or_else(|| "app".to_string(), |path| path.display().to_string())
                    ));
                }
                shared.store_result(index, result.clone());
                shared.emit(QueueEvent::AppFinished { result });
            }
            return shared.finish(&apps, false);
        }

        for index in 0..apps.len() {
            shared.poll_controls();
            if shared.aborted() {
                break;
            }
            let app = &apps[index];
            if shared.take_skip_current() || shared.is_skipped(&app.id) {
                let result = result_for(app, QueueItemStatus::Skipped, 0, Some("skipped".into()));
                finish_force_result(&shared, index, result);
                continue;
            }
            run_force_one(&shared, index, &apps);
        }
        let aborted = shared.aborted();
        shared.finish(&apps, aborted)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ForceCheck {
    Continue,
    Aborted,
    Terminated,
    Skipped,
}

enum ForceStageOutcome {
    Removed { messages: Vec<String> },
    Aborted,
    Terminated,
    Skipped,
    Failed(String),
}

fn check_force(shared: &ForceShared, token: &CancellationToken, app_id: &str) -> ForceCheck {
    shared.poll_controls();
    match token.signal() {
        CancelSignal::Aborted => ForceCheck::Aborted,
        CancelSignal::Terminated => ForceCheck::Terminated,
        CancelSignal::None => {
            if shared.take_skip_current() || shared.is_skipped(app_id) {
                ForceCheck::Skipped
            } else {
                ForceCheck::Continue
            }
        }
    }
}

fn stage_stop(check: ForceCheck) -> Option<ForceStageOutcome> {
    match check {
        ForceCheck::Continue => None,
        ForceCheck::Aborted => Some(ForceStageOutcome::Aborted),
        ForceCheck::Terminated => Some(ForceStageOutcome::Terminated),
        ForceCheck::Skipped => Some(ForceStageOutcome::Skipped),
    }
}

fn run_force_one(shared: &Arc<ForceShared>, index: usize, apps: &[AppEntry]) {
    let app = &apps[index];
    let token = shared.register_token(&app.id);
    let result = force_one_result(shared, app, apps, &token);
    shared.unregister_token(&app.id);
    finish_force_result(shared, index, result);
}

fn force_one_result(
    shared: &Arc<ForceShared>,
    app: &AppEntry,
    apps: &[AppEntry],
    token: &CancellationToken,
) -> QueueResult {
    if let Err(reason) = force_eligibility(app, shared.options.protected_ids.contains(&app.id)) {
        return result_for(
            app,
            QueueItemStatus::Skipped,
            0,
            Some(format!("Force Uninstall blocked: {}", reason.label())),
        );
    }

    shared.emit(QueueEvent::AppStarted {
        app_id: app.id.clone(),
        display_name: app.display_name.clone(),
        attempt: 1,
        command: format!(
            "Force Uninstall: {}",
            app.install_location
                .as_deref()
                .map_or_else(|| app.id.clone(), |path| path.display().to_string())
        ),
    });

    if let Err(message) = run_force_pre_hook(shared, app, token) {
        if shared.aborted() {
            return result_for(
                app,
                QueueItemStatus::Cancelled,
                1,
                Some("queue aborted".into()),
            );
        }
        return result_for(app, QueueItemStatus::Failed, 1, Some(message));
    }

    match force_remove_stages(shared, app, apps, token) {
        ForceStageOutcome::Removed { mut messages } => {
            run_force_post_hook(shared, app, token, &mut messages);
            result_for(
                app,
                QueueItemStatus::Succeeded,
                1,
                Some(if messages.is_empty() {
                    "Force Uninstall completed".into()
                } else {
                    messages.join("; ")
                }),
            )
        }
        ForceStageOutcome::Aborted => result_for(
            app,
            QueueItemStatus::Cancelled,
            1,
            Some("queue aborted".into()),
        ),
        ForceStageOutcome::Terminated => result_for(
            app,
            QueueItemStatus::Failed,
            1,
            Some("Terminated by user".into()),
        ),
        ForceStageOutcome::Skipped => {
            result_for(app, QueueItemStatus::Skipped, 1, Some("skipped".into()))
        }
        ForceStageOutcome::Failed(message) => {
            result_for(app, QueueItemStatus::Failed, 1, Some(message))
        }
    }
}

fn run_force_pre_hook(
    shared: &ForceShared,
    app: &AppEntry,
    token: &CancellationToken,
) -> Result<(), String> {
    let Some(raw) = shared.options.hooks.command_for(HookPhase::Pre) else {
        return Ok(());
    };
    let spec = validate_hook(Some(raw), shared.deps.fs.as_ref())
        .map_err(|error| format!("pre-uninstall hook invalid: {error}"))?
        .ok_or_else(|| "pre-uninstall hook is empty".to_string())?;
    match run_hook_cancellable(
        shared.deps.launcher.as_ref(),
        &spec,
        app,
        HookPhase::Pre,
        shared.options.timeout,
        token,
        &|| shared.poll_controls(),
    ) {
        Ok(outcome) if outcome.succeeded() => Ok(()),
        Ok(outcome) => Err(format!(
            "pre-uninstall hook failed: {}",
            outcome.message.unwrap_or_else(|| "non-zero exit".into())
        )),
        Err(error) => Err(format!("pre-uninstall hook failed: {error}")),
    }
}

fn run_force_post_hook(
    shared: &ForceShared,
    app: &AppEntry,
    token: &CancellationToken,
    messages: &mut Vec<String>,
) {
    let Some(raw) = shared.options.hooks.command_for(HookPhase::Post) else {
        return;
    };
    shared.poll_controls();
    if shared.aborted() {
        messages.push("post-uninstall hook skipped: queue aborted".into());
        return;
    }
    let result = validate_hook(Some(raw), shared.deps.fs.as_ref()).and_then(|spec| {
        let spec = spec.ok_or_else(|| "post-uninstall hook is empty".to_string())?;
        run_hook_cancellable(
            shared.deps.launcher.as_ref(),
            &spec,
            app,
            HookPhase::Post,
            shared.options.timeout,
            token,
            &|| shared.poll_controls(),
        )
        .map_err(|error| format!("post-uninstall hook failed: {error}"))
    });
    match result {
        Ok(outcome) if outcome.succeeded() => {}
        Ok(outcome) => messages.push(format!(
            "post-uninstall hook warning: {}",
            outcome.message.unwrap_or_else(|| "non-zero exit".into())
        )),
        Err(message) => messages.push(format!("post-uninstall hook warning: {message}")),
    }
}

fn force_remove_stages(
    shared: &ForceShared,
    app: &AppEntry,
    apps: &[AppEntry],
    token: &CancellationToken,
) -> ForceStageOutcome {
    if let Some(stop) = stage_stop(check_force(shared, token, &app.id)) {
        return stop;
    }
    let Some(location) = app.install_location.as_deref() else {
        return ForceStageOutcome::Failed("no install location is known".into());
    };
    let remaining: Vec<AppEntry> = apps
        .iter()
        .filter(|other| other.id != app.id)
        .cloned()
        .collect();
    let safety = SafetyEngine::new(shared.deps.fs.as_ref(), &shared.deps.paths, &remaining);
    let assessment = safety.assess_path(app, location, &PathRole::InstallDirectory);
    if assessment.hard_blocked {
        return ForceStageOutcome::Failed(format!(
            "safety blocked: {}",
            assessment.reasons.join("; ")
        ));
    }
    if assessment.level < ConfidenceLevel::Good {
        return ForceStageOutcome::Failed(format!(
            "safety confidence {} below good: {}",
            assessment.level.label(),
            assessment.reasons.join("; ")
        ));
    }
    let mut messages = Vec::new();

    let mut registry_keys = Vec::new();
    if let Some(key) = app.registry_key.as_ref() {
        match shared.deps.registry.key_exists(key) {
            Ok(true) => registry_keys.push(key.clone()),
            Ok(false) => {}
            Err(error) => {
                return ForceStageOutcome::Failed(format!(
                    "could not inspect registry key: {error}"
                ))
            }
        }
    }
    if !registry_keys.is_empty() {
        let Some(root) = shared.options.backup_root.as_ref() else {
            return ForceStageOutcome::Failed(
                "no backup directory available, refusing registry deletion".into(),
            );
        };
        let app_root = root.join(crate::util::stable_path_id("force", &[&app.id]));
        match RegistryBackup::build(
            shared.deps.registry.as_ref(),
            shared.deps.writer.as_ref(),
            &app_root,
            &registry_keys,
        ) {
            Ok(backup) => messages.push(format!("registry backup: {}", backup.directory.display())),
            Err(error) => {
                return ForceStageOutcome::Failed(format!(
                    "registry backup failed, nothing deleted: {error}"
                ))
            }
        }
    }
    if let Some(stop) = stage_stop(check_force(shared, token, &app.id)) {
        return stop;
    }

    if shared.options.auto_kill_locking_processes {
        let processes = match shared.deps.process_control.find_locking(location) {
            Ok(processes) => processes,
            Err(error) => {
                return ForceStageOutcome::Failed(format!(
                    "could not inspect locking processes: {error}"
                ))
            }
        };
        if !processes.is_empty() {
            shared.emit(QueueEvent::AppKillingProcesses {
                app_id: app.id.clone(),
                processes: processes.clone(),
            });
            for process in processes {
                if let Some(stop) = stage_stop(check_force(shared, token, &app.id)) {
                    return stop;
                }
                if let Err(error) = shared.deps.process_control.terminate(process.pid) {
                    return ForceStageOutcome::Failed(format!(
                        "could not terminate {} ({}): {error}",
                        process.name, process.pid
                    ));
                }
                messages.push(format!("terminated {} ({})", process.name, process.pid));
            }
        }
    }
    if let Some(stop) = stage_stop(check_force(shared, token, &app.id)) {
        return stop;
    }

    if shared.deps.fs.exists(location) {
        match shared
            .deps
            .remover
            .remove(location, shared.options.delete_mode)
        {
            Ok(_) => messages.push(format!("removed {}", location.display())),
            Err(error) => {
                return ForceStageOutcome::Failed(format!(
                    "could not remove {}: {error}",
                    location.display()
                ))
            }
        }
    }
    if let Some(stop) = stage_stop(check_force(shared, token, &app.id)) {
        return stop;
    }

    for key in &registry_keys {
        match shared.deps.registry_writer.delete_tree(key) {
            Ok(()) => messages.push(format!("deleted registry key {}", key.path)),
            Err(error) => {
                return ForceStageOutcome::Failed(format!(
                    "could not delete registry key {}: {error}",
                    key.path
                ))
            }
        }
        if let Some(stop) = stage_stop(check_force(shared, token, &app.id)) {
            return stop;
        }
    }

    if let Some(stop) = stage_stop(check_force(shared, token, &app.id)) {
        return stop;
    }
    if let Some(manager) = shared.deps.startup.as_ref() {
        let needle = location.to_string_lossy().to_ascii_lowercase();
        let owned: Vec<_> = manager
            .list()
            .entries
            .into_iter()
            .filter(|entry| entry.command.to_ascii_lowercase().contains(&needle))
            .collect();
        for entry in owned {
            if let Some(stop) = stage_stop(check_force(shared, token, &app.id)) {
                return stop;
            }
            match manager.delete(&entry, false) {
                Ok(()) => messages.push(format!("removed startup entry {}", entry.name)),
                Err(error) => messages.push(format!(
                    "startup cleanup warning for {}: {}",
                    entry.name, error
                )),
            }
        }
    }
    ForceStageOutcome::Removed { messages }
}

fn finish_force_result(shared: &ForceShared, index: usize, result: QueueResult) {
    shared.store_result(index, result.clone());
    shared.emit(QueueEvent::AppFinished { result });
}

fn result_for(
    app: &AppEntry,
    status: QueueItemStatus,
    attempts: u32,
    message: Option<String>,
) -> QueueResult {
    let mut result = QueueResult::new(
        app.id.clone(),
        app.display_name.clone(),
        app.installer_type,
        status,
    );
    result.attempts = attempts;
    result.message = message;
    result
}

struct ForceShared {
    events: Mutex<Sender<QueueEvent>>,
    controls: Mutex<Receiver<QueueControl>>,
    cancellation: CancellationToken,
    skip_current: AtomicBool,
    skipped: Mutex<HashSet<String>>,
    active_tokens: Mutex<HashMap<String, CancellationToken>>,
    terminate_requests: Mutex<HashSet<String>>,
    results: Mutex<Vec<Option<QueueResult>>>,
    options: ForceOptions,
    deps: ForceDeps,
}

impl ForceShared {
    fn emit(&self, event: QueueEvent) {
        let sender = lock(&self.events);
        let _ = sender.send(event);
    }

    fn aborted(&self) -> bool {
        self.cancellation.is_aborted()
    }

    fn take_skip_current(&self) -> bool {
        self.skip_current.swap(false, Ordering::SeqCst)
    }

    fn is_skipped(&self, app_id: &str) -> bool {
        lock(&self.skipped).contains(app_id)
    }

    fn poll_controls(&self) {
        let controls = lock(&self.controls);
        loop {
            match controls.try_recv() {
                Ok(QueueControl::Abort) => self.cancellation.abort(),
                Ok(QueueControl::SkipCurrent) => {
                    self.skip_current.store(true, Ordering::SeqCst);
                }
                Ok(QueueControl::SkipApp { app_id }) => {
                    lock(&self.skipped).insert(app_id);
                }
                Ok(QueueControl::TerminateHung { app_id }) => {
                    let active = lock(&self.active_tokens);
                    if let Some(token) = active.get(&app_id) {
                        token.request_terminate();
                    } else {
                        lock(&self.terminate_requests).insert(app_id);
                    }
                }
                Ok(QueueControl::AllowKill { .. } | QueueControl::Retry { .. }) => {}
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
    }

    fn register_token(&self, app_id: &str) -> CancellationToken {
        lock(&self.terminate_requests).remove(app_id);
        let token = self.cancellation.fork();
        lock(&self.active_tokens).insert(app_id.to_owned(), token.clone());
        token
    }

    fn unregister_token(&self, app_id: &str) {
        lock(&self.active_tokens).remove(app_id);
        lock(&self.terminate_requests).remove(app_id);
    }

    fn store_result(&self, index: usize, result: QueueResult) {
        if let Some(slot) = lock(&self.results).get_mut(index) {
            *slot = Some(result);
        }
    }

    fn finish(&self, apps: &[AppEntry], aborted: bool) -> QueueSummary {
        let mut stored = lock(&self.results);
        for (index, slot) in stored.iter_mut().enumerate() {
            if slot.is_none() {
                let app = &apps[index];
                *slot = Some(QueueResult {
                    app_id: app.id.clone(),
                    display_name: app.display_name.clone(),
                    installer_type: app.installer_type,
                    status: if aborted {
                        QueueItemStatus::Cancelled
                    } else {
                        QueueItemStatus::Skipped
                    },
                    exit_code: None,
                    attempts: 0,
                    message: Some(if aborted {
                        "queue aborted".into()
                    } else {
                        "not run".into()
                    }),
                });
            }
        }
        let results: Vec<QueueResult> = stored.drain(..).flatten().collect();
        drop(stored);
        let summary = QueueSummary { results, aborted };
        self.emit(QueueEvent::Finished {
            summary: summary.clone(),
        });
        summary
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Architecture;

    fn app(source: AppSource, installer: InstallerType, location: Option<&str>) -> AppEntry {
        let mut app = AppEntry::new("test:1", "Test App", source);
        app.installer_type = installer;
        app.install_location = location.map(std::path::PathBuf::from);
        app
    }

    #[test]
    fn eligible_sources_with_install_location() {
        for source in [
            AppSource::Registry,
            AppSource::Orphaned,
            AppSource::Winget,
            AppSource::Scoop,
            AppSource::Chocolatey,
        ] {
            let entry = app(source, InstallerType::Unknown, Some(r"C:\apps\test"));
            assert_eq!(force_eligibility(&entry, false), Ok(()), "{source:?}");
        }
        for installer in [
            InstallerType::Portable,
            InstallerType::Nsis,
            InstallerType::InnoSetup,
            InstallerType::InstallShield,
            InstallerType::Squirrel,
            InstallerType::Burn,
            InstallerType::Unknown,
        ] {
            let entry = app(AppSource::Registry, installer, Some(r"C:\apps\test"));
            assert_eq!(force_eligibility(&entry, false), Ok(()), "{installer:?}");
        }
    }

    #[test]
    fn hard_blocks_take_priority_in_contract_order() {
        let cases = [
            (
                AppSource::AppX,
                InstallerType::AppX,
                ForceIneligibility::StoreAppX,
            ),
            (
                AppSource::Steam,
                InstallerType::Steam,
                ForceIneligibility::LauncherGame,
            ),
            (
                AppSource::Epic,
                InstallerType::Unknown,
                ForceIneligibility::LauncherGame,
            ),
            (
                AppSource::Gog,
                InstallerType::Unknown,
                ForceIneligibility::LauncherGame,
            ),
            (
                AppSource::Ea,
                InstallerType::Unknown,
                ForceIneligibility::LauncherGame,
            ),
            (
                AppSource::Ubisoft,
                InstallerType::Unknown,
                ForceIneligibility::LauncherGame,
            ),
            (
                AppSource::Msi,
                InstallerType::Unknown,
                ForceIneligibility::MsiRegistration,
            ),
            (
                AppSource::Registry,
                InstallerType::Msi,
                ForceIneligibility::MsiRegistration,
            ),
        ];
        for (source, installer, expected) in cases {
            let entry = app(source, installer, Some(r"C:\apps\test"));
            assert_eq!(
                force_eligibility(&entry, false),
                Err(expected),
                "{source:?}"
            );
        }
    }

    #[test]
    fn windows_features_and_updates_are_never_force_eligible() {
        for source in [AppSource::WindowsFeature, AppSource::WindowsUpdate] {
            let mut entry = app(source, InstallerType::Unknown, Some(r"C:\apps\test"));
            entry.is_system_component = true;
            assert_eq!(
                force_eligibility(&entry, false),
                Err(ForceIneligibility::WindowsComponent),
                "{source:?}"
            );
        }
    }

    #[test]
    fn shared_and_system_roots_are_refused_but_their_app_subfolders_remain_eligible() {
        for root in [
            r"C:\",
            r"D:\",
            r"C:\Program Files",
            r"C:\Program Files (x86)",
            r"C:\Windows",
            r"C:\ProgramData",
            r"C:\Program Files\Common Files",
        ] {
            let entry = app(AppSource::Registry, InstallerType::Unknown, Some(root));
            assert_eq!(
                force_eligibility(&entry, false),
                Err(ForceIneligibility::SharedSystemLocation),
                "{root}"
            );
        }
        for location in [
            r"C:\Program Files\Alpha",
            r"C:\Program Files (x86)\Beta",
            r"C:\ProgramData\Gamma",
        ] {
            let entry = app(AppSource::Registry, InstallerType::Unknown, Some(location));
            assert_eq!(
                force_eligibility(&entry, false),
                Ok(()),
                "app subfolder {location} must stay eligible"
            );
        }
    }

    #[test]
    fn store_appx_blocked_by_installer_type_without_appx_source() {
        let entry = app(
            AppSource::Registry,
            InstallerType::AppX,
            Some(r"C:\apps\test"),
        );
        assert_eq!(
            force_eligibility(&entry, false),
            Err(ForceIneligibility::StoreAppX)
        );
    }

    #[test]
    fn msi_source_blocked_even_when_installer_type_is_not_normalized() {
        let entry = app(
            AppSource::Msi,
            InstallerType::Unknown,
            Some(r"C:\apps\test"),
        );
        assert_eq!(
            force_eligibility(&entry, false),
            Err(ForceIneligibility::MsiRegistration)
        );
    }

    #[test]
    fn missing_and_empty_location_block() {
        assert_eq!(
            force_eligibility(
                &app(AppSource::Registry, InstallerType::Portable, None),
                false
            ),
            Err(ForceIneligibility::NoInstallLocation)
        );
        assert_eq!(
            force_eligibility(
                &app(AppSource::Registry, InstallerType::Portable, Some("")),
                false
            ),
            Err(ForceIneligibility::NoInstallLocation)
        );
    }

    #[test]
    fn protected_and_system_component_win_over_every_other_reason() {
        let mut entry = app(AppSource::AppX, InstallerType::Msi, None);
        entry.is_system_component = true;
        assert_eq!(
            force_eligibility(&entry, true),
            Err(ForceIneligibility::Protected)
        );
        assert_eq!(
            force_eligibility(&entry, false),
            Err(ForceIneligibility::SystemComponent)
        );

        let mut game = app(AppSource::Steam, InstallerType::AppX, None);
        game.is_system_component = true;
        assert_eq!(
            force_eligibility(&game, false),
            Err(ForceIneligibility::SystemComponent)
        );
        assert_eq!(
            force_eligibility(&game, true),
            Err(ForceIneligibility::Protected)
        );
        game.is_system_component = false;
        assert_eq!(
            force_eligibility(&game, false),
            Err(ForceIneligibility::StoreAppX)
        );
    }

    #[test]
    fn path_existence_is_not_checked() {
        let entry = app(
            AppSource::Orphaned,
            InstallerType::Portable,
            Some(r"C:\does\not\exist"),
        );
        assert_eq!(entry.architecture, Architecture::Neutral);
        assert_eq!(force_eligibility(&entry, false), Ok(()));
    }
}
