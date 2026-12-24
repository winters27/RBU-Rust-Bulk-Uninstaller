#![forbid(unsafe_code)]

//! Engine and domain layer for rbu.
//!
//! This crate contains no platform-specific code. All operating-system access
//! is expressed through the traits in [`ports`] and implemented by `rbu-win32`.

pub mod bcul;
pub mod command;
pub mod csv;
pub mod dead_registry;
pub mod dedupe;
pub mod engine;
pub mod error;
pub mod export;
pub mod footprint;
pub mod force;
pub mod heuristics;
pub mod hooks;
pub mod junk;
pub mod model;
pub mod package_id;
pub mod paths;
pub mod ports;
pub mod presets;
pub mod program_files;
pub mod providers;
pub mod quirks;
pub mod restore;
pub mod runner;
pub mod safety;
pub mod signature;
pub mod size;
pub mod staging;
pub mod startup;
pub mod update;
pub mod util;

#[cfg(test)]
pub(crate) mod test_support;

pub use bcul::{import_bcul, BculIgnoredRule, BculImportResult, MAX_BCUL_BYTES};
pub use command::{
    parse_command, preview_with_override, quiet_override_tokens, quote_argument,
    resolve_executable, uninstaller_executable, CommandArgument, CommandSpec, ParsedCommand,
};
pub use dead_registry::{
    backup_directory as dead_registry_backup_directory, is_dead_registry_entry,
    remove_dead_registry_entries, requires_elevation, DeadRegistryRemovalResult,
};
pub use engine::{DiscoveryEngine, DiscoveryOptions, DiscoverySources};
pub use error::ProviderError;
pub use export::{
    app_id_list, csv_bytes, installer_name, json_bytes, parse_app_id_list, source_name,
};
pub use footprint::{rbu_local_dir, CleanupMode, CleanupRoots, FootprintCategory, SelfCleanReport};
pub use force::{force_eligibility, ForceDeps, ForceIneligibility, ForceOptions, ForceQueue};
pub use heuristics::InstallerHeuristics;
pub use hooks::{run_hook, validate_hook, HookConfig, HookOutcome, HookPhase};
pub use junk::{
    CleanupEngine, CleanupOptions, CleanupReport, CleanupResult, CleanupStatus, CleanupSummary,
    JunkCandidate, JunkFailure, JunkKind, JunkReport, JunkScanner, ScheduledOnRebootSummary,
};
pub use model::{
    AppEntry, AppSource, Architecture, CertificateStatus, DiscoveryReport, InstallerType,
    ProviderFailure, QuietSupport,
};
pub use paths::SystemPaths;
pub use ports::{
    AppProvider, AppxPackageInfo, AppxPackageSource, DeleteMode, DirEntryInfo, DirEntryMeta,
    ElevationError, ElevationService, FileRemover, FileSystem, FileWriter, KnownFolder,
    KnownFolderError, KnownFolders, MsiProduct, MsiProductSource, OptionalFeatureInfo,
    OptionalFeatureSource, RealFileSystem, RealFileWriter, RegistryData, RegistryError,
    RegistryHive, RegistryKey, RegistryReader, RegistryValue, RegistryValueKind, RegistryView,
    RegistryWriter, RemoveError, RemoveOutcome, RestorePointError, RestorePointService,
    ShortcutError, ShortcutResolver, SignatureVerifier, WindowsUpdateInfo, WindowsUpdateSource,
};
pub use presets::{
    parse_preset_json, resolve_preset, PresetApp, PresetFilters, PresetResolution, RbulPreset,
    RBUL_VERSION,
};
pub use program_files::{
    ProgramFilesCandidate, ProgramFilesDeletion, ProgramFilesFailure, ProgramFilesReport,
    ProgramFilesScanner,
};
pub use quirks::{
    classify_exit, failure_message, infer_installer_type, quiet_command_base, resolve_quirk,
    ExitCodePolicy, ExitDisposition, InstallerQuirkRule, ProcessBehavior, QuietPolicy, QuirkInfo,
    INSTALLER_QUIRKS, QUIRK_RULES,
};
pub use restore::{
    restore_point_error, sanitize_restore_description, DEFAULT_RESTORE_DESCRIPTION,
    MAX_RESTORE_DESCRIPTION,
};
pub use runner::{
    plan_queue_orders, AppxRemover, CancelSignal, CancellationToken, LockingProcess,
    ProcessControl, ProcessLauncher, ProcessOutcome, QueueControl, QueueEvent, QueueEvents,
    QueueItemStatus, QueueResult, QueueSummary, RunnerDeps, RunnerError, RunningProcess, Sleeper,
    SystemSleeper, UninstallOptions, UninstallQueue,
};
pub use safety::{
    CandidateRef, ConfidenceLevel, PathRole, RegistryRole, SafetyAssessment, SafetyEngine,
};
pub use size::{estimate_directory_size, SizeLimits};
pub use startup::{
    StartupEntry, StartupError, StartupFailure, StartupListing, StartupManager, StartupScope,
    StartupSource, StartupStore,
};
