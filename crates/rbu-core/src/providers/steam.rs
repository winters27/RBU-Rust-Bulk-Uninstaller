use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::error::ProviderError;
use crate::model::{AppEntry, AppSource, Architecture, InstallerType};
use crate::ports::{AppProvider, FileSystem};
use crate::util::normalize_path_key;

use super::steam_vdf::{object_get, parse, VdfValue};

/// Discovers Steam applications from `libraryfolders.vdf` and app manifests.
pub struct SteamAppProvider {
    fs: Arc<dyn FileSystem>,
    root: Option<PathBuf>,
}

impl SteamAppProvider {
    pub fn new(fs: Arc<dyn FileSystem>, root: Option<PathBuf>) -> Self {
        Self { fs, root }
    }
}

impl AppProvider for SteamAppProvider {
    fn name(&self) -> &'static str {
        "steam"
    }

    fn discover(&self) -> Result<Vec<AppEntry>, ProviderError> {
        let Some(root) = self.root.as_deref() else {
            return Ok(Vec::new());
        };
        if !self.fs.is_dir(root) {
            return Ok(Vec::new());
        }

        let mut libraries = vec![root.to_path_buf()];
        let library_file = root.join(r"steamapps\libraryfolders.vdf");
        match self.fs.read_to_string(&library_file) {
            Ok(contents) => libraries.extend(parse_library_folders(&contents)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(path = %library_file.display(), error = %error, "failed to read Steam library folders");
            }
        }

        let mut seen_libraries = HashSet::new();
        let mut seen_apps = HashSet::new();
        let mut apps = Vec::new();

        for library in libraries {
            let key = normalize_path_key(&library);
            if !seen_libraries.insert(key) {
                continue;
            }
            let steamapps = library.join("steamapps");
            if !self.fs.is_dir(&steamapps) {
                continue;
            }
            let entries = match self.fs.read_dir(&steamapps) {
                Ok(entries) => entries,
                Err(error) => {
                    tracing::warn!(path = %steamapps.display(), error = %error, "failed to scan Steam library");
                    continue;
                }
            };
            for entry in entries {
                if !entry.is_file {
                    continue;
                }
                let Some(file_name) = entry.path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                let lower = file_name.to_lowercase();
                if !(lower.starts_with("appmanifest_") && lower.ends_with(".acf")) {
                    continue;
                }
                let contents = match self.fs.read_to_string(&entry.path) {
                    Ok(contents) => contents,
                    Err(error) => {
                        tracing::warn!(path = %entry.path.display(), error = %error, "failed to read Steam app manifest");
                        continue;
                    }
                };
                if let Some(mut app) = manifest_entry(&contents, &library) {
                    if seen_apps.insert(app.id.clone()) {
                        app.install_date = self.fs.created_date(&entry.path);
                        app.install_date_estimated = app.install_date.is_some();
                        apps.push(app);
                    }
                }
            }
        }

        Ok(apps)
    }
}

fn parse_library_folders(contents: &str) -> Vec<PathBuf> {
    let Ok(document) = parse(contents) else {
        return Vec::new();
    };
    let Some(folders) = document.get("libraryfolders").and_then(VdfValue::as_object) else {
        return Vec::new();
    };

    let mut paths = Vec::new();
    for value in folders.values() {
        match value {
            VdfValue::String(path) if looks_like_windows_path(path) => {
                paths.push(PathBuf::from(path));
            }
            VdfValue::Object(object) => {
                if let Some(path) = object_get(object, "path")
                    .and_then(VdfValue::as_str)
                    .filter(|path| looks_like_windows_path(path))
                {
                    paths.push(PathBuf::from(path));
                }
            }
            _ => {}
        }
    }
    paths
}

fn looks_like_windows_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/'))
        || value.starts_with(r"\\")
}

fn manifest_entry(contents: &str, library: &Path) -> Option<AppEntry> {
    let document = parse(contents).ok()?;
    let state = document
        .get("AppState")
        .and_then(VdfValue::as_object)
        .or_else(|| document.as_object())?;
    let field = |name: &str| object_get(state, name).and_then(VdfValue::as_str);

    let app_id = field("appid")?.trim();
    if app_id.is_empty() {
        return None;
    }
    // Bit 2 (value 4) means "fully installed". Higher bits add update state
    // ("update required", "files missing", "update started") and must not hide
    // an installed game: 6, 20 and 1028 all include the installed bit.
    if field("StateFlags")?.trim().parse::<u32>().ok()? & 4 == 0 {
        return None;
    }
    let name = field("name")?.trim();
    if name.is_empty() {
        return None;
    }
    let install_dir = field("installdir")?.trim();
    if install_dir.is_empty() {
        return None;
    }
    let estimated_size_bytes = field("SizeOnDisk").and_then(|size| size.trim().parse::<u64>().ok());

    let mut app = AppEntry::new(
        format!("steam:{app_id}"),
        name.to_string(),
        AppSource::Steam,
    );
    app.install_location = Some(library.join("steamapps").join("common").join(install_dir));
    app.estimated_size_bytes = estimated_size_bytes;
    app.uninstall_string = Some(format!("steam://uninstall/{app_id}"));
    app.installer_type = InstallerType::Steam;
    app.architecture = Architecture::Neutral;
    Some(app)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::RealFileSystem;
    use tempfile::TempDir;

    fn write_manifest(path: &Path, app_id: u32, name: &str, state: u32, install_dir: &str) {
        let contents = format!(
            r#""AppState"
{{
    "appid" "{app_id}"
    "name" "{name}"
    "StateFlags" "{state}"
    "installdir" "{install_dir}"
    "SizeOnDisk" "4096"
}}"#
        );
        std::fs::write(path, contents).unwrap();
    }

    #[test]
    fn parses_fixture_manifest() {
        let contents = include_str!("../../../../tests/fixtures/steam/appmanifest_730.acf");
        let app = manifest_entry(contents, Path::new(r"C:\Program Files (x86)\Steam")).unwrap();
        assert_eq!(app.id, "steam:730");
        assert_eq!(app.display_name, "Counter-Strike 2");
        assert_eq!(app.estimated_size_bytes, Some(123_456_789));
        assert_eq!(
            app.install_location.as_deref(),
            Some(Path::new(
                r"C:\Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive"
            ))
        );
        assert_eq!(
            app.uninstall_string.as_deref(),
            Some("steam://uninstall/730")
        );
    }

    #[test]
    fn skips_not_fully_installed_apps() {
        let contents = include_str!("../../../../tests/fixtures/steam/appmanifest_730.acf")
            .replace("\"StateFlags\" \"4\"", "\"StateFlags\" \"2\"");
        assert!(manifest_entry(&contents, Path::new(r"C:\Steam")).is_none());
    }

    #[test]
    fn accepts_installed_flag_bits_beyond_exactly_four() {
        // 6 = installed + update required, 20 = installed + files missing,
        // 1028 adds the "update started" bit. Only bit 2 means "fully installed".
        for flags in [4u32, 6, 20, 1028] {
            let contents = include_str!("../../../../tests/fixtures/steam/appmanifest_730.acf")
                .replace(
                    "\"StateFlags\" \"4\"",
                    &format!("\"StateFlags\" \"{flags}\""),
                );
            let app = manifest_entry(&contents, Path::new(r"C:\Steam"));
            assert!(app.is_some(), "StateFlags {flags} is an installed game");
        }
    }

    #[test]
    fn discovers_apps_across_libraries() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("Steam");
        let second = temp.path().join("SteamLibrary");
        std::fs::create_dir_all(root.join("steamapps")).unwrap();
        std::fs::create_dir_all(second.join("steamapps")).unwrap();

        let escaped_second = second.display().to_string().replace('\\', "\\\\");
        std::fs::write(
            root.join(r"steamapps\libraryfolders.vdf"),
            format!(
                r#""libraryfolders"
{{
    "0" {{ "path" "{escaped_second}" }}
    "1" {{ "path" "{}" }}
}}"#,
                root.display().to_string().replace('\\', "\\\\")
            ),
        )
        .unwrap();

        write_manifest(
            &root.join(r"steamapps\appmanifest_730.acf"),
            730,
            "Counter-Strike 2",
            4,
            "cs2",
        );
        write_manifest(
            &second.join(r"steamapps\appmanifest_440.acf"),
            440,
            "Team Fortress 2",
            4,
            "tf2",
        );
        write_manifest(
            &second.join(r"steamapps\appmanifest_999.acf"),
            999,
            "Not Installed",
            2,
            "gone",
        );

        let provider = SteamAppProvider::new(Arc::new(RealFileSystem), Some(root));
        let apps = provider.discover().unwrap();
        assert_eq!(apps.len(), 2);
        let ids: HashSet<_> = apps.iter().map(|app| app.id.as_str()).collect();
        assert!(ids.contains("steam:730"));
        assert!(ids.contains("steam:440"));
        assert!(!ids.contains("steam:999"));
    }

    #[test]
    fn accepts_v1_library_folders() {
        let contents = include_str!("../../../../tests/fixtures/steam/libraryfolders.vdf");
        let paths = parse_library_folders(contents);
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0], PathBuf::from(r"C:\Program Files (x86)\Steam"));
        assert_eq!(paths[1], PathBuf::from(r"D:\SteamLibrary"));
    }

    #[test]
    fn missing_root_is_not_an_error() {
        let provider = SteamAppProvider::new(Arc::new(RealFileSystem), None);
        assert!(provider.discover().unwrap().is_empty());
    }
}
