//! Authenticode verification with an in-memory and on-disk result cache.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use rbu_core::model::CertificateStatus;
use rbu_core::ports::SignatureVerifier;
use rbu_core::util::normalize_path_key;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    HANDLE, HWND, TRUST_E_NOSIGNATURE, TRUST_E_PROVIDER_UNKNOWN, TRUST_E_SUBJECT_FORM_UNKNOWN,
};
use windows::Win32::Security::WinTrust::{
    WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
    WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_NONE,
    WTD_REVOKE_NONE, WTD_STATEACTION_IGNORE, WTD_UI_NONE,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CachedSignature {
    len: u64,
    modified_nanos: u128,
    status: CertificateStatus,
}

/// WinVerifyTrust-backed verifier with in-memory + optional on-disk cache.
#[derive(Debug, Default)]
pub struct Win32SignatureVerifier {
    cache: Mutex<HashMap<String, CachedSignature>>,
    cache_path: Option<PathBuf>,
    dirty: AtomicBool,
}

impl Win32SignatureVerifier {
    pub fn new() -> Self {
        let cache_path = rbu_core::footprint::signature_cache_path();
        Self::with_cache_path(cache_path)
    }

    pub fn with_cache_path(cache_path: Option<PathBuf>) -> Self {
        let cache = cache_path.as_deref().map(load_cache).unwrap_or_default();
        Self {
            cache: Mutex::new(cache),
            cache_path,
            dirty: AtomicBool::new(false),
        }
    }

    pub fn flush(&self) {
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let Some(path) = self.cache_path.as_deref() else {
            return;
        };
        if let Ok(cache) = self.cache.lock() {
            save_cache(path, &cache);
        }
    }
}

impl Drop for Win32SignatureVerifier {
    fn drop(&mut self) {
        self.flush();
    }
}

impl SignatureVerifier for Win32SignatureVerifier {
    fn verify(&self, path: &Path) -> CertificateStatus {
        let Ok(meta) = std::fs::metadata(path) else {
            return CertificateStatus::Unchecked;
        };
        if !meta.is_file() {
            return CertificateStatus::Unchecked;
        }
        let len = meta.len();
        let modified_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        let key = normalize_path_key(path);

        if let Ok(cache) = self.cache.lock() {
            if let Some(entry) = cache.get(&key) {
                if entry.len == len && entry.modified_nanos == modified_nanos {
                    return entry.status;
                }
            }
        }

        let status = verify_file(path);
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(
                key,
                CachedSignature {
                    len,
                    modified_nanos,
                    status,
                },
            );
            self.dirty.store(true, Ordering::Release);
        }
        status
    }
}

fn load_cache(path: &Path) -> HashMap<String, CachedSignature> {
    let Ok(contents) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    let mut map = HashMap::new();
    for line in contents.lines() {
        let mut parts = line.split('\t');
        let (Some(len_s), Some(mtime_s), Some(status_s), Some(key)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let (Ok(len), Ok(modified_nanos), Some(status)) = (
            len_s.parse::<u64>(),
            mtime_s.parse::<u128>(),
            parse_status(status_s),
        ) else {
            continue;
        };
        map.insert(
            key.to_string(),
            CachedSignature {
                len,
                modified_nanos,
                status,
            },
        );
    }
    map
}

fn save_cache(path: &Path, cache: &HashMap<String, CachedSignature>) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut out = String::with_capacity(cache.len() * 96);
    for (key, entry) in cache {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            entry.len,
            entry.modified_nanos,
            status_code(entry.status),
            key
        ));
    }
    let _ = std::fs::write(path, out);
}

fn status_code(status: CertificateStatus) -> u8 {
    match status {
        CertificateStatus::Valid => 1,
        CertificateStatus::Invalid => 2,
        CertificateStatus::Unsigned => 3,
        CertificateStatus::Unchecked => 0,
    }
}

fn parse_status(code: &str) -> Option<CertificateStatus> {
    match code {
        "1" => Some(CertificateStatus::Valid),
        "2" => Some(CertificateStatus::Invalid),
        "3" => Some(CertificateStatus::Unsigned),
        "0" => Some(CertificateStatus::Unchecked),
        _ => None,
    }
}

fn verify_file(path: &Path) -> CertificateStatus {
    let path_wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(path_wide.as_ptr()),
        hFile: HANDLE(std::ptr::null_mut()),
        pgKnownSubject: std::ptr::null_mut(),
    };

    let mut trust_data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut file_info,
        },
        dwStateAction: WTD_STATEACTION_IGNORE,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE,
        ..Default::default()
    };

    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: the file path stays alive for the call, `trust_data` points at a
    // valid WINTRUST_FILE_INFO, and no UI or state handle is requested.
    let status = unsafe {
        WinVerifyTrust(
            HWND(std::ptr::null_mut()),
            &mut action,
            &mut trust_data as *mut _ as *mut c_void,
        )
    };

    classify(status)
}

fn classify(status: i32) -> CertificateStatus {
    if status == 0 {
        return CertificateStatus::Valid;
    }
    // These three TrustVerify results mean "there is no signature to verify",
    // not "the signature is broken".
    if [
        TRUST_E_NOSIGNATURE,
        TRUST_E_SUBJECT_FORM_UNKNOWN,
        TRUST_E_PROVIDER_UNKNOWN,
    ]
    .iter()
    .any(|expected| status as u32 == expected.0 as u32)
    {
        CertificateStatus::Unsigned
    } else {
        CertificateStatus::Invalid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_trust_statuses() {
        assert_eq!(classify(0), CertificateStatus::Valid);
        assert_eq!(classify(TRUST_E_NOSIGNATURE.0), CertificateStatus::Unsigned);
        assert_eq!(
            classify(TRUST_E_SUBJECT_FORM_UNKNOWN.0),
            CertificateStatus::Unsigned
        );
        assert_eq!(
            classify(TRUST_E_PROVIDER_UNKNOWN.0),
            CertificateStatus::Unsigned
        );
        assert_eq!(classify(0x8009_6010u32 as i32), CertificateStatus::Invalid);
    }

    #[test]
    fn missing_file_is_unchecked_and_is_not_cached_as_invalid() {
        let verifier = Win32SignatureVerifier::with_cache_path(None);
        assert_eq!(
            verifier.verify(Path::new(r"C:\does-not-exist-rbu\missing.exe")),
            CertificateStatus::Unchecked
        );
    }

    #[test]
    fn on_disk_cache_roundtrips_and_invalidates_on_size_change() {
        // A per-test TempDir keeps parallel/repeated runs from sharing a cache
        // file. The verifier's Drop flush runs before TempDir cleanup because
        // it is declared later in this scope.
        let temp = tempfile::tempdir().expect("temp dir");
        let target = temp.path().join("dummy.exe");
        std::fs::write(&target, b"hello").unwrap();
        let cache_file = temp.path().join("sig-cache.v1");

        let meta = std::fs::metadata(&target).unwrap();
        let mtime = meta
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let mut seed = HashMap::new();
        seed.insert(
            normalize_path_key(&target),
            CachedSignature {
                len: meta.len(),
                modified_nanos: mtime,
                status: CertificateStatus::Valid,
            },
        );
        save_cache(&cache_file, &seed);
        assert!(cache_file.is_file(), "seed cache must be written");

        let verifier = Win32SignatureVerifier::with_cache_path(Some(cache_file.clone()));
        assert_eq!(verifier.verify(&target), CertificateStatus::Valid);

        // A different file length is a deterministic invalidation input: it
        // cannot collide with a timestamps-only comparison, so the dummy bytes
        // are re-verified as Unsigned/Invalid.
        std::fs::write(&target, b"hello world!").unwrap();
        assert_ne!(verifier.verify(&target), CertificateStatus::Valid);
    }
}
