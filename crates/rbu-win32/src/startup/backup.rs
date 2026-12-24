//! Make a recovery copy before removing a startup registration.
//! Never execute the copy or overwrite a previous backup.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::time::SystemTime;

use rbu_core::StartupEntry;

pub(super) fn utf16(text: &str) -> Vec<u8> {
    std::iter::once(0xfeff)
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect()
}

pub(super) fn save(
    root: &Path,
    entry: &StartupEntry,
    filename: &str,
    mut source: impl io::Read,
) -> io::Result<()> {
    fs::create_dir_all(root)?;
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let dir = root.join(format!("{stamp}-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let mut copy = File::create_new(dir.join(filename))?;
    io::copy(&mut source, &mut copy)?;
    copy.sync_all()?;
    let mut info = File::create_new(dir.join("entry.txt"))?;
    writeln!(
        info,
        "Name: {}\nLocation: {}\nSource: {}\nEnabled: {}",
        entry.name,
        entry.location,
        entry.source.label(),
        entry.enabled
    )?;
    if entry.source == rbu_core::StartupSource::StartupFolder {
        writeln!(
            info,
            "Original file: {}",
            super::startup_file(entry).display()
        )?;
    }
    info.sync_all()
}
