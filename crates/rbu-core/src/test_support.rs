use std::collections::{BTreeSet, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::ports::{
    DirEntryInfo, FileSystem, KnownFolder, KnownFolderError, KnownFolders, RegistryData,
    RegistryError, RegistryKey, RegistryReader, RegistryValue, RegistryValueKind,
};

/// In-memory registry for deterministic provider tests.
#[derive(Clone, Default)]
pub struct MockRegistry {
    values: Arc<Mutex<HashMap<RegistryKey, Vec<RegistryValue>>>>,
    keys: Arc<Mutex<HashSet<RegistryKey>>>,
    failures: Arc<Mutex<HashMap<RegistryKey, RegistryError>>>,
}

impl MockRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_key(self, key: RegistryKey, values: Vec<RegistryValue>) -> Self {
        self.keys.lock().unwrap().insert(key.clone());
        self.values.lock().unwrap().insert(key, values);
        self
    }

    pub fn with_failure(self, key: RegistryKey, error: RegistryError) -> Self {
        self.failures.lock().unwrap().insert(key, error);
        self
    }
}

impl RegistryReader for MockRegistry {
    fn subkeys(&self, key: &RegistryKey) -> Result<Vec<String>, RegistryError> {
        if let Some(error) = self.failures.lock().unwrap().get(key) {
            return Err(error.clone());
        }
        let prefix = format!("{}\\", key.path).to_lowercase();
        let mut names = BTreeSet::new();
        for candidate in self.keys.lock().unwrap().iter() {
            if candidate.hive != key.hive || candidate.view != key.view {
                continue;
            }
            let path = candidate.path.to_lowercase();
            if let Some(rest) = path.strip_prefix(&prefix) {
                if !rest.is_empty() && !rest.contains('\\') {
                    if let Some(name) = candidate.path.rsplit('\\').next() {
                        names.insert(name.to_string());
                    }
                }
            }
        }
        Ok(names.into_iter().collect())
    }

    fn values(&self, key: &RegistryKey) -> Result<Vec<RegistryValue>, RegistryError> {
        if let Some(error) = self.failures.lock().unwrap().get(key) {
            return Err(error.clone());
        }
        Ok(self
            .values
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .unwrap_or_default())
    }

    fn key_exists(&self, key: &RegistryKey) -> Result<bool, RegistryError> {
        if let Some(error) = self.failures.lock().unwrap().get(key) {
            return Err(error.clone());
        }
        Ok(self.keys.lock().unwrap().contains(key))
    }
}

pub fn string_value(name: &str, value: &str) -> RegistryValue {
    RegistryValue {
        name: name.to_string(),
        kind: RegistryValueKind::String,
        data: RegistryData::String(value.to_string()),
    }
}

/// In-memory shell-known folder resolver.
#[derive(Clone, Default)]
pub struct MockKnownFolders {
    paths: Arc<Mutex<HashMap<KnownFolder, PathBuf>>>,
    failures: Arc<Mutex<HashMap<KnownFolder, KnownFolderError>>>,
}

impl MockKnownFolders {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_path(self, folder: KnownFolder, path: impl Into<PathBuf>) -> Self {
        self.paths.lock().unwrap().insert(folder, path.into());
        self
    }

    pub fn with_failure(self, folder: KnownFolder, error: KnownFolderError) -> Self {
        self.failures.lock().unwrap().insert(folder, error);
        self
    }
}

impl KnownFolders for MockKnownFolders {
    fn path(&self, folder: KnownFolder) -> Result<PathBuf, KnownFolderError> {
        if let Some(error) = self.failures.lock().unwrap().get(&folder) {
            return Err(error.clone());
        }
        self.paths
            .lock()
            .unwrap()
            .get(&folder)
            .cloned()
            .ok_or_else(|| KnownFolderError::new(-1, "folder not configured"))
    }
}

pub fn dword_value(name: &str, value: u32) -> RegistryValue {
    RegistryValue {
        name: name.to_string(),
        kind: RegistryValueKind::Dword,
        data: RegistryData::Dword(value),
    }
}

/// In-memory filesystem for deterministic provider, heuristic, and parser tests.
#[derive(Debug, Clone, Default)]
pub struct InMemoryFileSystem {
    files: Arc<Mutex<HashMap<PathBuf, Vec<u8>>>>,
    dirs: Arc<Mutex<HashSet<PathBuf>>>,
    reparse_points: Arc<Mutex<HashSet<PathBuf>>>,
    canonical_aliases: Arc<HashMap<PathBuf, PathBuf>>,
}

impl InMemoryFileSystem {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_file(self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) -> Self {
        self.insert_file(path.into(), bytes.into());
        self
    }

    pub fn with_text(self, path: impl Into<PathBuf>, text: &str) -> Self {
        self.with_file(path, text.as_bytes())
    }

    pub fn with_dir(self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        self.add_parents(&path);
        self.dirs.lock().unwrap().insert(path);
        self
    }

    pub fn with_reparse_point(self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        self.add_parents(&path);
        self.dirs.lock().unwrap().insert(path.clone());
        self.reparse_points.lock().unwrap().insert(path);
        self
    }

    pub fn with_canonical_alias(
        mut self,
        alias: impl Into<PathBuf>,
        canonical: impl Into<PathBuf>,
    ) -> Self {
        Arc::make_mut(&mut self.canonical_aliases).insert(alias.into(), canonical.into());
        self
    }

    fn resolve(&self, path: &Path) -> PathBuf {
        self.canonical_aliases
            .iter()
            .find_map(|(alias, canonical)| {
                path.strip_prefix(alias)
                    .ok()
                    .map(|rest| canonical.join(rest))
            })
            .unwrap_or_else(|| path.to_path_buf())
    }

    fn insert_file(&self, path: PathBuf, bytes: Vec<u8>) {
        self.add_parents(&path);
        self.files.lock().unwrap().insert(path, bytes);
    }

    fn add_parents(&self, path: &Path) {
        let mut dirs = self.dirs.lock().unwrap();
        for ancestor in path.ancestors().skip(1) {
            if ancestor.as_os_str().is_empty() {
                break;
            }
            dirs.insert(ancestor.to_path_buf());
        }
    }
}

impl FileSystem for InMemoryFileSystem {
    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>> {
        let path = &self.resolve(path);
        if !self.is_dir(path) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "directory not found",
            ));
        }

        let mut entries = Vec::new();
        for file in self.files.lock().unwrap().keys() {
            if file.parent() == Some(path) {
                entries.push(DirEntryInfo {
                    path: file.clone(),
                    is_dir: false,
                    is_file: true,
                });
            }
        }
        for dir in self.dirs.lock().unwrap().iter() {
            if dir.parent() == Some(path) {
                entries.push(DirEntryInfo {
                    path: dir.clone(),
                    is_dir: true,
                    is_file: false,
                });
            }
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        let path = &self.resolve(path);
        let files = self.files.lock().unwrap();
        let bytes = files
            .get(path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "file not found"))?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn read_prefix(&self, path: &Path, limit: usize) -> io::Result<Vec<u8>> {
        let path = &self.resolve(path);
        let files = self.files.lock().unwrap();
        let bytes = files
            .get(path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "file not found"))?;
        let end = bytes.len().min(limit);
        Ok(bytes[..end].to_vec())
    }

    fn exists(&self, path: &Path) -> bool {
        let path = &self.resolve(path);
        self.files.lock().unwrap().contains_key(path) || self.dirs.lock().unwrap().contains(path)
    }

    fn is_dir(&self, path: &Path) -> bool {
        let path = &self.resolve(path);
        self.dirs.lock().unwrap().contains(path)
    }

    fn file_size(&self, path: &Path) -> Option<u64> {
        let path = &self.resolve(path);
        self.files
            .lock()
            .unwrap()
            .get(path)
            .map(|bytes| bytes.len() as u64)
    }

    fn is_reparse_point(&self, path: &Path) -> bool {
        let path = &self.resolve(path);
        self.reparse_points.lock().unwrap().contains(path)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        Ok(self.resolve(path))
    }
}

#[cfg(test)]
mod filesystem_tests {
    use super::InMemoryFileSystem;
    use crate::ports::FileSystem;

    #[test]
    fn in_memory_filesystem_reads_files_and_directories() {
        let fs = InMemoryFileSystem::new()
            .with_file(r"C:\Program Files\Demo\unins000.exe", b"binary")
            .with_text(r"C:\Program Files\Demo\manifest.json", "{}");

        assert!(fs.exists(std::path::Path::new(r"C:\Program Files\Demo")));
        assert!(fs.exists(std::path::Path::new(r"C:\Program Files\Demo\unins000.exe")));
        assert_eq!(
            fs.file_size(std::path::Path::new(r"C:\Program Files\Demo\unins000.exe")),
            Some(6)
        );
        assert_eq!(
            fs.read_prefix(
                std::path::Path::new(r"C:\Program Files\Demo\unins000.exe"),
                3
            )
            .unwrap(),
            b"bin"
        );

        let entries = fs
            .read_dir(std::path::Path::new(r"C:\Program Files\Demo"))
            .unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().any(|entry| entry.is_file));
    }
}
