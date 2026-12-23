//! Leftover candidate model.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ports::RegistryKey;
use crate::safety::ConfidenceLevel;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JunkKind {
    InstallDirectory,
    PublisherDirectory,
    AppDataDirectory,
    StartMenuShortcut,
    DesktopShortcut,
    UninstallRegistryKey,
    AppRegistryKey,
    EmptyRegistryKey,
    RegisteredApplication,
    TaskFolder,
    ScheduledTask,
    Service,
}

impl JunkKind {
    pub fn tag(self) -> &'static str {
        match self {
            Self::InstallDirectory => "install",
            Self::PublisherDirectory => "publisher",
            Self::AppDataDirectory => "appdata",
            Self::StartMenuShortcut => "start-menu",
            Self::DesktopShortcut => "desktop",
            Self::UninstallRegistryKey => "uninstall-key",
            Self::AppRegistryKey => "app-key",
            Self::EmptyRegistryKey => "empty-key",
            Self::RegisteredApplication => "registered-app",
            Self::TaskFolder => "task-folder",
            Self::ScheduledTask => "task",
            Self::Service => "service",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::InstallDirectory => "install directory",
            Self::PublisherDirectory => "publisher folder",
            Self::AppDataDirectory => "application data",
            Self::StartMenuShortcut => "Start Menu shortcut",
            Self::DesktopShortcut => "desktop shortcut",
            Self::UninstallRegistryKey => "uninstall registry key",
            Self::AppRegistryKey => "application registry key",
            Self::EmptyRegistryKey => "empty registry key",
            Self::RegisteredApplication => "stale registry value",
            Self::TaskFolder => "empty Task Scheduler folder",
            Self::ScheduledTask => "scheduled task",
            Self::Service => "Windows service",
        }
    }

    pub fn is_registry(self) -> bool {
        matches!(
            self,
            Self::UninstallRegistryKey
                | Self::AppRegistryKey
                | Self::EmptyRegistryKey
                | Self::RegisteredApplication
        )
    }

    pub fn is_manual_only(self) -> bool {
        matches!(self, Self::ScheduledTask | Self::Service)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JunkCandidate {
    pub id: String,
    pub app_ids: Vec<String>,
    pub kind: JunkKind,
    pub path: Option<PathBuf>,
    /// Live review evidence only. Never treat a shared registration as a tree.
    #[serde(skip)]
    pub registration: Option<super::Registration>,
    pub registry_key: Option<RegistryKey>,
    pub target: Option<PathBuf>,
    pub display: String,
    pub size_bytes: Option<u64>,
    /// Absent when a safety limit prevented a complete walk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_count: Option<u64>,
    /// In-memory scan snapshot only. Never serialize personal filenames or use them for deletion.
    #[serde(skip)]
    pub contents: Option<std::sync::Arc<crate::safety::FolderPreview>>,
    pub confidence: ConfidenceLevel,
    /// The safety engine rejected the path/key itself (system/shared/protected),
    /// not merely its content confidence. Hard-blocked candidates are never
    /// selectable, even after the user unlocks risky items.
    #[serde(default)]
    pub hard_blocked: bool,
    pub reasons: Vec<String>,
    pub selected_by_default: bool,
    /// Settings and saved data require explicit selection in the review UI.
    #[serde(default)]
    pub requires_review: bool,
    /// Public launchers can be used by other Windows accounts.
    #[serde(skip)]
    pub public_launcher: bool,
    pub manual_only: bool,
    pub reparse_point: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JunkFailure {
    pub label: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JunkReport {
    pub candidates: Vec<JunkCandidate>,
    pub failures: Vec<JunkFailure>,
}
