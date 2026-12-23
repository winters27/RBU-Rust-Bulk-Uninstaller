//! Read-only, metadata-only probes for the background storage scan.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    FileAttributeTagInfo, FileIdInfo, FileStandardInfo, GetDriveTypeW, GetFileAttributesW,
    GetFileInformationByHandleEx, QueryDosDeviceW, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO,
};
use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileUsage {
    /// Volume serial and full file ID for deduplicating hard links within a scan.
    pub id: (u64, u128),
    pub allocated: u64,
    pub logical: u64,
    pub links: u32,
}

fn ordinary_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.contains([':', '\0', '*', '?', '"', '<', '>', '|'])
    {
        return false;
    }
    // DOS device names also work with extensions, e.g. NUL.txt.
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
    {
        return false;
    }
    !stem.split_at_checked(3).is_some_and(|(prefix, suffix)| {
        (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
            && matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
    })
}

// Validate before Path::components can silently remove embedded dot segments.
fn disk_path(path: &Path) -> Option<&str> {
    let text = path.to_str()?;
    let [letter, b':', b'\\' | b'/', ..] = text.as_bytes() else {
        return None;
    };
    let tail = &text[3..];
    (letter.is_ascii_alphabetic()
        && (tail.is_empty() || tail.split_terminator(['\\', '/']).all(ordinary_name)))
    .then_some(text)
}

fn fixed_drive(letter: u8) -> bool {
    let drive = [letter as u16, b':' as u16, 0];
    let mut target = [0u16; 512];
    // SAFETY: drive is NUL-terminated and target is a live output buffer.
    if unsafe { QueryDosDeviceW(PCWSTR(drive.as_ptr()), Some(&mut target)) } == 0 {
        return false;
    }
    // Reject redirected and SUBST drives before probing the root, including
    // aliases that could hide a junction in an otherwise fixed drive.
    let first = target.split(|unit| *unit == 0).next().unwrap_or_default();
    let Ok(device) = String::from_utf16(first) else {
        return false;
    };
    if !device
        .strip_prefix(r"\Device\HarddiskVolume")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a live, NUL-terminated drive root.
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_FIXED }
}

fn allowed_attributes(attributes: u32, directory: bool) -> bool {
    let skip = FILE_ATTRIBUTE_REPARSE_POINT
        | FILE_ATTRIBUTE_DEVICE
        | FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    attributes != 0
        && attributes & skip.0 == 0
        && (attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0) == directory
}

fn open_metadata(path: &Path, directory: bool) -> io::Result<File> {
    let mut flags = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL;
    if directory {
        flags |= FILE_FLAG_BACKUP_SEMANTICS;
    }
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags(flags.0)
        .open(path)?;
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: file owns the handle throughout the call and tag is the exact
    // writable output type for FileAttributeTagInfo.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileAttributeTagInfo,
            (&raw mut tag).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )?;
    }
    if !allowed_attributes(tag.FileAttributes, directory) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

/// Check each component from the root down, stopping before following any
/// redirect. Repeat immediately before enumerating each directory.
pub fn safe_local_dir(path: &Path) -> bool {
    let Some(text) = disk_path(path) else {
        return false;
    };
    if !fixed_drive(text.as_bytes()[0]) {
        return false;
    }
    let mut current = PathBuf::from(&text[..3]);
    // WindowsApps allows a directory attribute query even when opening
    // its parent for a handle is denied. No directory listing is needed.
    let directory = ordinary_directory;
    if !directory(&current) {
        return false;
    }
    text[3..].split_terminator(['\\', '/']).all(|name| {
        current.push(name);
        directory(&current)
    })
}

fn ordinary_directory(p: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: wide holds the NUL-terminated path until the query returns.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    allowed_attributes(attributes, true)
}

/// Only for a direct child discovered under a validated root. Every
/// ancestor has already been checked on descent. Recheck the directory
/// itself immediately before listing, without repeating the volume and
/// ancestor probes for every subdirectory.
pub fn ordinary_child_dir(path: &Path) -> bool {
    path.file_name()
        .and_then(|s| s.to_str())
        .is_some_and(ordinary_name)
        && ordinary_directory(path)
}

// FILE_STAT_BASIC_INFORMATION from ntifs.h. windows 0.62 lacks this
// class. Resolve the export once so older Windows releases can still start.
#[repr(C)]
#[derive(Default)]
struct BasicStat {
    file_id_and_times: [i64; 5],
    allocation: i64,
    length: i64,
    attributes: u32,
    reparse_tag: u32,
    links: u32,
    device_type: u32,
    characteristics: u32,
    reserved: u32,
    volume: u64,
    id: [u8; 16],
}
const _: () = assert!(size_of::<BasicStat>() == 104);

fn by_name(path: &Path) -> Option<FileUsage> {
    use std::os::windows::ffi::OsStrExt;
    use std::sync::OnceLock;
    use windows::core::{s, w};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    type Query = unsafe extern "system" fn(PCWSTR, i32, *mut BasicStat, u32) -> i32;
    static QUERY: OnceLock<Option<Query>> = OnceLock::new();
    // SAFETY: kernel32 stays loaded for the lifetime of the process.
    // Query uses the documented GetFileInformationByName ABI.
    let query = (*QUERY.get_or_init(|| unsafe {
        let module = GetModuleHandleW(w!("kernel32.dll")).ok()?;
        let proc = GetProcAddress(module, s!("GetFileInformationByName"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            Query,
        >(proc))
    }))?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut stat = BasicStat::default();
    // SAFETY: the path stays NUL terminated and FileStatBasicByNameInfo
    // (3) writes one BasicStat into the supplied buffer.
    let ok = unsafe {
        query(
            PCWSTR(wide.as_ptr()),
            3,
            &mut stat,
            size_of::<BasicStat>() as u32,
        )
    };
    let id = u128::from_le_bytes(stat.id);
    (ok != 0
        && allowed_attributes(stat.attributes, false)
        && stat.reparse_tag == 0
        && stat.volume != 0
        && id != 0
        && stat.links > 0
        && stat.allocation >= 0
        && stat.length >= 0)
        .then_some(FileUsage {
            id: (stat.volume, id),
            allocated: stat.allocation as u64,
            logical: stat.length as u64,
            links: stat.links,
        })
}

/// Only for ordinary directory entries under a validated parent. Windows
/// supplies these attributes with the directory listing at no extra I/O.
pub fn listed_file_usage(item: &std::fs::DirEntry) -> io::Result<FileUsage> {
    use std::os::windows::fs::MetadataExt;
    if !allowed_attributes(item.metadata()?.file_attributes(), false) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let path = item.path();
    if !item.file_name().to_str().is_some_and(ordinary_name) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if let Some(info) = by_name(&path) {
        return Ok(info);
    }
    file_usage(&path)
}

/// Measure one direct child of a directory just checked with [safe_local_dir].
/// The caller validates the ancestors once per directory. All file queries
/// use one non-following handle so a rename cannot mix two files' metadata.
pub fn file_usage(path: &Path) -> io::Result<FileUsage> {
    let text = disk_path(path).ok_or(io::ErrorKind::InvalidInput)?;
    if text.ends_with(['\\', '/']) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = open_metadata(path, false)?;
    let handle = HANDLE(file.as_raw_handle());
    let mut standard = FILE_STANDARD_INFO::default();
    let mut identity = FILE_ID_INFO::default();
    // SAFETY: file owns handle throughout both calls. Each class is paired
    // with its corresponding writable struct and the exact buffer length.
    unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileStandardInfo,
            (&raw mut standard).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )?;
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&raw mut identity).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )?;
    }
    let id = u128::from_le_bytes(identity.FileId.Identifier);
    if id == 0
        || identity.VolumeSerialNumber == 0
        || standard.NumberOfLinks == 0
        || standard.DeletePending
        || standard.Directory
        || standard.AllocationSize < 0
        || standard.EndOfFile < 0
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(FileUsage {
        id: (identity.VolumeSerialNumber, id),
        allocated: standard.AllocationSize as u64,
        logical: standard.EndOfFile as u64,
        links: standard.NumberOfLinks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn hard_links_share_identity_and_report_allocation() {
        let root = tempfile::tempdir().unwrap();
        assert!(safe_local_dir(root.path()));
        let path = root.path().join("data.bin");
        let link = root.path().join("alias.bin");
        fs::write(&path, [11u8; 8193]).unwrap();
        fs::hard_link(&path, &link).unwrap();
        let usage = file_usage(&path).unwrap();
        if let Some(fast) = by_name(&path) {
            assert_eq!(fast, usage);
        }
        for item in fs::read_dir(root.path()).unwrap() {
            assert_eq!(listed_file_usage(&item.unwrap()).unwrap(), usage);
        }
        assert_eq!(usage, file_usage(&link).unwrap());
        assert_eq!(usage.logical, 8193);
        assert_eq!(usage.links, 2);
        assert!(usage.allocated > 0);
        assert_ne!(usage.id.1, 0);
        assert!(!safe_local_dir(&path));
        assert!(file_usage(root.path()).is_err());
        let empty = root.path().join("empty");
        File::create(&empty).unwrap();
        let second = file_usage(&empty).unwrap();
        assert_ne!(usage.id, second.id);
        assert_eq!(second.logical, 0);
    }

    #[test]
    fn rejects_ambiguous_paths_before_probing() {
        for path in [
            r"\\server\share",
            r"\\?\C:\Apps",
            r"\\.\PhysicalDrive0",
            r"relative\file",
            r"C:relative",
            r"C:\Apps\.\file",
            r"C:/Apps/../file",
            r"C:\Apps\name:stream",
            r"C:\Apps\bad.\child",
            r"C:\Apps\bad \child",
            r"C:\Apps\Nul.txt",
            r"C:\Apps\com1",
            r"C:\Apps\LPT².sys",
            "C:\\Apps\\name\0tail",
        ] {
            assert!(disk_path(Path::new(path)).is_none(), "{path}");
        }
        assert!(disk_path(Path::new(r"C:\Program Files\App\")).is_some());
    }

    #[test]
    fn rejects_offline_and_redirected_entries() {
        for flag in [
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_ATTRIBUTE_DEVICE,
        ] {
            assert!(!allowed_attributes(flag.0, false));
            assert!(!allowed_attributes(
                (flag | FILE_ATTRIBUTE_DIRECTORY).0,
                true
            ));
        }
    }

    #[test]
    fn rejects_junction_as_root_or_ancestor() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join(r"real\child")).unwrap();
        let result = std::process::Command::new("cmd")
            .current_dir(root.path())
            .args(["/D", "/C", "mklink", "/J", "redirect", "real"])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(safe_local_dir(&root.path().join(r"real\child")));
        assert!(!ordinary_child_dir(&root.path().join("redirect")));
        assert!(!safe_local_dir(&root.path().join("redirect")));
        assert!(!safe_local_dir(&root.path().join(r"redirect\child")));
    }
}
