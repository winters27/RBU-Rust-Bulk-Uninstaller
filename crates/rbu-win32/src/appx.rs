//! Installed AppX/MSIX package enumeration through WinRT.

use std::path::PathBuf;

use rayon::prelude::*;
use rbu_core::error::ProviderError;
use rbu_core::model::Architecture;
use rbu_core::ports::{AppxPackageInfo, AppxPackageSource};
use windows::core::HSTRING;
use windows::ApplicationModel::{Package, PackageSignatureKind};
use windows::Management::Deployment::PackageManager;
use windows::System::ProcessorArchitecture;
use windows::Win32::Foundation::E_ACCESSDENIED;

use crate::winrt;

/// AppX adapter backed by `PackageManager::FindPackages`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32AppxPackages;

impl Win32AppxPackages {
    pub fn new() -> Self {
        Self
    }
}

impl AppxPackageSource for Win32AppxPackages {
    fn packages(&self) -> Result<Vec<AppxPackageInfo>, ProviderError> {
        self.packages_filtered(true)
    }

    fn packages_filtered(
        &self,
        include_frameworks: bool,
    ) -> Result<Vec<AppxPackageInfo>, ProviderError> {
        winrt::initialize_mta();
        let started = std::time::Instant::now();

        let manager = PackageManager::new().map_err(appx_error)?;
        let iterable = match manager.FindPackages() {
            Ok(iterable) => iterable,
            Err(error) if error.code() == E_ACCESSDENIED => manager
                .FindPackagesByUserSecurityId(&HSTRING::new())
                .map_err(appx_error)?,
            Err(error) => return Err(appx_error(error)),
        };
        let iterator = iterable.First().map_err(appx_error)?;
        let mut packages = Vec::new();
        while iterator.HasCurrent().map_err(appx_error)? {
            packages.push(iterator.Current().map_err(appx_error)?);
            iterator.MoveNext().map_err(appx_error)?;
        }
        drop(iterator);
        tracing::debug!(
            packages = packages.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "appx package enumeration"
        );

        let resolve_started = std::time::Instant::now();
        let infos: Vec<AppxPackageInfo> = packages
            .par_iter()
            .filter_map(|package| {
                winrt::initialize_mta();
                package_info(package, include_frameworks)
            })
            .collect();
        tracing::debug!(
            kept = infos.len(),
            elapsed_ms = resolve_started.elapsed().as_millis() as u64,
            "appx package field resolution"
        );
        Ok(infos)
    }
}

fn appx_error(error: windows::core::Error) -> ProviderError {
    ProviderError::new("appx", error.message())
}

fn package_logo(root: &std::path::Path, scheme: &str, path: &str) -> Option<String> {
    use std::path::{Component, Prefix};

    let path = path.strip_prefix('/').unwrap_or(path).replace('/', "\\");
    let path = PathBuf::from(path);
    let logo = match scheme {
        // Windows resolves sparse packages and language/scale resources outside InstalledLocation.
        "file" => path,
        "ms-appx" if path.components().all(|c| matches!(c, Component::Normal(_))) => {
            root.join(path)
        }
        _ => return None,
    };
    let mut parts = logo.components();
    if !matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        || parts.next() != Some(Component::RootDir)
        || !parts.all(
            |c| matches!(c, Component::Normal(n) if !n.to_string_lossy().contains([':', '\0'])),
        )
        || !logo.extension()?.eq_ignore_ascii_case("png")
    {
        return None;
    }
    Some(logo.to_str()?.to_owned())
}

fn package_info(package: &Package, include_frameworks: bool) -> Option<AppxPackageInfo> {
    let is_resource_package = package.IsResourcePackage().unwrap_or(false);
    if is_resource_package {
        return None;
    }
    let is_bundle = package.IsBundle().unwrap_or(false);
    if is_bundle {
        return None;
    }
    let is_framework = package.IsFramework().unwrap_or(false);
    if is_framework && !include_frameworks {
        return None;
    }

    let id = package.Id().ok()?;
    let full_name = id.FullName().ok()?.to_string();
    let family_name = id.FamilyName().ok()?.to_string();
    let name = id.Name().ok()?.to_string();

    let version = id
        .Version()
        .ok()
        .map(|version| {
            format!(
                "{}.{}.{}.{}",
                version.Major, version.Minor, version.Build, version.Revision
            )
        })
        .unwrap_or_default();

    let architecture = id
        .Architecture()
        .ok()
        .map(map_architecture)
        .unwrap_or(Architecture::Neutral);

    let display_name = package
        .DisplayName()
        .ok()
        .map(|value| value.to_string())
        .filter(|value| !value.trim().is_empty() && !value.starts_with("ms-resource:"));

    let publisher_display_name = package
        .PublisherDisplayName()
        .ok()
        .map(|value| value.to_string())
        .filter(|value| !value.trim().is_empty() && !value.starts_with("ms-resource:"));

    let publisher = publisher_display_name.or_else(|| {
        id.Publisher()
            .ok()
            .map(|value| value.to_string())
            .filter(|value| !value.is_empty())
    });

    let install_location = package
        .InstalledLocation()
        .ok()
        .and_then(|folder| folder.Path().ok())
        .map(|path| PathBuf::from(path.to_string()));

    let install_date = package
        .InstalledDate()
        .ok()
        .and_then(|stamp| crate::local_install_date(stamp.UniversalTime));
    let display_icon = install_location.as_ref().and_then(|root| {
        let logo = package.Logo().ok()?;
        let scheme = logo.SchemeName().ok()?.to_string();
        if !logo.Host().ok()?.is_empty() {
            return None;
        }
        let path = windows::Foundation::Uri::UnescapeComponent(&logo.Path().ok()?)
            .ok()?
            .to_string();
        package_logo(root, &scheme, &path)
    });

    Some(AppxPackageInfo {
        install_date,
        display_icon,
        full_name,
        family_name,
        name,
        display_name,
        publisher,
        version,
        architecture,
        install_location,
        is_framework,
        is_resource_package,
        is_bundle,
        is_system: package
            .SignatureKind()
            .map(|kind| kind.0 == PackageSignatureKind::System.0)
            .unwrap_or(false),
    })
}

fn map_architecture(architecture: ProcessorArchitecture) -> Architecture {
    match architecture {
        ProcessorArchitecture::X64 => Architecture::X64,
        ProcessorArchitecture::X86 => Architecture::X86,
        ProcessorArchitecture::Arm64 => Architecture::Arm64,
        _ => Architecture::Neutral,
    }
}

#[cfg(test)]
mod logo_tests {
    use super::*;

    #[test]
    fn accepts_resolved_local_assets_and_rejects_network_and_traversal() {
        let root = std::path::Path::new(r"C:\Packages\App");
        assert_eq!(
            package_logo(root, "file", "/C:/Apps/Name Here/logo.png").as_deref(),
            Some(r"C:\Apps\Name Here\logo.png")
        );
        assert_eq!(
            package_logo(root, "ms-appx", "/Assets/logo.png").as_deref(),
            Some(r"C:\Packages\App\Assets\logo.png")
        );
        for path in [
            "//server/share/icon.png",
            "/C:/file.png:bad.png",
            "/C:/a/../x.png",
            "C:relative.png",
            "/C:/exe.dll",
        ] {
            assert!(package_logo(root, "file", path).is_none(), "{path}");
        }
        assert!(package_logo(root, "ms-appx", "/../file.png").is_none());
        assert!(package_logo(root, "https", "/logo.png").is_none());
    }
}
