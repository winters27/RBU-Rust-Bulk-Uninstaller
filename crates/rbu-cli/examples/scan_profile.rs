//! Measurement harness for discovery latency (release build).
//! Run modes:
//!   scan_profile                 cold per-provider + engine timings in child processes
//!   scan_profile --one <name>    one provider (cold process)
//!   scan_profile --engine <mode> old-default | after-gui | after-cli (cold process)
//!   scan_profile --stages        post-provider stages (cold process)
#![forbid(unsafe_code)]

use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use rbu_core::dedupe::dedupe;
use rbu_core::engine::{DiscoveryEngine, DiscoveryOptions, DiscoverySources};
use rbu_core::heuristics::InstallerHeuristics;
use rbu_core::ports::{AppProvider, FileSystem, RealFileSystem, RegistryReader, SignatureVerifier};
use rbu_core::providers::{
    AppxAppProvider, ChocolateyAppProvider, EaAppProvider, EpicAppProvider, GogAppProvider,
    MsiAppProvider, OrphanScanner, RegistryAppProvider, ScoopAppProvider, SteamAppProvider,
    UbisoftAppProvider, WindowsFeatureProvider, WindowsUpdateProvider, WingetAppProvider,
};
use rbu_core::signature::SignatureVerification;
use rbu_core::SystemPaths;
use rbu_win32::{
    Win32AppxPackages, Win32MsiProducts, Win32OptionalFeatures, Win32Registry,
    Win32SignatureVerifier, Win32WindowsUpdates,
};

const PROVIDERS: &[&str] = &[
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
    "windows-update",
];

struct Entry {
    name: &'static str,
    provider: Box<dyn AppProvider>,
}

fn build_providers(
    fs: &Arc<dyn FileSystem>,
    registry: &Arc<dyn RegistryReader>,
    paths: &SystemPaths,
) -> Vec<Entry> {
    vec![
        Entry {
            name: "registry",
            provider: Box::new(RegistryAppProvider::new(registry.clone())),
        },
        Entry {
            name: "msi",
            provider: Box::new(MsiAppProvider::new(Arc::new(Win32MsiProducts::new()))),
        },
        Entry {
            name: "appx",
            provider: Box::new(AppxAppProvider::new(Arc::new(Win32AppxPackages::new()))),
        },
        Entry {
            name: "winget",
            provider: Box::new(WingetAppProvider::new(
                fs.clone(),
                paths.winget_packages.clone(),
            )),
        },
        Entry {
            name: "scoop",
            provider: Box::new(ScoopAppProvider::new(fs.clone(), paths.scoop_root.clone())),
        },
        Entry {
            name: "chocolatey",
            provider: Box::new(ChocolateyAppProvider::new(
                fs.clone(),
                paths.chocolatey_lib.clone(),
            )),
        },
        Entry {
            name: "steam",
            provider: Box::new(SteamAppProvider::new(fs.clone(), paths.steam_root.clone())),
        },
        Entry {
            name: "epic",
            provider: Box::new(EpicAppProvider::new(
                fs.clone(),
                paths.epic_manifests.clone(),
            )),
        },
        Entry {
            name: "gog",
            provider: Box::new(GogAppProvider::new(registry.clone())),
        },
        Entry {
            name: "ea",
            provider: Box::new(EaAppProvider::new(registry.clone())),
        },
        Entry {
            name: "ubisoft",
            provider: Box::new(UbisoftAppProvider::new(registry.clone())),
        },
        Entry {
            name: "windows-feature",
            provider: Box::new(WindowsFeatureProvider::new(
                Arc::new(Win32OptionalFeatures::new()),
                paths.windows_dir.clone(),
            )),
        },
        Entry {
            name: "windows-update",
            provider: Box::new(WindowsUpdateProvider::new(
                Arc::new(Win32WindowsUpdates::new(registry.clone())),
                paths.windows_dir.clone(),
            )),
        },
    ]
}

fn engine_for(mode: &str) -> DiscoveryEngine {
    let registry = Arc::new(Win32Registry::new());
    let paths = SystemPaths::detect_with_registry(registry.as_ref());
    let fs: Arc<dyn FileSystem> = Arc::new(RealFileSystem);
    let registry: Arc<dyn RegistryReader> = registry;
    let options = match mode {
        "old-default" => DiscoveryOptions {
            verify_signatures: true,
            scan_orphans: true,
            include_windows_features: true,
            include_windows_updates: true,
        },
        "after-gui" | "after-cli" => DiscoveryOptions {
            verify_signatures: false,
            scan_orphans: true,
            include_windows_features: false,
            include_windows_updates: false,
        },
        other => panic!("unknown engine mode {other}"),
    };
    DiscoveryEngine::default_windows(
        DiscoverySources {
            fs,
            registry: registry.clone(),
            msi_products: Arc::new(Win32MsiProducts::new()),
            appx_packages: Arc::new(Win32AppxPackages::new()),
            optional_features: Arc::new(Win32OptionalFeatures::new()),
            windows_updates: Arc::new(Win32WindowsUpdates::new(registry)),
            signature_verifier: Arc::new(Win32SignatureVerifier::new()),
        },
        &paths,
        options,
    )
}

fn one(name: &str) {
    let registry = Arc::new(Win32Registry::new());
    let paths = SystemPaths::detect_with_registry(registry.as_ref());
    let fs: Arc<dyn FileSystem> = Arc::new(RealFileSystem);
    let registry: Arc<dyn RegistryReader> = registry;
    let entries = build_providers(&fs, &registry, &paths);
    let entry = entries
        .into_iter()
        .find(|entry| entry.name == name)
        .expect("known provider name");
    let start = Instant::now();
    let result = entry.provider.discover();
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    match result {
        Ok(apps) => println!("provider\t{}\t{:.1}\tcount={}", name, ms, apps.len()),
        Err(error) => println!("provider\t{}\t{:.1}\tERR={}", name, ms, error.message),
    }
}

fn stages() {
    let registry = Arc::new(Win32Registry::new());
    let paths = SystemPaths::detect_with_registry(registry.as_ref());
    let fs: Arc<dyn FileSystem> = Arc::new(RealFileSystem);
    let registry: Arc<dyn RegistryReader> = registry;
    let entries = build_providers(&fs, &registry, &paths);
    let mut all = Vec::new();
    for entry in entries {
        let result = entry.provider.discover();
        if let Ok(mut apps) = result {
            all.append(&mut apps);
        }
    }
    let start = Instant::now();
    let mut deduped = dedupe(all);
    println!(
        "stage\tdedupe\t{:.1}\tcount={}",
        start.elapsed().as_secs_f64() * 1000.0,
        deduped.len()
    );

    let heuristics = InstallerHeuristics::new(fs.clone());
    let start = Instant::now();
    heuristics.apply_all(&mut deduped);
    println!(
        "stage\theuristics\t{:.1}",
        start.elapsed().as_secs_f64() * 1000.0
    );

    let mut verified = deduped.clone();
    let verifier: Arc<dyn SignatureVerifier> = Arc::new(Win32SignatureVerifier::new());
    let signatures = SignatureVerification::new(fs.clone(), verifier);
    let start = Instant::now();
    signatures.apply(&mut verified);
    println!(
        "stage\tsignature_verification\t{:.1}",
        start.elapsed().as_secs_f64() * 1000.0
    );

    let orphan = OrphanScanner::new(fs.clone(), &paths);
    let start = Instant::now();
    let orphans = orphan.discover(&deduped);
    println!(
        "stage\torphan_after_heuristics\t{:.1}\tcount={}",
        start.elapsed().as_secs_f64() * 1000.0,
        orphans.as_ref().map_or(0, |v| v.len())
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--one") {
        one(&args[1]);
        return;
    }
    if args.first().map(String::as_str) == Some("--engine") {
        let mode = &args[1];
        let engine = engine_for(mode);
        let start = Instant::now();
        let report = engine.discover();
        println!(
            "engine\t{}\t{:.1}\tcount={}\tfailures={}",
            mode,
            start.elapsed().as_secs_f64() * 1000.0,
            report.apps.len(),
            report.failures.len()
        );
        return;
    }
    if args.first().map(String::as_str) == Some("--stages") {
        stages();
        return;
    }

    let exe = std::env::current_exe().expect("current exe");
    for name in PROVIDERS {
        let output = Command::new(&exe).arg("--one").arg(name).output().unwrap();
        print!("{}", String::from_utf8_lossy(&output.stdout));
    }
    for mode in ["old-default", "after-gui"] {
        let output = Command::new(&exe)
            .arg("--engine")
            .arg(mode)
            .output()
            .unwrap();
        print!("{}", String::from_utf8_lossy(&output.stdout));
    }
    let output = Command::new(&exe).arg("--stages").output().unwrap();
    print!("{}", String::from_utf8_lossy(&output.stdout));
}
