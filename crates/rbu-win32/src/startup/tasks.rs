use std::collections::HashSet;

use rbu_core::util::decode_xml_entities;
use rbu_core::{
    StartupEntry, StartupError, StartupFailure, StartupListing, StartupScope, StartupSource,
};
use std::ffi::c_void;

use windows::core::{BSTR, GUID};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, IsValidSid, TokenUser, PSID, TOKEN_QUERY};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::TaskScheduler::{
    IRegisteredTask, IRegisteredTaskCollection, ITaskFolder, ITaskFolderCollection, ITaskService,
    TASK_ENUM_HIDDEN,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::Variant::{VARIANT, VT_I4};

use crate::com::with_sta;
use crate::error::Win32Error;

const TASK_SCHEDULER_CLSID: GUID = GUID::from_u128(0x0f87369f_a4e5_4cfc_bd3e_73e6154572dd);
const MAX_ITEMS: usize = 5000;
const MAX_DEPTH: usize = 3;

pub(super) struct TaskStartup;

impl TaskStartup {
    pub(super) fn new() -> Self {
        Self
    }

    pub(super) fn entries(&self) -> StartupListing {
        match with_sta(collect_tasks) {
            Ok(listing) => listing,
            Err(error) => StartupListing {
                entries: Vec::new(),
                failures: vec![failure(error.to_string())],
            },
        }
    }

    pub(super) fn set_enabled(
        &self,
        entry: &StartupEntry,
        enabled: bool,
    ) -> Result<(), StartupError> {
        let (folder_path, task_name) = split_task_path(&entry.location).ok_or_else(|| {
            StartupError::new(
                0,
                format!("invalid scheduled task path: {}", entry.location),
            )
        })?;
        with_sta(move || {
            let service = connect()?;
            let folder = service_get_folder(&service, &folder_path)?;
            let task = folder_get_task(&folder, &task_name)?;
            let value = windows::Win32::Foundation::VARIANT_BOOL(if enabled { -1 } else { 0 });
            // SAFETY: task is a live Task Scheduler COM object, and SetEnabled only changes the
            // enabled flag. The COM apartment is initialized by with_sta on this thread.
            unsafe { task.SetEnabled(value) }?;
            Ok(())
        })
        .map_err(startup_error)
    }

    pub(super) fn delete(
        &self,
        entry: &StartupEntry,
        backup_root: &std::path::Path,
    ) -> Result<(), StartupError> {
        let (folder_path, task_name) = split_task_path(&entry.location).ok_or_else(|| {
            StartupError::new(
                0,
                format!("invalid scheduled task path: {}", entry.location),
            )
        })?;
        let reviewed = entry.clone();
        let backup_root = backup_root.to_owned();
        with_sta(move || {
            let service = connect()?;
            let folder = service_get_folder(&service, &folder_path)?;
            // Refresh the exact registration, including its Scheduler subfolder.
            let current = folder_get_task(&folder, &task_name)?;
            let xml = task_xml(&current)?;
            if parse_command(&xml) != reviewed.command
                || task_enabled(&current)? != reviewed.enabled
            {
                return Err(Win32Error::Message(
                    "Task command changed. Rescan before removing it.".into(),
                ));
            }
            super::backup::save(
                &backup_root,
                &reviewed,
                "task.xml",
                super::backup::utf16(&xml).as_slice(),
            )?;
            let refreshed = folder_get_task(&folder, &task_name)?;
            if task_xml(&refreshed)? != xml || task_enabled(&refreshed)? != reviewed.enabled {
                return Err(Win32Error::Message(
                    "Task changed during backup. Rescan before removing it.".into(),
                ));
            }
            drop(refreshed);
            drop(current);
            folder_delete_task(&folder, &task_name)?;
            let fresh = connect()?;
            let lookup = service_get_folder(&fresh, &folder_path)
                .and_then(|folder| folder_get_task(&folder, &task_name));
            match lookup {
                Err(error) if matches!(error.code(), 2 | 3) => Ok(()),
                Err(error) => Err(error),
                Ok(_) => Err(Win32Error::Message(
                    "Task Scheduler still reports this task. Rescan before trying again.".into(),
                )),
            }
        })
        .map_err(startup_error)
    }
}

fn connect() -> Result<ITaskService, Win32Error> {
    // SAFETY: CoCreateInstance is called with the documented Task Scheduler class id and the
    // in-process server context. The resulting interface is used only inside this COM apartment.
    let service: ITaskService =
        unsafe { CoCreateInstance(&TASK_SCHEDULER_CLSID, None, CLSCTX_INPROC_SERVER) }?;
    let empty = VARIANT::default();
    // SAFETY: all four VARIANT arguments are default empty variants, as required to connect to
    // the local Task Scheduler service.
    unsafe { service.Connect(&empty, &empty, &empty, &empty) }?;
    Ok(service)
}

pub struct Win32TaskFolders;

impl rbu_core::junk::TaskFolders for Win32TaskFolders {
    fn is_empty(&self, name: &str) -> Result<bool, String> {
        let name = name.to_owned();
        with_sta(move || empty_folder(&connect()?, &name)).map_err(|e| e.to_string())
    }
    fn remove_empty(&self, name: &str) -> Result<(), String> {
        let name = name.to_owned();
        with_sta(move || {
            let service = connect()?;
            let root = service_get_folder(&service, r"\")?;
            if !empty_folder(&service, &name)? {
                return Err(Win32Error::Message(
                    "Task folder changed. Scan again.".into(),
                ));
            }
            // SAFETY: this is a single verified child of the live root in this STA.
            unsafe { root.DeleteFolder(&BSTR::from(name.as_str()), 0) }?;
            match service_get_folder(&connect()?, &format!(r"\{name}")) {
                Err(e) if matches!(e.code(), 2 | 3) => Ok(()),
                Err(e) => Err(e),
                Ok(_) => Err(Win32Error::Message("Task folder is still present.".into())),
            }
        })
        .map_err(|e| e.to_string())
    }
}

fn empty_folder(service: &ITaskService, name: &str) -> Result<bool, Win32Error> {
    if name.trim().is_empty()
        || name.trim() != name
        || name.ends_with('.')
        || name.contains(['\\', '/', '\0'])
        || name.eq_ignore_ascii_case("Microsoft")
        || name.eq_ignore_ascii_case("Windows")
    {
        return Ok(false);
    }
    let path = format!(r"\{name}");
    let folder = match service_get_folder(service, &path) {
        Err(e) if matches!(e.code(), 2 | 3) => return Ok(false),
        result => result?,
    };
    Ok(task_folder_path(&folder)?.eq_ignore_ascii_case(&path)
        && folder_tasks(&folder)?.1 == 0
        && folder_folders(&folder)?.1 == 0)
}

/// Capture all actions, including tasks with triggers outside the Startup tab.
pub fn task_references() -> Option<Vec<String>> {
    with_sta(|| {
        let mut references = Some(Vec::new());
        let listing = collect_with_references(&mut references)?;
        Ok(if listing.failures.is_empty() {
            references
        } else {
            None
        })
    })
    .ok()
    .flatten()
}

fn collect_tasks() -> Result<StartupListing, Win32Error> {
    collect_with_references(&mut None)
}

fn collect_with_references(
    references: &mut Option<Vec<String>>,
) -> Result<StartupListing, Win32Error> {
    let service = connect()?;
    let root = service_get_folder(&service, "\\")?;
    let mut listing = StartupListing::default();
    let mut seen = HashSet::new();
    let mut visited = 0usize;
    walk_folder(
        &root,
        0,
        &mut visited,
        &mut seen,
        &mut listing.entries,
        &mut listing.failures,
        references,
    );
    if visited >= MAX_ITEMS {
        *references = None;
    }
    Ok(listing)
}

fn walk_folder(
    folder: &ITaskFolder,
    depth: usize,
    visited: &mut usize,
    seen: &mut HashSet<String>,
    entries: &mut Vec<StartupEntry>,
    failures: &mut Vec<StartupFailure>,
    references: &mut Option<Vec<String>>,
) {
    if *visited >= MAX_ITEMS || depth > MAX_DEPTH {
        return;
    }

    match folder_tasks(folder) {
        Ok((tasks, count)) => {
            for index in 1..=count {
                if *visited >= MAX_ITEMS {
                    failures.push(failure(format!(
                        "scheduled task scan stopped after {MAX_ITEMS} items"
                    )));
                    return;
                }
                *visited += 1;
                if let Err(message) = read_task(&tasks, index, seen, entries, references) {
                    failures.push(failure(message));
                }
            }
        }
        Err(error) => failures.push(failure(error.to_string())),
    }

    if depth >= MAX_DEPTH {
        *references = None;
        return;
    }

    match folder_folders(folder) {
        Ok((folders, count)) => {
            for index in 1..=count {
                if *visited >= MAX_ITEMS {
                    return;
                }
                *visited += 1;
                let subfolder = match get_folder(&folders, index) {
                    Ok(folder) => folder,
                    Err(error) => {
                        failures.push(failure(error.to_string()));
                        continue;
                    }
                };
                let path = match task_folder_path(&subfolder) {
                    Ok(path) => path,
                    Err(error) => {
                        failures.push(failure(error.to_string()));
                        continue;
                    }
                };
                if is_microsoft_path(&path) {
                    continue;
                }
                walk_folder(
                    &subfolder,
                    depth + 1,
                    visited,
                    seen,
                    entries,
                    failures,
                    references,
                );
            }
        }
        Err(error) => failures.push(failure(error.to_string())),
    }
}

fn folder_tasks(folder: &ITaskFolder) -> Result<(IRegisteredTaskCollection, i32), Win32Error> {
    // SAFETY: folder is a live Task Scheduler COM object from this apartment.
    let collection = unsafe { folder.GetTasks(TASK_ENUM_HIDDEN.0) }?;
    // SAFETY: the collection belongs to the live folder.
    let count = unsafe { collection.Count() }?;
    Ok((collection, count))
}

fn folder_folders(folder: &ITaskFolder) -> Result<(ITaskFolderCollection, i32), Win32Error> {
    // SAFETY: folder is a live Task Scheduler COM object from this apartment.
    let collection = unsafe { folder.GetFolders(0) }?;
    // SAFETY: the collection belongs to the live folder.
    let count = unsafe { collection.Count() }?;
    Ok((collection, count))
}

fn get_folder(collection: &ITaskFolderCollection, index: i32) -> Result<ITaskFolder, Win32Error> {
    let variant = variant_i32(index);
    // SAFETY: the collection was fetched by walk_folder and the index is within
    // its Count, so this is a direct item lookup rather than a fresh RPC.
    unsafe { collection.get_Item(&variant) }.map_err(Into::into)
}

fn read_task(
    collection: &IRegisteredTaskCollection,
    index: i32,
    seen: &mut HashSet<String>,
    entries: &mut Vec<StartupEntry>,
    references: &mut Option<Vec<String>>,
) -> Result<(), String> {
    let variant = variant_i32(index);
    // SAFETY: the collection was fetched by walk_folder and the index is within
    // its Count, so this is a direct item lookup rather than a fresh RPC.
    let task: IRegisteredTask =
        unsafe { collection.get_Item(&variant) }.map_err(|error| error.message())?;

    let name = task_name(&task).map_err(|error| error.to_string())?;
    let path = task_path(&task).map_err(|error| error.to_string())?;
    if is_microsoft_path(&path) || !seen.insert(path.clone()) {
        return Ok(());
    }

    let xml = task_xml(&task).map_err(|error| error.to_string())?;
    if let Some(references) = references {
        references.push(xml);
        return Ok(());
    }
    if !is_startup_task(&xml) {
        return Ok(());
    }

    let enabled = task_enabled(&task).map_err(|error| error.to_string())?;
    let command = parse_command(&xml);
    let mut entry = StartupEntry::new(
        name,
        command,
        StartupSource::ScheduledTask,
        task_scope(&xml),
        enabled,
        path,
    );
    if xml.matches("<Command>").count() == 1 {
        super::targets::resolve_task(
            &mut entry,
            &xml_tag(&xml, "Command").unwrap_or_default(),
            &xml_tag(&xml, "WorkingDirectory").unwrap_or_default(),
            &xml_tag(&xml, "Arguments").unwrap_or_default(),
        );
    }
    entries.push(entry);
    Ok(())
}

/// Identities that make a scheduled task machine-wide regardless of who is
/// signed in: the service accounts, the Administrators/Users/Guest groups,
/// and Everyone.
const MACHINE_PRINCIPALS: &[&str] = &[
    "s-1-5-18",
    "s-1-5-19",
    "s-1-5-20",
    "s-1-5-32-544",
    "s-1-5-32-545",
    "s-1-5-32-546",
    "s-1-1-0",
    "nt authority\\system",
    "nt authority\\local service",
    "nt authority\\network service",
    "builtin\\administrators",
    "builtin\\users",
    "builtin\\guests",
    "everyone",
    "system",
];

/// Classify one scheduled task from its principal instead of assuming every
/// task is machine-wide.
///
/// `pub(super)` because [`crate::startup::scheduled_task_scope`] exposes the
/// same rule for callers that only have the definition file.
pub(super) fn task_scope(xml: &str) -> StartupScope {
    let current_user = std::env::var("USERNAME").ok();
    let current_sid = current_user_sid();
    task_scope_with(xml, current_user.as_deref(), current_sid.as_deref())
}

fn task_scope_with(
    xml: &str,
    current_user: Option<&str>,
    current_sid: Option<&str>,
) -> StartupScope {
    let Some(principal) = xml_tag(xml, "UserId").or_else(|| xml_tag(xml, "GroupId")) else {
        return StartupScope::Machine;
    };
    let principal = principal.trim();
    if principal.is_empty() {
        return StartupScope::Machine;
    }
    // Well-known/service principals stay machine-wide even when they happen
    // to equal the current user's SID (e.g. a service running as SYSTEM).
    let lowered = principal.to_ascii_lowercase();
    if MACHINE_PRINCIPALS.contains(&lowered.as_str()) {
        return StartupScope::Machine;
    }
    // Tasks often name the account by SID (`S-1-5-21-...`), which never
    // matches `%USERNAME%`; compare against the SID string first.
    if let Some(current_sid) = current_sid.map(str::trim).filter(|sid| !sid.is_empty()) {
        if principal.eq_ignore_ascii_case(current_sid) {
            return StartupScope::User;
        }
    }
    let Some(current_user) = current_user.map(str::trim).filter(|user| !user.is_empty()) else {
        return StartupScope::Machine;
    };
    if account_name(principal).eq_ignore_ascii_case(account_name(current_user)) {
        StartupScope::User
    } else {
        // Another user's task needs administrator rights just like a
        // machine-wide one.
        StartupScope::Machine
    }
}

/// The current user's SID as an `S-1-5-...` string, from the process token.
///
/// `None` on any failure; callers keep the `%USERNAME%` fallback (the
/// conservative outcome classifies unmatched tasks as machine-wide).
pub fn current_user_sid() -> Option<String> {
    let mut token = HANDLE(std::ptr::null_mut());
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle that needs no
    // closing, and `token` is a valid out pointer for the owned access token.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return None;
    }
    let sid = token_user_sid(token);
    // SAFETY: `token` is the owned handle returned by `OpenProcessToken`
    // above and has not been closed yet.
    let _ = unsafe { CloseHandle(token) };
    sid
}

/// Read the user SID out of `token` with `GetTokenInformation(TokenUser)`.
///
/// `token` must be a live token handle; it stays owned by the caller.
fn token_user_sid(token: HANDLE) -> Option<String> {
    let mut needed = 0u32;
    // SAFETY: a null buffer with zero length only queries the required size;
    // `needed` is a valid out pointer. This call is expected to fail with
    // ERROR_INSUFFICIENT_BUFFER while reporting that size.
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    if needed == 0 {
        return None;
    }
    let mut buffer = vec![0u8; needed as usize];
    let mut returned = 0u32;
    // SAFETY: `buffer` is sized to the queried length, its pointer is valid
    // for writes of that many bytes, and `token` is live for the call.
    let result = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr() as *mut c_void),
            needed,
            &mut returned,
        )
    };
    if result.is_err() {
        return None;
    }
    // Only the bytes the OS actually wrote are initialized. Keep every later
    // read inside that prefix, not merely inside the allocation.
    let written = (returned as usize).min(buffer.len());
    if written < std::mem::size_of::<PSID>() {
        return None;
    }
    // TOKEN_USER's first field is the SID pointer, stored inside this same
    // buffer after the struct. Read it unaligned: a `Vec<u8>` carries no
    // alignment guarantee for the struct on paper.
    // SAFETY: `GetTokenInformation` filled at least the TOKEN_USER prefix of
    // `buffer` (`written` bytes), so reading its first field stays inside the
    // initialized allocation.
    let sid: PSID = unsafe { std::ptr::read_unaligned(buffer.as_ptr() as *const PSID) };
    if sid.0.is_null() {
        return None;
    }
    let buffer_start = buffer.as_ptr() as usize;
    let sid_start = sid.0 as usize;
    let offset = sid_start.checked_sub(buffer_start)?;
    // Prove the whole declared SID fits in the initialized prefix before any
    // API that dereferences it. A pointer one byte inside the buffer is not
    // enough for `IsValidSid`: it reads the header and subauthorities.
    let bytes = sid_bytes(&buffer[..written], offset)?;
    // SAFETY: `sid` equals `buffer_start + offset`, and `bytes` proves that
    // the complete declared SID is initialized within `buffer`; `IsValidSid`
    // therefore cannot read past the allocation.
    if !unsafe { IsValidSid(sid) }.as_bool() {
        return None;
    }
    format_sid(bytes)
}

/// The byte slice of the SID at `offset`, when `buffer` contains its complete
/// 8-byte header and every subauthority the header declares.
fn sid_bytes(buffer: &[u8], offset: usize) -> Option<&[u8]> {
    let header = buffer.get(offset..offset.checked_add(8)?)?;
    let count = header[1] as usize;
    let length = 8usize.checked_add(count.checked_mul(4)?)?;
    buffer.get(offset..offset.checked_add(length)?)
}

/// Format a binary SID as `S-<revision>-<authority>-<subauthority...>`: the
/// identifier authority is 6 big-endian bytes and each subauthority a
/// little-endian `u32`. Hand-rolled because `Win32_Security_Authorization`
/// (with `ConvertSidToStringSidW`) is not an enabled feature.
fn format_sid(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 8 {
        return None;
    }
    let revision = bytes[0];
    let count = bytes[1] as usize;
    if bytes.len() < 8usize.checked_add(count.checked_mul(4)?)? {
        return None;
    }
    // The authority is 6 bytes; pad it into the top of a `u64` to read it BE.
    let mut authority_bytes = [0u8; 8];
    authority_bytes[2..].copy_from_slice(&bytes[2..8]);
    let authority = u64::from_be_bytes(authority_bytes);
    let mut text = format!("S-{revision}-{authority}");
    for index in 0..count {
        let start = 8 + index * 4;
        let subauthority = u32::from_le_bytes(bytes[start..start + 4].try_into().ok()?);
        text.push_str(&format!("-{subauthority}"));
    }
    Some(text)
}

/// The account part of `DOMAIN\user`; identities without a domain pass through.
fn account_name(identity: &str) -> &str {
    identity
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(identity)
        .trim()
}

fn variant_i32(value: i32) -> VARIANT {
    let mut variant = VARIANT::default();
    // SAFETY: VARIANT is a union-like struct. VT_I4 selects the lVal member, which is initialized
    // immediately below before the variant is passed to COM.
    unsafe {
        let inner = &mut *variant.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = value;
    }
    variant
}

fn service_get_folder(service: &ITaskService, path: &str) -> Result<ITaskFolder, Win32Error> {
    let path = BSTR::from(path);
    // SAFETY: service is a live Task Scheduler COM object in this apartment.
    unsafe { service.GetFolder(&path) }.map_err(Into::into)
}

fn folder_get_task(folder: &ITaskFolder, name: &str) -> Result<IRegisteredTask, Win32Error> {
    let name = BSTR::from(name);
    // SAFETY: folder is a live Task Scheduler COM object in this apartment.
    unsafe { folder.GetTask(&name) }.map_err(Into::into)
}

fn folder_delete_task(folder: &ITaskFolder, name: &str) -> Result<(), Win32Error> {
    let name = BSTR::from(name);
    // SAFETY: folder is a live Task Scheduler COM object in this apartment.
    unsafe { folder.DeleteTask(&name, 0) }.map_err(Into::into)
}

fn task_folder_path(folder: &ITaskFolder) -> Result<String, Win32Error> {
    // SAFETY: folder is a live Task Scheduler COM object in this apartment.
    unsafe { folder.Path() }
        .map(|path| path.to_string())
        .map_err(Into::into)
}

fn task_name(task: &IRegisteredTask) -> Result<String, Win32Error> {
    // SAFETY: task is a live Task Scheduler COM object in this apartment.
    unsafe { task.Name() }
        .map(|name| name.to_string())
        .map_err(Into::into)
}

fn task_path(task: &IRegisteredTask) -> Result<String, Win32Error> {
    // SAFETY: task is a live Task Scheduler COM object in this apartment.
    unsafe { task.Path() }
        .map(|path| path.to_string())
        .map_err(Into::into)
}

fn task_xml(task: &IRegisteredTask) -> Result<String, Win32Error> {
    // SAFETY: task is a live Task Scheduler COM object in this apartment.
    unsafe { task.Xml() }
        .map(|xml| xml.to_string())
        .map_err(Into::into)
}

fn task_enabled(task: &IRegisteredTask) -> Result<bool, Win32Error> {
    // SAFETY: task is a live Task Scheduler COM object in this apartment.
    unsafe { task.Enabled() }
        .map(|enabled| enabled.0 != 0)
        .map_err(Into::into)
}

fn is_microsoft_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower == "\\microsoft" || lower.starts_with("\\microsoft\\")
}

fn is_startup_task(xml: &str) -> bool {
    ["<LogonTrigger", "<BootTrigger", "<RegistrationTrigger"]
        .iter()
        .any(|tag| xml.contains(tag))
}

fn parse_command(xml: &str) -> String {
    let command = xml_tag(xml, "Command").unwrap_or_default();
    let arguments = xml_tag(xml, "Arguments").unwrap_or_default();
    if arguments.trim().is_empty() {
        command
    } else {
        format!("{command} {arguments}")
    }
}

fn xml_tag(xml: &str, tag: &str) -> Option<String> {
    let start = format!("<{tag}>");
    let end = format!("</{tag}>");
    let value = xml.split_once(&start)?.1.split_once(&end)?.0;
    Some(decode_xml_entities(value.trim()))
}

fn split_task_path(path: &str) -> Option<(String, String)> {
    let trimmed = path.trim_end_matches('\\');
    let (parent, name) = trimmed.rsplit_once('\\')?;
    if name.is_empty() {
        return None;
    }
    let parent = if parent.is_empty() { "\\" } else { parent };
    Some((parent.to_string(), name.to_string()))
}

fn failure(message: String) -> StartupFailure {
    StartupFailure {
        source: StartupSource::ScheduledTask,
        message,
    }
}

fn startup_error(error: Win32Error) -> StartupError {
    StartupError::new(error.code(), error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_task_xml_command_and_entities() {
        let xml = r#"<Task><Triggers><LogonTrigger/></Triggers><Actions><Exec>
            <Command>&quot;C:\Program Files\App\app.exe&quot;</Command>
            <Arguments>--start &amp; --quiet</Arguments>
        </Exec></Actions></Task>"#;
        assert!(is_startup_task(xml));
        assert_eq!(
            parse_command(xml),
            "\"C:\\Program Files\\App\\app.exe\" --start & --quiet"
        );
    }

    #[test]
    fn ignores_non_startup_tasks() {
        assert!(!is_startup_task(
            "<Task><Triggers><TimeTrigger/></Triggers></Task>"
        ));
    }

    #[test]
    fn splits_root_and_nested_task_paths() {
        assert_eq!(
            split_task_path("\\Task"),
            Some(("\\".to_string(), "Task".to_string()))
        );
        assert_eq!(
            split_task_path("\\Folder\\Task"),
            Some(("\\Folder".to_string(), "Task".to_string()))
        );
        assert_eq!(split_task_path("Task"), None);
    }

    #[test]
    fn identifies_microsoft_folder() {
        assert!(is_microsoft_path("\\Microsoft\\Windows\\Defrag"));
        assert!(is_microsoft_path("\\microsoft"));
        assert!(!is_microsoft_path("\\Vendor\\Task"));
    }

    #[test]
    fn decodes_numeric_entities() {
        assert_eq!(decode_xml_entities("a&#x41;b&#66;c"), "aAbBc");
    }

    #[test]
    fn classifies_task_scope_from_the_principal() {
        let task = |tag: &str, value: &str| {
            format!("<Task><Principals><Principal><{tag}>{value}</{tag}></Principal></Principals></Task>")
        };

        assert_eq!(
            task_scope_with(&task("UserId", "DESKTOP\\alice"), Some("alice"), None),
            StartupScope::User
        );
        assert_eq!(
            task_scope_with(&task("UserId", "alice"), Some("alice"), None),
            StartupScope::User
        );
        assert_eq!(
            task_scope_with(&task("UserId", "S-1-5-18"), Some("alice"), None),
            StartupScope::Machine
        );
        assert_eq!(
            task_scope_with(&task("GroupId", "S-1-5-32-545"), Some("alice"), None),
            StartupScope::Machine
        );
        assert_eq!(
            task_scope_with(&task("UserId", "DESKTOP\\bob"), Some("alice"), None),
            StartupScope::Machine
        );
        assert_eq!(
            task_scope_with("<Task/>", Some("alice"), None),
            StartupScope::Machine
        );
    }

    #[test]
    fn classifies_task_scope_from_the_user_sid() {
        let task = |tag: &str, value: &str| {
            format!("<Task><Principals><Principal><{tag}>{value}</{tag}></Principal></Principals></Task>")
        };
        let alice_sid = "S-1-5-21-3623801015-3369982906-596353826-1001";
        let bob_sid = "S-1-5-21-3623801015-3369982906-596353826-1002";

        // A SID principal matching the current user is user-scoped, even
        // without (or against) a username to compare against.
        assert_eq!(
            task_scope_with(&task("UserId", alice_sid), None, Some(alice_sid)),
            StartupScope::User
        );
        assert_eq!(
            task_scope_with(&task("UserId", alice_sid), Some("alice"), Some(alice_sid)),
            StartupScope::User
        );
        assert_eq!(
            task_scope_with(
                &task("UserId", alice_sid),
                Some("alice"),
                Some(&alice_sid.to_ascii_lowercase())
            ),
            StartupScope::User
        );
        assert_eq!(
            task_scope_with(&task("GroupId", alice_sid), None, Some(alice_sid)),
            StartupScope::User
        );
        // Another user's SID is machine-scoped, username match or not.
        assert_eq!(
            task_scope_with(&task("UserId", bob_sid), Some("alice"), Some(alice_sid)),
            StartupScope::Machine
        );
        // Well-known SIDs stay machine-wide even when equal to the current SID.
        assert_eq!(
            task_scope_with(&task("UserId", "S-1-5-18"), Some("alice"), Some("S-1-5-18")),
            StartupScope::Machine
        );
        assert_eq!(
            task_scope_with(
                &task("GroupId", "S-1-5-32-545"),
                Some("alice"),
                Some("S-1-5-32-545")
            ),
            StartupScope::Machine
        );
        // Missing SID falls back to the username; a SID principal with no
        // SID to compare cannot be proven user-scoped.
        assert_eq!(
            task_scope_with(&task("UserId", alice_sid), Some("alice"), None),
            StartupScope::Machine
        );
        // Missing identities and empty principals fall back to machine.
        assert_eq!(
            task_scope_with(&task("UserId", "alice"), None, None),
            StartupScope::Machine
        );
        assert_eq!(
            task_scope_with(&task("UserId", "alice"), Some(""), Some("")),
            StartupScope::Machine
        );
        assert_eq!(
            task_scope_with(&task("UserId", ""), Some("alice"), Some(alice_sid)),
            StartupScope::Machine
        );
    }

    #[test]
    fn formats_a_synthetic_sid() {
        let mut bytes = vec![1u8, 4];
        bytes.extend_from_slice(&5u64.to_be_bytes()[2..]);
        for subauthority in [21u32, 3623801015, 3369982906, 596353826] {
            bytes.extend_from_slice(&subauthority.to_le_bytes());
        }
        assert_eq!(
            format_sid(&bytes),
            Some("S-1-5-21-3623801015-3369982906-596353826".to_owned())
        );
        // Truncated SIDs (short header or missing subauthorities) are refused.
        assert_eq!(format_sid(&bytes[..7]), None);
        assert_eq!(format_sid(&bytes[..bytes.len() - 1]), None);
    }

    #[test]
    fn sid_bytes_requires_the_whole_declared_sid() {
        let mut bytes = vec![1u8, 1];
        bytes.extend_from_slice(&5u64.to_be_bytes()[2..]);
        bytes.extend_from_slice(&21u32.to_le_bytes());
        assert_eq!(sid_bytes(&bytes, 0), Some(bytes.as_slice()));
        assert_eq!(sid_bytes(&bytes[..7], 0), None);
        assert_eq!(sid_bytes(&bytes, 8), None);
        assert_eq!(sid_bytes(&bytes[..bytes.len() - 1], 0), None);
        assert_eq!(sid_bytes(&bytes, usize::MAX), None);

        // A header that declares four subauthorities but carries none is
        // rejected before any SID-reading Win32 call can see it.
        let mut declared = vec![1u8, 4];
        declared.extend_from_slice(&5u64.to_be_bytes()[2..]);
        assert_eq!(sid_bytes(&declared, 0), None);
    }

    #[test]
    fn current_user_sid_is_a_sid_string() {
        let sid = current_user_sid().expect("the process token yields a user SID");
        assert!(sid.starts_with("S-1-"), "unexpected SID shape: {sid}");
    }
}
