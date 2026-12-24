use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use time::Date;

use crate::ports::RegistryKey;
use crate::util::{
    exe_path_from_command, expand_env_vars, extract_drive_letter, normalize_path_key,
};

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
    WindowsFeature,
    WindowsUpdate,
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

    /// Windows Optional Features and removable OS updates are managed by
    /// Component Based Servicing, not by ordinary uninstaller files.
    pub fn is_windows_component(self) -> bool {
        matches!(self, Self::WindowsFeature | Self::WindowsUpdate)
    }

    /// These sources run `dism.exe`/`wusa.exe`, which require an elevated token.
    pub fn requires_elevation(self) -> bool {
        self.is_windows_component()
    }

    /// Windows owns their servicing store and registry keys, so RBU must never
    /// scan for or delete filesystem/registry leftovers from these entries.
    pub fn skips_leftovers(self) -> bool {
        self.is_windows_component()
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

    /// Normalized drive letter the app is installed on.
    ///
    /// `install_location` is authoritative when non-empty. Otherwise falls back
    /// to the display icon and then the uninstaller executable, skipping system
    /// binaries such as `msiexec.exe` and `C:\Windows\System32\...` so an
    /// unknown location is never misattributed to the Windows drive.
    pub fn install_drive(&self) -> Option<char> {
        if let Some(location) = self.install_location.as_deref() {
            let raw = location.to_string_lossy();
            if !raw.trim().is_empty() {
                return extract_drive_letter(&raw);
            }
        }
        if let Some(icon) = self.display_icon.as_deref() {
            if let Some(drive) = display_icon_path(icon).as_deref().and_then(app_path_drive) {
                return Some(drive);
            }
        }
        self.uninstaller_command()
            .and_then(exe_path_from_command)
            .as_deref()
            .and_then(app_path_drive)
    }
}

fn display_icon_path(icon: &str) -> Option<std::path::PathBuf> {
    let trimmed = icon.trim();
    if trimmed.is_empty() {
        return None;
    }
    let trimmed = trimmed.strip_prefix('@').unwrap_or(trimmed).trim();
    let expanded = expand_env_vars(trimmed);
    if let Some(rest) = expanded.strip_prefix('"') {
        let end = rest.find('"').unwrap_or(rest.len());
        let path = rest[..end].trim();
        return (!path.is_empty()).then(|| std::path::PathBuf::from(path));
    }
    let path = match expanded.rsplit_once(',') {
        Some((path, index)) if index.trim().parse::<i32>().is_ok() => path.trim(),
        _ => expanded.trim(),
    };
    (!path.is_empty()).then(|| std::path::PathBuf::from(path))
}

fn app_path_drive(path: &std::path::Path) -> Option<char> {
    let raw = path.to_string_lossy();
    let key = normalize_path_key(path);
    let file_name = key.rsplit('\\').next().unwrap_or_default();
    let is_system_binary = file_name == "msiexec.exe"
        || key.contains("\\windows\\system32\\")
        || key.ends_with("\\windows\\system32")
        || key.contains("\\windows\\syswow64\\")
        || key.ends_with("\\windows\\syswow64");
    (!is_system_binary)
        .then(|| extract_drive_letter(&raw))
        .flatten()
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

    #[test]
    fn install_drive_prefers_install_location() {
        let mut app = AppEntry::new("app", "App", AppSource::Registry);
        app.install_location = Some(r"d:\Games\App".into());
        app.uninstall_string = Some(r#""C:\Windows\System32\msiexec.exe" /x {1}"#.into());
        assert_eq!(app.install_drive(), Some('D'));
    }

    #[test]
    fn install_drive_falls_back_to_display_icon_and_uninstaller() {
        let mut icon_app = AppEntry::new("icon", "Icon", AppSource::Registry);
        icon_app.display_icon = Some(r#""E:\Apps\Icon\icon.exe",0"#.into());
        assert_eq!(icon_app.install_drive(), Some('E'));

        let mut resource_icon = AppEntry::new("resource", "Resource", AppSource::Registry);
        resource_icon.display_icon = Some(r"F:\Apps\Resource\app.dll,-101".into());
        assert_eq!(resource_icon.install_drive(), Some('F'));

        let mut uninstaller = AppEntry::new("uninstall", "Uninstall", AppSource::Registry);
        uninstaller.uninstall_string = Some(r#""D:\Apps\Tool\unins000.exe" /S"#.into());
        assert_eq!(uninstaller.install_drive(), Some('D'));

        let mut quoted_icon = AppEntry::new("at-icon", "At icon", AppSource::Registry);
        quoted_icon.display_icon = Some(r#"@G:\Apps\At\app.ico,-3"#.into());
        assert_eq!(quoted_icon.install_drive(), Some('G'));
    }

    #[test]
    fn install_drive_ignores_msiexec_and_system_binary_fallbacks() {
        for command in [
            r"msiexec.exe /x {11111111-1111-1111-1111-111111111111}",
            r"C:\Windows\System32\msiexec.exe /x {11111111-1111-1111-1111-111111111111}",
            r#""C:\Windows\System32\msiexec.exe" /x {11111111-1111-1111-1111-111111111111}"#,
            r"C:\Windows\SysWOW64\rundll32.exe foo.dll,Entry",
        ] {
            let mut app = AppEntry::new("sys", "System", AppSource::Registry);
            app.uninstall_string = Some(command.into());
            assert_eq!(app.install_drive(), None, "{command}");
        }

        let mut icon = AppEntry::new("shell-icon", "Shell icon", AppSource::Registry);
        icon.display_icon = Some(r"C:\Windows\System32\shell32.dll,0".into());
        assert_eq!(icon.install_drive(), None);

        let mut empty = AppEntry::new("empty", "Empty", AppSource::Registry);
        empty.install_location = Some(PathBuf::new());
        empty.display_icon = Some("  ".into());
        empty.uninstall_string = Some("  ".into());
        assert_eq!(empty.install_drive(), None);
    }

    #[test]
    fn install_drive_returns_none_for_unc_and_relative_install_locations() {
        let mut unc = AppEntry::new("unc", "UNC", AppSource::Registry);
        unc.install_location = Some(r"\\server\share\app".into());
        unc.uninstall_string = Some(r"C:\Windows\System32\msiexec.exe".into());
        assert_eq!(unc.install_drive(), None);

        let mut relative = AppEntry::new("relative", "Relative", AppSource::Registry);
        relative.install_location = Some(r"Apps\Local".into());
        assert_eq!(relative.install_drive(), None);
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
