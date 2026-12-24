//! Read-only storage accounting for one inventory generation. This module
//! never supplies paths to uninstall, force removal or leftover cleanup.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rbu_core::util::{
    exe_path_from_command, is_specific_install_root, normalize_path_key, path_is_within,
};
use rbu_core::{model::DiskUsage, paths::SystemPaths, AppEntry, AppSource};
use rbu_win32::storage::{
    file_usage, listed_file_usage, ordinary_child_dir, safe_local_dir, FileUsage,
};

const MAX_ENTRIES: usize = 200_000;
const MAX_DEPTH: usize = 40;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Program,
    Data,
    Cache,
}

impl Kind {
    fn child(self, name: &std::ffi::OsStr) -> Self {
        match name.to_string_lossy().to_ascii_lowercase().as_str() {
            "cache"
            | "caches"
            | "code cache"
            | "gpucache"
            | "shadercache"
            | "cache_storage"
            | "cachestorage"
            | "dawncache"
            | "dawngraphitecache"
            | "dawnwebgpucache"
            | "grshadercache"
            | "graphitedawncache"
            | "gpupersistentcache"
            | "scriptcache"
            | "component_crx_cache"
            | "extensions_crx_cache"
            | "discord_asset_cache"
            | "http cache"
            | "webcache"
            | "cache2" => Self::Cache,
            // Store apps can keep redirected profiles in LocalCache.
            // Treat these and explicit data folders as data even inside a cache.
            "localcache" | "crashpad" => Self::Data,
            "user data" | "userdata" | "profiles" | "settings" | "saves" | "saved games"
            | "local storage" | "indexeddb" | "localstate" | "roamingstate" | "databases" => {
                Self::Data
            }
            _ => self,
        }
    }
}

#[derive(Default)]
struct Counter {
    usage: DiskUsage,
    // Only multiply-linked files need an identity table. Ordinary files
    // are streamed, without keeping paths or a per-file inventory.
    linked: HashMap<(u64, u128), (FileUsage, u32, Kind, bool)>,
}

impl Counter {
    fn add(&mut self, file: FileUsage, kind: Kind, shared_root: bool) {
        if file.links == 1 {
            self.count(file, kind, shared_root);
            return;
        }
        let entry = self
            .linked
            .entry(file.id)
            .or_insert((file, 0, kind, shared_root));
        entry.1 += 1;
        entry.3 |= shared_root;
        if entry.0.links != file.links || entry.0.allocated != file.allocated {
            self.usage.partial = true;
            entry.3 = true;
        }
        // Treat mixed-use links as data before treating them as cache.
        if kind == Kind::Data || (kind == Kind::Program && entry.2 == Kind::Cache) {
            entry.2 = kind;
        }
    }

    fn count(&mut self, file: FileUsage, kind: Kind, shared: bool) {
        self.usage.files += 1;
        self.usage.logical += file.logical;
        if shared {
            self.usage.shared += file.allocated;
        } else {
            match kind {
                Kind::Program => self.usage.program += file.allocated,
                Kind::Cache => self.usage.cache += file.allocated,
                Kind::Data => self.usage.data += file.allocated,
            }
        }
    }

    fn finish(mut self) -> DiskUsage {
        for (file, seen, kind, shared) in std::mem::take(&mut self.linked).into_values() {
            self.count(file, kind, shared || seen != file.links);
        }
        self.usage
    }
}

fn allowed_root(path: &Path, paths: &SystemPaths) -> bool {
    let key = normalize_path_key(path);
    if !is_specific_install_root(&key) || !path.is_absolute() {
        return false;
    }
    if paths
        .windows_dir
        .as_ref()
        .is_some_and(|p| path_is_within(&key, &normalize_path_key(p)))
    {
        return false;
    }
    let low = paths
        .user_profile
        .as_ref()
        .map(|p| p.join("AppData").join("LocalLow"));
    let programs = paths.local_appdata.as_ref().map(|p| p.join("Programs"));
    for protected in [
        &paths.program_files,
        &paths.program_files_x86,
        &paths.common_program_files,
        &paths.common_program_files_x86,
        &paths.local_appdata,
        &paths.appdata,
        &paths.program_data,
        &paths.user_profile,
        &paths.public_root,
        &paths.desktop_user,
        &paths.documents,
        &low,
        &programs,
    ]
    .into_iter()
    .flatten()
    {
        if path_is_within(&normalize_path_key(protected), &key) {
            return false;
        }
    }
    !matches!(
        key.rsplit('\\').next(),
        Some(
            "windowsapps"
                | "packages"
                | "programs"
                | "microsoft"
                | "steamapps"
                | "common"
                | "downloads"
                | "documents"
                | "desktop"
                | "temp"
                | "roaming"
                | "local"
                | "locallow"
        )
    )
}

fn app_stem(app: &AppEntry) -> String {
    let name = app.display_name.trim();
    let stem = app
        .version
        .as_deref()
        .filter(|v| !v.is_empty())
        .and_then(|v| name.strip_suffix(v))
        .filter(|s| s.ends_with(' '))
        .unwrap_or(name);
    stem.trim().to_ascii_lowercase()
}

fn main_folder(app: &AppEntry, paths: &SystemPaths) -> Option<PathBuf> {
    if let Some(root) = app.install_location.as_ref() {
        return allowed_root(root, paths).then(|| root.clone());
    }
    // Only infer a missing root from a matching product folder under a
    // known program container. Never measure an uninstaller's shared parent.
    let stem = app_stem(app);
    if stem.len() < 4 || stem.contains(['/', '\\', ':', '"']) || stem.starts_with('.') {
        return None;
    }
    let programs = paths.local_appdata.as_ref().map(|dir| dir.join("Programs"));
    for parent in [&paths.program_files, &paths.program_files_x86, &programs]
        .into_iter()
        .flatten()
    {
        let dir = parent.join(&stem);
        if !allowed_root(&dir, paths) {
            continue;
        }
        let known_exe = [&app.display_icon, &app.uninstall_string]
            .into_iter()
            .flatten()
            .filter_map(|cmd| exe_path_from_command(cmd))
            .any(|exe| {
                exe.parent()
                    .is_some_and(|p| normalize_path_key(p) == normalize_path_key(&dir))
            });
        if safe_local_dir(&dir)
            && (known_exe || file_usage(&dir.join(format!("{stem}.exe"))).is_ok())
        {
            return Some(dir);
        }
    }
    None
}

fn data_name_matches(stem: &str, leaf: &str) -> bool {
    if stem.len() < 4
        || matches!(
            stem,
            "microsoft"
                | "windows"
                | "common"
                | "programs"
                | "packages"
                | "temp"
                | "cache"
                | "user data"
                | "google"
                | "apple"
        )
    {
        return false;
    }
    if leaf == stem {
        return true;
    }
    // A reverse-domain folder is a hint, never a cleanup target. Reject
    // suffixes such as ".test" or "-backup" and ambiguous short names.
    let mut parts = leaf.split('.');
    stem.len() >= 6
        && matches!(
            parts.next(),
            Some("app" | "com" | "org" | "dev" | "io" | "net")
        )
        && matches!((parts.next(), parts.next()), (Some(vendor), Some(product))
            if (!vendor.is_empty() && product == stem) || (vendor == stem && product == "dev"))
        && parts.next().is_none()
}

// Only claim an identified browser profile, never the shared vendor folder.
fn browser_profile(stem: &str, publisher: Option<&str>) -> Option<&'static str> {
    let publisher = publisher?.trim().to_ascii_lowercase();
    let product = stem.split_once(" (").map_or(stem, |(name, _)| name);
    match (product, publisher.as_str()) {
        ("microsoft edge", "microsoft corporation") => Some(r"Microsoft\Edge\User Data"),
        ("google chrome", "google llc") => Some(r"Google\Chrome\User Data"),
        ("brave", "brave software inc") => Some(r"BraveSoftware\Brave-Browser\User Data"),
        ("mozilla firefox", "mozilla") => Some(r"Mozilla\Firefox"),
        ("zen browser", "zen oss team") => Some("zen"),
        _ => None,
    }
}

fn data_roots(paths: &SystemPaths, cancelled: &impl Fn() -> bool) -> Vec<(String, PathBuf)> {
    let low = paths
        .user_profile
        .as_ref()
        .map(|p| p.join("AppData").join("LocalLow"));
    let mut result = Vec::new();
    for dir in [
        &paths.local_appdata,
        &paths.appdata,
        &paths.program_data,
        &low,
    ]
    .into_iter()
    .flatten()
    {
        if cancelled() || !safe_local_dir(dir) {
            continue;
        }
        if let Ok(entries) = std::fs::read_dir(dir) {
            for item in entries.take(8192).flatten() {
                if cancelled() {
                    return result;
                }
                if item.file_type().is_ok_and(|t| t.is_dir()) {
                    result.push((
                        item.file_name().to_string_lossy().to_ascii_lowercase(),
                        item.path(),
                    ));
                }
            }
        }
    }
    result
}

struct Plan {
    id: String,
    roots: Vec<(PathBuf, Kind)>,
}
type Owners = HashMap<String, Option<usize>>;

fn plans(
    apps: &[AppEntry],
    paths: &SystemPaths,
    cancelled: &impl Fn() -> bool,
) -> (Vec<Plan>, Owners) {
    let data = data_roots(paths, cancelled);
    let mut plans = Vec::new();
    let mut owners = Owners::new();
    for app in apps.iter().filter(|a| !a.is_system_component) {
        if cancelled() {
            break;
        }
        let Some(root) = main_folder(app, paths) else {
            continue;
        };
        let mut roots = vec![(root, Kind::Program)];
        let stem = app_stem(app);
        if app.source == AppSource::AppX {
            let parts: Vec<_> = app.id.trim_start_matches("appx:").split('_').collect();
            if let (Some(local), [name, _, _, _, publisher]) =
                (&paths.local_appdata, parts.as_slice())
            {
                let folder = local.join("Packages").join(format!("{name}_{publisher}"));
                if !name.is_empty()
                    && !publisher.is_empty()
                    && !name.contains(['\\', '/', ':'])
                    && !publisher.contains(['\\', '/', ':'])
                    && safe_local_dir(&folder)
                {
                    roots.push((folder, Kind::Data));
                }
            }
        } else if !app.is_orphaned {
            if let Some(relative) = browser_profile(&stem, app.publisher.as_deref()) {
                for base in [&paths.local_appdata, &paths.appdata].into_iter().flatten() {
                    let folder = base.join(relative);
                    if allowed_root(&folder, paths) && safe_local_dir(&folder) {
                        roots.push((folder, Kind::Data));
                    }
                }
            }
            for (leaf, path) in &data {
                if data_name_matches(&stem, leaf) && allowed_root(path, paths) {
                    roots.push((path.clone(), Kind::Data));
                }
            }
        }
        let index = plans.len();
        let mut seen = HashSet::new();
        roots.retain(|(p, _)| {
            let key = normalize_path_key(p);
            if !seen.insert(key.clone()) {
                return false;
            }
            owners
                .entry(key)
                .and_modify(|owner| *owner = None)
                .or_insert(Some(index));
            true
        });
        plans.push(Plan {
            id: app.id.clone(),
            roots,
        });
    }
    (plans, owners)
}

fn measure(plan: &Plan, owners: &Owners, cancelled: &impl Fn() -> bool) -> Option<DiskUsage> {
    measure_with_budget(plan, owners, cancelled, MAX_ENTRIES)
}
fn measure_with_budget(
    plan: &Plan,
    owners: &Owners,
    cancelled: &impl Fn() -> bool,
    mut budget: usize,
) -> Option<DiskUsage> {
    let mut count = Counter::default();

    for (index, (root, role)) in plan.roots.iter().enumerate() {
        let shared = owners
            .get(&normalize_path_key(root))
            .is_some_and(Option::is_none);
        let mut stack = vec![(root.clone(), *role, 0)];
        while let Some((dir, kind, depth)) = stack.pop() {
            if cancelled() {
                return None;
            }
            let valid = if depth == 0 {
                safe_local_dir(&dir)
            } else {
                depth <= MAX_DEPTH && ordinary_child_dir(&dir)
            };
            let entries = if valid {
                std::fs::read_dir(&dir).ok()
            } else {
                None
            };
            let Some(entries) = entries else {
                if index == 0 && depth == 0 {
                    return None;
                }
                count.usage.partial = true;
                continue;
            };
            for entry in entries {
                if cancelled() {
                    return None;
                }
                if budget == 0 {
                    count.usage.partial = true;
                    return Some(count.finish());
                }
                budget -= 1;
                if budget.is_multiple_of(256) {
                    std::thread::yield_now();
                }
                let Ok(item) = entry else {
                    count.usage.partial = true;
                    continue;
                };
                match item.file_type() {
                    Ok(t) if t.is_dir() => {
                        let path = item.path();
                        // A nested installation is measured with its own owner.
                        if !owners.contains_key(&normalize_path_key(&path)) {
                            stack.push((path, kind.child(&item.file_name()), depth + 1));
                        }
                    }
                    Ok(t) if t.is_file() => match listed_file_usage(&item) {
                        Ok(info) => count.add(info, kind, shared),
                        Err(_) => count.usage.partial = true,
                    },
                    _ => count.usage.partial = true,
                }
            }
        }
    }
    Some(count.finish())
}

pub(super) fn scan(
    apps: &[AppEntry],
    cancelled: impl Fn() -> bool + Sync,
    mut deliver: impl FnMut(Vec<(String, DiskUsage)>),
) {
    let (plans, owners) = plans(apps, &SystemPaths::detect(), &cancelled);
    let mut batch = Vec::new();
    let mut last = Instant::now();
    let mut first = true;
    // Bound concurrency independently of the number of programs. Each app
    // owns its hard-link table, so no per-file synchronization is needed.
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .div_ceil(4)
        .min(4);
    let pending = std::sync::Mutex::new(plans.into_iter());
    std::thread::scope(|scope| {
        let (send, receive) = std::sync::mpsc::channel();
        let pending = &pending;
        let owners = &owners;
        let cancelled = &cancelled;
        for _ in 0..workers {
            let send = send.clone();
            scope.spawn(move || {
                while !cancelled() {
                    let Some(plan) = pending.lock().unwrap().next() else {
                        break;
                    };
                    if let Some(usage) = measure(&plan, owners, cancelled) {
                        if send.send((plan.id, usage)).is_err() {
                            break;
                        }
                    }
                }
            });
        }
        drop(send);
        while !cancelled() {
            let timeout = Duration::from_millis(150);
            let next = if batch.is_empty() {
                receive
                    .recv()
                    .map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected)
            } else {
                receive.recv_timeout(timeout.saturating_sub(last.elapsed()))
            };
            match next {
                Ok(entry) => batch.push(entry),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
            if first || batch.len() >= 24 || last.elapsed() >= timeout {
                first = false;
                deliver(std::mem::take(&mut batch));
                last = Instant::now();
            }
        }
    });
    if !batch.is_empty() && !cancelled() {
        deliver(batch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(id: u128, links: u32) -> FileUsage {
        FileUsage {
            id: (1, id),
            links,
            allocated: 4096,
            logical: 1024,
        }
    }

    #[test]
    fn hard_links_are_deduplicated_and_outside_links_are_never_private() {
        let mut c = Counter::default();
        c.add(file(1, 2), Kind::Cache, false);
        c.add(file(1, 2), Kind::Data, false);
        c.add(file(2, 3), Kind::Program, false);
        c.add(file(2, 3), Kind::Program, false);
        c.add(file(3, 1), Kind::Cache, false);
        c.add(file(4, 1), Kind::Program, true);
        let d = c.finish();
        assert_eq!(d.files, 4);
        assert_eq!(d.logical, 4096);
        assert_eq!(d.shared, 8192);
        assert_eq!(d.private(), 8192);
        assert_eq!(d.program, 0);
        assert_eq!(d.data, 4096);
        assert_eq!(d.cache, 4096);
    }

    #[test]
    fn matches_whole_product_names_and_recognized_bundle_ids_only() {
        assert!(data_name_matches("sampletool", "com.sampletool.dev"));
        assert!(data_name_matches("exampleapp", "app.vendor.exampleapp"));
        assert!(!data_name_matches(
            "exampleapp",
            "app.vendor.exampleapp.test"
        ));
        assert!(!data_name_matches("sampletool", "sampletool-native-test"));
        assert!(!data_name_matches("packages", "packages"));
    }

    #[test]
    fn browser_profiles_require_matching_identity_and_exclude_sibling_products() {
        let publisher = Some("Microsoft Corporation");
        assert_eq!(
            browser_profile("microsoft edge", publisher),
            Some(r"Microsoft\Edge\User Data")
        );
        assert_eq!(
            browser_profile("microsoft edge webview2 runtime", publisher),
            None
        );
        assert_eq!(browser_profile("microsoft edge", Some("Other")), None);
        assert_eq!(
            browser_profile("zen browser (x64 en-us)", Some("Zen OSS Team")),
            Some("zen")
        );
    }

    #[test]
    fn categories_follow_folders_and_protect_user_data() {
        let child = |k: Kind, s: &str| k.child(std::ffi::OsStr::new(s));
        assert_eq!(child(Kind::Program, "cAcHe"), Kind::Cache);
        assert_eq!(child(Kind::Program, "CacheViewer"), Kind::Program);
        assert_eq!(child(Kind::Program, "User Data"), Kind::Data);
        assert_eq!(child(Kind::Data, "Code Cache"), Kind::Cache);
        assert_eq!(child(Kind::Data, "extensions"), Kind::Data);
        assert_eq!(child(Kind::Data, "LocalCache"), Kind::Data);
        assert_eq!(child(Kind::Cache, "Saves"), Kind::Data);
        assert_eq!(child(Kind::Cache, "Local Storage"), Kind::Data);
    }

    #[test]
    fn windows_scan_separates_cache_data_nested_apps_and_external_links() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Editor");
        let nested = root.join("Child");
        let data = temp.path().join("Data");
        let cache = root.join("Cache");
        for dir in [&nested, &cache, &data] {
            std::fs::create_dir_all(dir).unwrap();
        }
        for dir in [&root, &cache, &data, &nested] {
            std::fs::write(dir.join("test.bin"), vec![7u8; 16384]).unwrap();
        }
        std::fs::hard_link(data.join("test.bin"), temp.path().join("external.bin")).unwrap();
        std::fs::hard_link(root.join("test.bin"), root.join("another.bin")).unwrap();
        std::fs::write(data.join("save.bin"), vec![0u8; 16384]).unwrap();
        let owners = HashMap::from([
            (normalize_path_key(&root), Some(0)),
            (normalize_path_key(&nested), Some(1)),
        ]);
        let plan = Plan {
            id: "editor".into(),
            roots: vec![(root.clone(), Kind::Program), (data, Kind::Data)],
        };
        assert!(measure(&plan, &owners, &|| true).is_none());
        let limited = measure_with_budget(&plan, &owners, &|| false, 1).unwrap();
        assert!(limited.partial);
        let mut app = AppEntry::new("example", "Example", AppSource::Registry);
        app.estimated_size_bytes = Some(1_000_000);
        app.disk_usage = Some(limited);
        assert_eq!(app.footprint_bytes(), Some(1_000_000));
        let d = measure(&plan, &owners, &|| false).unwrap();
        assert_eq!(d.files, 4);
        assert_eq!(d.logical, 4 * 16384);
        assert_eq!(
            d.program,
            file_usage(&root.join("test.bin")).unwrap().allocated
        );
        assert!(d.cache > 0 && d.data > 0 && d.shared > 0);
        assert!(!d.partial);
        let shared = HashMap::from([(normalize_path_key(&root), None)]);
        let d = measure(
            &Plan {
                id: "dup".into(),
                roots: vec![(root, Kind::Program)],
            },
            &shared,
            &|| false,
        )
        .unwrap();
        assert_eq!(d.private(), 0);
        assert!(d.shared > 0);
    }
}
