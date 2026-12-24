//! MSI product enumeration through the Windows Installer API.

use std::collections::HashSet;
use std::path::PathBuf;

use rayon::prelude::*;

use crate::registry::Win32Registry;
use rbu_core::error::ProviderError;
use rbu_core::ports::{
    MsiProduct, MsiProductSource, RegistryHive, RegistryKey, RegistryReader, RegistryView,
};
use rbu_core::util::parse_install_date;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::System::ApplicationInstallationAndServicing::{
    MsiEnumProductsExW, MsiGetProductInfoExW, MSIINSTALLCONTEXT, MSIINSTALLCONTEXT_ALL,
};

/// MSI adapter backed by `MsiEnumProductsExW`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32MsiProducts;

impl Win32MsiProducts {
    pub fn new() -> Self {
        Self
    }
}

impl MsiProductSource for Win32MsiProducts {
    fn products(&self) -> Result<Vec<MsiProduct>, ProviderError> {
        let mut raw_products = Vec::new();
        let mut index = 0u32;
        let mut sid = vec![0u16; 256];

        loop {
            let mut product_code = [0u16; 39];
            let mut context = MSIINSTALLCONTEXT::default();
            let mut sid_length = sid.len() as u32;

            // SAFETY: output buffers are correctly sized for the documented
            // limits, and null input filters mean "all visible products".
            let result = unsafe {
                MsiEnumProductsExW(
                    PCWSTR::null(),
                    PCWSTR::null(),
                    MSIINSTALLCONTEXT_ALL.0 as u32,
                    index,
                    Some(&mut product_code),
                    Some(&mut context as *mut MSIINSTALLCONTEXT),
                    Some(PWSTR(sid.as_mut_ptr())),
                    Some(&mut sid_length as *mut u32),
                )
            };

            if result == ERROR_NO_MORE_ITEMS.0 {
                break;
            }
            if result != ERROR_SUCCESS.0 {
                return Err(ProviderError::new(
                    "msi",
                    format!("MsiEnumProductsExW failed with {result}"),
                ));
            }

            index += 1;
            let code = wide_until_nul(&product_code);
            if code.is_empty() {
                continue;
            }
            let sid_str =
                String::from_utf16_lossy(&sid[..sid_length.min(sid.len() as u32) as usize]);
            let sid_str = sid_str.trim_end_matches('\0').to_string();

            raw_products.push((code, sid_str, context));
        }

        let registry = Win32Registry::new();
        // One pass over the four Uninstall roots replaces up to four per-product
        // key opens for every MSI product.
        let system_components = SystemComponentProducts::capture(&registry);
        let products = raw_products
            .par_iter()
            .map(|(code, sid, context)| read_product(code, sid, *context, &system_components))
            .collect();

        Ok(products)
    }
}

fn read_product(
    product_code: &str,
    user_sid: &str,
    context: MSIINSTALLCONTEXT,
    system_components: &SystemComponentProducts,
) -> MsiProduct {
    let code_wide = to_wide(product_code);
    let sid_wide = (!user_sid.is_empty()).then(|| to_wide(user_sid));
    let code_ptr = PCWSTR(code_wide.as_ptr());
    let sid_ptr = sid_wide
        .as_ref()
        .map_or(PCWSTR::null(), |sid| PCWSTR(sid.as_ptr()));

    let name = product_info(code_ptr, sid_ptr, context, w!("InstalledProductName"))
        .or_else(|| product_info(code_ptr, sid_ptr, context, w!("ProductName")));
    let publisher = product_info(code_ptr, sid_ptr, context, w!("Publisher"));
    let version = product_info(code_ptr, sid_ptr, context, w!("VersionString"));
    let install_location = product_info(code_ptr, sid_ptr, context, w!("InstallLocation"))
        .map(|location| location.trim().trim_matches('"').to_string())
        .filter(|location| !location.is_empty())
        .map(PathBuf::from);
    let install_date = product_info(code_ptr, sid_ptr, context, w!("InstallDate"))
        .and_then(|date| parse_install_date(&date));
    let display_icon = product_info(code_ptr, sid_ptr, context, w!("ProductIcon"));

    MsiProduct {
        product_code: product_code.to_string(),
        name: name.clone(),
        publisher,
        version,
        install_location,
        install_date,
        display_icon,
        is_system_component: name.is_none() || system_components.contains(product_code),
    }
}

/// Product codes whose Uninstall key carries a non-zero `SystemComponent`.
///
/// Captured once per discovery pass; the previous implementation opened up to
/// four registry keys for every MSI product.
struct SystemComponentProducts {
    codes: HashSet<String>,
}

impl SystemComponentProducts {
    fn capture(registry: &Win32Registry) -> Self {
        let mut codes = HashSet::new();
        for hive in [RegistryHive::Hklm, RegistryHive::Hkcu] {
            for view in [RegistryView::Native64, RegistryView::Native32] {
                let root = RegistryKey::new(
                    hive,
                    view,
                    r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
                );
                let Ok(children) = registry.subkeys(&root) else {
                    continue;
                };
                for child in children {
                    let key = root.child(&child);
                    if is_system_component_value(registry.query_dword(&key, "SystemComponent")) {
                        codes.insert(normalize_product_code(&child));
                    }
                }
            }
        }
        Self { codes }
    }

    fn contains(&self, product_code: &str) -> bool {
        self.codes.contains(&normalize_product_code(product_code))
    }
}

/// Registry product keys and MSI codes are both braced GUIDs; normalize case
/// and the optional braces so the two spellings compare equal.
fn normalize_product_code(code: &str) -> String {
    let trimmed = code.trim().trim_matches(['{', '}']);
    format!("{{{}}}", trimmed.to_ascii_uppercase())
}

/// `SystemComponent` is a DWORD flag: any non-zero value hides the product,
/// matching `providers/registry.rs`.
fn is_system_component_value(value: Option<u32>) -> bool {
    value.is_some_and(|value| value != 0)
}

fn product_info(
    code: PCWSTR,
    sid: PCWSTR,
    context: MSIINSTALLCONTEXT,
    property: PCWSTR,
) -> Option<String> {
    let mut stack_buf = [0u16; 256];
    let mut written = stack_buf.len() as u32;

    // SAFETY: `code` and `sid` are null-terminated; `stack_buf` has `written`
    // writable UTF-16 elements.
    let result = unsafe {
        MsiGetProductInfoExW(
            code,
            sid,
            context,
            property,
            Some(PWSTR(stack_buf.as_mut_ptr())),
            Some(&mut written as *mut u32),
        )
    };

    if result == ERROR_SUCCESS.0 {
        let value = String::from_utf16_lossy(&stack_buf[..(written as usize).min(stack_buf.len())]);
        let value = value.trim_end_matches('\0').trim();
        return (!value.is_empty()).then(|| value.to_string());
    }

    if result != ERROR_MORE_DATA.0 {
        return None;
    }

    let mut capacity = written.max(1) + 1;
    for _ in 0..2 {
        let mut value = vec![0u16; capacity as usize];
        let mut written = capacity;
        // SAFETY: `value` has `capacity` writable UTF-16 elements, matching the
        // size passed in `written`.
        let result = unsafe {
            MsiGetProductInfoExW(
                code,
                sid,
                context,
                property,
                Some(PWSTR(value.as_mut_ptr())),
                Some(&mut written as *mut u32),
            )
        };

        if result == ERROR_MORE_DATA.0 {
            capacity = written + 1;
            continue;
        }
        if result != ERROR_SUCCESS.0 {
            return None;
        }

        let value = String::from_utf16_lossy(&value[..written.min(capacity) as usize]);
        let value = value.trim_end_matches('\0').trim();
        return (!value.is_empty()).then(|| value.to_string());
    }

    None
}

fn wide_until_nul(buffer: &[u16]) -> String {
    let length = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

fn to_wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_nonzero_system_component_dword_hides_the_product() {
        assert!(is_system_component_value(Some(1)));
        assert!(is_system_component_value(Some(2)));
        assert!(!is_system_component_value(Some(0)));
        assert!(!is_system_component_value(None));
    }

    #[test]
    fn system_component_lookup_normalizes_braces_and_case() {
        let mut codes = HashSet::new();
        codes.insert(normalize_product_code(
            "{aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee}",
        ));
        let products = SystemComponentProducts { codes };
        assert!(products.contains("{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}"));
        assert!(products.contains("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"));
        assert!(!products.contains("{00000000-0000-0000-0000-000000000000}"));
    }
}
