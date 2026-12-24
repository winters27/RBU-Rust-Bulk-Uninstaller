//! Probe only local drive paths, distinguishing a missing target from an inaccessible one.
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT};
use windows::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE};

#[derive(PartialEq, Eq)]
pub(crate) enum LocalFile {
    Present(PathBuf),
    Missing,
}

pub(crate) fn resolve_local_file(path: &Path, links_left: u8) -> Option<LocalFile> {
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    if parts.next() != Some(Component::RootDir) || !letter.is_ascii_alphabetic() {
        return None;
    }
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a live, NUL-terminated drive root.
    let drive = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
    if !matches!(drive, DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK) {
        return None;
    }
    let mut current = PathBuf::from(format!("{}:\\", letter as char));
    let mut file = false;
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return None;
        };
        let text = name.to_string_lossy();
        if text.contains([':', '\0', '/', '\\']) || text.ends_with(['.', ' ']) {
            return None;
        }
        current.push(name);
        let meta = match current.symlink_metadata() {
            Ok(meta) => meta,
            Err(err) if drive != DRIVE_REMOVABLE && err.kind() == std::io::ErrorKind::NotFound => {
                return Some(LocalFile::Missing)
            }
            Err(_) => return None,
        };
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            let remaining = links_left.checked_sub(1)?;
            let target = current.read_link().ok()?;
            return redirected_file(&current, &target, parts.as_path(), remaining);
        }
        file = meta.is_file();
    }
    file.then_some(LocalFile::Present(current))
}

// Canonicalizing the original path could open a share before its target is checked.
pub(crate) fn redirected_file(
    link: &Path,
    target: &Path,
    tail: &Path,
    links_left: u8,
) -> Option<LocalFile> {
    let mut redirected = match target.components().next()? {
        Component::Prefix(prefix)
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
                && target.is_absolute() =>
        {
            target.to_owned()
        }
        Component::Normal(_) => link.parent()?.join(target),
        _ => return None,
    };
    if !tail.as_os_str().is_empty() {
        redirected.push(tail);
    }
    resolve_local_file(&redirected, links_left)
}
