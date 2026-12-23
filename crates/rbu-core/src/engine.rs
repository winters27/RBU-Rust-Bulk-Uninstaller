use std::sync::Arc;

use rayon::prelude::*;

use crate::dedupe::dedupe;
use crate::heuristics::InstallerHeuristics;
use crate::model::{AppEntry, DiscoveryReport, ProviderFailure};
use crate::paths::SystemPaths;
use crate::ports::{
    AppProvider, AppxPackageSource, FileSystem, MsiProductSource, OptionalFeatureSource,
    RegistryReader, SignatureVerifier, WindowsUpdateSource,
};
use crate::providers::{
    AppxAppProvider, ChocolateyAppProvider, EaAppProvider, EpicAppProvider, GogAppProvider,
    MsiAppProvider, OrphanScanner, RegistryAppProvider, ScoopAppProvider, SteamAppProvider,
    UbisoftAppProvider, WindowsFeatureProvider, WindowsUpdateProvider, WingetAppProvider,
};
use crate::signature::SignatureVerification;

/// Controls optional discovery passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscoveryOptions {
    /// Verify uninstaller signatures after merging. Defaults to `true`.
    pub verify_signatures: bool,
    /// Run the orphan scanner after provider discovery. Defaults to `true`.
    pub scan_orphans: bool,
}

impl Default for DiscoveryOptions {
    fn default() -> Self {
        Self {
            verify_signatures: true,
            scan_orphans: true,
        }
    }
}

/// Platform adapters needed to assemble the standard Windows discovery engine.
pub struct DiscoverySources {
    /// File-system access shared by providers, orphan scanning, signature verification and heuristics.
    pub fs: Arc<dyn FileSystem>,
    /// Registry access used by registry-backed providers.
    pub registry: Arc<dyn RegistryReader>,
    /// Windows Installer product source supplied by the platform crate.
    pub msi_products: Arc<dyn MsiProductSource>,
    /// AppX/WinRT package source supplied by the platform crate.
    pub appx_packages: Arc<dyn AppxPackageSource>,
    /// Windows Optional Feature source supplied by the platform crate.
    pub optional_features: Arc<dyn OptionalFeatureSource>,
    /// Installed Windows update source supplied by the platform crate.
    pub windows_updates: Arc<dyn WindowsUpdateSource>,
    /// Authenticode verifier used by the signature-verification pass.
    pub signature_verifier: Arc<dyn SignatureVerifier>,
}

/// Runs providers in parallel, then the optional orphan pass, dedupe and
/// signature verification.
pub struct DiscoveryEngine {
    providers: Vec<Box<dyn AppProvider>>,
    orphan_scanner: Option<OrphanScanner>,
    signature_verification: Option<SignatureVerification>,
    heuristics: Option<InstallerHeuristics>,
    options: DiscoveryOptions,
}

impl DiscoveryEngine {
    pub fn new(
        providers: Vec<Box<dyn AppProvider>>,
        orphan_scanner: Option<OrphanScanner>,
        signature_verification: Option<SignatureVerification>,
        options: DiscoveryOptions,
    ) -> Self {
        Self {
            providers,
            orphan_scanner,
            signature_verification,
            heuristics: None,
            options,
        }
    }

    /// Build the standard Windows discovery engine shared by the CLI and GUI.
    /// Registers all 13 providers in canonical order and wires the orphan
    /// scanner, signature verification and installer heuristics.
    pub fn default_windows(
        sources: DiscoverySources,
        paths: &SystemPaths,
        options: DiscoveryOptions,
    ) -> Self {
        let providers: Vec<Box<dyn AppProvider>> = vec![
            Box::new(RegistryAppProvider::new(sources.registry.clone())),
            Box::new(MsiAppProvider::new(sources.msi_products)),
            Box::new(AppxAppProvider::new(sources.appx_packages)),
            Box::new(WingetAppProvider::new(
                sources.fs.clone(),
                paths.winget_packages.clone(),
            )),
            Box::new(ScoopAppProvider::new(
                sources.fs.clone(),
                paths.scoop_root.clone(),
            )),
            Box::new(ChocolateyAppProvider::new(
                sources.fs.clone(),
                paths.chocolatey_lib.clone(),
            )),
            Box::new(SteamAppProvider::new(
                sources.fs.clone(),
                paths.steam_root.clone(),
            )),
            Box::new(EpicAppProvider::new(
                sources.fs.clone(),
                paths.epic_manifests.clone(),
            )),
            Box::new(GogAppProvider::new(sources.registry.clone())),
            Box::new(EaAppProvider::new(sources.registry.clone())),
            Box::new(UbisoftAppProvider::new(sources.registry.clone())),
            Box::new(WindowsFeatureProvider::new(
                sources.optional_features,
                paths.windows_dir.clone(),
            )),
            Box::new(WindowsUpdateProvider::new(
                sources.windows_updates,
                paths.windows_dir.clone(),
            )),
        ];

        let orphan = OrphanScanner::new(sources.fs.clone(), paths).with_services(sources.registry);
        let signatures = SignatureVerification::new(sources.fs.clone(), sources.signature_verifier);
        let heuristics = InstallerHeuristics::new(sources.fs);
        Self::new(providers, Some(orphan), Some(signatures), options).with_heuristics(heuristics)
    }

    pub fn with_heuristics(mut self, heuristics: InstallerHeuristics) -> Self {
        self.heuristics = Some(heuristics);
        self
    }

    pub fn discover(&self) -> DiscoveryReport {
        let results: Vec<Result<Vec<AppEntry>, crate::error::ProviderError>> = self
            .providers
            .par_iter()
            .map(|provider| {
                let _span = tracing::info_span!("provider", name = provider.name()).entered();
                provider.discover()
            })
            .collect();

        let mut apps = Vec::new();
        let mut failures = Vec::new();
        for result in results {
            match result {
                Ok(mut discovered) => apps.append(&mut discovered),
                Err(error) => failures.push(ProviderFailure {
                    provider: error.provider.to_string(),
                    message: error.message,
                }),
            }
        }

        if self.options.scan_orphans {
            if let Some(scanner) = &self.orphan_scanner {
                let _span = tracing::info_span!("provider", name = "orphan").entered();
                match scanner.discover(&apps) {
                    Ok(mut orphans) => apps.append(&mut orphans),
                    Err(error) => failures.push(ProviderFailure {
                        provider: error.provider.to_string(),
                        message: error.message,
                    }),
                }
            }
        }

        let mut apps = {
            let _span = tracing::info_span!("dedupe").entered();
            dedupe(apps)
        };
        if let Some(heuristics) = &self.heuristics {
            let _span = tracing::info_span!("heuristics").entered();
            heuristics.apply_all(&mut apps);
        }
        if self.options.verify_signatures {
            if let Some(verification) = &self.signature_verification {
                let _span = tracing::info_span!("signature_verification").entered();
                verification.apply(&mut apps);
            }
        }

        apps.sort_by(|left, right| {
            crate::util::cmp_ignore_case(&left.display_name, &right.display_name)
                .then_with(|| left.id.cmp(&right.id))
        });

        DiscoveryReport { apps, failures }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::error::ProviderError;
    use crate::model::CertificateStatus;
    use crate::ports::{AppxPackageInfo, MsiProduct};
    use crate::test_support::{InMemoryFileSystem, MockRegistry};

    struct StubMsiProducts;

    impl MsiProductSource for StubMsiProducts {
        fn products(&self) -> Result<Vec<MsiProduct>, ProviderError> {
            Ok(Vec::new())
        }
    }

    struct StubAppxPackages;

    impl AppxPackageSource for StubAppxPackages {
        fn packages(&self) -> Result<Vec<AppxPackageInfo>, ProviderError> {
            Ok(Vec::new())
        }
    }

    struct StubOptionalFeatures;

    impl OptionalFeatureSource for StubOptionalFeatures {
        fn features(&self) -> Result<Vec<crate::ports::OptionalFeatureInfo>, ProviderError> {
            Ok(Vec::new())
        }
    }

    struct StubWindowsUpdates;

    impl WindowsUpdateSource for StubWindowsUpdates {
        fn updates(&self) -> Result<Vec<crate::ports::WindowsUpdateInfo>, ProviderError> {
            Ok(Vec::new())
        }
    }

    struct StubSignatureVerifier;

    impl SignatureVerifier for StubSignatureVerifier {
        fn verify(&self, _path: &Path) -> CertificateStatus {
            CertificateStatus::Unchecked
        }
    }

    #[test]
    fn default_windows_registers_all_providers_in_canonical_order() {
        let engine = DiscoveryEngine::default_windows(
            DiscoverySources {
                fs: Arc::new(InMemoryFileSystem::new()),
                registry: Arc::new(MockRegistry::new()),
                msi_products: Arc::new(StubMsiProducts),
                appx_packages: Arc::new(StubAppxPackages),
                optional_features: Arc::new(StubOptionalFeatures),
                windows_updates: Arc::new(StubWindowsUpdates),
                signature_verifier: Arc::new(StubSignatureVerifier),
            },
            &SystemPaths::default(),
            DiscoveryOptions::default(),
        );

        assert_eq!(
            engine
                .providers
                .iter()
                .map(|provider| provider.name())
                .collect::<Vec<_>>(),
            [
                "registry",
                "msi",
                "appx",
                "winget",
                "scoop",
                "chocolatey",
                "steam",
                "epic",
                "gog",
                "ea",
                "ubisoft",
                "windows-feature",
                "windows-update"
            ]
        );
    }
}
