use std::io;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::error::ProviderError;
use crate::model::{AppEntry, Architecture, CertificateStatus};

/// Registry hive containing an application entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RegistryHive {
    Hklm,
    Hkcu,
}

/// Registry view requested explicitly so 32- and 64-bit entries are both seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RegistryView {
    Native64,
    Native32,
}

/// A registry key addressed by hive, view and path.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RegistryKey {
    pub hive: RegistryHive,
    pub view: RegistryView,
    pub path: String,
}

impl RegistryKey {
    pub fn new(hive: RegistryHive, view: RegistryView, path: impl Into<String>) -> Self {
        Self {
            hive,
            view,
            path: path.into(),
        }
    }

    pub fn child(&self, name: &str) -> Self {
        Self {
            path: format!("{}\\{}", self.path, name),
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RegistryValueKind {
    String,
    ExpandString,
    Dword,
    Qword,
    MultiString,
    Binary,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryData {
    String(String),
    Dword(u32),
    Qword(u64),
    MultiString(Vec<String>),
    Binary(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryValue {
    pub name: String,
    pub kind: RegistryValueKind,
    pub data: RegistryData,
}

impl RegistryValue {
    pub fn as_str(&self) -> Option<&str> {
        match &self.data {
            RegistryData::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self.data {
            RegistryData::Dword(value) => Some(u64::from(value)),
            RegistryData::Qword(value) => Some(value),
            _ => None,
        }
    }
}

/// Read-only registry access. The Windows implementation expands
/// `REG_EXPAND_SZ` values and strips trailing NUL characters.
pub trait RegistryReader: Send + Sync {
    fn last_write_date(&self, _key: &RegistryKey) -> Option<time::Date> {
        None
    }

    fn subkeys(&self, key: &RegistryKey) -> Result<Vec<String>, RegistryError>;
    fn values(&self, key: &RegistryKey) -> Result<Vec<RegistryValue>, RegistryError>;

    fn string_value(&self, key: &RegistryKey, name: &str) -> Option<String> {
        self.values(key)
            .ok()?
            .iter()
            .find(|value| value.name.eq_ignore_ascii_case(name))?
            .as_str()
            .map(str::to_owned)
    }

    /// Whether a key exists. Implementations should distinguish "not found"
    /// from access denied instead of treating both as missing.
    fn key_exists(&self, key: &RegistryKey) -> Result<bool, RegistryError> {
        match self.subkeys(key) {
            Ok(_) => Ok(true),
            Err(error) if error.code == 2 || error.code == 3 => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// Destructive registry access. Only the cleanup engine may call this.
pub trait RegistryWriter: Send + Sync {
    fn delete_tree(&self, key: &RegistryKey) -> Result<(), RegistryError>;

    fn delete_empty_key(&self, _key: &RegistryKey) -> Result<(), RegistryError> {
        Err(RegistryError::new(-1, "Empty key removal is unavailable"))
    }

    fn delete_matching_value(
        &self,
        _key: &RegistryKey,
        _value: &RegistryValue,
    ) -> Result<(), RegistryError> {
        Err(RegistryError::new(-1, "Value removal is unavailable"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("registry error {code}: {message}")]
pub struct RegistryError {
    pub code: i32,
    pub message: String,
}

impl RegistryError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn is_access_denied(&self) -> bool {
        self.code == 5
    }

    /// Win32 `ERROR_FILE_NOT_FOUND` and `ERROR_PATH_NOT_FOUND`.
    ///
    /// Optional launcher roots (GOG, EA, Ubisoft) are absent on most machines
    /// and must be treated as empty rather than as provider failures.
    pub fn is_not_found(&self) -> bool {
        matches!(self.code, 2 | 3)
    }
}

/// Minimal filesystem seam used by every provider and the orphan scanner.
pub trait FileSystem: Send + Sync {
    fn created_date(&self, _path: &Path) -> Option<time::Date> {
        None
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>>;
    fn read_to_string(&self, path: &Path) -> io::Result<String>;
    /// Read at most `limit` bytes from the start of a file. Used for bounded
    /// PE string scans without loading multi-gigabyte installers.
    fn read_prefix(&self, path: &Path, limit: usize) -> io::Result<Vec<u8>>;
    fn exists(&self, path: &Path) -> bool;
    /// A service folder is safe to release only if the image is known to be absent.
    fn may_exist(&self, path: &Path) -> bool {
        self.exists(path)
    }
    fn is_dir(&self, path: &Path) -> bool;
    fn file_size(&self, path: &Path) -> Option<u64>;
    fn modified(&self, _path: &Path) -> Option<std::time::SystemTime> {
        None
    }

    /// True for symlinks, junctions and other reparse points. Safety checks
    /// must never descend through them.
    fn is_reparse_point(&self, path: &Path) -> bool {
        let _ = path;
        false
    }

    /// Resolve a path without the `\\?\` prefix. Defaults to the input.
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        Ok(path.to_path_buf())
    }

    /// Read directory entries with inline type, reparse-point, and size metadata.
    /// Avoids extra per-entry stat calls when the OS directory listing provides them.
    fn read_dir_meta(&self, path: &Path) -> io::Result<Vec<DirEntryMeta>> {
        let entries = self.read_dir(path)?;
        Ok(entries
            .into_iter()
            .map(|entry| {
                let is_reparse_point = self.is_reparse_point(&entry.path);
                let file_size = if entry.is_file && !is_reparse_point {
                    self.file_size(&entry.path).unwrap_or(0)
                } else {
                    0
                };
                DirEntryMeta {
                    modified: self.modified(&entry.path),
                    path: entry.path,
                    is_dir: entry.is_dir,
                    is_file: entry.is_file,
                    is_reparse_point,
                    file_size,
                }
            })
            .collect())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntryInfo {
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntryMeta {
    pub modified: Option<std::time::SystemTime>,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_file: bool,
    pub is_reparse_point: bool,
    pub file_size: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RealFileSystem;

impl FileSystem for RealFileSystem {
    fn created_date(&self, path: &Path) -> Option<time::Date> {
        let timestamp = std::fs::symlink_metadata(path).ok()?.created().ok()?;
        if timestamp <= std::time::UNIX_EPOCH || timestamp > std::time::SystemTime::now() {
            return None;
        }
        let instant = time::OffsetDateTime::from(timestamp);
        let offset = time::UtcOffset::local_offset_at(instant).unwrap_or(time::UtcOffset::UTC);
        Some(instant.to_offset(offset).date())
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            entries.push(DirEntryInfo {
                path: entry.path(),
                is_dir: file_type.is_dir(),
                is_file: file_type.is_file(),
            });
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        std::fs::read_to_string(path)
    }

    fn read_prefix(&self, path: &Path, limit: usize) -> io::Result<Vec<u8>> {
        let file = std::fs::File::open(path)?;
        let mut buffer = Vec::with_capacity(limit.min(64 * 1024));
        file.take(limit as u64).read_to_end(&mut buffer)?;
        Ok(buffer)
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn may_exist(&self, path: &Path) -> bool {
        path.try_exists().unwrap_or(true)
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    fn modified(&self, path: &Path) -> Option<std::time::SystemTime> {
        std::fs::symlink_metadata(path).ok()?.modified().ok()
    }

    fn file_size(&self, path: &Path) -> Option<u64> {
        std::fs::metadata(path).ok().map(|metadata| metadata.len())
    }

    fn is_reparse_point(&self, path: &Path) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            std::fs::symlink_metadata(path)
                .map(|metadata| metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
                .unwrap_or(false)
        }
        #[cfg(not(windows))]
        {
            std::fs::symlink_metadata(path)
                .map(|metadata| metadata.file_type().is_symlink())
                .unwrap_or(false)
        }
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        let canonical = std::fs::canonicalize(path)?;
        Ok(strip_verbatim_prefix(canonical))
    }

    fn read_dir_meta(&self, path: &Path) -> io::Result<Vec<DirEntryMeta>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            #[cfg(windows)]
            let (is_reparse_point, file_size) = {
                use std::os::windows::fs::MetadataExt;
                const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
                (
                    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0,
                    meta.file_size(),
                )
            };
            #[cfg(not(windows))]
            let (is_reparse_point, file_size) = (meta.file_type().is_symlink(), meta.len());

            entries.push(DirEntryMeta {
                modified: meta.modified().ok(),
                path: entry.path(),
                is_dir: meta.is_dir(),
                is_file: meta.is_file(),
                is_reparse_point,
                file_size,
            });
        }
        Ok(entries)
    }
}

fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

/// How file cleanup is performed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeleteMode {
    #[default]
    RecycleBin,
    Permanent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveOutcome {
    Recycled,
    PermanentlyDeleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("remove error {code}: {message}")]
pub struct RemoveError {
    pub code: i32,
    pub message: String,
}

impl RemoveError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// A live process holds the path, so no delete can succeed until it exits.
    ///
    /// `IFileOperation` reports `ERROR_ACCESS_DENIED` for an in-use item that
    /// denies delete sharing, and the Win32 file APIs report the two lock
    /// codes directly. COM and shell callers may instead surface the
    /// `FACILITY_WIN32` HRESULT forms of those codes, or the shell copy
    /// engine's sharing-violation code, so all of those forms count here.
    pub fn is_sharing_violation(&self) -> bool {
        // Compare as `u32` so the negative `i32` bit patterns of FAILED
        // HRESULTs match their unsigned constants.
        [
            ERROR_ACCESS_DENIED_CODE as u32,
            ERROR_SHARING_VIOLATION_CODE,
            ERROR_LOCK_VIOLATION_CODE,
            ERROR_DIR_NOT_EMPTY_CODE,
            HRESULT_ERROR_ACCESS_DENIED,
            HRESULT_ERROR_SHARING_VIOLATION,
            HRESULT_ERROR_LOCK_VIOLATION,
            HRESULT_ERROR_DIR_NOT_EMPTY,
            COPYENGINE_E_SHARING_VIOLATION,
        ]
        .contains(&(self.code as u32))
    }
}

const ERROR_ACCESS_DENIED_CODE: i32 = 5;
const ERROR_SHARING_VIOLATION_CODE: u32 = 32;
const ERROR_LOCK_VIOLATION_CODE: u32 = 33;
const ERROR_DIR_NOT_EMPTY_CODE: u32 = 145;
const HRESULT_ERROR_ACCESS_DENIED: u32 = 0x8007_0005;
const HRESULT_ERROR_SHARING_VIOLATION: u32 = 0x8007_0020;
const HRESULT_ERROR_LOCK_VIOLATION: u32 = 0x8007_0021;
const HRESULT_ERROR_DIR_NOT_EMPTY: u32 = 0x8007_0091;
const COPYENGINE_E_SHARING_VIOLATION: u32 = 0x8027_0009;

/// Deletes a file tree or returns it to the Recycle Bin.
pub trait FileRemover: Send + Sync {
    fn remove(&self, path: &Path, mode: DeleteMode) -> Result<RemoveOutcome, RemoveError>;
}

/// Registers one path for deletion at the next reboot.
///
/// This is the last resort for a file a running process keeps open. Windows
/// implements it with `MOVEFILE_DELAY_UNTIL_REBOOT`, which requires an
/// administrator token, so [`RebootDeleteErrorKind::RequiresElevation`] is an
/// expected outcome rather than a fault.
pub trait RebootDeleter: Send + Sync {
    fn schedule(&self, path: &Path) -> Result<(), RebootDeleteError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RebootDeleteErrorKind {
    /// The process lacks the administrator token the API requires.
    RequiresElevation,
    /// A symlink or junction: deleting the link at boot would delete its target.
    ReparsePoint,
    /// A relative or otherwise ineligible path.
    InvalidPath,
    /// The tree is deeper or larger than a boot-time rename list may hold.
    TooLarge,
    /// The path no longer exists when it is handed to the scheduler.
    NotFound,
    /// Any other Win32 failure.
    Io,
}

impl RebootDeleteErrorKind {
    /// Backwards-compatible spelling kept for existing callers.
    #[allow(non_upper_case_globals)]
    pub const ElevationRequired: Self = Self::RequiresElevation;
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("reboot delete error ({code}): {message}")]
pub struct RebootDeleteError {
    pub kind: RebootDeleteErrorKind,
    pub code: i32,
    pub message: String,
}

impl RebootDeleteError {
    pub fn new(kind: RebootDeleteErrorKind, code: i32, message: impl Into<String>) -> Self {
        Self {
            kind,
            code,
            message: message.into(),
        }
    }

    pub fn elevation_required() -> Self {
        Self::new(
            RebootDeleteErrorKind::RequiresElevation,
            ERROR_ACCESS_DENIED_CODE,
            "Locked by another process — restart RBU as Administrator to schedule removal on next reboot",
        )
    }

    pub fn requires_elevation() -> Self {
        Self::elevation_required()
    }

    pub fn not_found() -> Self {
        Self::new(RebootDeleteErrorKind::NotFound, 2, "path no longer exists")
    }

    pub fn is_elevation_required(&self) -> bool {
        self.kind == RebootDeleteErrorKind::RequiresElevation
    }
}

/// Resolves the target of a Windows shortcut.
pub trait ShortcutResolver: Send + Sync {
    fn resolve(&self, shortcut: &Path) -> Result<PathBuf, ShortcutError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("shortcut error {code}: {message}")]
pub struct ShortcutError {
    pub code: i32,
    pub message: String,
}

impl ShortcutError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Small writable seam for backup and manifest files.
pub trait FileWriter: Send + Sync {
    fn create_dir_all(&self, path: &Path) -> io::Result<()>;
    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RealFileWriter;

impl FileWriter for RealFileWriter {
    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path)
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        std::fs::write(path, bytes)
    }
}

/// Verifies the Authenticode signature of an executable.
pub trait SignatureVerifier: Send + Sync {
    fn verify(&self, path: &Path) -> CertificateStatus;
}

/// One product reported by the Windows Installer API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MsiProduct {
    pub product_code: String,
    pub name: Option<String>,
    pub publisher: Option<String>,
    pub version: Option<String>,
    pub install_location: Option<PathBuf>,
    pub install_date: Option<time::Date>,
    pub display_icon: Option<String>,
    pub is_system_component: bool,
}

pub trait MsiProductSource: Send + Sync {
    fn products(&self) -> Result<Vec<MsiProduct>, ProviderError>;
}

/// Normalized data returned by the WinRT package manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppxPackageInfo {
    pub full_name: String,
    pub family_name: String,
    pub name: String,
    pub display_name: Option<String>,
    pub publisher: Option<String>,
    pub version: String,
    pub architecture: Architecture,
    pub install_location: Option<PathBuf>,
    pub install_date: Option<time::Date>,
    pub display_icon: Option<String>,
    pub is_framework: bool,
    pub is_resource_package: bool,
    pub is_bundle: bool,
    pub is_system: bool,
}

pub trait AppxPackageSource: Send + Sync {
    fn packages(&self) -> Result<Vec<AppxPackageInfo>, ProviderError>;

    fn packages_filtered(
        &self,
        _include_frameworks: bool,
    ) -> Result<Vec<AppxPackageInfo>, ProviderError> {
        self.packages()
    }
}

/// One Windows Optional Feature reported by `Win32_OptionalFeature` or a
/// fixture. `enabled` mirrors `InstallState == 1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionalFeatureInfo {
    pub name: String,
    pub caption: Option<String>,
    pub enabled: bool,
}

/// Read-only source of Windows Optional Features.
pub trait OptionalFeatureSource: Send + Sync {
    fn features(&self) -> Result<Vec<OptionalFeatureInfo>, ProviderError>;
}

/// One installed Windows update candidate. `removable` is the platform's
/// uninstallability verdict; permanent Servicing Stack Updates and base OS
/// packages must arrive with `removable == false` or be filtered before this
/// layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsUpdateInfo {
    pub kb: String,
    pub title: Option<String>,
    pub classification: Option<String>,
    pub install_date: Option<time::Date>,
    pub removable: bool,
}

/// Read-only source of installed Windows updates.
pub trait WindowsUpdateSource: Send + Sync {
    fn updates(&self) -> Result<Vec<WindowsUpdateInfo>, ProviderError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ElevationError {
    #[error("elevation was cancelled or denied")]
    Cancelled,
    #[error("elevation failed: {0}")]
    Failed(String),
    #[error("elevated process exited with code {0}")]
    ExitCode(u32),
}

pub trait ElevationService: Send + Sync {
    fn is_elevated(&self) -> bool;
    fn relaunch_elevated(&self, program: &Path, args: &[String]) -> Result<(), ElevationError>;
    fn spawn_elevated(&self, program: &Path, args: &[String]) -> Result<(), ElevationError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("restore point failed with status {code}")]
pub struct RestorePointError {
    pub code: u32,
}

impl RestorePointError {
    pub fn new(code: u32) -> Self {
        Self { code }
    }
}

pub trait RestorePointService: Send + Sync {
    fn create(&self, description: &str) -> Result<(), RestorePointError>;
}

/// Shell-known folder needed for safety and startup discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KnownFolder {
    Desktop,
    Documents,
    StartupUser,
    StartupCommon,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("known folder error {code}: {message}")]
pub struct KnownFolderError {
    pub code: i32,
    pub message: String,
}

impl KnownFolderError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Resolves redirected shell folders such as OneDrive Desktop and Documents.
pub trait KnownFolders: Send + Sync {
    fn path(&self, folder: KnownFolder) -> Result<PathBuf, KnownFolderError>;
}

/// A source of installed applications.
pub trait AppProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn discover(&self) -> Result<Vec<AppEntry>, ProviderError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_error_classifies_bare_and_hresult_sharing_violations() {
        let sharing_codes = [
            ERROR_ACCESS_DENIED_CODE,
            ERROR_SHARING_VIOLATION_CODE as i32,
            ERROR_LOCK_VIOLATION_CODE as i32,
            ERROR_DIR_NOT_EMPTY_CODE as i32,
            HRESULT_ERROR_ACCESS_DENIED as i32,
            HRESULT_ERROR_SHARING_VIOLATION as i32,
            HRESULT_ERROR_LOCK_VIOLATION as i32,
            HRESULT_ERROR_DIR_NOT_EMPTY as i32,
            COPYENGINE_E_SHARING_VIOLATION as i32,
        ];
        for code in sharing_codes {
            assert!(
                RemoveError::new(code, "locked").is_sharing_violation(),
                "code {code:#010x} must be a sharing violation"
            );
        }

        let non_sharing_codes = [0, 2, -1, 0x8007_0002_u32 as i32, 0x8027_0001_u32 as i32];
        for code in non_sharing_codes {
            assert!(
                !RemoveError::new(code, "other").is_sharing_violation(),
                "code {code:#010x} must not be a sharing violation"
            );
        }
    }
}
