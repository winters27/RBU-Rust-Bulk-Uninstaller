use std::sync::Arc;

use crate::error::ProviderError;
use crate::model::{AppEntry, AppSource, Architecture, InstallerType};
use crate::ports::{AppProvider, MsiProduct, MsiProductSource};

/// Maps Windows Installer products to application entries.
pub struct MsiAppProvider {
    source: Arc<dyn MsiProductSource>,
}

impl MsiAppProvider {
    pub fn new(source: Arc<dyn MsiProductSource>) -> Self {
        Self { source }
    }
}

impl AppProvider for MsiAppProvider {
    fn name(&self) -> &'static str {
        "msi"
    }

    fn discover(&self) -> Result<Vec<AppEntry>, ProviderError> {
        let products = self.source.products()?;
        Ok(products.into_iter().filter_map(product_to_entry).collect())
    }
}

/// Map one Windows Installer product to an app entry.
///
/// When the product reports no name the raw `{GUID}` code becomes the display
/// name; [`crate::dedupe`] later prefers a human-readable Registry
/// `DisplayName` for the same product code.
fn product_to_entry(product: MsiProduct) -> Option<AppEntry> {
    let code = normalize_product_code(&product.product_code)?;
    let mut app = AppEntry::new(
        format!("msi:{code}"),
        product.name.unwrap_or_else(|| code.clone()),
        AppSource::Msi,
    );
    app.publisher = product.publisher;
    app.version = product.version;
    app.install_date = product.install_date;
    app.provider_icon = product.display_icon;
    app.install_location = product.install_location;
    app.uninstall_string = Some(format!("msiexec.exe /x {code}"));
    app.quiet_uninstall_string = Some(format!("msiexec.exe /x {code} /qn /norestart"));
    app.installer_type = InstallerType::Msi;
    app.architecture = Architecture::Neutral;
    app.is_system_component = product.is_system_component;
    Some(app)
}

fn normalize_product_code(code: &str) -> Option<String> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        Some(trimmed.to_ascii_uppercase())
    } else {
        Some(format!("{{{}}}", trimmed.to_ascii_uppercase()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::parse_install_date;
    use std::path::PathBuf;

    struct FakeProducts(Vec<MsiProduct>);

    impl MsiProductSource for FakeProducts {
        fn products(&self) -> Result<Vec<MsiProduct>, ProviderError> {
            Ok(self.0.clone())
        }
    }

    impl MsiProduct {
        fn demo() -> Self {
            Self {
                product_code: "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}".into(),
                name: Some("Demo MSI".into()),
                publisher: Some("Demo Corp".into()),
                version: Some("1.2.3".into()),
                install_location: Some(PathBuf::from(r"C:\Program Files\Demo")),
                install_date: parse_install_date("2024-01-31"),
                display_icon: Some(r"C:\Windows\Installer\Demo\demo.ico".into()),
                is_system_component: false,
            }
        }
    }

    #[test]
    fn maps_product_with_uninstall_strings() {
        let provider = MsiAppProvider::new(Arc::new(FakeProducts(vec![MsiProduct::demo()])));
        let apps = provider.discover().unwrap();
        assert_eq!(apps.len(), 1);
        let app = &apps[0];
        assert_eq!(app.id, "msi:{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}");
        assert_eq!(app.display_name, "Demo MSI");
        assert_eq!(
            app.provider_icon.as_deref(),
            Some(r"C:\Windows\Installer\Demo\demo.ico")
        );
        assert_eq!(app.publisher.as_deref(), Some("Demo Corp"));
        assert_eq!(app.version.as_deref(), Some("1.2.3"));
        assert!(app.display_icon.is_none());
        assert_eq!(app.installer_type, InstallerType::Msi);
        assert_eq!(
            app.uninstall_string.as_deref(),
            Some("msiexec.exe /x {AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}")
        );
        assert_eq!(
            app.quiet_uninstall_string.as_deref(),
            Some("msiexec.exe /x {AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE} /qn /norestart")
        );
    }

    #[test]
    fn wraps_unbraced_product_codes() {
        let mut product = MsiProduct::demo();
        product.product_code = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE".into();
        product.name = None;
        let provider = MsiAppProvider::new(Arc::new(FakeProducts(vec![product])));
        let app = &provider.discover().unwrap()[0];
        assert_eq!(app.id, "msi:{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}");
        assert_eq!(app.display_name, "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}");
    }

    #[test]
    fn skips_empty_product_codes() {
        let mut product = MsiProduct::demo();
        product.product_code = "  ".into();
        let provider = MsiAppProvider::new(Arc::new(FakeProducts(vec![product])));
        assert!(provider.discover().unwrap().is_empty());
    }
}
