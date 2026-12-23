use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;

use crate::error::ProviderError;
use crate::model::{AppEntry, AppSource, InstallerType};
use crate::paths::SystemPaths;
use crate::ports::{FileSystem, RegistryHive, RegistryKey, RegistryReader, RegistryView};
use crate::util::{
    exe_path_from_command, normalize_name_key, normalize_path_key, path_is_within, stable_id,
};

const GENERIC_DIRECTORIES: &[&str] = &[
    "chocolatey",
    "common files",
    "dotnet",
    "hyper-v",
    "installshield installation information",
    "internet explorer",
    "microsoft",
    "microsoft gameinput",
    "microsoft shared",
    "microsoft.net",
    "modifiablewindowsapps",
    "msbuild",
    "reference assemblies",
    "scoop",
    "steam",
    "steamlibrary",
    "temp",
    "uninstall information",
    "update",
    "winget",
    "windows mail",
    "windows media player",
    "windows nt",
    "windows photo viewer",
    "windows powershell",
    "windowsapps",
    "wsl",
    "xboxservice",
];

/// Deterministic cap on directory entries inspected per custom portable root.
const MAX_CUSTOM_ROOT_ENTRIES: usize = 2000;

pub(crate) fn service_folders(
    fs: &dyn FileSystem,
    registry: Option<&dyn RegistryReader>,
    roots: &[String],
) -> Result<HashSet<String>, crate::ports::RegistryError> {
    let Some(registry) = registry else {
        return Ok(HashSet::new());
    };
    let services = RegistryKey::new(
        RegistryHive::Hklm,
        RegistryView::Native64,
        r"SYSTEM\CurrentControlSet\Services",
    );
    Ok(registry
        .subkeys(&services)?
        .into_iter()
        .filter_map(|name| {
            let command = registry.string_value(&services.child(&name), "ImagePath")?;
            let exe = exe_path_from_command(&command).or_else(|| {
                let path = crate::util::expand_env_vars(command.trim());
                path.to_ascii_lowercase()
                    .ends_with(".sys")
                    .then(|| PathBuf::from(path))
            })?;
            let path = exe.to_str()?;
            let exe = Path::new(path.strip_prefix(r"\??\").unwrap_or(path));
            let directory = normalize_path_key(exe.parent()?);
            roots.iter().find_map(|root| {
                let tail = directory.strip_prefix(root)?.strip_prefix('\\')?;
                let child = tail.split('\\').next().filter(|part| !part.is_empty())?;
                (fs.may_exist(exe) && !fs.is_dir(exe)).then(|| format!("{root}\\{child}"))
            })
        })
        .collect())
}

/// Finds install directories that no provider claimed as installed software.
pub struct OrphanScanner {
    fs: Arc<dyn FileSystem>,
    roots: Vec<PathBuf>,
    /// Extra user-configured portable application folders (already validated).
    custom_roots: Vec<PathBuf>,
    services: Option<Arc<dyn RegistryReader>>,
}

impl OrphanScanner {
    pub fn new(fs: Arc<dyn FileSystem>, paths: &SystemPaths) -> Self {
        let default_roots: Vec<PathBuf> = [
            paths.program_files.clone(),
            paths.program_files_x86.clone(),
            paths
                .local_appdata
                .as_ref()
                .map(|root| root.join("Programs")),
        ]
        .into_iter()
        .flatten()
        .collect();
        Self {
            fs,
            roots: default_roots,
            custom_roots: Vec::new(),
            services: None,
        }
    }

    pub fn with_roots(fs: Arc<dyn FileSystem>, roots: Vec<PathBuf>) -> Self {
        Self {
            fs,
            roots,
            custom_roots: Vec::new(),
            services: None,
        }
    }

    /// Build a scanner that also scans user-configured portable folders.
    ///
    /// Invalid entries (missing, not a directory, or reparse points) and
    /// folders already among the default roots are ignored. Custom roots are
    /// scanned with a bounded entry count so a huge folder cannot block
    /// discovery.
    pub fn new_with_custom_dirs(
        fs: Arc<dyn FileSystem>,
        paths: &SystemPaths,
        custom_dirs: Vec<PathBuf>,
    ) -> Self {
        let mut scanner = Self::new(fs.clone(), paths);
        scanner.custom_roots = scanner.validated_custom_roots(&custom_dirs);
        scanner
    }

    /// Builder form of [`Self::new_with_custom_dirs`] for callers that already
    /// have a scanner (e.g. built with [`Self::with_roots`]).
    pub fn with_custom_dirs(mut self, custom_dirs: Vec<PathBuf>) -> Self {
        self.custom_roots = self.validated_custom_roots(&custom_dirs);
        self
    }

    fn validated_custom_roots(&self, custom_dirs: &[PathBuf]) -> Vec<PathBuf> {
        let default_keys: std::collections::HashSet<String> = self
            .roots
            .iter()
            .map(|root| normalize_path_key(root))
            .collect();
        let mut seen = default_keys;
        let mut validated = Vec::new();
        for dir in custom_dirs {
            let key = normalize_path_key(dir);
            if key.is_empty() || !seen.insert(key) {
                continue;
            }
            if !self.fs.is_dir(dir) || self.fs.is_reparse_point(dir) {
                tracing::warn!(path = %dir.display(), "ignoring invalid custom portable folder");
                continue;
            }
            validated.push(dir.clone());
        }
        validated
    }

    pub fn with_services(mut self, registry: Arc<dyn RegistryReader>) -> Self {
        self.services = Some(registry);
        self
    }

    /// Scan after the provider pass so claimed install locations can be excluded.
    pub fn discover(&self, known: &[AppEntry]) -> Result<Vec<AppEntry>, ProviderError> {
        let normalized_roots: Vec<String> = self
            .roots
            .iter()
            .map(|root| normalize_path_key(root))
            .collect();
        let mut claimed: Vec<String> = known
            .iter()
            .filter_map(|app| app.install_location.as_deref())
            .map(normalize_path_key)
            .collect();
        for app in known {
            self.claim_command_parent(
                &mut claimed,
                &normalized_roots,
                app.uninstall_string.as_deref(),
            );
            self.claim_command_parent(&mut claimed, &normalized_roots, app.display_icon.as_deref());
        }

        claimed.extend(
            service_folders(
                self.fs.as_ref(),
                self.services.as_deref(),
                &normalized_roots,
            )
            .map_err(|error| ProviderError::new("services", error))?,
        );
        let known_names = KnownNameIndex::new(known);
        let claimed_set: HashSet<String> = claimed.into_iter().collect();
        let mut claimed_sorted: Vec<String> = claimed_set.iter().cloned().collect();
        claimed_sorted.sort_unstable();

        let mut candidates: Vec<(PathBuf, String, String)> = self
            .roots
            .iter()
            .filter(|root| self.fs.is_dir(root))
            .flat_map(|root| self.read_candidate_entries(root, None))
            .collect();

        for root in &self.custom_roots {
            candidates.extend(self.read_candidate_entries(root, Some(MAX_CUSTOM_ROOT_ENTRIES)));
        }

        candidates.retain(|(path, name, candidate)| {
            if !self.fs.is_dir(path) || self.fs.is_reparse_point(path) {
                return false;
            }
            if name.starts_with('.') || is_generic_directory(name) {
                return false;
            }
            if matches_known_name(name, &known_names) {
                return false;
            }
            !is_claimed_path(candidate, &claimed_set, &claimed_sorted)
        });

        let orphans = candidates
            .into_par_iter()
            .filter_map(|(path, name, candidate)| {
                if !self.contains_executable(&path, 2) {
                    return None;
                }
                let mut app = AppEntry::new(
                    stable_id("orphan", &[&candidate]),
                    name,
                    AppSource::Orphaned,
                );
                app.install_location = Some(path);
                app.is_orphaned = true;
                app.installer_type = InstallerType::Unknown;
                Some(app)
            })
            .collect();

        Ok(orphans)
    }

    fn claim_command_parent(
        &self,
        claimed: &mut Vec<String>,
        normalized_roots: &[String],
        command: Option<&str>,
    ) {
        let Some(executable) = command.and_then(exe_path_from_command) else {
            return;
        };
        let Some(parent) = executable.parent() else {
            return;
        };
        let parent = normalize_path_key(parent);
        if parent.is_empty() {
            return;
        }
        let inside_root = normalized_roots
            .iter()
            .any(|root| parent != *root && path_is_within(&parent, root));
        if inside_root {
            claimed.push(parent);
        }
    }

    /// List immediate child directories of a root as candidate entries.
    ///
    /// `cap` bounds custom roots (default roots keep their historical unbounded
    /// behavior). Entries that are reparse points are skipped so a junction or
    /// symlink cannot escape the root or form a traversal loop.
    fn read_candidate_entries(
        &self,
        root: &Path,
        cap: Option<usize>,
    ) -> Vec<(PathBuf, String, String)> {
        let entries = match self.fs.read_dir_meta(root) {
            Ok(entries) => entries,
            Err(error) => {
                tracing::warn!(path = %root.display(), error = %error, "failed to scan orphan root");
                return Vec::new();
            }
        };
        let mut candidates = Vec::new();
        let mut scanned = 0usize;
        for entry in entries {
            if !entry.is_dir || entry.is_reparse_point {
                continue;
            }
            if let Some(cap) = cap {
                if scanned >= cap {
                    tracing::warn!(
                        path = %root.display(),
                        cap,
                        "custom portable root entry cap reached; truncating scan"
                    );
                    break;
                }
                scanned += 1;
            }
            let key = normalize_path_key(&entry.path);
            let name = entry
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string);
            let Some(name) = name else {
                continue;
            };
            candidates.push((entry.path, name, key));
        }
        candidates
    }

    fn contains_executable(&self, directory: &Path, depth: u8) -> bool {
        if depth == 0 || self.fs.is_reparse_point(directory) {
            return false;
        }
        let Ok(entries) = self.fs.read_dir_meta(directory) else {
            return false;
        };
        if entries.iter().any(|entry| {
            entry.is_file
                && !entry.is_reparse_point
                && entry
                    .path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
        }) {
            return true;
        }
        entries
            .iter()
            .filter(|entry| entry.is_dir && !entry.is_reparse_point)
            .any(|entry| self.contains_executable(&entry.path, depth - 1))
    }
}

fn is_generic_directory(name: &str) -> bool {
    let normalized = name.trim().to_lowercase();
    normalized.starts_with("windows defender") || GENERIC_DIRECTORIES.contains(&normalized.as_str())
}

fn compact_name(name: &str) -> String {
    name.chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn name_tokens(name: &str) -> Vec<String> {
    name.split(|character: char| !character.is_alphanumeric())
        .filter(|token| token.len() >= 2)
        .map(|token| token.to_ascii_lowercase())
        .collect()
}

fn is_generic_name_token(token: &str) -> bool {
    matches!(
        token,
        "microsoft" | "windows" | "common" | "visual" | "program" | "software" | "app" | "apps"
    )
}

/// Known-name match keys built once per scan. Exact and prefix checks use
/// sorted key lists and a first-token set, so each candidate costs
/// O(log n) instead of scanning every installed app.
#[derive(Default)]
struct KnownNameIndex {
    first_tokens: HashSet<String>,
    compact_sorted: Vec<String>,
    normalized_sorted: Vec<String>,
}

impl KnownNameIndex {
    fn new(known: &[AppEntry]) -> Self {
        let mut index = Self::default();
        for app in known {
            let compact = compact_name(&app.display_name);
            if compact.is_empty() {
                continue;
            }
            let normalized = normalize_name_key(&app.display_name);
            let mut tokens = name_tokens(&normalized);
            if tokens.len() >= 2 {
                index.first_tokens.insert(tokens.swap_remove(0));
            }
            index.compact_sorted.push(compact);
            index.normalized_sorted.push(normalized);
        }
        index.compact_sorted.sort_unstable();
        index.normalized_sorted.sort_unstable();
        index.compact_sorted.dedup();
        index.normalized_sorted.dedup();
        index
    }
}

fn prefix_exists(sorted: &[String], prefix: &str) -> bool {
    let position = sorted.partition_point(|known| known.as_str() < prefix);
    sorted
        .get(position)
        .is_some_and(|known| known.starts_with(prefix))
}

fn exact_exists(sorted: &[String], needle: &str) -> bool {
    sorted
        .binary_search_by(|known| known.as_str().cmp(needle))
        .is_ok()
}

fn matches_known_name(name: &str, known_names: &KnownNameIndex) -> bool {
    let candidate = compact_name(name);
    if candidate.is_empty() {
        return false;
    }
    let normalized = normalize_name_key(name);
    let candidate_tokens = name_tokens(name);
    let candidate_first = candidate_tokens.first().filter(|token| {
        candidate_tokens.len() >= 2 && token.len() >= 3 && !is_generic_name_token(token)
    });
    candidate_first.is_some_and(|token| known_names.first_tokens.contains(token))
        || (if candidate.len() >= 4 {
            prefix_exists(&known_names.compact_sorted, &candidate)
        } else {
            exact_exists(&known_names.compact_sorted, &candidate)
        })
        || exact_exists(&known_names.normalized_sorted, &normalized)
        || (normalized.len() >= 2 && {
            let mut prefix = String::with_capacity(normalized.len() + 1);
            prefix.push_str(&normalized);
            prefix.push(' ');
            prefix_exists(&known_names.normalized_sorted, &prefix)
        })
}

fn is_claimed_path(candidate: &str, claimed: &HashSet<String>, claimed_sorted: &[String]) -> bool {
    let mut current = candidate;
    loop {
        if claimed.contains(current) {
            return true;
        }
        let Some(separator) = current.rfind('\\') else {
            break;
        };
        if separator == 0 {
            break;
        }
        if separator == 2 && current.as_bytes().get(1) == Some(&b':') {
            if claimed.contains(&current[..3]) {
                return true;
            }
            break;
        }
        current = &current[..separator];
    }
    let mut position = claimed_sorted.partition_point(|path| path.as_str() < candidate);
    if claimed_sorted
        .get(position)
        .is_some_and(|path| path == candidate)
    {
        position += 1;
    }
    claimed_sorted.get(position).is_some_and(|path| {
        path.len() > candidate.len()
            && path.starts_with(candidate)
            && path.as_bytes()[candidate.len()] == b'\\'
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::RealFileSystem;
    use tempfile::TempDir;

    fn touch_exe(root: &Path, relative: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"fake exe").unwrap();
    }

    fn scanner(root: &Path) -> OrphanScanner {
        OrphanScanner::with_roots(Arc::new(RealFileSystem), vec![root.join("Program Files")])
    }

    #[test]
    fn registered_service_folder_is_not_an_orphan_but_its_neighbor_is() {
        use crate::test_support::{string_value, MockRegistry};
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("Program Files");
        touch_exe(&root, r"Example Privileged\bin\helper.exe");
        touch_exe(&root, r"Example Privileged Old\app.exe");
        let key = RegistryKey::new(
            RegistryHive::Hklm,
            RegistryView::Native64,
            r"SYSTEM\CurrentControlSet\Services\Example",
        );
        let command = format!(
            r#""{}\Example Privileged\bin\helper.exe" --service"#,
            root.display()
        );
        let missing = format!(r"{}\Example Privileged Old\gone.exe", root.display());
        let mut stale = key.clone();
        stale.path.push_str("Old");
        let registry = MockRegistry::new()
            .with_key(key, vec![string_value("ImagePath", &command)])
            .with_key(stale, vec![string_value("ImagePath", &missing)]);
        let apps = scanner(temp.path())
            .with_services(Arc::new(registry))
            .discover(&[])
            .unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].display_name, "Example Privileged Old");
    }

    #[test]
    fn reports_unclaimed_directories_with_executables() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        touch_exe(&root.join("Program Files"), r"Orphan\orphan.exe");
        std::fs::create_dir_all(root.join(r"Program Files\NoExe\data")).unwrap();

        let orphans = scanner(root).discover(&[]).unwrap();
        assert_eq!(orphans.len(), 1);
        assert_eq!(orphans[0].display_name, "Orphan");
        assert!(orphans[0].is_orphaned);
        assert_eq!(orphans[0].source, AppSource::Orphaned);
    }

    #[test]
    fn skips_claimed_paths_and_their_children() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        touch_exe(&root.join("Program Files"), r"Claimed\claimed.exe");
        touch_exe(&root.join("Program Files"), r"Claimed\sub\helper.exe");

        let mut known = AppEntry::new("reg:1", "Claimed", AppSource::Registry);
        known.install_location = Some(root.join(r"Program Files\Claimed"));
        let orphans = scanner(root).discover(&[known]).unwrap();
        assert!(orphans.is_empty());
    }

    #[test]
    fn skips_generic_directories() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        touch_exe(&root.join("Program Files"), r"Common Files\tool.exe");
        touch_exe(&root.join("Program Files"), r"Microsoft\thing.exe");
        touch_exe(
            &root.join("Program Files"),
            r"Windows Defender Advanced Threat Protection\MsMpEng.exe",
        );
        let orphans = scanner(root).discover(&[]).unwrap();
        assert!(orphans.is_empty());
    }

    #[test]
    fn skips_parent_of_uninstall_executable() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let install = root.join("Program Files").join("ViaUninstall");
        touch_exe(&root.join("Program Files"), r"ViaUninstall\uninstall.exe");

        let mut known = AppEntry::new("reg:2", "Different Name", AppSource::Registry);
        known.uninstall_string = Some(format!(
            "\"{}\" /S",
            install.join("uninstall.exe").display()
        ));

        let orphans = scanner(root).discover(&[known]).unwrap();
        assert!(orphans.is_empty());
    }

    #[test]
    fn skips_directories_matching_known_application_names() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        touch_exe(&root.join("Program Files"), r"Rayburst\rayburst.exe");
        touch_exe(&root.join("Program Files"), r"OBS Studio\obs64.exe");
        touch_exe(&root.join("Program Files"), r"Go\go.exe");
        touch_exe(&root.join("Program Files"), r"vlc-win64\vlc.exe");
        touch_exe(
            &root.join("Program Files"),
            r"Rust stable MSVC 1.93\rustc.exe",
        );

        let mut rayburst = AppEntry::new("reg:3", "Rayburst Renderer", AppSource::Registry);
        rayburst.install_location = None;
        let mut obs = AppEntry::new("reg:4", "obs-studio", AppSource::Registry);
        obs.install_location = None;
        let go = AppEntry::new(
            "msi:go",
            "Go Programming Language amd64 go1.27.0",
            AppSource::Msi,
        );
        let vlc = AppEntry::new("reg:5", "VLC media player", AppSource::Registry);
        let rust = AppEntry::new("msi:rust", "Rust 1.93 (MSVC 64-bit)", AppSource::Msi);

        let orphans = scanner(root)
            .discover(&[rayburst, obs, go, vlc, rust])
            .expect("scan orphans");
        assert!(orphans.is_empty());
    }

    #[test]
    fn only_scans_two_levels_for_executables() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        touch_exe(
            &root.join("Program Files"),
            r"Deep\level1\level2\buried.exe",
        );
        let orphans = scanner(root).discover(&[]).unwrap();
        assert!(orphans.is_empty());
    }

    fn paths(root: &Path) -> SystemPaths {
        SystemPaths {
            program_files: Some(root.join("Program Files")),
            program_files_x86: Some(root.join("Program Files (x86)")),
            local_appdata: Some(root.join(r"AppData\Local")),
            ..SystemPaths::default()
        }
    }

    fn custom_scanner(root: &Path, custom_dirs: Vec<PathBuf>) -> OrphanScanner {
        OrphanScanner::new_with_custom_dirs(Arc::new(RealFileSystem), &paths(root), custom_dirs)
    }

    #[test]
    fn custom_portable_folder_is_discovered() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let custom = root.join("PortableApps");
        touch_exe(&custom, r"PortableTool\PortableTool.exe");

        let orphans = custom_scanner(root, vec![custom]).discover(&[]).unwrap();
        assert_eq!(orphans.len(), 1);
        assert_eq!(orphans[0].display_name, "PortableTool");
    }

    #[test]
    fn missing_and_file_custom_dirs_are_ignored() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let missing = root.join("DoesNotExist");
        let file = root.join("afile.txt");
        std::fs::write(&file, b"not a dir").unwrap();

        let orphans = custom_scanner(root, vec![missing, file])
            .discover(&[])
            .unwrap();
        assert!(orphans.is_empty());
    }

    #[test]
    fn custom_dir_equal_to_default_root_is_deduped() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let program_files = root.join("Program Files");
        touch_exe(&program_files, r"UniquePortable\tool.exe");

        let orphans = custom_scanner(root, vec![program_files.clone()])
            .discover(&[])
            .unwrap();
        // Without dedupe this would be discovered twice.
        assert_eq!(orphans.len(), 1);
        assert_eq!(orphans[0].display_name, "UniquePortable");
    }

    #[test]
    fn claimed_install_location_in_custom_dir_is_excluded() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let custom = root.join("PortableApps");
        let install = custom.join("ClaimedPortable");
        touch_exe(&custom, r"ClaimedPortable\tool.exe");

        let mut known = AppEntry::new("reg:custom", "Claimed Portable", AppSource::Registry);
        known.install_location = Some(install);
        let orphans = custom_scanner(root, vec![custom])
            .discover(&[known])
            .unwrap();
        assert!(orphans.is_empty());
    }

    #[test]
    fn custom_root_entry_cap_bounds_scan() {
        use crate::test_support::InMemoryFileSystem;

        let root = PathBuf::from(r"C:\Root");
        let custom = root.join("Portable");
        let mut fs = InMemoryFileSystem::new().with_dir(&custom);
        for index in 0..(MAX_CUSTOM_ROOT_ENTRIES + 5) {
            let name = format!("App{index:04}");
            let dir = custom.join(&name);
            fs = fs.with_file(dir.join(format!("{name}.exe")), b"exe");
        }

        let scanner =
            OrphanScanner::new_with_custom_dirs(Arc::new(fs), &paths(&root), vec![custom]);
        let orphans = scanner.discover(&[]).unwrap();
        assert_eq!(orphans.len(), MAX_CUSTOM_ROOT_ENTRIES);
    }

    #[test]
    fn reparse_points_are_not_scanned() {
        use crate::test_support::InMemoryFileSystem;

        let root = PathBuf::from(r"C:\Root");
        let custom = root.join("Portable");
        let junction = custom.join("JunctionApp");
        let normal = custom.join("NormalApp");
        let fs = InMemoryFileSystem::new()
            .with_dir(&custom)
            .with_reparse_point(&junction)
            .with_file(junction.join("junction.exe"), b"exe")
            .with_file(normal.join("normal.exe"), b"exe");

        let scanner =
            OrphanScanner::new_with_custom_dirs(Arc::new(fs), &paths(&root), vec![custom]);
        let orphans = scanner.discover(&[]).unwrap();
        assert_eq!(orphans.len(), 1);
        assert_eq!(orphans[0].display_name, "NormalApp");
    }

    #[test]
    fn claimed_path_index_preserves_overlap_and_sibling_boundaries() {
        let claimed: HashSet<String> =
            [r"c:\program files\vendor\app", r"c:\program files\old\sub"]
                .into_iter()
                .map(str::to_owned)
                .collect();
        let mut sorted: Vec<String> = claimed.iter().cloned().collect();
        sorted.sort_unstable();

        assert!(is_claimed_path(
            r"c:\program files\vendor\app",
            &claimed,
            &sorted
        ));
        assert!(is_claimed_path(
            r"c:\program files\vendor\app\bin",
            &claimed,
            &sorted
        ));
        assert!(is_claimed_path(r"c:\program files\old", &claimed, &sorted));
        assert!(!is_claimed_path(
            r"c:\program files\vendor\application",
            &claimed,
            &sorted
        ));
    }
}
