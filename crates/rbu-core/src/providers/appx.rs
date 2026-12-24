use std::collections::HashSet;
use std::sync::Arc;

use crate::error::ProviderError;
use crate::model::{AppEntry, AppSource, InstallerType};
use crate::ports::{AppProvider, AppxPackageInfo, AppxPackageSource};

/// Maps WinRT packages to application entries.
pub struct AppxAppProvider {
    source: Arc<dyn AppxPackageSource>,
    include_frameworks: bool,
}

impl AppxAppProvider {
    pub fn new(source: Arc<dyn AppxPackageSource>) -> Self {
        Self {
            source,
            include_frameworks: false,
        }
    }

    pub fn with_frameworks(mut self, include: bool) -> Self {
        self.include_frameworks = include;
        self
    }
}

impl AppProvider for AppxAppProvider {
    fn name(&self) -> &'static str {
        "appx"
    }

    fn discover(&self) -> Result<Vec<AppEntry>, ProviderError> {
        let packages = self.source.packages_filtered(self.include_frameworks)?;
        let mut seen_families = HashSet::new();
        let mut apps = Vec::new();

        for package in packages {
            if package.is_bundle || package.is_resource_package {
                continue;
            }
            if package.is_framework && !self.include_frameworks {
                continue;
            }
            if !seen_families.insert(package.family_name.to_lowercase()) {
                continue;
            }
            if let Some(app) = package_to_entry(package) {
                apps.push(app);
            }
        }

        Ok(apps)
    }
}

fn package_to_entry(package: AppxPackageInfo) -> Option<AppEntry> {
    let display_name = package
        .display_name
        .filter(|name| !name.trim().is_empty() && !name.starts_with("ms-resource:"))
        .unwrap_or_else(|| package.name.clone());

    let mut app = AppEntry::new(
        format!("appx:{}", package.full_name),
        display_name,
        AppSource::AppX,
    );
    app.publisher = package.publisher;
    app.version = Some(package.version);
    app.install_location = package.install_location;
    app.install_date = package.install_date;
    app.install_date_estimated = app.install_date.is_some();
    app.provider_icon = package.display_icon;
    app.installer_type = InstallerType::AppX;
    app.architecture = package.architecture;
    app.is_system_component = package.is_system;
    Some(app)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Architecture;

    struct FakePackages(Vec<AppxPackageInfo>);

    impl AppxPackageSource for FakePackages {
        fn packages(&self) -> Result<Vec<AppxPackageInfo>, ProviderError> {
            Ok(self.0.clone())
        }
    }

    fn package(full_name: &str, family: &str, name: &str) -> AppxPackageInfo {
        AppxPackageInfo {
            full_name: full_name.into(),
            family_name: family.into(),
            name: name.into(),
            display_name: Some("Demo App".into()),
            publisher: Some("CN=Demo".into()),
            version: "1.0.0.0".into(),
            architecture: Architecture::X64,
            install_location: Some(r"C:\Program Files\WindowsApps\Demo".into()),
            install_date: crate::util::parse_install_date("20240229"),
            display_icon: Some("logo.png".to_owned()),
            is_framework: false,
            is_resource_package: false,
            is_bundle: false,
            is_system: false,
        }
    }

    #[test]
    fn maps_package() {
        let provider = AppxAppProvider::new(Arc::new(FakePackages(vec![package(
            "Demo_1.0.0.0_x64__abc",
            "Demo_abc",
            "Demo",
        )])));
        let apps = provider.discover().unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].id, "appx:Demo_1.0.0.0_x64__abc");
        assert_eq!(apps[0].display_name, "Demo App");
        assert_eq!(apps[0].installer_type, InstallerType::AppX);
        assert_eq!(apps[0].architecture, Architecture::X64);
        assert_eq!(
            apps[0].install_date,
            crate::util::parse_install_date("20240229")
        );
        assert!(apps[0].install_date_estimated);
        assert_eq!(apps[0].provider_icon.as_deref(), Some("logo.png"));
        assert!(apps[0].display_icon.is_none());
    }

    #[test]
    fn skips_frameworks_resources_bundles_and_duplicate_families() {
        let mut framework = package("Framework", "Framework_abc", "Framework");
        framework.is_framework = true;
        let mut resource = package("Resource", "Demo_abc", "Resource");
        resource.is_resource_package = true;
        let mut bundle = package("Bundle", "Bundle_abc", "Bundle");
        bundle.is_bundle = true;
        let provider = AppxAppProvider::new(Arc::new(FakePackages(vec![
            bundle,
            resource,
            framework,
            package("Demo_1", "Demo_abc", "Demo"),
            package("Demo_2", "demo_abc", "Demo"),
        ])));
        let apps = provider.discover().unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].id, "appx:Demo_1");
    }

    #[test]
    fn includes_frameworks_when_requested() {
        let mut framework = package("Framework", "Framework_abc", "Framework");
        framework.is_framework = true;
        let provider =
            AppxAppProvider::new(Arc::new(FakePackages(vec![framework]))).with_frameworks(true);
        assert_eq!(provider.discover().unwrap().len(), 1);
    }

    #[test]
    fn falls_back_for_resource_display_names() {
        let mut package = package("Demo_1", "Demo_abc", "Demo");
        package.display_name = Some("ms-resource:AppName".into());
        let provider = AppxAppProvider::new(Arc::new(FakePackages(vec![package])));
        assert_eq!(provider.discover().unwrap()[0].display_name, "Demo");
    }
}
