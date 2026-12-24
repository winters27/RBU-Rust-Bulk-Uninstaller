//! UTF-16 `.reg` export written before any registry deletion.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::ports::{
    FileWriter, RegistryData, RegistryError, RegistryHive, RegistryKey, RegistryReader,
    RegistryValue, RegistryValueKind, RegistryView,
};
use crate::util::stable_path_id;

const MAX_KEYS: usize = 20_000;

#[derive(Debug, Clone, Serialize)]
pub struct BackupEntry {
    pub hive: RegistryHive,
    pub view: RegistryView,
    pub key: String,
    pub file: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupManifest {
    pub created_unix: i64,
    pub entries: Vec<BackupEntry>,
}

#[derive(Debug, Clone)]
pub struct RegistryBackup {
    pub directory: PathBuf,
    pub entries: Vec<BackupEntry>,
}

impl RegistryBackup {
    /// Serialize every tree into memory, then write the files. A read error
    /// aborts before anything is written, so cleanup can abort with no deletion.
    pub fn build(
        reader: &dyn RegistryReader,
        writer: &dyn FileWriter,
        backup_root: &Path,
        keys: &[RegistryKey],
    ) -> Result<Self, RegistryError> {
        Self::build_reviewed(reader, writer, backup_root, keys, &[])
    }

    pub(super) fn build_reviewed(
        reader: &dyn RegistryReader,
        writer: &dyn FileWriter,
        backup_root: &Path,
        keys: &[RegistryKey],
        registrations: &[(&RegistryKey, Option<&RegistryValue>)],
    ) -> Result<Self, RegistryError> {
        let created_unix = time::OffsetDateTime::now_utc().unix_timestamp();
        let mut files = Vec::new();
        let mut entries = Vec::new();
        for key in keys {
            let mut lines = String::from("Windows Registry Editor Version 5.00\r\n\r\n");
            let mut key_count = 0;
            export_tree(reader, key, &mut lines, &mut key_count)?;
            // Keys and view tags come from the registry, so the file name must
            // be derived only from the path-safe stable hash.
            let name = format!(
                "{}.reg",
                stable_path_id(
                    "backup",
                    &[&key.path, hive_tag(key.hive), view_tag(key.view)]
                )
            );
            files.push((backup_root.join(&name), encode_reg(&lines)));
            entries.push(BackupEntry {
                hive: key.hive,
                view: key.view,
                key: key.path.clone(),
                file: name,
                note: "REG_EXPAND_SZ values are exported already expanded".into(),
            });
        }
        // Never export an entire shared key for one broken value. These
        // snapshots contain either the exact reviewed REG_SZ or an empty key.
        for &(key, value) in registrations {
            let mut lines = format!(
                "Windows Registry Editor Version 5.00\r\n\r\n[{}]\r\n",
                registry_path(key)
            );
            let leaf = value.map_or("", |v| v.name.as_str());
            if let Some(value) = value {
                write_value(&mut lines, value);
            }
            lines.push_str("\r\n");
            let name = format!(
                "{}.reg",
                stable_path_id("registration", &[hive_tag(key.hive), &key.path, leaf])
            );
            files.push((backup_root.join(&name), encode_reg(&lines)));
            entries.push(BackupEntry {
                hive: key.hive,
                view: key.view,
                key: key.path.clone(),
                file: name,
                note: value.map_or_else(
                    || "Empty app key".to_string(),
                    |_| format!("Only value {leaf}"),
                ),
            });
        }
        let manifest = BackupManifest {
            created_unix,
            entries: entries.clone(),
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|error| RegistryError::new(-1, error.to_string()))?;

        writer
            .create_dir_all(backup_root)
            .map_err(|error| RegistryError::new(-2, error.to_string()))?;
        for (path, bytes) in files {
            writer
                .write(&path, &bytes)
                .map_err(|error| RegistryError::new(-3, error.to_string()))?;
        }
        writer
            .write(&backup_root.join("manifest.json"), &manifest_bytes)
            .map_err(|error| RegistryError::new(-4, error.to_string()))?;

        Ok(Self {
            directory: backup_root.to_path_buf(),
            entries,
        })
    }
}

fn export_tree(
    reader: &dyn RegistryReader,
    key: &RegistryKey,
    output: &mut String,
    count: &mut usize,
) -> Result<(), RegistryError> {
    *count += 1;
    if *count > MAX_KEYS {
        return Err(RegistryError::new(
            -5,
            "registry tree exceeds backup key limit",
        ));
    }
    write!(output, "[{}]\r\n", registry_path(key))
        .map_err(|error| RegistryError::new(-6, error.to_string()))?;
    for value in reader.values(key)? {
        write_value(output, &value);
    }
    output.push_str("\r\n");

    let mut children = reader.subkeys(key)?;
    children.sort();
    for child in children {
        export_tree(reader, &key.child(&child), output, count)?;
    }
    Ok(())
}

fn write_value(output: &mut String, value: &RegistryValue) {
    if value.name.is_empty() {
        output.push('@');
    } else {
        output.push('"');
        output.push_str(&escape_string(&value.name));
        output.push('"');
    }
    output.push('=');
    match &value.data {
        RegistryData::String(text) => {
            if value.kind == RegistryValueKind::ExpandString {
                output.push_str("hex(2):");
                output.push_str(&hex_utf16(text, true));
            } else {
                output.push('"');
                output.push_str(&escape_string(text));
                output.push('"');
            }
        }
        RegistryData::Dword(number) => {
            output.push_str(&format!("dword:{number:08x}"));
        }
        RegistryData::Qword(number) => {
            output.push_str("hex(b):");
            output.push_str(&hex_bytes(&number.to_le_bytes()));
        }
        RegistryData::MultiString(values) => {
            output.push_str("hex(7):");
            output.push_str(&hex_utf16_multi(values));
        }
        RegistryData::Binary(bytes) => {
            output.push_str("hex:");
            output.push_str(&hex_bytes(bytes));
        }
    }
    output.push_str("\r\n");
}

fn escape_string(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

fn hex_bytes(bytes: &[u8]) -> String {
    let parts: Vec<String> = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    wrap_hex(&parts)
}

fn hex_utf16(text: &str, null_terminated: bool) -> String {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    if null_terminated {
        units.push(0);
    }
    let parts: Vec<String> = units
        .iter()
        .flat_map(|unit| unit.to_le_bytes())
        .map(|byte| format!("{byte:02x}"))
        .collect();
    wrap_hex(&parts)
}

fn hex_utf16_multi(values: &[String]) -> String {
    let mut units: Vec<u16> = Vec::new();
    for value in values {
        units.extend(value.encode_utf16());
        units.push(0);
    }
    units.push(0);
    let parts: Vec<String> = units
        .iter()
        .flat_map(|unit| unit.to_le_bytes())
        .map(|byte| format!("{byte:02x}"))
        .collect();
    wrap_hex(&parts)
}

fn wrap_hex(parts: &[String]) -> String {
    let mut output = String::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        if index > 0 && index % 25 == 0 {
            output.push_str("\\\r\n  ");
        }
        output.push_str(part);
    }
    output
}

fn encode_reg(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xfe];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

fn registry_path(key: &RegistryKey) -> String {
    let mut path = key.path.clone();
    if key.hive == RegistryHive::Hklm && key.view == RegistryView::Native32 {
        // Native32 keys are stored logically without WOW6432Node; the export
        // must name the physical key or restoring it would hit the 64-bit view.
        if let Some(rest) = path
            .get(..9)
            .filter(|prefix| prefix.eq_ignore_ascii_case("Software\\"))
            .map(|_| &path[9..])
        {
            if !rest
                .get(..12)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("WOW6432Node\\"))
            {
                path = format!("{}\\WOW6432Node\\{}", &path[..8], rest);
            }
        }
    }
    format!("{}\\{}", hive_tag(key.hive), path)
}

fn hive_tag(hive: RegistryHive) -> &'static str {
    match hive {
        RegistryHive::Hklm => "HKEY_LOCAL_MACHINE",
        RegistryHive::Hkcu => "HKEY_CURRENT_USER",
    }
}

fn view_tag(view: RegistryView) -> &'static str {
    match view {
        RegistryView::Native64 => "64",
        RegistryView::Native32 => "32",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{dword_value, string_value, MockRegistry};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MemoryWriter {
        files: Arc<Mutex<std::collections::HashMap<PathBuf, Vec<u8>>>>,
    }

    impl FileWriter for MemoryWriter {
        fn create_dir_all(&self, _path: &Path) -> std::io::Result<()> {
            Ok(())
        }

        fn write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
            self.files
                .lock()
                .unwrap()
                .insert(path.to_path_buf(), bytes.to_vec());
            Ok(())
        }
    }

    #[test]
    fn exports_utf16_reg_with_defaults_and_types() {
        let key = RegistryKey::new(
            RegistryHive::Hklm,
            RegistryView::Native64,
            r"SOFTWARE\Acme\App",
        );
        let child = key.child("Sub");
        let registry = MockRegistry::new()
            .with_key(
                key.clone(),
                vec![
                    string_value("DisplayName", "Acme \"App\""),
                    dword_value("Flag", 7),
                    RegistryValue {
                        name: String::new(),
                        kind: RegistryValueKind::String,
                        data: RegistryData::String("default".into()),
                    },
                ],
            )
            .with_key(child, vec![]);
        let writer = MemoryWriter::default();
        let backup = RegistryBackup::build(
            &registry,
            &writer,
            Path::new(r"C:\Backup\1"),
            std::slice::from_ref(&key),
        )
        .unwrap();
        assert_eq!(backup.entries.len(), 1);
        let files = writer.files.lock().unwrap();
        let reg = files
            .iter()
            .find(|(path, _)| path.extension().is_some_and(|ext| ext == "reg"))
            .map(|(_, bytes)| bytes)
            .unwrap();
        assert_eq!(&reg[..2], &[0xff, 0xfe]);
        let text = String::from_utf16(
            &reg[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(text.contains(r#"[HKEY_LOCAL_MACHINE\SOFTWARE\Acme\App]"#));
        assert!(text.contains(r#""DisplayName"="Acme \"App\"""#));
        assert!(text.contains(r#""Flag"=dword:00000007"#));
        assert!(text.contains("@=\"default\""));
        assert!(text.contains(r#"[HKEY_LOCAL_MACHINE\SOFTWARE\Acme\App\Sub]"#));
    }

    #[test]
    fn read_failure_aborts_before_writes() {
        let key = RegistryKey::new(RegistryHive::Hkcu, RegistryView::Native64, r"Software\Acme");
        let registry =
            MockRegistry::new().with_failure(key.clone(), RegistryError::new(5, "access denied"));
        let writer = MemoryWriter::default();
        let error =
            RegistryBackup::build(&registry, &writer, Path::new(r"C:\Backup"), &[key]).unwrap_err();
        assert_eq!(error.code, 5);
        assert!(writer.files.lock().unwrap().is_empty());
    }

    fn reg_text(files: &std::collections::HashMap<PathBuf, Vec<u8>>) -> String {
        let bytes = files
            .iter()
            .find(|(path, _)| path.extension().is_some_and(|ext| ext == "reg"))
            .map(|(_, bytes)| bytes)
            .unwrap();
        String::from_utf16(
            &bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }

    #[test]
    fn hklm_native32_export_names_wow6432node_key() {
        let key = RegistryKey::new(
            RegistryHive::Hklm,
            RegistryView::Native32,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Gone",
        );
        let registry = MockRegistry::new().with_key(key.clone(), vec![]);
        let writer = MemoryWriter::default();
        RegistryBackup::build(&registry, &writer, Path::new(r"C:\Backup"), &[key]).unwrap();
        let text = reg_text(&writer.files.lock().unwrap());
        assert!(text.contains(
            r"[HKEY_LOCAL_MACHINE\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Gone]"
        ));
    }

    #[test]
    fn hkcu_native32_export_stays_in_shared_software_view() {
        let key = RegistryKey::new(
            RegistryHive::Hkcu,
            RegistryView::Native32,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Gone",
        );
        let registry = MockRegistry::new().with_key(key.clone(), vec![]);
        let writer = MemoryWriter::default();
        RegistryBackup::build(&registry, &writer, Path::new(r"C:\Backup"), &[key]).unwrap();
        let text = reg_text(&writer.files.lock().unwrap());
        assert!(text.contains(
            r"[HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Uninstall\Gone]"
        ));
        assert!(!text.contains("HKEY_CURRENT_USER\\Software\\WOW6432Node"));
    }

    #[test]
    fn expand_string_is_exported_as_hex_two() {
        let key = RegistryKey::new(RegistryHive::Hkcu, RegistryView::Native64, r"Software\Acme");
        let registry = MockRegistry::new().with_key(
            key.clone(),
            vec![RegistryValue {
                name: "Path".into(),
                kind: RegistryValueKind::ExpandString,
                data: RegistryData::String(r"C:\Expanded".into()),
            }],
        );
        let writer = MemoryWriter::default();
        RegistryBackup::build(&registry, &writer, Path::new(r"C:\Backup"), &[key]).unwrap();
        let files = writer.files.lock().unwrap();
        let reg = files
            .iter()
            .find(|(path, _)| path.extension().is_some_and(|ext| ext == "reg"))
            .map(|(_, bytes)| bytes)
            .unwrap();
        let text = String::from_utf16(
            &reg[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(text.contains("\"Path\"=hex(2):"));
    }

    #[test]
    fn qword_is_exported_as_eight_bytes() {
        let key = RegistryKey::new(RegistryHive::Hkcu, RegistryView::Native64, r"Software\Acme");
        let registry = MockRegistry::new().with_key(
            key.clone(),
            vec![RegistryValue {
                name: "Big".into(),
                kind: RegistryValueKind::Qword,
                data: RegistryData::Qword(7),
            }],
        );
        let writer = MemoryWriter::default();
        RegistryBackup::build(&registry, &writer, Path::new(r"C:\Backup"), &[key]).unwrap();
        let files = writer.files.lock().unwrap();
        let reg = files
            .iter()
            .find(|(path, _)| path.extension().is_some_and(|ext| ext == "reg"))
            .map(|(_, bytes)| bytes)
            .unwrap();
        let text = String::from_utf16(
            &reg[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(text.contains("\"Big\"=hex(b):07,00,00,00,00,00,00,00"));
    }
}
