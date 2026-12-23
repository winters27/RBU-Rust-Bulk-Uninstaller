//! Registry-backed discovery of removable Windows updates.
//!
//! Two Windows-owned locations are consulted: the OS update entries under the
//! Uninstall roots and installed Component Based Servicing packages. Both live
//! behind read-only registry keys, so discovery needs no elevation and never
//! runs `wusa.exe` or `dism.exe`.

use std::collections::HashMap;
use std::sync::Arc;

use rbu_core::package_id::normalize_kb_id;
use rbu_core::ports::{
    RegistryError, RegistryHive, RegistryKey, RegistryReader, RegistryValue, RegistryView,
    WindowsUpdateInfo, WindowsUpdateSource,
};
use rbu_core::util::parse_install_date;
use rbu_core::ProviderError;

const UNINSTALL_ROOT: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
const CBS_PACKAGES_ROOT: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Component Based Servicing\Packages";

/// Read-only Windows update source backed by `Win32Registry`.
#[derive(Clone)]
pub struct Win32WindowsUpdates {
    registry: Arc<dyn RegistryReader>,
}

impl Win32WindowsUpdates {
    pub fn new(registry: Arc<dyn RegistryReader>) -> Self {
        Self { registry }
    }
}

impl WindowsUpdateSource for Win32WindowsUpdates {
    fn updates(&self) -> Result<Vec<WindowsUpdateInfo>, ProviderError> {
        let mut candidates: HashMap<String, WindowsUpdateInfo> = HashMap::new();
        for view in [RegistryView::Native64, RegistryView::Native32] {
            scan_uninstall_root(
                self.registry.as_ref(),
                RegistryHive::Hklm,
                view,
                &mut candidates,
            )
            .map_err(|error| ProviderError::new("windows-update", error))?;
        }
        scan_cbs_packages(self.registry.as_ref(), &mut candidates)
            .map_err(|error| ProviderError::new("windows-update", error))?;
        Ok(candidates.into_values().collect())
    }
}

fn scan_uninstall_root(
    registry: &dyn RegistryReader,
    hive: RegistryHive,
    view: RegistryView,
    candidates: &mut HashMap<String, WindowsUpdateInfo>,
) -> Result<(), RegistryError> {
    let root = RegistryKey::new(hive, view, UNINSTALL_ROOT);
    let subkeys = match registry.subkeys(&root) {
        Ok(subkeys) => subkeys,
        Err(error) if error.is_not_found() || error.is_access_denied() => return Ok(()),
        Err(error) => return Err(error),
    };
    for subkey in subkeys {
        let key = root.child(&subkey);
        let values = match registry.values(&key) {
            Ok(values) => values,
            Err(error) if error.is_not_found() || error.is_access_denied() => continue,
            Err(error) => {
                tracing::warn!(path = %key.path, error = %error, "failed to read update entry");
                continue;
            }
        };
        if let Some(update) = uninstall_update(&subkey, &values) {
            merge_candidate(candidates, update);
        }
    }
    Ok(())
}

fn uninstall_update(subkey: &str, values: &[RegistryValue]) -> Option<WindowsUpdateInfo> {
    let release_type = string_value(values, "ReleaseType").unwrap_or_default();
    let parent = string_value(values, "ParentKeyName").unwrap_or_default();
    let display_name = string_value(values, "DisplayName");
    let kb_article = string_value(values, "KBArticle");
    let key_is_kb = normalize_kb_id(subkey).is_some();

    let update_like = key_is_kb
        || release_type
            .split(',')
            .map(|part| part.trim().to_ascii_lowercase())
            .any(|part| {
                part.contains("update") || part.contains("hotfix") || part == "service pack"
            })
        || parent.eq_ignore_ascii_case("OperatingSystem")
        || kb_article.is_some();
    if !update_like || contains_non_removable_marker(&release_type) {
        return None;
    }
    if let Some(publisher) = string_value(values, "Publisher") {
        if !publisher.to_ascii_lowercase().contains("microsoft") {
            return None;
        }
    }
    if dword_value(values, "NoRemove").is_some_and(|value| value != 0)
        || dword_value(values, "Permanent").is_some_and(|value| value != 0)
    {
        return None;
    }
    let kb = normalize_kb_id(subkey)
        .or_else(|| kb_article.as_deref().and_then(normalize_kb_id))
        .or_else(|| display_name.as_deref().and_then(extract_kb_from_text))?;
    if display_name
        .as_deref()
        .is_some_and(contains_non_removable_marker)
        || contains_non_removable_marker(subkey)
    {
        return None;
    }
    let install_date = string_value(values, "InstallDate")
        .as_deref()
        .and_then(parse_install_date);
    Some(WindowsUpdateInfo {
        kb,
        title: display_name,
        classification: (!release_type.is_empty()).then_some(release_type),
        install_date,
        removable: true,
    })
}

fn scan_cbs_packages(
    registry: &dyn RegistryReader,
    candidates: &mut HashMap<String, WindowsUpdateInfo>,
) -> Result<(), RegistryError> {
    let root = RegistryKey::new(
        RegistryHive::Hklm,
        RegistryView::Native64,
        CBS_PACKAGES_ROOT,
    );
    let subkeys = match registry.subkeys(&root) {
        Ok(subkeys) => subkeys,
        Err(error) if error.is_not_found() || error.is_access_denied() => return Ok(()),
        Err(error) => return Err(error),
    };
    for subkey in subkeys {
        let Some(kb) = cbs_package_kb(&subkey) else {
            continue;
        };
        let key = root.child(&subkey);
        let values = match registry.values(&key) {
            Ok(values) => values,
            Err(error) if error.is_not_found() || error.is_access_denied() => continue,
            Err(error) => {
                tracing::warn!(path = %key.path, error = %error, "failed to read CBS package");
                continue;
            }
        };
        if !cbs_package_removable(&subkey, &values) {
            continue;
        }
        let classification = string_value(&values, "InstallClient")
            .map(|client| {
                if client.to_ascii_lowercase().contains("security") {
                    "Security Update".into()
                } else {
                    "Update".into()
                }
            })
            .unwrap_or_else(|| "Update".into());
        merge_candidate(
            candidates,
            WindowsUpdateInfo {
                kb,
                title: None,
                classification: Some(classification),
                install_date: None,
                removable: true,
            },
        );
    }
    Ok(())
}

fn cbs_package_kb(subkey: &str) -> Option<String> {
    if contains_non_removable_marker(subkey) {
        return None;
    }
    let first = subkey.split('~').next().unwrap_or(subkey);
    let lower = first.to_ascii_lowercase();
    let allowed_shape = lower.starts_with("package_for_kb")
        || lower
            .strip_prefix("package_")
            .and_then(|rest| rest.split_once("_for_kb").map(|(number, _)| number))
            .is_some_and(|number| {
                !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
            });
    if !allowed_shape {
        return None;
    }
    extract_kb_from_text(first)
}

fn cbs_package_removable(subkey: &str, values: &[RegistryValue]) -> bool {
    if contains_non_removable_marker(subkey) {
        return false;
    }
    if dword_value(values, "NoRemove").is_some_and(|value| value != 0)
        || dword_value(values, "Permanent").is_some_and(|value| value != 0)
    {
        return false;
    }
    // Fully installed CBS packages are 0x70 (112). Staged, pending or staged-off
    // packages are not safe to present as removable.
    if dword_value(values, "CurrentState") != Some(112) {
        return false;
    }
    if let Some(client) = string_value(values, "InstallClient") {
        let client = client.to_ascii_lowercase();
        if client.contains("servicing")
            || client.contains("push button")
            || client.contains("safeos")
            || client.contains("winre")
            || client.contains("servicing stack")
        {
            return false;
        }
    }
    true
}

fn merge_candidate(
    candidates: &mut HashMap<String, WindowsUpdateInfo>,
    candidate: WindowsUpdateInfo,
) {
    match candidates.get_mut(&candidate.kb) {
        Some(existing) => {
            if existing.title.is_none() {
                existing.title = candidate.title;
            }
            if (existing.classification.is_none()
                || existing.classification.as_deref() == Some("Update"))
                && candidate.classification.is_some()
            {
                existing.classification = candidate.classification;
            }
            if existing.install_date.is_none() {
                existing.install_date = candidate.install_date;
            }
        }
        None => {
            candidates.insert(candidate.kb.clone(), candidate);
        }
    }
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

fn dword_value(values: &[RegistryValue], name: &str) -> Option<u64> {
    values
        .iter()
        .find(|value| value.name.eq_ignore_ascii_case(name))
        .and_then(RegistryValue::as_u64)
}

fn extract_kb_from_text(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index + 2 <= bytes.len() {
        if bytes[index].eq_ignore_ascii_case(&b'k') && bytes[index + 1].eq_ignore_ascii_case(&b'b')
        {
            let start = index + 2;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end > start {
                if let Some(kb) = normalize_kb_id(&text[index..end]) {
                    return Some(kb);
                }
            }
        }
        index += 1;
    }
    None
}

fn contains_non_removable_marker(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "servicingstack",
        "servicing stack",
        "servicing_stack",
        "permanent",
        "baseos",
        "base os",
        "safeos",
        "safe os",
        "winre",
        "foundation",
        "languagepack",
        "language pack",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbu_core::ports::{RegistryData, RegistryValueKind};

    fn text(name: &str, value: &str) -> RegistryValue {
        RegistryValue {
            name: name.into(),
            kind: RegistryValueKind::String,
            data: RegistryData::String(value.into()),
        }
    }

    fn dword(name: &str, value: u32) -> RegistryValue {
        RegistryValue {
            name: name.into(),
            kind: RegistryValueKind::Dword,
            data: RegistryData::Dword(value),
        }
    }

    #[test]
    fn parses_removable_uninstall_update_and_rejects_permanent_markers() {
        let entry = uninstall_update(
            "KB5043076",
            &[
                text("DisplayName", "Security Update for Windows (KB5043076)"),
                text("ReleaseType", "Security Update"),
                text("InstallDate", "20250909"),
                dword("NoRemove", 0),
            ],
        )
        .unwrap();
        assert_eq!(entry.kb, "KB5043076");
        assert!(entry.removable);
        let date = entry.install_date.expect("install date parsed");
        assert_eq!(
            (date.year(), u8::from(date.month()), date.day()),
            (2025, 9, 9)
        );

        assert!(uninstall_update(
            "KB5043076",
            &[
                text("DisplayName", "Permanent update"),
                text("ReleaseType", "Security Update"),
                dword("NoRemove", 1),
            ]
        )
        .is_none());
        assert!(uninstall_update(
            "KB5000001",
            &[
                text("DisplayName", "Servicing Stack Update"),
                text("ReleaseType", "Servicing Stack Update"),
            ]
        )
        .is_none());
        assert!(uninstall_update(
            "KB5000002",
            &[
                text("DisplayName", "Third party update"),
                text("ReleaseType", "Update"),
                text("Publisher", "Contoso"),
            ]
        )
        .is_none());
    }

    #[test]
    fn cbs_packages_must_be_installed_removable_kb_packages() {
        let installed = "Package_for_KB5043076~31bf3856ad364e35~amd64~~10.0.1.1";
        assert_eq!(cbs_package_kb(installed).as_deref(), Some("KB5043076"));
        assert!(cbs_package_removable(
            installed,
            &[
                dword("CurrentState", 112),
                text("InstallClient", "WindowsUpdateAgent"),
            ]
        ));
        assert!(!cbs_package_removable(
            installed,
            &[
                dword("CurrentState", 64),
                text("InstallClient", "WindowsUpdateAgent"),
            ]
        ));
        assert!(!cbs_package_removable(
            installed,
            &[
                dword("CurrentState", 112),
                text("InstallClient", "Push Button Reset - Update"),
            ]
        ));
        assert_eq!(
            cbs_package_kb("Package_for_ServicingStack_123~amd64~~10.0.1.1"),
            None
        );
        assert_eq!(
            cbs_package_kb("Microsoft-Windows-BaseOS-Package~amd64~~10.0.1.1"),
            None
        );
    }

    #[test]
    fn extracts_kb_from_display_names() {
        assert_eq!(
            extract_kb_from_text("2025-09 Update (kb05043076)"),
            Some("KB5043076".into())
        );
        assert_eq!(extract_kb_from_text("no update id here"), None);
    }
}
