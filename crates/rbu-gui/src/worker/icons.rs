use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use egui::{Context, TextureHandle, TextureOptions};
use rbu_core::util::exe_path_from_command;
use rbu_core::{AppEntry, AppSource, StartupEntry};
use rbu_win32::{IconImage, Win32IconExtractor};

/// Up to 6.25 MiB at 80 x 80 RGBA, independent of the monitor's scale.
const ICON_RAM_CACHE_CAPACITY: usize = 256;

pub enum IconRequest {
    Load {
        app_id: String,
        /// Raw spec handed to the extractor; it may carry the `,index` suffix.
        spec: String,
        /// Shared cache key derived from `spec`.
        key: String,
    },
    Shutdown,
}

pub enum IconResult {
    Loaded {
        app_id: String,
        key: String,
        image: IconImage,
    },
    Failed {
        app_id: String,
        key: String,
        message: String,
    },
}

pub struct IconService {
    pub requests: Sender<IconRequest>,
    pub results: Receiver<IconResult>,
}

impl IconService {
    pub fn spawn(ctx: Context) -> Self {
        let (request_tx, request_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        thread::spawn(move || {
            let extractor = Win32IconExtractor::new();
            let mut cache = RamIconCache::new(ICON_RAM_CACHE_CAPACITY);
            while let Ok(request) = request_rx.recv() {
                let IconRequest::Load { app_id, spec, key } = request else {
                    break;
                };
                let result = cache.get_or_extract(&key, || {
                    extractor
                        .extract_display_icon(&spec)
                        .map_err(|error| error.to_string())
                });
                let sent = match result {
                    Ok(image) => result_tx.send(IconResult::Loaded { app_id, key, image }),
                    Err(message) => result_tx.send(IconResult::Failed {
                        app_id,
                        key,
                        message,
                    }),
                };
                if sent.is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self {
            requests: request_tx,
            results: result_rx,
        }
    }
}

/// LRU cache for decoded icons, keyed by normalized spec.
///
/// `order` is oldest-first, so the front is evicted when the cap is reached;
/// both operations are O(cache size), which is bounded by the cap.
struct RamIconCache {
    capacity: usize,
    entries: HashMap<String, IconImage>,
    order: VecDeque<String>,
}

impl RamIconCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get_or_extract(
        &mut self,
        key: &str,
        extract: impl FnOnce() -> Result<IconImage, String>,
    ) -> Result<IconImage, String> {
        if let Some(value) = self.entries.get(key).cloned() {
            self.touch(key);
            return Ok(value);
        }
        let value = extract()?;
        if self.entries.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        self.entries.insert(key.to_owned(), value.clone());
        self.order.push_back(key.to_owned());
        Ok(value)
    }

    fn touch(&mut self, key: &str) {
        if let Some(position) = self.order.iter().position(|candidate| candidate == key) {
            if let Some(entry) = self.order.remove(position) {
                self.order.push_back(entry);
            }
        }
    }
}

fn monochrome_tone(rgba: &[u8]) -> Option<bool> {
    let mut light = 0;
    let mut dark = 0;
    let mut visible = 0;
    for &[r, g, b, a] in rgba.as_chunks::<4>().0 {
        if a < 64 {
            continue;
        }
        visible += 1;
        if r.min(g).min(b) >= 205 {
            light += 1;
        }
        if r.max(g).max(b) <= 50 {
            dark += 1;
        }
    }
    if visible == 0 || visible * 4 == rgba.len() {
        return None;
    }
    if dark * 10 > visible * 9 {
        Some(true)
    } else if light * 10 > visible * 9 {
        Some(false)
    } else {
        None
    }
}

enum IconSlot {
    Ready(TextureHandle, Option<bool>),
    Failed,
}

struct Candidate {
    spec: String,
    key: String,
}

impl Candidate {
    fn new(spec: String) -> Self {
        Self {
            key: normalize_icon_spec(&spec),
            spec,
        }
    }
}

#[derive(Default)]
pub struct IconCache {
    slots: HashMap<String, IconSlot>,
    app_specs: HashMap<String, Vec<Candidate>>,
    pending: HashSet<String>,
}

impl IconCache {
    pub fn clear(&mut self) {
        self.slots.clear();
        self.app_specs.clear();
        self.pending.clear();
    }

    fn current(&self, app_id: &str) -> Option<&Candidate> {
        self.app_specs
            .get(app_id)?
            .iter()
            .find(|source| !matches!(self.slots.get(&source.key), Some(IconSlot::Failed)))
    }

    pub fn texture(&self, app_id: &str) -> Option<&TextureHandle> {
        match self.slots.get(&self.current(app_id)?.key) {
            Some(IconSlot::Ready(texture, _)) => Some(texture),
            _ => None,
        }
    }

    pub fn needs_backdrop(&self, id: &str, dark: bool) -> bool {
        matches!(self.current(id).and_then(|source| self.slots.get(&source.key)),
            Some(IconSlot::Ready(_, Some(is_dark))) if dark == *is_dark)
    }

    pub fn fallback_hint(&self, app_id: &str) -> Option<&'static str> {
        match self.current(app_id)?.spec.as_str() {
            CHOCO_ICON => Some("Chocolatey icon. No app icon was available."),
            _ => None,
        }
    }

    pub fn is_known(&self, app_id: &str) -> bool {
        self.app_specs.contains_key(app_id)
            && self.current(app_id).is_none_or(|source| {
                self.slots.contains_key(&source.key) || self.pending.contains(&source.key)
            })
    }

    pub fn request(&mut self, app: &AppEntry, requests: &Sender<IconRequest>) {
        self.queue(&app.id, || icon_candidates(app), requests);
    }

    pub fn request_spec(&mut self, id: &str, spec: Option<String>, requests: &Sender<IconRequest>) {
        self.queue(
            id,
            || spec.into_iter().map(Candidate::new).collect(),
            requests,
        );
    }

    fn queue(
        &mut self,
        id: &str,
        sources: impl FnOnce() -> Vec<Candidate>,
        requests: &Sender<IconRequest>,
    ) {
        self.app_specs.entry(id.to_owned()).or_insert_with(sources);
        let Some(source) = self.current(id) else {
            return;
        };
        if self.slots.contains_key(&source.key) || self.pending.contains(&source.key) {
            return;
        }
        let key = source.key.clone();
        if requests
            .send(IconRequest::Load {
                app_id: id.to_owned(),
                spec: source.spec.clone(),
                key: key.clone(),
            })
            .is_ok()
        {
            self.pending.insert(key);
        }
    }

    pub fn handle_result(&mut self, ctx: &Context, result: IconResult) {
        match result {
            IconResult::Loaded { key, image, .. } => {
                if !self.pending.remove(&key) {
                    return;
                }
                if matches!(self.slots.get(&key), Some(IconSlot::Ready(..))) {
                    return;
                }
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [image.width as usize, image.height as usize],
                    &image.rgba,
                );
                let texture = ctx.load_texture(
                    format!("app-icon:{key}"),
                    color,
                    TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)),
                );
                self.slots
                    .insert(key, IconSlot::Ready(texture, monochrome_tone(&image.rgba)));
            }
            IconResult::Failed { key, .. } => {
                if !self.pending.remove(&key) {
                    return;
                }
                self.slots.entry(key).or_insert(IconSlot::Failed);
            }
        }
    }

    /// Re-point the cache at the live rows after a rescan or a startup reload.
    ///
    /// Both tables share one cache, so the live set is the app list plus the
    /// startup listing. Textures whose spec is still referenced are kept —
    /// identity included — so neither icon column flashes; specs no longer named
    /// by a live row are dropped.
    pub fn retain_live(&mut self, apps: &[AppEntry], startup: &[StartupEntry]) {
        self.app_specs.clear();
        for app in apps {
            self.app_specs.insert(app.id.clone(), icon_candidates(app));
        }
        for entry in startup {
            let candidates = startup_icon_spec(entry)
                .into_iter()
                .map(Candidate::new)
                .collect();
            self.app_specs.insert(entry.id.clone(), candidates);
        }
        let live_keys: HashSet<_> = self
            .app_specs
            .values()
            .flatten()
            .map(|source| &source.key)
            .collect();
        self.slots
            .retain(|key, slot| live_keys.contains(key) && matches!(slot, IconSlot::Ready(..)));
        self.pending.retain(|key| live_keys.contains(key));
    }
}

/// Normalize an icon spec into a key shared by every app naming the same icon.
///
/// Windows paths are case-insensitive, quoting and `/` separators are
/// presentation noise, and a missing index means zero. The `,index` suffix is
/// preserved because it selects a different image out of the same file.
pub fn normalize_icon_spec(raw: &str) -> String {
    let (path, index) = rbu_win32::icon::split_icon_spec(raw);
    format!("{}#{index}", path.replace('/', "\\").to_ascii_lowercase())
}

const CHOCO_ICON: &str = r"%ProgramData%\chocolatey\bin\choco.exe";

/// First source the worker will try, before failures advance to the next candidate.
pub fn icon_spec_for(app: &AppEntry) -> Option<String> {
    icon_candidates(app)
        .into_iter()
        .next()
        .map(|source| source.spec)
}

fn icon_candidates(app: &AppEntry) -> Vec<Candidate> {
    let mut sources = Vec::new();
    let mut add = |spec: String| {
        let source = Candidate::new(spec);
        if !sources
            .iter()
            .any(|other: &Candidate| other.key == source.key)
        {
            sources.push(source);
        }
    };
    for icon in [app.display_icon.as_deref(), app.provider_icon.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|icon| !icon.is_empty())
    {
        add(icon.to_owned());
        if app.source == AppSource::AppX && app.display_name.eq_ignore_ascii_case("Microsoft Edge")
        {
            if let Some(dir) = std::path::Path::new(icon)
                .parent()
                .filter(|p| p.is_absolute())
            {
                add(dir.join("msedge.exe").display().to_string());
            }
        }
    }
    if let Some(root) = app
        .install_location
        .as_deref()
        .filter(|_| app.source != AppSource::AppX)
    {
        let folder = root.file_name().and_then(|name| name.to_str());
        for name in [folder, Some(app.display_name.trim())]
            .into_iter()
            .flatten()
        {
            if !name.is_empty() && !name.contains(['\\', '/', ':', '\0', '"']) {
                let exe = format!("{name}.exe");
                add(root.join(&exe).display().to_string());
                if app.source == AppSource::Chocolatey {
                    add(root.join("tools").join(&exe).display().to_string());
                }
            }
        }
    }
    for raw in [
        app.uninstall_string.as_deref(),
        app.quiet_uninstall_string.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let Some(path) = exe_path_from_command(raw) else {
            continue;
        };
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if !matches!(
            name.as_str(),
            "msiexec.exe"
                | "cmd.exe"
                | "rundll32.exe"
                | "powershell.exe"
                | "pwsh.exe"
                | "winget.exe"
                | "explorer.exe"
        ) {
            add(path.display().to_string());
        }
    }
    if app.source == AppSource::Chocolatey {
        add(CHOCO_ICON.to_owned());
    }
    sources
}

/// The executable a startup command launches, as an extractable icon spec.
///
/// A Startup-folder shortcut or a task action that names no `.exe` yields `None`,
/// so the table falls back to the linked app's icon and then to the monogram.
pub fn startup_icon_spec(entry: &StartupEntry) -> Option<String> {
    if let Some(path) = &entry.launch_path {
        // Scripts normally have no embedded artwork. Use the owning app icon.
        return path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("ico"))
            .then(|| path.display().to_string());
    }
    if entry.missing_target.is_some() {
        return None;
    }
    exe_path_from_command(&entry.command)
        .filter(|path| path.is_absolute())
        .map(|path| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry_app(uninstall: Option<&str>) -> AppEntry {
        let mut app = AppEntry::new("reg:x", "App", AppSource::Registry);
        app.uninstall_string = uninstall.map(str::to_owned);
        app
    }

    fn icon_app(id: &str, icon: &str) -> AppEntry {
        let mut app = AppEntry::new(id, id, AppSource::Registry);
        app.display_icon = Some(icon.to_owned());
        app
    }

    fn image(seed: u8) -> IconImage {
        IconImage {
            width: 1,
            height: 1,
            rgba: vec![seed, 0, 0, 255],
        }
    }

    #[test]
    fn normalizes_specs_that_name_the_same_icon() {
        assert_eq!(
            normalize_icon_spec(r#""C:/Apps/App.exe",0"#),
            normalize_icon_spec("C:/apps/APP.EXE")
        );
        let base = normalize_icon_spec("C:/Apps/App.exe");
        let indexed = normalize_icon_spec("C:/Apps/App.exe,2");
        assert!(indexed.starts_with(base.trim_end_matches("#0")));
        assert!(indexed.ends_with("#2"));
        assert_ne!(
            normalize_icon_spec("C:/Apps/App.exe,0"),
            normalize_icon_spec("C:/Apps/App.exe,2")
        );
    }

    #[test]
    fn ram_cache_evicts_the_least_recently_used_entry() {
        let mut cache = RamIconCache::new(2);
        cache
            .get_or_extract("a", || Ok(image(1)))
            .expect("insert a");
        cache
            .get_or_extract("b", || Ok(image(2)))
            .expect("insert b");
        // A hit refreshes "a", so "b" is now the oldest.
        cache
            .get_or_extract("a", || unreachable!("cached icons are not re-extracted"))
            .expect("hit a");
        cache
            .get_or_extract("c", || Ok(image(3)))
            .expect("insert c");

        assert!(cache.entries.contains_key("a"));
        assert!(!cache.entries.contains_key("b"), "b should be evicted");
        assert!(cache.entries.contains_key("c"));
        assert_eq!(cache.entries["a"].rgba[0], 1);
    }

    #[test]
    fn apps_sharing_a_spec_share_one_texture() {
        let ctx = Context::default();
        let (requests, _rx) = mpsc::channel();
        let mut cache = IconCache::default();
        let first = icon_app("one", "C:/Apps/shared.exe");
        let second = icon_app("two", "c:/apps/SHARED.EXE");
        cache.request(&first, &requests);
        cache.request(&second, &requests);

        cache.handle_result(
            &ctx,
            IconResult::Loaded {
                app_id: "one".to_owned(),
                key: normalize_icon_spec("C:/Apps/shared.exe"),
                image: image(7),
            },
        );

        let one = cache.texture("one").expect("first app texture");
        let two = cache.texture("two").expect("second app texture");
        assert_eq!(one.id(), two.id(), "shared specs must share one upload");
    }

    #[test]
    fn rescan_keeps_live_textures_and_drops_stale_ones() {
        let ctx = Context::default();
        let (requests, _rx) = mpsc::channel();
        let mut cache = IconCache::default();
        let kept = icon_app("kept", "C:/Apps/kept.exe");
        let removed = icon_app("removed", "C:/Apps/removed.exe");
        cache.request(&kept, &requests);
        cache.request(&removed, &requests);
        cache.handle_result(
            &ctx,
            IconResult::Loaded {
                app_id: "kept".to_owned(),
                key: normalize_icon_spec("C:/Apps/kept.exe"),
                image: image(1),
            },
        );
        cache.handle_result(
            &ctx,
            IconResult::Loaded {
                app_id: "removed".to_owned(),
                key: normalize_icon_spec("C:/Apps/removed.exe"),
                image: image(2),
            },
        );
        let before = cache.texture("kept").expect("kept texture").id();

        cache.retain_live(std::slice::from_ref(&kept), &[]);

        assert_eq!(
            cache.texture("kept").expect("retained texture").id(),
            before,
            "a live texture must not be re-uploaded"
        );
        assert!(cache.texture("removed").is_none());
    }

    #[test]
    fn rescan_with_changed_spec_requests_the_new_icon() {
        let (requests, rx) = mpsc::channel();
        let mut cache = IconCache::default();
        let old = icon_app("one", "C:/Apps/old.exe");
        cache.request(&old, &requests);
        let _ = rx.try_recv().expect("first request");

        let new = icon_app("one", "C:/Apps/new.exe");
        cache.retain_live(std::slice::from_ref(&new), &[]);
        assert!(!cache.is_known("one"));

        cache.request(&new, &requests);
        assert!(cache.is_known("one"));
        let IconRequest::Load { key, .. } = rx.try_recv().expect("new request") else {
            panic!("expected a load request");
        };
        assert_eq!(key, normalize_icon_spec("C:/Apps/new.exe"));
    }

    #[test]
    fn only_transparent_low_contrast_glyphs_need_a_backdrop() {
        assert_eq!(
            monochrome_tone(&[255, 255, 255, 255, 0, 0, 0, 0]),
            Some(false)
        );
        assert_eq!(monochrome_tone(&[0, 0, 0, 255, 0, 0, 0, 0]), Some(true));
        assert_eq!(monochrome_tone(&[0, 100, 230, 255, 0, 0, 0, 0]), None);
        assert_eq!(monochrome_tone(&[0, 0, 0, 255]), None);
    }

    #[test]
    fn prefers_display_icon() {
        let mut app = registry_app(Some(r"C:\App\unins.exe"));
        app.display_icon = Some(r#""C:\App\app.exe",0"#.into());
        assert_eq!(
            icon_spec_for(&app).as_deref(),
            Some(r#""C:\App\app.exe",0"#)
        );
    }

    #[test]
    fn falls_back_to_quoted_uninstaller() {
        let app = registry_app(Some(r#""C:\Program Files\App\unins.exe" /S"#));
        assert_eq!(
            icon_spec_for(&app).as_deref(),
            Some(r"C:\Program Files\App\unins.exe")
        );
    }

    #[test]
    fn excludes_generic_launchers() {
        let app = registry_app(Some(r"C:\Windows\System32\msiexec.exe /x {X}"));
        assert_eq!(icon_spec_for(&app), None);
    }

    #[test]
    fn handles_unquoted_exe_with_arguments() {
        let app = registry_app(Some(r"C:\App\unins.exe /S"));
        assert_eq!(icon_spec_for(&app).as_deref(), Some(r"C:\App\unins.exe"));
    }

    #[test]
    fn retries_failed_icons_after_rescan() {
        let mut ram = RamIconCache::new(1);
        assert!(ram.get_or_extract("bad", || Err("missing".into())).is_err());
        assert_eq!(
            ram.get_or_extract("bad", || Ok(image(1))).unwrap(),
            image(1)
        );
        let app = icon_app("one", "C:/Apps/old.exe");
        let (tx, rx) = mpsc::channel();
        let mut cache = IconCache::default();
        cache.request(&app, &tx);
        let IconRequest::Load { app_id, key, .. } = rx.try_recv().unwrap() else {
            panic!()
        };
        cache.handle_result(
            &Context::default(),
            IconResult::Failed {
                app_id,
                key,
                message: "missing".into(),
            },
        );
        assert!(cache.is_known("one"));
        cache.retain_live(std::slice::from_ref(&app), &[]);
        assert!(!cache.is_known("one"));
        cache.request(&app, &tx);
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn failed_shared_source_advances_to_distinct_app_executables() {
        let mut a = icon_app("one", "C:/Apps/missing.ico");
        let mut b = icon_app("two", "C:/Apps/missing.ico");
        a.uninstall_string = Some(r"C:\Apps\first.exe -remove".into());
        b.quiet_uninstall_string = Some(r"C:\Apps\second.exe -quiet".into());
        let (tx, rx) = mpsc::channel();
        let mut cache = IconCache::default();
        cache.request(&a, &tx);
        cache.request(&b, &tx);
        let IconRequest::Load { app_id, key, .. } = rx.try_recv().unwrap() else {
            panic!()
        };
        assert!(rx.try_recv().is_err());
        cache.handle_result(
            &Context::default(),
            IconResult::Failed {
                app_id,
                key,
                message: "missing".into(),
            },
        );
        for (app, expected) in [(&a, r"C:\Apps\first.exe"), (&b, r"C:\Apps\second.exe")] {
            assert!(!cache.is_known(&app.id));
            cache.request(app, &tx);
            let IconRequest::Load { spec, .. } = rx.try_recv().unwrap() else {
                panic!()
            };
            assert_eq!(spec, expected);
        }
    }

    #[test]
    fn provider_logo_follows_display_icon_and_precedes_guesses() {
        let mut app = icon_app("one", r"C:\Apps\demo.exe,2");
        app.provider_icon = Some(r"C:\Windows\Installer\Demo\icon.ico".into());
        app.install_location = Some(r"C:\Apps\Demo".into());
        let sources = icon_candidates(&app);
        assert_eq!(sources[0].spec, r"C:\Apps\demo.exe,2");
        assert_eq!(sources[1].spec, r"C:\Windows\Installer\Demo\icon.ico");
        assert_eq!(sources[2].spec, r"C:\Apps\Demo\Demo.exe");
    }

    #[test]
    fn named_software_is_preferred_to_its_package_manager() {
        let mut app = AppEntry::new("one", "Wget", AppSource::Chocolatey);
        app.install_location = Some(r"C:\Chocolatey\lib\wget".into());
        let sources = icon_candidates(&app);
        assert_eq!(sources[1].spec, r"C:\Chocolatey\lib\wget\tools\wget.exe");
        assert_eq!(sources.last().unwrap().spec, CHOCO_ICON);
        app.display_name = r"..\foreign".into();
        assert!(icon_candidates(&app)
            .iter()
            .all(|s| !s.spec.contains("foreign")));
    }

    #[test]
    fn shared_installer_icon_does_not_mask_an_app_icon() {
        let mut named = AppEntry::new("one", "Demo", AppSource::Msi);
        named.display_icon = Some(r"C:\Apps\demo.ico".into());
        assert!(icon_candidates(&AppEntry::new("msi", "Other", AppSource::Msi)).is_empty());
        let default = AppEntry::new("two", "Other", AppSource::Chocolatey);
        let (tx, _rx) = mpsc::channel();
        let mut cache = IconCache::default();
        cache.request(&default, &tx);
        cache.handle_result(
            &Context::default(),
            IconResult::Loaded {
                app_id: default.id.clone(),
                key: normalize_icon_spec(CHOCO_ICON),
                image: image(1),
            },
        );
        cache.retain_live(&[named, default], &[]);
        assert!(cache.texture("two").is_some());
        assert!(cache.fallback_hint("two").unwrap().contains("Chocolatey"));
        assert!(cache.fallback_hint("one").is_none());
        assert!(!cache.is_known("one"));
        assert!(cache.texture("one").is_none());
    }
}
