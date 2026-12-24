use std::path::PathBuf;
use std::sync::Arc;

use rayon::prelude::*;

use crate::error::ProviderError;
use crate::model::{AppEntry, AppSource, Architecture};
use crate::ports::{AppProvider, RegistryKey, RegistryReader, RegistryValue, RegistryView};
use crate::util::{expand_env_vars, parse_install_date, stable_id};

const UNINSTALL_ROOT: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

/// Reads conventional uninstall entries from both registry views of HKLM and
/// HKCU. Access-denied roots are skipped.
pub struct RegistryAppProvider {
    registry: Arc<dyn RegistryReader>,
}

impl RegistryAppProvider {
    pub fn new(registry: Arc<dyn RegistryReader>) -> Self {
        Self { registry }
    }
}

impl AppProvider for RegistryAppProvider {
    fn name(&self) -> &'static str {
        "registry"
    }

    fn discover(&self) -> Result<Vec<AppEntry>, ProviderError> {
        const ROOTS: [(&str, crate::ports::RegistryHive, &str, RegistryView); 4] = [
            (
                "hklm",
                crate::ports::RegistryHive::Hklm,
                "64",
                RegistryView::Native64,
            ),
            (
                "hklm",
                crate::ports::RegistryHive::Hklm,
                "32",
                RegistryView::Native32,
            ),
            (
                "hkcu",
                crate::ports::RegistryHive::Hkcu,
                "64",
                RegistryView::Native64,
            ),
            (
                "hkcu",
                crate::ports::RegistryHive::Hkcu,
                "32",
                RegistryView::Native32,
            ),
        ];

        let root_results: Vec<Result<Vec<AppEntry>, ProviderError>> = ROOTS
            .par_iter()
            .map(|&(hive_tag, hive, view_tag, view)| {
                let root = RegistryKey::new(hive, view, UNINSTALL_ROOT);
                let subkeys = match self.registry.subkeys(&root) {
                    Ok(subkeys) => subkeys,
                    Err(error) if error.is_access_denied() => {
                        tracing::debug!(path = %root.path, "skipping access-denied uninstall root");
                        return Ok(Vec::new());
                    }
                    Err(error) => {
                        return Err(ProviderError::new("registry", error));
                    }
                };

                let apps: Vec<AppEntry> = subkeys
                    .par_iter()
                    .filter_map(|subkey| {
                        let key = root.child(subkey);
                        match self.registry.values(&key) {
                            Ok(values) => {
                                let mut app = entry_from_values(&key, &values, hive_tag, view_tag)?;
                                if app.install_date.is_none() {
                                    app.install_date = self.registry.last_write_date(&key);
                                    app.install_date_estimated = app.install_date.is_some();
                                }
                                Some(app)
                            }
                            Err(error) if error.is_access_denied() => {
                                tracing::debug!(path = %key.path, "skipping access-denied uninstall key");
                                None
                            }
                            Err(error) => {
                                tracing::warn!(path = %key.path, error = %error, "failed to read uninstall key");
                                None
                            }
                        }
                    })
                    .collect();
                Ok(apps)
            })
            .collect();

        let mut apps = Vec::new();
        for result in root_results {
            apps.extend(result?);
        }
        Ok(apps)
    }
}

fn entry_from_values(
    key: &RegistryKey,
    values: &[RegistryValue],
    hive_tag: &str,
    view_tag: &str,
) -> Option<AppEntry> {
    let display_name = string_value(values, "DisplayName")?;
    let install_date = values
        .iter()
        .find(|v| v.name.eq_ignore_ascii_case("InstallDate"))
        .and_then(|v| {
            v.as_str()
                .and_then(parse_install_date)
                .or_else(|| parse_install_date(&v.as_u64()?.to_string()))
        });
    let install_location = string_value(values, "InstallLocation")
        .map(|location| {
            let path = location.trim();
            let path = path
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(path);
            expand_env_vars(path)
        })
        .filter(|location| !location.is_empty())
        .map(PathBuf::from);
    let estimated_size_bytes = values
        .iter()
        .find(|value| value.name.eq_ignore_ascii_case("EstimatedSize"))
        .and_then(RegistryValue::as_u64)
        .and_then(|kilobytes| kilobytes.checked_mul(1024));

    let subkey_name = key.path.rsplit('\\').next().unwrap_or_default();
    let product_code = registry_guid(subkey_name);
    let windows_installer = values
        .iter()
        .find(|value| value.name.eq_ignore_ascii_case("WindowsInstaller"))
        .and_then(RegistryValue::as_u64)
        .is_some_and(|value| value != 0);

    let mut uninstall_string = string_value(values, "UninstallString");
    if uninstall_string.is_none() && windows_installer {
        if let Some(code) = &product_code {
            uninstall_string = Some(format!("msiexec.exe /x {code}"));
        }
    }

    let id = stable_id("reg", &[hive_tag, view_tag, &key.path]);
    let mut app = AppEntry::new(id, display_name, AppSource::Registry);
    app.publisher = string_value(values, "Publisher");
    app.version = string_value(values, "DisplayVersion");
    app.install_date = install_date;
    app.install_location = install_location;
    app.uninstall_string = uninstall_string;
    app.quiet_uninstall_string = string_value(values, "QuietUninstallString");
    app.estimated_size_bytes = estimated_size_bytes;
    app.installer_type = if windows_installer || product_code.is_some() {
        crate::model::InstallerType::Msi
    } else {
        crate::model::InstallerType::Unknown
    };
    app.architecture = match key.view {
        RegistryView::Native64 => Architecture::X64,
        RegistryView::Native32 => Architecture::X86,
    };
    app.is_system_component = is_system_component(values);
    app.display_icon = string_value(values, "DisplayIcon");
    app.registry_key = Some(key.clone());
    Some(app)
}

fn string_value(values: &[RegistryValue], name: &str) -> Option<String> {
    values
        .iter()
        .find(|value| value.name.eq_ignore_ascii_case(name))
        .and_then(RegistryValue::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn is_system_component(values: &[RegistryValue]) -> bool {
    let flag = values
        .iter()
        .find(|value| value.name.eq_ignore_ascii_case("SystemComponent"))
        .and_then(RegistryValue::as_u64)
        .is_some_and(|value| value != 0);
    if flag {
        return true;
    }
    if string_value(values, "ParentKeyName").is_some() {
        return true;
    }
    string_value(values, "ReleaseType").is_some_and(|release_type| {
        release_type
            .split(',')
            .map(|part| part.trim().to_lowercase())
            .any(|part| {
                matches!(
                    part.as_str(),
                    "update" | "hotfix" | "security update" | "service pack"
                )
            })
    })
}

/// Extract a braced GUID from an uninstall subkey name.
fn registry_guid(value: &str) -> Option<String> {
    let candidate = value.trim();
    let inner = candidate
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))?;
    let bytes = inner.as_bytes();
    if bytes.len() != 36 {
        return None;
    }
    let valid = bytes.iter().enumerate().all(|(index, byte)| match index {
        8 | 13 | 18 | 23 => *byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    });
    valid.then(|| format!("{{{}}}", inner.to_ascii_uppercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::RegistryHive;
    use crate::test_support::{dword_value, string_value as value, MockRegistry};

    fn root() -> RegistryKey {
        RegistryKey::new(RegistryHive::Hklm, RegistryView::Native64, UNINSTALL_ROOT)
    }

    fn provider(registry: MockRegistry) -> RegistryAppProvider {
        RegistryAppProvider::new(Arc::new(registry))
    }

    #[test]
    fn numeric_install_date_is_a_calendar_date() {
        let registry = MockRegistry::new().with_key(
            root().child("app"),
            vec![
                value("DisplayName", "App"),
                dword_value("InstallDate", 20240229),
            ],
        );
        let apps = provider(registry).discover().unwrap();
        assert_eq!(apps[0].install_date, parse_install_date("20240229"));
        assert!(!apps[0].install_date_estimated);
    }

    #[test]
    fn maps_typical_entry() {
        let app_key = root().child("{11111111-2222-3333-4444-555555555555}");
        let registry = MockRegistry::new().with_key(
            app_key.clone(),
            vec![
                value("DisplayName", "Demo App"),
                value("Publisher", "Demo Corp"),
                value("DisplayVersion", "4.5.6"),
                value("InstallDate", "20240315"),
                value("InstallLocation", r"C:\Program Files\Demo"),
                value(
                    "UninstallString",
                    r#""C:\Program Files\Demo\uninstall.exe""#,
                ),
                value("DisplayIcon", r"C:\Program Files\Demo\icon.exe,0"),
                dword_value("EstimatedSize", 2048),
                dword_value("WindowsInstaller", 1),
            ],
        );

        let apps = provider(registry).discover().unwrap();
        assert_eq!(apps.len(), 1);
        let app = &apps[0];
        assert_eq!(app.display_name, "Demo App");
        assert_eq!(app.publisher.as_deref(), Some("Demo Corp"));
        assert_eq!(app.version.as_deref(), Some("4.5.6"));
        assert_eq!(app.install_date, parse_install_date("2024-03-15"));
        assert_eq!(
            app.install_location.as_deref(),
            Some(std::path::Path::new(r"C:\Program Files\Demo"))
        );
        assert_eq!(app.estimated_size_bytes, Some(2048 * 1024));
        assert_eq!(app.installer_type, crate::model::InstallerType::Msi);
        assert_eq!(app.architecture, Architecture::X64);
        assert_eq!(app.registry_key.as_ref(), Some(&app_key));
        assert_eq!(
            app.display_icon.as_deref(),
            Some(r"C:\Program Files\Demo\icon.exe,0")
        );
        assert!(app.id.starts_with("reg:"));
    }

    #[test]
    fn strips_install_location_quotes_before_filesystem_checks() {
        let registry = MockRegistry::new().with_key(
            root().child("Widget"),
            vec![
                value("DisplayName", "Widget"),
                value("InstallLocation", r#""C:\Program Files\Widget""#),
            ],
        );
        let apps = provider(registry).discover().unwrap();
        assert_eq!(
            apps[0].install_location,
            Some(PathBuf::from(r"C:\Program Files\Widget"))
        );
    }

    #[test]
    fn expands_install_location() {
        std::env::set_var("RBU_TEST_INSTALL_DIR", r"C:\Expanded");
        let app_key = root().child("Demo");
        let registry = MockRegistry::new().with_key(
            app_key,
            vec![
                value("DisplayName", "Demo"),
                value("InstallLocation", r"%RBU_TEST_INSTALL_DIR%\Demo"),
            ],
        );
        let apps = provider(registry).discover().unwrap();
        assert_eq!(
            apps[0].install_location.as_deref(),
            Some(std::path::Path::new(r"C:\Expanded\Demo"))
        );
    }

    #[test]
    fn syntheses_msi_uninstall_string() {
        let code = "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}";
        let app_key = root().child(code);
        let registry = MockRegistry::new().with_key(
            app_key,
            vec![
                value("DisplayName", "Demo"),
                dword_value("WindowsInstaller", 1),
            ],
        );
        let apps = provider(registry).discover().unwrap();
        assert_eq!(
            apps[0].uninstall_string.as_deref(),
            Some(format!("msiexec.exe /x {code}").as_str())
        );
    }

    #[test]
    fn skips_entries_without_display_name() {
        let registry = MockRegistry::new()
            .with_key(root().child("NoName"), vec![value("Publisher", "Someone")]);
        assert!(provider(registry).discover().unwrap().is_empty());
    }

    #[test]
    fn flags_system_components() {
        let registry = MockRegistry::new()
            .with_key(
                root().child("One"),
                vec![
                    value("DisplayName", "One"),
                    dword_value("SystemComponent", 1),
                ],
            )
            .with_key(
                root().child("Two"),
                vec![
                    value("DisplayName", "Two"),
                    value("ParentKeyName", "Parent"),
                ],
            )
            .with_key(
                root().child("Three"),
                vec![
                    value("DisplayName", "Three"),
                    value("ReleaseType", "Security Update"),
                ],
            );
        let apps = provider(registry).discover().unwrap();
        assert_eq!(apps.len(), 3);
        assert!(apps.iter().all(|app| app.is_system_component));
    }

    #[test]
    fn skips_access_denied_roots_and_keys() {
        let denied = RegistryKey::new(RegistryHive::Hkcu, RegistryView::Native32, UNINSTALL_ROOT);
        let registry = MockRegistry::new()
            .with_failure(denied, crate::ports::RegistryError::new(5, "denied"))
            .with_key(root().child("Good"), vec![value("DisplayName", "Good")])
            .with_key(root().child("Denied"), vec![value("DisplayName", "Denied")])
            .with_failure(
                root().child("Denied"),
                crate::ports::RegistryError::new(5, "denied"),
            )
            .with_failure(
                RegistryKey::new(RegistryHive::Hklm, RegistryView::Native32, UNINSTALL_ROOT),
                crate::ports::RegistryError::new(5, "denied"),
            );
        let apps = provider(registry).discover().unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].display_name, "Good");
    }

    #[test]
    fn scans_both_views() {
        let registry = MockRegistry::new()
            .with_key(root().child("App64"), vec![value("DisplayName", "App 64")])
            .with_key(
                RegistryKey::new(RegistryHive::Hklm, RegistryView::Native32, UNINSTALL_ROOT)
                    .child("App32"),
                vec![value("DisplayName", "App 32")],
            );
        let apps = provider(registry).discover().unwrap();
        assert_eq!(apps.len(), 2);
        let ids: std::collections::HashSet<_> = apps.iter().map(|app| app.id.clone()).collect();
        assert_eq!(ids.len(), 2);
    }

    #[test]
    fn registry_guid_validation() {
        assert_eq!(
            registry_guid("{11111111-2222-3333-4444-555555555555}").as_deref(),
            Some("{11111111-2222-3333-4444-555555555555}")
        );
        assert!(registry_guid("not-a-guid").is_none());
    }
}
