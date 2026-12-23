use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use crate::error::ProviderError;
use crate::model::{AppEntry, AppSource, QuietSupport};
use crate::package_id::{dism_disable_feature_command, is_safe_feature_name};
use crate::ports::{AppProvider, OptionalFeatureSource};

const PUBLISHER: &str = "Microsoft Corporation";

/// Maps enabled Windows Optional Features to dism-backed uninstall entries.
pub struct WindowsFeatureProvider {
    source: Arc<dyn OptionalFeatureSource>,
    windows_dir: Option<PathBuf>,
}

impl WindowsFeatureProvider {
    pub fn new(source: Arc<dyn OptionalFeatureSource>, windows_dir: Option<PathBuf>) -> Self {
        Self {
            source,
            windows_dir,
        }
    }
}

impl AppProvider for WindowsFeatureProvider {
    fn name(&self) -> &'static str {
        "windows-feature"
    }

    fn discover(&self) -> Result<Vec<AppEntry>, ProviderError> {
        let features = self.source.features()?;
        let Some(windows_dir) = self.windows_dir.as_deref() else {
            return Ok(Vec::new());
        };

        let mut seen = HashSet::new();
        let mut apps = Vec::new();
        for feature in features {
            if !feature.enabled {
                continue;
            }
            let name = feature.name.trim();
            if !is_safe_feature_name(name) {
                tracing::warn!(feature = %name, "skipping optional feature with an unsafe name");
                continue;
            }
            if !seen.insert(name.to_ascii_lowercase()) {
                continue;
            }
            let Some(uninstall_string) = dism_disable_feature_command(windows_dir, name, false)
            else {
                continue;
            };
            let Some(quiet_uninstall_string) =
                dism_disable_feature_command(windows_dir, name, true)
            else {
                continue;
            };
            let display_name = feature
                .caption
                .as_deref()
                .map(str::trim)
                .filter(|caption| !caption.is_empty())
                .unwrap_or(name);

            let mut app = AppEntry::new(
                format!("winfeature:{name}"),
                display_name,
                AppSource::WindowsFeature,
            );
            app.publisher = Some(PUBLISHER.into());
            app.uninstall_string = Some(uninstall_string);
            app.quiet_uninstall_string = Some(quiet_uninstall_string);
            app.quiet_support = QuietSupport::Supported;
            app.is_system_component = true;
            apps.push(app);
        }
        Ok(apps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::OptionalFeatureInfo;

    struct FakeFeatures(Vec<OptionalFeatureInfo>);

    impl OptionalFeatureSource for FakeFeatures {
        fn features(&self) -> Result<Vec<OptionalFeatureInfo>, ProviderError> {
            Ok(self.0.clone())
        }
    }

    fn feature(name: &str, caption: Option<&str>, enabled: bool) -> OptionalFeatureInfo {
        OptionalFeatureInfo {
            name: name.into(),
            caption: caption.map(str::to_owned),
            enabled,
        }
    }

    fn provider(items: Vec<OptionalFeatureInfo>) -> WindowsFeatureProvider {
        WindowsFeatureProvider::new(
            Arc::new(FakeFeatures(items)),
            Some(PathBuf::from(r"C:\Windows")),
        )
    }

    #[test]
    fn includes_enabled_features_and_skips_disabled_and_unsafe_names() {
        let apps = provider(vec![
            feature("NetFx3", Some("  .NET Framework 3.5  "), true),
            feature("Disabled-Feature", Some("Disabled"), false),
            feature("Bad;Feature", Some("Hostile"), true),
            feature("NetFx3", Some("Duplicate"), true),
            feature("WorkFolders-Client", None, true),
        ])
        .discover()
        .unwrap();

        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].id, "winfeature:NetFx3");
        assert_eq!(apps[0].display_name, ".NET Framework 3.5");
        assert_eq!(apps[0].publisher.as_deref(), Some("Microsoft Corporation"));
        assert_eq!(apps[0].source, AppSource::WindowsFeature);
        assert!(apps[0].is_system_component);
        assert_eq!(apps[0].quiet_support, QuietSupport::Supported);
        assert_eq!(apps[1].id, "winfeature:WorkFolders-Client");
        assert_eq!(apps[1].display_name, "WorkFolders-Client");
    }

    #[test]
    fn builds_system32_dism_commands_with_norestart_and_quiet_switch() {
        let apps = provider(vec![feature("NetFx3", None, true)])
            .discover()
            .unwrap();
        assert_eq!(
            apps[0].uninstall_string.as_deref(),
            Some(
                r#""C:\Windows\System32\dism.exe" /Online /Disable-Feature /FeatureName:NetFx3 /NoRestart"#
            )
        );
        assert_eq!(
            apps[0].quiet_uninstall_string.as_deref(),
            Some(
                r#""C:\Windows\System32\dism.exe" /Online /Disable-Feature /FeatureName:NetFx3 /NoRestart /Quiet"#
            )
        );
        assert_eq!(apps[0].installer_type, crate::model::InstallerType::Unknown);
    }

    #[test]
    fn source_failure_is_returned_for_nonfatal_engine_warning() {
        struct Failing;
        impl OptionalFeatureSource for Failing {
            fn features(&self) -> Result<Vec<OptionalFeatureInfo>, ProviderError> {
                Err(ProviderError::new("windows-feature", "access is denied"))
            }
        }
        let provider =
            WindowsFeatureProvider::new(Arc::new(Failing), Some(PathBuf::from(r"C:\Windows")));
        assert!(provider.discover().is_err());
    }
}
