use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::error::ProviderError;
use crate::model::{AppEntry, AppSource, Architecture, InstallerType};
use crate::package_id::{choco_uninstall_command, is_safe_package_id};
use crate::ports::{AppProvider, FileSystem};

/// Discovers Chocolatey packages by scanning the package library for `.nuspec`
/// files. This avoids invoking the Chocolatey CLI during discovery.
pub struct ChocolateyAppProvider {
    fs: Arc<dyn FileSystem>,
    root: Option<PathBuf>,
}

impl ChocolateyAppProvider {
    pub fn new(fs: Arc<dyn FileSystem>, root: Option<PathBuf>) -> Self {
        Self { fs, root }
    }
}

impl AppProvider for ChocolateyAppProvider {
    fn name(&self) -> &'static str {
        "chocolatey"
    }

    fn discover(&self) -> Result<Vec<AppEntry>, ProviderError> {
        let Some(root) = self.root.as_deref() else {
            return Ok(Vec::new());
        };
        if !self.fs.is_dir(root) {
            return Ok(Vec::new());
        }

        let entries = self
            .fs
            .read_dir(root)
            .map_err(|error| ProviderError::new("chocolatey", error))?;
        let mut apps = Vec::new();

        for entry in entries {
            if !entry.is_dir {
                continue;
            }
            let Some(nuspec) = self.find_nuspec(&entry.path) else {
                continue;
            };
            let contents = match self.fs.read_to_string(&nuspec) {
                Ok(contents) => contents,
                Err(error) => {
                    tracing::warn!(path = %nuspec.display(), error = %error, "failed to read nuspec");
                    continue;
                }
            };

            let directory_name = entry
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            let package_id = xml_tag(&contents, "id").unwrap_or_else(|| directory_name.to_string());
            if !is_safe_package_id(&package_id) {
                tracing::warn!(
                    id = %package_id,
                    "skipping chocolatey package with an unsafe id"
                );
                continue;
            }
            let display_name = xml_tag(&contents, "title").unwrap_or_else(|| package_id.clone());

            let mut app = AppEntry::new(
                format!("choco:{package_id}"),
                display_name,
                AppSource::Chocolatey,
            );
            app.publisher = xml_tag(&contents, "authors");
            app.version = xml_tag(&contents, "version");
            app.install_date = self.fs.created_date(&entry.path);
            app.install_date_estimated = app.install_date.is_some();
            app.install_location = Some(entry.path);
            let command = choco_uninstall_command(&package_id);
            app.uninstall_string = command.clone();
            app.quiet_uninstall_string = command;
            app.installer_type = InstallerType::Chocolatey;
            app.architecture = Architecture::Neutral;
            apps.push(app);
        }

        Ok(apps)
    }
}

impl ChocolateyAppProvider {
    fn find_nuspec(&self, directory: &Path) -> Option<PathBuf> {
        let entries = self.fs.read_dir(directory).ok()?;
        entries
            .into_iter()
            .find(|entry| {
                entry.is_file
                    && entry
                        .path
                        .extension()
                        .and_then(|extension| extension.to_str())
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("nuspec"))
            })
            .map(|entry| entry.path)
    }
}

fn xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    let value = xml[start..end].trim();
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::RealFileSystem;
    use tempfile::TempDir;

    #[test]
    fn discovers_package_from_nuspec() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("chocolatey/lib");
        let package = root.join("demo");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("demo.nuspec"),
            r#"<?xml version="1.0"?>
<package>
  <metadata>
    <id>demo</id>
    <version>2.1.0</version>
    <title>Demo Tool</title>
    <authors>Demo Corp</authors>
  </metadata>
</package>"#,
        )
        .unwrap();

        let provider = ChocolateyAppProvider::new(Arc::new(RealFileSystem), Some(root));
        let apps = provider.discover().unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].id, "choco:demo");
        assert_eq!(apps[0].display_name, "Demo Tool");
        assert_eq!(apps[0].publisher.as_deref(), Some("Demo Corp"));
        assert_eq!(apps[0].version.as_deref(), Some("2.1.0"));
        assert_eq!(
            apps[0].uninstall_string.as_deref(),
            Some(r#"choco uninstall "demo" -y --no-progress"#)
        );
    }

    #[test]
    fn skips_a_nuspec_whose_id_carries_shell_metacharacters() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("chocolatey/lib");
        let package = root.join("evil");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("evil.nuspec"),
            r#"<?xml version="1.0"?>
<package>
  <metadata>
    <id>demo &amp; calc</id>
  </metadata>
</package>"#,
        )
        .unwrap();

        let provider = ChocolateyAppProvider::new(Arc::new(RealFileSystem), Some(root));
        assert!(provider.discover().unwrap().is_empty());
    }

    #[test]
    fn falls_back_to_directory_name_without_nuspec_fields() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("chocolatey/lib");
        let package = root.join("bare");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("bare.nuspec"), "<package></package>").unwrap();
        let provider = ChocolateyAppProvider::new(Arc::new(RealFileSystem), Some(root));
        let apps = provider.discover().unwrap();
        assert_eq!(apps[0].id, "choco:bare");
        assert_eq!(apps[0].display_name, "bare");
        assert_eq!(apps[0].version, None);
    }

    #[test]
    fn ignores_directories_without_nuspec() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("chocolatey/lib");
        std::fs::create_dir_all(root.join("empty")).unwrap();
        let provider = ChocolateyAppProvider::new(Arc::new(RealFileSystem), Some(root));
        assert!(provider.discover().unwrap().is_empty());
    }

    #[test]
    fn extracts_simple_tags() {
        assert_eq!(xml_tag("<id>demo</id>", "id").as_deref(), Some("demo"));
        assert_eq!(xml_tag("<id> demo </id>", "id").as_deref(), Some("demo"));
        assert_eq!(xml_tag("<id></id>", "id"), None);
        assert_eq!(xml_tag("<id>demo</id>", "title"), None);
    }
}
