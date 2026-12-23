//! Pure force-uninstall eligibility rules shared by the UI and the worker.

use crate::model::{AppEntry, AppSource, InstallerType};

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
