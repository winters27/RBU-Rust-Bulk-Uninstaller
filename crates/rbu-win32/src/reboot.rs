//! Reboot-scheduled deletion through `MoveFileExW`.
//!
//! `MoveFileExW(path, NULL, MOVEFILE_DELAY_UNTIL_REBOOT)` writes the path into
//! the kernel's pending-rename list, which is replayed before the boot-time
//! services start. It is the only way to remove a file a running process keeps
//! open, and it needs an administrator token.
//!
//! One path per call: a directory survives the reboot only if it is empty by
//! then, so `rbu_core::junk::RebootScheduler` walks the tree and calls this
//! depth-first with every child before its parent. Reparse points are queued as
//! leaves and never traversed by the core walker.

use std::path::{Component, Path, Prefix};

use rbu_core::ports::{ElevationService, RebootDeleteError, RebootDeleteErrorKind, RebootDeleter};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};

use crate::elevation::Win32Elevation;

/// Normal Win32 path limit including the terminating NUL.
const MAX_PATH_UNITS: usize = 260;

/// Actionable message shared with core's cleanup failure report.
const ELEVATION_MESSAGE: &str =
    "Locked by another process — restart RBU as Administrator to schedule removal on next reboot";

#[derive(Debug, Clone, Copy)]
pub struct Win32RebootDeleter {
    /// The process token cannot change while the process lives, so the check
    /// runs once instead of on every path.
    elevated: bool,
}

impl Win32RebootDeleter {
    pub fn new() -> Self {
        Self {
            elevated: Win32Elevation::new().is_elevated(),
        }
    }
}

impl Default for Win32RebootDeleter {
    fn default() -> Self {
        Self::new()
    }
}

impl RebootDeleter for Win32RebootDeleter {
    fn schedule(&self, path: &Path) -> Result<(), RebootDeleteError> {
        if !path.is_absolute() {
            return Err(RebootDeleteError::new(
                RebootDeleteErrorKind::InvalidPath,
                0,
                format!(
                    "scheduling a delete on reboot needs an absolute path, got {}",
                    path.display()
                ),
            ));
        }
        // Probe without following a reparse point: a missing path is distinct
        // from a missing token, while a junction/symlink is queued itself.
        match std::fs::symlink_metadata(path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(RebootDeleteError::new(
                    RebootDeleteErrorKind::NotFound,
                    error.raw_os_error().unwrap_or(2),
                    format!("path no longer exists: {}", path.display()),
                ));
            }
            Err(error) => {
                return Err(RebootDeleteError::new(
                    RebootDeleteErrorKind::Io,
                    error.raw_os_error().unwrap_or(0),
                    error.to_string(),
                ));
            }
        }
        if !self.elevated {
            return Err(RebootDeleteError::requires_elevation());
        }

        let wide = to_wide(path);
        // SAFETY: `wide` is null-terminated and outlives the call. The second
        // argument is NULL because the entry only registers a delete, not a
        // rename, which is what MOVEFILE_DELAY_UNTIL_REBOOT documents.
        let result = unsafe {
            MoveFileExW(
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                MOVEFILE_DELAY_UNTIL_REBOOT,
            )
        };
        result.map_err(|error| {
            let code = normalize_win32_code(error.code().0);
            let kind = kind_for_code(code);
            let message = match kind {
                RebootDeleteErrorKind::RequiresElevation => ELEVATION_MESSAGE.to_owned(),
                RebootDeleteErrorKind::NotFound => {
                    format!("path no longer exists: {}", path.display())
                }
                _ => error.message(),
            };
            RebootDeleteError::new(kind, code, message)
        })
    }
}

fn normalize_win32_code(code: i32) -> i32 {
    let raw = code as u32;
    if raw & 0xFFFF_0000 == 0x8007_0000 {
        (raw & 0xFFFF) as i32
    } else {
        code
    }
}

fn kind_for_code(code: i32) -> RebootDeleteErrorKind {
    match normalize_win32_code(code) {
        // PendingFileRenameOperations lives under HKLM.
        5 => RebootDeleteErrorKind::RequiresElevation,
        2 | 3 => RebootDeleteErrorKind::NotFound,
        _ => RebootDeleteErrorKind::Io,
    }
}

/// Encode a path as UTF-16, using the extended-length namespace for long,
/// traversal-free drive and UNC paths.
///
/// The original path is never normalized or canonicalized: if it contains
/// `.`/`..` components it is passed through unchanged, so any traversal checks
/// performed by the caller stay effective.
fn to_wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    let extended = extended_wide_path(path, units);
    extended.into_iter().chain(std::iter::once(0)).collect()
}

fn extended_wide_path(path: &Path, units: Vec<u16>) -> Vec<u16> {
    if units.len() < MAX_PATH_UNITS {
        return units;
    }
    if path
        .components()
        .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
    {
        return units;
    }
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return units;
    };
    match prefix.kind() {
        Prefix::Disk(_) => {
            let mut wide = Vec::with_capacity(units.len() + 4);
            wide.extend(r"\\?\".encode_utf16());
            wide.extend_from_slice(&units);
            wide
        }
        Prefix::UNC(_, _) => {
            let mut wide = Vec::with_capacity(units.len() + 6);
            wide.extend(r"\\?\UNC\".encode_utf16());
            wide.extend_from_slice(&units[2..]);
            wide
        }
        Prefix::Verbatim(_) | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(_, _) => units,
        _ => units,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str, null_terminated: bool) -> Vec<u16> {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        if null_terminated {
            units.push(0);
        }
        units
    }

    #[test]
    fn a_relative_path_is_rejected_before_anything_else() {
        let error = Win32RebootDeleter { elevated: true }
            .schedule(Path::new(r"relative\file.exe"))
            .expect_err("relative paths cannot be queued for a reboot");

        assert_eq!(error.kind, RebootDeleteErrorKind::InvalidPath);
    }

    #[test]
    fn a_missing_path_is_not_found_not_missing_elevation() {
        let temp = tempfile::TempDir::new().expect("temp dir");
        let error = Win32RebootDeleter { elevated: false }
            .schedule(&temp.path().join("gone.exe"))
            .expect_err("a path that does not exist cannot be queued");

        assert_eq!(error.kind, RebootDeleteErrorKind::NotFound);
        assert!(!error.is_elevation_required());
    }

    #[test]
    fn an_unelevated_process_gets_the_typed_elevation_error() {
        let temp = tempfile::TempDir::new().expect("temp dir");
        let file = temp.path().join("locked.dll");
        std::fs::write(&file, b"dll").expect("write fixture");

        let error = Win32RebootDeleter { elevated: false }
            .schedule(&file)
            .expect_err("an unelevated process cannot queue a reboot delete");

        assert!(error.is_elevation_required());
        assert_eq!(error.kind, RebootDeleteErrorKind::RequiresElevation);
        assert_eq!(error.message, ELEVATION_MESSAGE);
    }

    #[test]
    fn a_reparse_point_reaches_the_elevation_gate_instead_of_being_refused() {
        let temp = tempfile::TempDir::new().expect("temp dir");
        let target = temp.path().join("target.txt");
        std::fs::write(&target, b"keep").expect("target fixture");
        let link = temp.path().join("link.txt");
        if std::os::windows::fs::symlink_file(&target, &link).is_err() {
            return; // Creating symlinks needs privilege on some machines.
        }

        let error = Win32RebootDeleter { elevated: false }
            .schedule(&link)
            .expect_err("unelevated call must stop before MoveFileExW");

        assert!(error.is_elevation_required());
        assert_eq!(error.kind, RebootDeleteErrorKind::RequiresElevation);
    }

    #[test]
    fn access_denied_codes_require_elevation_in_both_forms() {
        assert_eq!(kind_for_code(5), RebootDeleteErrorKind::RequiresElevation);
        assert_eq!(
            kind_for_code(0x8007_0005_u32 as i32),
            RebootDeleteErrorKind::RequiresElevation
        );
    }

    #[test]
    fn not_found_codes_are_distinct_from_other_io_errors() {
        for code in [2, 3, 0x8007_0002_u32 as i32, 0x8007_0003_u32 as i32] {
            assert_eq!(kind_for_code(code), RebootDeleteErrorKind::NotFound);
        }
    }

    #[test]
    fn non_access_denied_codes_are_io() {
        assert_eq!(kind_for_code(32), RebootDeleteErrorKind::Io);
        assert_eq!(
            kind_for_code(0x8007_0020_u32 as i32),
            RebootDeleteErrorKind::Io
        );
        assert_eq!(kind_for_code(1), RebootDeleteErrorKind::Io);
    }

    #[test]
    fn short_paths_keep_the_original_wide_encoding() {
        let path = Path::new(r"C:\Program Files\Demo\app.exe");
        assert_eq!(to_wide(path), utf16(r"C:\Program Files\Demo\app.exe", true));
    }

    #[test]
    fn long_drive_paths_get_the_extended_prefix() {
        let long = format!(r"C:\{}", vec!["long-folder"; 30].join(r"\"));
        assert!(long.len() + 1 > MAX_PATH_UNITS);

        let expected = format!(r"\\?\{long}");
        assert_eq!(to_wide(Path::new(&long)), utf16(&expected, true));
    }

    #[test]
    fn long_unc_paths_get_the_extended_unc_prefix() {
        let tail = vec!["long-folder"; 30].join(r"\");
        let long = format!(r"\\server\share\{tail}");
        assert!(long.len() + 1 > MAX_PATH_UNITS);

        let expected = format!(r"\\?\UNC\server\share\{tail}");
        assert_eq!(to_wide(Path::new(&long)), utf16(&expected, true));
    }

    #[test]
    fn long_paths_with_traversal_are_never_rewritten() {
        let tail = vec!["long-folder"; 30].join(r"\");
        let long = format!(r"C:\{tail}\..\target.dll");
        assert!(long.len() + 1 > MAX_PATH_UNITS);

        let wide = to_wide(Path::new(&long));
        assert_eq!(wide, utf16(&long, true));
        assert!(wide[..4] != utf16(r"\\?\C", false)[..]);
    }

    #[test]
    fn already_extended_long_paths_are_not_double_prefixed() {
        let tail = vec!["long-folder"; 30].join(r"\");
        let long = format!(r"\\?\C:\{tail}");
        assert!(long.len() + 1 > MAX_PATH_UNITS);

        assert_eq!(to_wide(Path::new(&long)), utf16(&long, true));
    }
}
