use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use time::Date;

use crate::ports::RegistryKey;

/// How an application is installed and therefore how it should be uninstalled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallerType {
    Msi,
    InnoSetup,
    Nsis,
    InstallShield,
    Squirrel,
    Burn,
    AppX,
    Steam,
    Scoop,
    Chocolatey,
    Winget,
    Portable,
    #[default]
    Unknown,
}

/// Processor architecture an application is built for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Architecture {
    X64,
    X86,
    Arm64,
    #[default]
    Neutral,
}

/// Result of checking the digital signature of an uninstaller executable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CertificateStatus {
    Valid,
    Invalid,
    Unsigned,
    #[default]
    Unchecked,
}

/// Whether an application can be uninstalled without user interaction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuietSupport {
    Supported,
    Uncertain,
    Unsupported,
    #[default]
    Unknown,
}

/// Provider that discovered an application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppSource {
    Registry,
    Msi,
    AppX,
    Winget,
    Scoop,
    Chocolatey,
    Steam,
    Epic,
    Gog,
    Ea,
    Ubisoft,
    Orphaned,
}

impl AppSource {
    /// Whether this source is a PC game launcher.
    ///
    /// Game entries come from launcher metadata or launcher-owned registry
    /// keys rather than a conventional Windows uninstall entry.
    pub fn is_game(self) -> bool {
        matches!(
            self,
            Self::Steam | Self::Epic | Self::Gog | Self::Ea | Self::Ubisoft
        )
    }
}

/// Read-only metadata for one scan. Shared files do not contribute to
/// the private footprint. Category labels are hints, never deletion rules.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DiskUsage {
    pub program: u64,
    pub cache: u64,
    pub data: u64,
    pub shared: u64,
    pub logical: u64,
    pub files: u64,
    pub partial: bool,
}

impl DiskUsage {
    pub fn private(self) -> u64 {
        self.program
            .saturating_add(self.data)
            .saturating_add(self.cache)
    }
}

/// A single installed application discovered from one or more sources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppEntry {
    /// Stable identifier derived from the owning provider, e.g. `msi:{GUID}`.
    pub id: String,
    pub display_name: String,
    pub publisher: Option<String>,
    pub version: Option<String>,
    pub install_date: Option<Date>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub install_date_estimated: bool,
    pub install_location: Option<PathBuf>,
    pub uninstall_string: Option<String>,
    pub quiet_uninstall_string: Option<String>,
    pub quiet_support: QuietSupport,
    pub estimated_size_bytes: Option<u64>,
    #[serde(skip)]
    pub disk_usage: Option<DiskUsage>,
    pub installer_type: InstallerType,
    pub architecture: Architecture,
    pub is_system_component: bool,
    pub is_orphaned: bool,
    pub certificate_status: CertificateStatus,
    pub source: AppSource,
    pub display_icon: Option<String>,
    /// Artwork only. Unlike DisplayIcon, this never claims a folder for cleanup.
    #[serde(skip)]
    pub provider_icon: Option<String>,
    pub registry_key: Option<RegistryKey>,
    pub custom_note: Option<String>,
}

impl AppEntry {
    /// Measured private allocation when available. Preserve the provider's
    /// estimate separately for comparison and as an immediate fallback.
    pub fn footprint_bytes(&self) -> Option<u64> {
        match self.disk_usage {
            Some(usage) if usage.partial => {
                Some(usage.private().max(self.estimated_size_bytes.unwrap_or(0)))
            }
            Some(usage) => Some(usage.private()),
            None => self.estimated_size_bytes,
        }
    }

    /// Create an entry with neutral defaults. Providers fill in what they know.
    pub fn new(id: impl Into<String>, display_name: impl Into<String>, source: AppSource) -> Self {
        Self {
            id: id.into(),
            display_name: display_name.into(),
            publisher: None,
            version: None,
            install_date: None,
            install_date_estimated: false,
            install_location: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            quiet_support: QuietSupport::Unknown,
            estimated_size_bytes: None,
            disk_usage: None,
            installer_type: InstallerType::Unknown,
            architecture: Architecture::Neutral,
            is_system_component: false,
            is_orphaned: false,
            certificate_status: CertificateStatus::Unchecked,
            source,
            display_icon: None,
            provider_icon: None,
            registry_key: None,
            custom_note: None,
        }
    }

    /// The command RBU would actually run, preferring the silent form.
    ///
    /// On-demand checks (signature, uninstaller digest) use this so an app that
    /// only records a `QuietUninstallString` is still verifiable.
    pub fn uninstaller_command(&self) -> Option<&str> {
        let quiet = self
            .quiet_uninstall_string
            .as_deref()
            .filter(|value| !value.trim().is_empty());
        let normal = self
            .uninstall_string
            .as_deref()
            .filter(|value| !value.trim().is_empty());
        match (quiet, normal) {
            // A launcher URI cannot be executed by RBU's process launcher.
            // Prefer a concrete command when a merge recorded both forms.
            (Some(quiet), Some(normal))
                if crate::util::is_launcher_protocol(quiet)
                    && !crate::util::is_launcher_protocol(normal) =>
            {
                Some(normal)
            }
            (Some(quiet), _) => Some(quiet),
            (None, normal) => normal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_a_real_command_over_a_quiet_launcher_uri() {
        let mut app = AppEntry::new("steam:1", "Game", AppSource::Steam);
        app.quiet_uninstall_string = Some("steam://uninstall/1".into());
        app.uninstall_string = Some(r#""C:\Games\Game\uninstall.exe""#.into());

        assert_eq!(
            app.uninstaller_command(),
            Some(r#""C:\Games\Game\uninstall.exe""#)
        );
    }

    #[test]
    fn keeps_the_quiet_command_when_both_forms_are_real() {
        let mut app = AppEntry::new("reg:1", "Game", AppSource::Registry);
        app.quiet_uninstall_string = Some(r#""C:\Games\Game\uninstall.exe" /S"#.into());
        app.uninstall_string = Some(r#""C:\Games\Game\uninstall.exe""#.into());

        assert_eq!(
            app.uninstaller_command(),
            Some(r#""C:\Games\Game\uninstall.exe" /S"#)
        );
    }

    #[test]
    fn falls_back_to_the_normal_command() {
        let mut app = AppEntry::new("epic:1", "Game", AppSource::Epic);
        app.uninstall_string = Some("com.epicgames.launcher://apps/Game?action=uninstall".into());

        assert_eq!(
            app.uninstaller_command(),
            Some("com.epicgames.launcher://apps/Game?action=uninstall")
        );
    }

    #[test]
    fn identifies_launcher_game_sources() {
        for source in [
            AppSource::Steam,
            AppSource::Epic,
            AppSource::Gog,
            AppSource::Ea,
            AppSource::Ubisoft,
        ] {
            assert!(source.is_game(), "{source:?}");
        }
        assert!(!AppSource::Registry.is_game());
        assert!(!AppSource::Orphaned.is_game());
    }
}

/// Result of a full discovery run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryReport {
    pub apps: Vec<AppEntry>,
    pub failures: Vec<ProviderFailure>,
}

/// A provider that failed without aborting the rest of discovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderFailure {
    pub provider: String,
    pub message: String,
}
