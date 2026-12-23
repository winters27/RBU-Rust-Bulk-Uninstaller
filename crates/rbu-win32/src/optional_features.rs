//! Read enabled Windows Optional Features through the in-box WMI provider.
//!
//! `Win32_OptionalFeature` is available to standard users, so feature discovery
//! never needs UAC. The COM interfaces are called through their documented
//! vtables instead of a generated WMI feature so the crate keeps its existing
//! `windows` feature set.

use std::ffi::c_void;
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use rbu_core::ports::{OptionalFeatureInfo, OptionalFeatureSource};
use rbu_core::ProviderError;
use windows::core::{IUnknown, Interface, BSTR, GUID, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoSetProxyBlanket, CoTaskMemFree, CLSCTX_INPROC_SERVER, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Variant::{VariantClear, VariantToStringAlloc, VARIANT};

use crate::com;

const WBEM_LOCATOR_CLSID: GUID = GUID::from_u128(0x4590f811_1d3a_11d0_891f_00aa004b2e24);
const WBEM_FLAG_RETURN_IMMEDIATELY: i32 = 0x10;
const WBEM_FLAG_FORWARD_ONLY: i32 = 0x20;
const QUERY_TIMEOUT: Duration = Duration::from_millis(6000);
const NEXT_TIMEOUT_MS: i32 = 5000;
const CACHE_TTL: Duration = Duration::from_secs(30);

struct CachedFeatures {
    fetched_at: Instant,
    features: Vec<OptionalFeatureInfo>,
}

static FEATURE_CACHE: Mutex<Option<CachedFeatures>> = Mutex::new(None);

#[repr(C)]
struct IUnknownVtable {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

type ConnectServerFn = unsafe extern "system" fn(
    *mut c_void,
    *const u16,
    *const u16,
    *const u16,
    *const u16,
    i32,
    *const u16,
    *mut c_void,
    *mut *mut c_void,
) -> i32;

#[repr(C)]
struct WbemLocatorVtable {
    base: IUnknownVtable,
    connect_server: ConnectServerFn,
}

type ExecQueryFn = unsafe extern "system" fn(
    *mut c_void,
    *const u16,
    *const u16,
    i32,
    *mut c_void,
    *mut *mut c_void,
) -> i32;

#[repr(C)]
struct WbemServicesVtable {
    base: IUnknownVtable,
    // OpenNamespace, CancelAsyncCall, QueryObjectSink, GetObject, GetObjectAsync,
    // PutClass, PutClassAsync, DeleteClass, DeleteClassAsync, CreateClassEnum,
    // CreateClassEnumAsync, PutInstance, PutInstanceAsync, DeleteInstance,
    // DeleteInstanceAsync, CreateInstanceEnum, CreateInstanceEnumAsync.
    before_exec_query: [usize; 17],
    exec_query: ExecQueryFn,
}

type NextFn = unsafe extern "system" fn(*mut c_void, i32, u32, *mut *mut c_void, *mut u32) -> i32;

#[repr(C)]
struct EnumWbemClassObjectVtable {
    base: IUnknownVtable,
    reset: usize,
    next: NextFn,
}

type GetPropertyFn = unsafe extern "system" fn(
    *mut c_void,
    *const u16,
    i32,
    *mut VARIANT,
    *mut i32,
    *mut i32,
) -> i32;

#[repr(C)]
struct WbemClassObjectVtable {
    base: IUnknownVtable,
    get_qualifier_set: usize,
    get: GetPropertyFn,
}

struct OwnedCom(*mut c_void);

impl Drop for OwnedCom {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from a successful COM call and is
            // released exactly once when this guard drops. The vtable slot is
            // IUnknown::Release at offset 2.
            unsafe {
                let vtable = *(self.0 as *const *const IUnknownVtable);
                ((*vtable).release)(self.0);
            }
        }
    }
}

/// In-box WMI adapter for `Win32_OptionalFeature`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32OptionalFeatures;

impl Win32OptionalFeatures {
    pub fn new() -> Self {
        Self
    }
}

impl OptionalFeatureSource for Win32OptionalFeatures {
    fn features(&self) -> Result<Vec<OptionalFeatureInfo>, ProviderError> {
        if let Some(features) = cached_features() {
            return Ok(features);
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("rbu-wmi-optional-features".into())
            .spawn(move || {
                let result = com::init_apartment()
                    .map_err(|error| ProviderError::new("windows-feature", error))
                    .and_then(|_guard| query_optional_features());
                let _ = sender.send(result);
            })
            .map_err(|error| {
                ProviderError::new(
                    "windows-feature",
                    format!("failed to start WMI feature query: {error}"),
                )
            })?;

        match receiver.recv_timeout(QUERY_TIMEOUT) {
            Ok(result) => {
                if let Ok(features) = &result {
                    cache_features(features.clone());
                }
                result
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(ProviderError::new(
                "windows-feature",
                "WMI optional feature query timed out",
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(ProviderError::new(
                "windows-feature",
                "WMI optional feature query ended unexpectedly",
            )),
        }
    }
}

fn cached_features() -> Option<Vec<OptionalFeatureInfo>> {
    let guard = FEATURE_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.as_ref().and_then(|cached| {
        (cached.fetched_at.elapsed() < CACHE_TTL).then(|| cached.features.clone())
    })
}

fn cache_features(features: Vec<OptionalFeatureInfo>) {
    let mut guard = FEATURE_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = Some(CachedFeatures {
        fetched_at: Instant::now(),
        features,
    });
}

fn query_optional_features() -> Result<Vec<OptionalFeatureInfo>, ProviderError> {
    // SAFETY: standard in-proc COM activation of the documented WMI locator
    // class; no outer interface is supplied and the returned IUnknown is owned.
    let locator_unknown: IUnknown =
        unsafe { CoCreateInstance(&WBEM_LOCATOR_CLSID, None::<&IUnknown>, CLSCTX_INPROC_SERVER) }
            .map_err(|error| ProviderError::new("windows-feature", error.message()))?;
    let locator = OwnedCom(locator_unknown.into_raw());

    let namespace = BSTR::from(r"ROOT\CIMV2");
    let mut services = std::ptr::null_mut();
    // SAFETY: `locator` is a live IWbemLocator; all optional BSTR pointers are
    // null and `services` is a valid out pointer. The vtable's first method
    // after IUnknown is ConnectServer.
    let hr = unsafe {
        let vtable = *(locator.0 as *const *const WbemLocatorVtable);
        ((*vtable).connect_server)(
            locator.0,
            namespace.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            std::ptr::null_mut(),
            &mut services,
        )
    };
    if failed(hr) {
        return Err(wmi_error("ConnectServer", hr));
    }
    let services = OwnedCom(services);
    // SAFETY: `services` is a live interface pointer; ManuallyDrop borrows it
    // only for CoSetProxyBlanket, and OwnedCom retains the single ownership.
    let proxy = std::mem::ManuallyDrop::new(unsafe { IUnknown::from_raw(services.0) });
    // SAFETY: the COM call applies standard local WMI impersonation to the
    // proxy; no optional auth identity pointer is supplied.
    unsafe {
        CoSetProxyBlanket(
            &*proxy,
            10, // RPC_C_AUTHN_WINNT
            0,  // RPC_C_AUTHZ_NONE
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
    }
    .map_err(|error| ProviderError::new("windows-feature", error.message()))?;

    let language = BSTR::from("WQL");
    let query = BSTR::from("SELECT Name, Caption, InstallState FROM Win32_OptionalFeature");
    let mut enumerator = std::ptr::null_mut();
    // SAFETY: `services` is a live IWbemServices and the query BSTRs live
    // through the call. ExecQuery is the 18th method after IUnknown (17
    // methods before it), and `enumerator` is a valid out pointer.
    let hr = unsafe {
        let vtable = *(services.0 as *const *const WbemServicesVtable);
        ((*vtable).exec_query)(
            services.0,
            language.as_ptr(),
            query.as_ptr(),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            std::ptr::null_mut(),
            &mut enumerator,
        )
    };
    if failed(hr) {
        return Err(wmi_error("ExecQuery", hr));
    }
    let enumerator = OwnedCom(enumerator);

    let mut features = Vec::new();
    loop {
        let mut object = std::ptr::null_mut();
        let mut returned = 0u32;
        // SAFETY: `enumerator` is a live IEnumWbemClassObject, and `object` /
        // `returned` are valid out pointers.
        let hr = unsafe {
            let vtable = *(enumerator.0 as *const *const EnumWbemClassObjectVtable);
            ((*vtable).next)(enumerator.0, NEXT_TIMEOUT_MS, 1, &mut object, &mut returned)
        };
        if failed(hr) {
            return Err(wmi_error("Next", hr));
        }
        if hr != 0 || returned == 0 || object.is_null() {
            break;
        }
        let object = OwnedCom(object);
        let Some(name) = read_property(object.0, "Name")? else {
            continue;
        };
        let state = read_property(object.0, "InstallState")?
            .and_then(|value| value.trim().parse::<i32>().ok());
        features.push(OptionalFeatureInfo {
            name,
            caption: read_property(object.0, "Caption")?,
            enabled: state == Some(1),
        });
    }
    Ok(features)
}

fn read_property(object: *mut c_void, name: &str) -> Result<Option<String>, ProviderError> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut value = VARIANT::default();
    // SAFETY: `object` is a live IWbemClassObject; `wide` is a null-terminated
    // property name for the duration of the call, and `value` is a valid out
    // pointer. IWbemClassObject::Get is the second method after IUnknown.
    let hr = unsafe {
        let vtable = *(object as *const *const WbemClassObjectVtable);
        ((*vtable).get)(
            object,
            wide.as_ptr(),
            0,
            &mut value,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if failed(hr) {
        // A missing optional property is not a query failure.
        return Ok(None);
    }
    // SAFETY: `value` was initialized by Get; conversion allocates a PWSTR
    // that is freed with CoTaskMemFree, then VariantClear releases any BSTR.
    let text = unsafe {
        let converted = VariantToStringAlloc(&value).ok().and_then(|text| {
            let string = text.to_string().ok();
            CoTaskMemFree(Some(text.0 as *const c_void));
            string
        });
        let _ = VariantClear(&mut value);
        converted
    };
    Ok(text.filter(|text| !text.trim().is_empty()))
}

fn failed(hr: i32) -> bool {
    hr < 0
}

fn wmi_error(operation: &str, hr: i32) -> ProviderError {
    ProviderError::new(
        "windows-feature",
        format!("WMI {operation} failed with HRESULT 0x{:08X}", hr as u32),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_hresults_are_negative() {
        assert!(failed(0x8004_1003_u32 as i32));
        assert!(!failed(0));
        assert!(!failed(1));
    }

    #[test]
    fn guid_is_the_documented_wbem_locator_clsid() {
        assert_eq!(
            WBEM_LOCATOR_CLSID,
            GUID::from_u128(0x4590f811_1d3a_11d0_891f_00aa004b2e24)
        );
    }
}
