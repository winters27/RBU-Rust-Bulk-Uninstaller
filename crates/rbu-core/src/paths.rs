use std::path::{Path, PathBuf};

use crate::ports::{
    KnownFolder, KnownFolderError, KnownFolders, RegistryHive, RegistryKey, RegistryReader,
    RegistryView,
};

/// Well-known filesystem roots used by discovery providers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemPaths {
    pub program_files: Option<PathBuf>,
    pub program_files_x86: Option<PathBuf>,
    pub common_program_files: Option<PathBuf>,
    pub common_program_files_x86: Option<PathBuf>,
    pub local_appdata: Option<PathBuf>,
    pub appdata: Option<PathBuf>,
    pub program_data: Option<PathBuf>,
    pub user_profile: Option<PathBuf>,
    pub public_root: Option<PathBuf>,
    pub start_menu_user: Option<PathBuf>,
    pub start_menu_common: Option<PathBuf>,
    pub startup_user: Option<PathBuf>,
    pub startup_common: Option<PathBuf>,
    pub desktop_user: Option<PathBuf>,
    pub desktop_public: Option<PathBuf>,
    pub documents: Option<PathBuf>,
    pub windows_dir: Option<PathBuf>,
    pub scoop_root: Option<PathBuf>,
    pub steam_root: Option<PathBuf>,
    /// `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests`, the launcher's
    /// per-game `.item` manifest directory.
    pub epic_manifests: Option<PathBuf>,
    pub winget_packages: Option<PathBuf>,
    pub chocolatey_lib: Option<PathBuf>,
}

/// `%LOCALAPPDATA%\rbu`, the only per-user root RBU stages files under.
///
/// `%TEMP%` is shared with every process on the machine, so predictable names
/// there can be pre-created by another local user. A per-user root removes that
/// attack surface for elevated handoffs and updater helpers.
pub fn rbu_local_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|profile| PathBuf::from(profile).join("AppData").join("Local"))
        })?;
    Some(base.join("rbu"))
}

impl SystemPaths {
    pub(crate) fn local_low(&self) -> Option<PathBuf> {
        self.user_profile
            .as_ref()
            .map(|profile| profile.join("AppData").join("LocalLow"))
    }

    /// Detect roots from environment variables, with conventional fallbacks.
    pub fn detect() -> Self {
        let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let system_drive = env("SystemDrive").unwrap_or_else(|| PathBuf::from("C:"));
        let user_profile = env("USERPROFILE");
        let local_appdata = env("LOCALAPPDATA").or_else(|| {
            user_profile
                .as_ref()
                .map(|profile| profile.join(r"AppData\Local"))
        });
        let appdata = env("APPDATA").or_else(|| {
            user_profile
                .as_ref()
                .map(|profile| profile.join(r"AppData\Roaming"))
        });
        let program_data = env("PROGRAMDATA").or_else(|| Some(system_drive.join("ProgramData")));
        // "C:" is drive-relative. Never resolve a cleanup root from the working directory.
        let public_root = env("PUBLIC").filter(|root| root.is_absolute()).or_else(|| {
            let root = PathBuf::from(format!(r"{}\Users\Public", system_drive.display()));
            root.is_absolute().then_some(root)
        });
        let scoop_root =
            env("SCOOP").or_else(|| user_profile.as_ref().map(|profile| profile.join("scoop")));
        let start_menu_user = appdata
            .as_ref()
            .map(|root| root.join(r"Microsoft\Windows\Start Menu\Programs"));
        let start_menu_common = program_data
            .as_ref()
            .map(|root| root.join(r"Microsoft\Windows\Start Menu\Programs"));
        let startup_user = start_menu_user.as_ref().map(|root| root.join("Startup"));
        let startup_common = start_menu_common.as_ref().map(|root| root.join("Startup"));
        let desktop_user = user_profile.as_ref().map(|profile| profile.join("Desktop"));
        let desktop_public = public_root.as_ref().map(|root| root.join("Desktop"));
        let documents = user_profile
            .as_ref()
            .map(|profile| profile.join("Documents"));
        let epic_manifests = program_data
            .as_ref()
            .map(|root| root.join(r"Epic\EpicGamesLauncher\Data\Manifests"));

        Self {
            program_files: env("ProgramFiles").or_else(|| Some(system_drive.join("Program Files"))),
            program_files_x86: env("ProgramFiles(x86)")
                .or_else(|| Some(system_drive.join("Program Files (x86)"))),
            common_program_files: env("CommonProgramFiles")
                .or_else(|| Some(system_drive.join(r"Program Files\Common Files"))),
            common_program_files_x86: env("CommonProgramFiles(x86)")
                .or_else(|| Some(system_drive.join(r"Program Files (x86)\Common Files"))),
            winget_packages: local_appdata
                .as_ref()
                .map(|root| root.join(r"Microsoft\WinGet\Packages")),
            chocolatey_lib: program_data
                .as_ref()
                .map(|root| root.join(r"chocolatey\lib")),
            local_appdata,
            appdata,
            program_data,
            user_profile,
            public_root,
            start_menu_user,
            start_menu_common,
            startup_user,
            startup_common,
            desktop_user,
            desktop_public,
            documents,
            windows_dir: env("SystemRoot").or_else(|| Some(system_drive.join("Windows"))),
            scoop_root,
            steam_root: None,
            epic_manifests,
        }
    }

    /// Detect environment roots and resolve the Steam installation via registry.
    pub fn detect_with_registry(registry: &dyn RegistryReader) -> Self {
        let mut paths = Self::detect();
        paths.steam_root = resolve_steam_root(registry);
        paths
    }

    /// Overlay shell-known folders so OneDrive redirections are protected.
    pub fn apply_known_folders(
        &mut self,
        known: &dyn KnownFolders,
    ) -> Vec<(KnownFolder, KnownFolderError)> {
        let mut failures = Vec::new();
        for folder in [
            KnownFolder::Desktop,
            KnownFolder::Documents,
            KnownFolder::StartupUser,
            KnownFolder::StartupCommon,
        ] {
            match known.path(folder) {
                Ok(path) => match folder {
                    KnownFolder::Desktop => self.desktop_user = Some(path),
                    KnownFolder::Documents => self.documents = Some(path),
                    KnownFolder::StartupUser => self.startup_user = Some(path),
                    KnownFolder::StartupCommon => self.startup_common = Some(path),
                },
                Err(error) => failures.push((folder, error)),
            }
        }
        failures
    }

    /// Deterministic layout rooted at a temporary directory for tests.
    pub fn for_test(root: &Path) -> Self {
        Self {
            program_files: Some(root.join("Program Files")),
            program_files_x86: Some(root.join("Program Files (x86)")),
            common_program_files: Some(root.join(r"Program Files\Common Files")),
            common_program_files_x86: Some(root.join(r"Program Files (x86)\Common Files")),
            local_appdata: Some(root.join("LocalAppData")),
            appdata: Some(root.join("AppData")),
            program_data: Some(root.join("ProgramData")),
            user_profile: Some(root.join("User")),
            public_root: Some(root.join(r"Users\Public")),
            start_menu_user: Some(root.join(r"AppData\Microsoft\Windows\Start Menu\Programs")),
            start_menu_common: Some(
                root.join(r"ProgramData\Microsoft\Windows\Start Menu\Programs"),
            ),
            startup_user: Some(root.join(r"AppData\Microsoft\Windows\Start Menu\Programs\Startup")),
            startup_common: Some(
                root.join(r"ProgramData\Microsoft\Windows\Start Menu\Programs\Startup"),
            ),
            desktop_user: Some(root.join(r"User\Desktop")),
            desktop_public: Some(root.join(r"Users\Public\Desktop")),
            documents: Some(root.join(r"User\Documents")),
            windows_dir: Some(root.join("Windows")),
            scoop_root: Some(root.join("scoop")),
            steam_root: Some(root.join("Steam")),
            epic_manifests: Some(root.join(r"ProgramData\Epic\EpicGamesLauncher\Data\Manifests")),
            winget_packages: Some(root.join(r"LocalAppData\Microsoft\WinGet\Packages")),
            chocolatey_lib: Some(root.join(r"ProgramData\chocolatey\lib")),
        }
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;
    use crate::test_support::MockKnownFolders;

    #[test]
    fn overlays_redirected_known_folders() {
        let temp = tempfile::TempDir::new().unwrap();
        let mut paths = SystemPaths::for_test(temp.path());
        let known = MockKnownFolders::new()
            .with_path(KnownFolder::Desktop, temp.path().join(r"OneDrive\Desktop"))
            .with_path(
                KnownFolder::Documents,
                temp.path().join(r"OneDrive\Documents"),
            )
            .with_path(
                KnownFolder::StartupUser,
                temp.path().join(r"OneDrive\Startup"),
            )
            .with_path(
                KnownFolder::StartupCommon,
                temp.path().join(r"ProgramData\Startup"),
            );

        let failures = paths.apply_known_folders(&known);

        assert!(failures.is_empty());
        assert_eq!(
            paths.desktop_user,
            Some(temp.path().join(r"OneDrive\Desktop"))
        );
        assert_eq!(
            paths.documents,
            Some(temp.path().join(r"OneDrive\Documents"))
        );
        assert_eq!(
            paths.startup_user,
            Some(temp.path().join(r"OneDrive\Startup"))
        );
    }

    #[test]
    fn test_layout_places_epic_manifests_under_program_data() {
        let root = Path::new("Root");
        let paths = SystemPaths::for_test(root);
        let manifests = paths.epic_manifests.as_ref().expect("manifest root");
        assert!(manifests.starts_with(root));
        assert!(manifests.ends_with("Manifests"));
    }

    #[test]
    fn reports_failed_known_folders_and_keeps_fallback() {
        let temp = tempfile::TempDir::new().unwrap();
        let mut paths = SystemPaths::for_test(temp.path());
        let fallback = paths.documents.clone();
        let known = MockKnownFolders::new()
            .with_failure(KnownFolder::Documents, KnownFolderError::new(5, "denied"));

        let failures = paths.apply_known_folders(&known);

        assert_eq!(failures.len(), 4);
        assert_eq!(paths.documents, fallback);
    }
}

/// Resolve Steam's install directory from the registry, trying both views.
pub fn resolve_steam_root(registry: &dyn RegistryReader) -> Option<PathBuf> {
    let attempts = [
        (
            RegistryHive::Hkcu,
            RegistryView::Native64,
            r"Software\Valve\Steam",
            "SteamPath",
        ),
        (
            RegistryHive::Hkcu,
            RegistryView::Native32,
            r"Software\Valve\Steam",
            "SteamPath",
        ),
        (
            RegistryHive::Hklm,
            RegistryView::Native64,
            r"SOFTWARE\WOW6432Node\Valve\Steam",
            "InstallPath",
        ),
        (
            RegistryHive::Hklm,
            RegistryView::Native32,
            r"SOFTWARE\Valve\Steam",
            "InstallPath",
        ),
    ];

    for (hive, view, path, value_name) in attempts {
        let key = RegistryKey::new(hive, view, path);
        let Ok(values) = registry.values(&key) else {
            continue;
        };
        if let Some(value) = values
            .iter()
            .find(|value| value.name.eq_ignore_ascii_case(value_name))
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Some(PathBuf::from(value));
        }
    }

    None
}
