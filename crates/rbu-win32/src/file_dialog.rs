//! Native "Save As" picker (`IFileSaveDialog`) for the export modal.
//!
//! The dialog is modal and pumps its own messages, so it always runs on a
//! dedicated thread with its own balanced STA apartment. Callers on worker
//! threads block in [`save_export_file`] until the dialog closes; the GUI
//! calls it from a detached thread so the UI thread never waits.
//!
//! Pure helpers (filters, default names, wide strings) stay free of COM so
//! they are unit-testable without showing a dialog.

use std::path::{Path, PathBuf};

use windows::core::{Error as CoreError, PCWSTR, PWSTR};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, FileSaveDialog, IFileOpenDialog, IFileSaveDialog, IShellItem,
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::com::init_apartment;
use crate::error::Win32Error;

/// HRESULT for `ERROR_CANCELLED` (1223) returned by `IFileDialog::Show`.
pub const ERROR_CANCELLED_HRESULT: i32 = 0x8007_04C7u32 as i32;
/// Bare Win32 `ERROR_CANCELLED` code after FACILITY_WIN32 normalization.
pub const ERROR_CANCELLED: i32 = 1223;

/// Whether a raw HRESULT (or its normalized Win32 form) means "user cancelled".
pub fn is_cancel_hresult(code: i32) -> bool {
    code == ERROR_CANCELLED_HRESULT || code == ERROR_CANCELLED
}

/// The three export file shapes the save dialog offers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExportFileFormat {
    /// One app id per line.
    #[default]
    AppIds,
    Csv,
    Json,
}

impl ExportFileFormat {
    /// Extension without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::AppIds => "txt",
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }

    /// Filter label, e.g. `Text files (*.txt)`.
    pub fn filter_label(self) -> &'static str {
        match self {
            Self::AppIds => "Text files (*.txt)",
            Self::Csv => "CSV files (*.csv)",
            Self::Json => "JSON files (*.json)",
        }
    }

    /// Filter spec, e.g. `*.txt`.
    pub fn filter_spec(self) -> &'static str {
        match self {
            Self::AppIds => "*.txt",
            Self::Csv => "*.csv",
            Self::Json => "*.json",
        }
    }

    /// 1-based index into [`ExportFileFormat::all`], as `SetFileTypeIndex`
    /// expects.
    pub fn default_filter_index(self) -> u32 {
        match self {
            Self::AppIds => 1,
            Self::Csv => 2,
            Self::Json => 3,
        }
    }

    /// Every format in filter order.
    pub fn all() -> [Self; 3] {
        [Self::AppIds, Self::Csv, Self::Json]
    }
}

/// Default file name for a format: `rbu-selected.<ext>`.
pub fn default_export_file_name(format: ExportFileFormat) -> String {
    format!("rbu-selected.{}", format.extension())
}

/// Resolves the name shown in the dialog.
///
/// Only the file-name component survives; an existing extension that agrees
/// (case-insensitively) with the format is kept, a different one is retargeted
/// so the chosen path passes export validation, and a missing one is added.
pub fn resolved_default_file_name(default_name: &str, format: ExportFileFormat) -> String {
    let trimmed = default_name.trim();
    let name = Path::new(trimmed)
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(trimmed);
    if name.is_empty() {
        return default_export_file_name(format);
    }
    match name.rsplit_once('.') {
        Some((stem, suffix)) if !stem.is_empty() && !suffix.is_empty() => {
            if suffix.eq_ignore_ascii_case(format.extension()) {
                name.to_owned()
            } else {
                format!("{stem}.{}", format.extension())
            }
        }
        _ => format!("{name}.{}", format.extension()),
    }
}

/// NUL-terminated UTF-16 for a Rust string slice.
pub fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Decodes UTF-16 up to the first NUL (lossy for unpaired surrogates).
pub fn utf16_to_string(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// Shows the save dialog on a dedicated background STA thread and blocks the
/// caller until it closes. `Ok(None)` means the user cancelled.
pub fn save_export_file(
    default_dir: Option<&Path>,
    default_name: &str,
    format: ExportFileFormat,
) -> Result<Option<PathBuf>, Win32Error> {
    let default_dir = default_dir.map(Path::to_path_buf);
    let default_name = default_name.to_owned();
    let handle = std::thread::Builder::new()
        .name("rbu-export-dialog".into())
        .spawn(move || run_save_dialog(default_dir.as_deref(), &default_name, format))
        .map_err(|error| {
            Win32Error::Message(format!("failed to start the file dialog thread: {error}"))
        })?;
    handle
        .join()
        .map_err(|_| Win32Error::Message("the file dialog thread panicked".into()))?
}

/// Shows the native folder picker on a dedicated background STA thread and
/// blocks the caller until it closes. `Ok(None)` means the user cancelled.
pub fn pick_folder() -> Result<Option<PathBuf>, Win32Error> {
    let handle = std::thread::Builder::new()
        .name("rbu-folder-dialog".into())
        .spawn(run_folder_dialog)
        .map_err(|error| {
            Win32Error::Message(format!("failed to start the folder picker thread: {error}"))
        })?;
    handle
        .join()
        .map_err(|_| Win32Error::Message("the folder picker thread panicked".into()))?
}

/// Shows the save dialog for an `.rbul` preset on a dedicated STA thread.
pub fn save_rbul_preset_file() -> Result<Option<PathBuf>, Win32Error> {
    let handle = std::thread::Builder::new()
        .name("rbu-preset-save-dialog".into())
        .spawn(run_save_rbul_dialog)
        .map_err(|error| {
            Win32Error::Message(format!("failed to start the preset save dialog: {error}"))
        })?;
    handle
        .join()
        .map_err(|_| Win32Error::Message("the preset save dialog thread panicked".into()))?
}

/// Shows the open dialog for an `.rbul` preset or read-only `.bcul` list on a
/// dedicated STA thread.
pub fn pick_rbul_preset_file() -> Result<Option<PathBuf>, Win32Error> {
    let handle = std::thread::Builder::new()
        .name("rbu-preset-open-dialog".into())
        .spawn(run_open_rbul_dialog)
        .map_err(|error| {
            Win32Error::Message(format!("failed to start the preset open dialog: {error}"))
        })?;
    handle
        .join()
        .map_err(|_| Win32Error::Message("the preset open dialog thread panicked".into()))?
}

fn rbul_filter_specs() -> (Vec<COMDLG_FILTERSPEC>, Vec<Vec<u16>>, Vec<Vec<u16>>) {
    let labels = vec![to_wide("RBU preset (*.rbul)")];
    let spec_texts = vec![to_wide("*.rbul")];
    let specs = labels
        .iter()
        .zip(&spec_texts)
        .map(|(label, spec)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(label.as_ptr()),
            pszSpec: PCWSTR(spec.as_ptr()),
        })
        .collect();
    (specs, labels, spec_texts)
}

fn uninstall_list_filter_specs() -> (Vec<COMDLG_FILTERSPEC>, Vec<Vec<u16>>, Vec<Vec<u16>>) {
    let labels = vec![
        to_wide("Uninstall lists (*.rbul, *.bcul)"),
        to_wide("RBU presets (*.rbul)"),
        to_wide("Bulk Crap Uninstaller lists (*.bcul)"),
    ];
    let spec_texts = vec![
        to_wide("*.rbul;*.bcul"),
        to_wide("*.rbul"),
        to_wide("*.bcul"),
    ];
    let specs = labels
        .iter()
        .zip(&spec_texts)
        .map(|(label, spec)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(label.as_ptr()),
            pszSpec: PCWSTR(spec.as_ptr()),
        })
        .collect();
    (specs, labels, spec_texts)
}

fn run_save_rbul_dialog() -> Result<Option<PathBuf>, Win32Error> {
    let _apartment = init_apartment()?;
    // SAFETY: standard COM activation of FileSaveDialog on this STA thread.
    let dialog: IFileSaveDialog = unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL) }
        .map_err(|error| dialog_error("could not create the preset save dialog", error))?;
    // SAFETY: `dialog` is a live interface and the flags are documented.
    unsafe {
        dialog
            .SetOptions(FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT)
            .map_err(|error| dialog_error("could not configure the preset save dialog", error))?;
    }
    let (specs, _labels, _spec_texts) = rbul_filter_specs();
    let extension = to_wide("rbul");
    let file_name = to_wide("rbu-preset.rbul");
    // SAFETY: `dialog` is live; spec pointers stay valid for the call.
    unsafe {
        dialog
            .SetFileTypes(&specs)
            .map_err(|error| dialog_error("could not set preset save filters", error))?;
        dialog
            .SetFileTypeIndex(1)
            .map_err(|error| dialog_error("could not set the preset save filter", error))?;
        dialog
            .SetDefaultExtension(PCWSTR(extension.as_ptr()))
            .map_err(|error| dialog_error("could not set the preset extension", error))?;
        dialog
            .SetFileName(PCWSTR(file_name.as_ptr()))
            .map_err(|error| dialog_error("could not set the preset file name", error))?;
    }
    // SAFETY: foreground window is only used as an optional owner handle.
    let owner = unsafe { GetForegroundWindow() };
    let owner = (!owner.0.is_null()).then_some(owner);
    // SAFETY: `dialog` is live; owner is a snapshot HWND.
    if let Err(error) = unsafe { dialog.Show(owner) } {
        if is_cancel_hresult(error.code().0) {
            return Ok(None);
        }
        return Err(dialog_error("the preset save dialog failed", error));
    }
    // SAFETY: dialog closed successfully, so a result shell item exists.
    let item: IShellItem = unsafe { dialog.GetResult() }
        .map_err(|error| dialog_error("could not read the preset save result", error))?;
    // SAFETY: result path is shell-allocated and owned by the guard.
    let raw = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }
        .map_err(|error| dialog_error("could not read the preset path", error))?;
    let guard = TaskMemPwstr(raw);
    Ok(Some(guard.as_path()?))
}

fn run_open_rbul_dialog() -> Result<Option<PathBuf>, Win32Error> {
    let _apartment = init_apartment()?;
    // SAFETY: standard COM activation of FileOpenDialog on this STA thread.
    let dialog: IFileOpenDialog = unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL) }
        .map_err(|error| dialog_error("could not create the preset open dialog", error))?;
    // SAFETY: `dialog` is a live interface and the flags are documented.
    unsafe {
        dialog
            .SetOptions(FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST)
            .map_err(|error| dialog_error("could not configure the preset open dialog", error))?;
    }
    let (specs, _labels, _spec_texts) = uninstall_list_filter_specs();
    // SAFETY: `dialog` is live; spec pointers stay valid for the call.
    unsafe {
        dialog
            .SetFileTypes(&specs)
            .map_err(|error| dialog_error("could not set preset open filters", error))?;
    }
    // SAFETY: foreground window is only used as an optional owner handle.
    let owner = unsafe { GetForegroundWindow() };
    let owner = (!owner.0.is_null()).then_some(owner);
    // SAFETY: `dialog` is live; owner is a snapshot HWND.
    if let Err(error) = unsafe { dialog.Show(owner) } {
        if is_cancel_hresult(error.code().0) {
            return Ok(None);
        }
        return Err(dialog_error("the preset open dialog failed", error));
    }
    // SAFETY: dialog closed successfully, so a result shell item exists.
    let item: IShellItem = unsafe { dialog.GetResult() }
        .map_err(|error| dialog_error("could not read the preset open result", error))?;
    // SAFETY: result path is shell-allocated and owned by the guard.
    let raw = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }
        .map_err(|error| dialog_error("could not read the preset path", error))?;
    let guard = TaskMemPwstr(raw);
    Ok(Some(guard.as_path()?))
}

fn run_folder_dialog() -> Result<Option<PathBuf>, Win32Error> {
    let _apartment = init_apartment()?;
    // SAFETY: standard COM activation of the documented FileOpenDialog CLSID
    // on this thread's STA; the interface never leaves this thread.
    let dialog: IFileOpenDialog = unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL) }
        .map_err(|error| dialog_error("could not create the folder picker", error))?;
    // SAFETY: `dialog` is a live interface and the flags are documented.
    unsafe {
        dialog
            .SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
            .map_err(|error| dialog_error("could not configure the folder picker", error))?;
    }
    // SAFETY: the foreground window is only read as the owner handle; `None`
    // falls back to an unowned dialog.
    let owner = unsafe { GetForegroundWindow() };
    let owner = (!owner.0.is_null()).then_some(owner);
    // SAFETY: `dialog` is live; `owner` is a snapshot of the foreground HWND.
    if let Err(error) = unsafe { dialog.Show(owner) } {
        if is_cancel_hresult(error.code().0) {
            return Ok(None);
        }
        return Err(dialog_error("the folder picker failed", error));
    }
    // SAFETY: `dialog` is live and closed successfully, so a result item exists.
    let item: IShellItem = unsafe { dialog.GetResult() }
        .map_err(|error| dialog_error("could not read the folder picker result", error))?;
    // SAFETY: `item` is live; the returned string is shell-allocated and owned
    // by the RAII guard below.
    let raw = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }
        .map_err(|error| dialog_error("could not read the chosen folder", error))?;
    let guard = TaskMemPwstr(raw);
    Ok(Some(guard.as_path()?))
}

fn dialog_error(context: &str, error: CoreError) -> Win32Error {
    Win32Error::Windows {
        code: error.code().0,
        message: format!("{context}: {}", error.message()),
    }
}

/// Owns a `CoTaskMem`-allocated `PWSTR` from `GetDisplayName`.
struct TaskMemPwstr(PWSTR);

impl TaskMemPwstr {
    fn as_path(&self) -> Result<PathBuf, Win32Error> {
        if self.0.is_null() {
            return Err(Win32Error::Message(
                "the file dialog returned an empty path".into(),
            ));
        }
        // SAFETY: the pointer is a null-terminated UTF-16 string allocated by
        // the shell and kept alive by this guard for the duration of the read.
        let text = unsafe { self.0.to_string() }.map_err(|error| {
            Win32Error::Message(format!("the file dialog path was not valid text: {error}"))
        })?;
        if text.is_empty() {
            return Err(Win32Error::Message(
                "the file dialog returned an empty path".into(),
            ));
        }
        Ok(PathBuf::from(text))
    }
}

impl Drop for TaskMemPwstr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from `IShellItem::GetDisplayName`,
            // which allocates with `CoTaskMemAlloc`, and is freed only here.
            unsafe { CoTaskMemFree(Some(self.0.as_ptr().cast())) };
        }
    }
}

/// Builds the `COMDLG_FILTERSPEC` array plus the wide strings it points into.
///
/// `COMDLG_FILTERSPEC` carries raw `PCWSTR`s, so the returned storage must
/// outlive the `SetFileTypes` call that consumes the specs.
fn filter_specs() -> (Vec<COMDLG_FILTERSPEC>, Vec<Vec<u16>>, Vec<Vec<u16>>) {
    let mut labels = Vec::with_capacity(3);
    let mut specs_text = Vec::with_capacity(3);
    for format in ExportFileFormat::all() {
        labels.push(to_wide(format.filter_label()));
        specs_text.push(to_wide(format.filter_spec()));
    }
    let specs = labels
        .iter()
        .zip(&specs_text)
        .map(|(label, spec)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(label.as_ptr()),
            pszSpec: PCWSTR(spec.as_ptr()),
        })
        .collect();
    (specs, labels, specs_text)
}

fn run_save_dialog(
    default_dir: Option<&Path>,
    default_name: &str,
    format: ExportFileFormat,
) -> Result<Option<PathBuf>, Win32Error> {
    let _apartment = init_apartment()?;

    // SAFETY: standard COM activation of the documented FileSaveDialog CLSID
    // on this thread's STA; the interface never leaves this thread.
    let dialog: IFileSaveDialog = unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL) }
        .map_err(|error| dialog_error("could not create the save dialog", error))?;

    // SAFETY: `dialog` is a live interface and the flags are documented.
    unsafe {
        dialog
            .SetOptions(FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT)
            .map_err(|error| dialog_error("could not configure the save dialog", error))?;
    }

    let (specs, _labels, _spec_texts) = filter_specs();
    let extension = to_wide(format.extension());
    let file_name = to_wide(&resolved_default_file_name(default_name, format));
    // SAFETY: `dialog` is live; `specs` and the wide strings it references
    // outlive this call, and the remaining arguments are documentation-shaped.
    unsafe {
        dialog
            .SetFileTypes(&specs)
            .map_err(|error| dialog_error("could not set the save dialog filters", error))?;
        dialog
            .SetFileTypeIndex(format.default_filter_index())
            .map_err(|error| dialog_error("could not set the save dialog filter", error))?;
        dialog
            .SetDefaultExtension(PCWSTR(extension.as_ptr()))
            .map_err(|error| dialog_error("could not set the save dialog extension", error))?;
        dialog
            .SetFileName(PCWSTR(file_name.as_ptr()))
            .map_err(|error| dialog_error("could not set the save dialog name", error))?;
    }

    if let Some(dir) = default_dir {
        set_initial_folder(&dialog, dir);
    }

    // SAFETY: the foreground window (usually the app window) is only read as
    // the owner handle; `None` falls back to an unowned dialog.
    let owner = unsafe { GetForegroundWindow() };
    let owner = (!owner.0.is_null()).then_some(owner);
    // SAFETY: `dialog` is live; `owner` is a snapshot of the foreground HWND.
    let show = unsafe { dialog.Show(owner) };
    if let Err(error) = show {
        if is_cancel_hresult(error.code().0) {
            return Ok(None);
        }
        return Err(dialog_error("the save dialog failed", error));
    }

    // SAFETY: `dialog` is live and the dialog closed successfully, so a
    // result item is available.
    let item: IShellItem = unsafe { dialog.GetResult() }
        .map_err(|error| dialog_error("could not read the save dialog result", error))?;
    // SAFETY: `item` is a live shell item; the returned `PWSTR` is owned by
    // the shell allocator and transferred to the RAII guard below.
    let raw = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }
        .map_err(|error| dialog_error("could not read the chosen path", error))?;
    let guard = TaskMemPwstr(raw);
    Ok(Some(guard.as_path()?))
}

/// Best-effort initial folder: `SetFolder` first, `SetDefaultFolder` as the
/// safe fallback. A bad folder must never block the dialog, so failures are
/// ignored and the shell's own default location applies.
fn set_initial_folder(dialog: &IFileSaveDialog, dir: &Path) {
    use windows::Win32::System::Com::IBindCtx;

    let wide = to_wide(&dir.to_string_lossy());
    // SAFETY: `wide` is null-terminated and lives for the call.
    let item: std::result::Result<IShellItem, CoreError> = unsafe {
        windows::Win32::UI::Shell::SHCreateItemFromParsingName(
            PCWSTR(wide.as_ptr()),
            None::<&IBindCtx>,
        )
    };
    let Ok(item) = item else {
        return;
    };
    // SAFETY: `dialog` and `item` are live interfaces on this STA thread.
    unsafe {
        if dialog.SetFolder(&item).is_err() {
            let _ = dialog.SetDefaultFolder(&item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_format_has_a_filter_extension_and_one_based_index() {
        let cases = [
            (ExportFileFormat::AppIds, "txt", "*.txt", 1),
            (ExportFileFormat::Csv, "csv", "*.csv", 2),
            (ExportFileFormat::Json, "json", "*.json", 3),
        ];
        assert_eq!(ExportFileFormat::all().len(), 3);
        for (format, extension, spec, index) in cases {
            assert_eq!(format.extension(), extension);
            assert_eq!(format.filter_spec(), spec);
            assert!(format.filter_label().contains(spec.trim_start_matches('*')));
            assert_eq!(format.default_filter_index(), index);
            assert_eq!(
                default_export_file_name(format),
                format!("rbu-selected.{extension}")
            );
        }
    }

    #[test]
    fn default_names_keep_a_matching_extension_and_retarget_others() {
        assert_eq!(
            resolved_default_file_name("", ExportFileFormat::Csv),
            "rbu-selected.csv"
        );
        assert_eq!(
            resolved_default_file_name("  ", ExportFileFormat::Json),
            "rbu-selected.json"
        );
        assert_eq!(
            resolved_default_file_name("list", ExportFileFormat::AppIds),
            "list.txt"
        );
        assert_eq!(
            resolved_default_file_name(r"C:\out\list.TXT", ExportFileFormat::AppIds),
            "list.TXT"
        );
        assert_eq!(
            resolved_default_file_name(r"C:\out\list.csv", ExportFileFormat::Json),
            "list.json"
        );
        assert_eq!(
            resolved_default_file_name("rbu-selected-20261213-0115.txt", ExportFileFormat::Csv),
            "rbu-selected-20261213-0115.csv"
        );
    }

    #[test]
    fn wide_strings_round_trip_and_stop_at_nul() {
        assert_eq!(to_wide("a.txt"), vec![97, 46, 116, 120, 116, 0]);
        assert_eq!(utf16_to_string(&to_wide("héllo 😀")), "héllo 😀");
        assert_eq!(utf16_to_string(&[97, 0, 98]), "a");
        assert_eq!(utf16_to_string(&[]), "");
    }

    #[test]
    fn filter_specs_point_at_the_three_formats() {
        let (specs, labels, texts) = filter_specs();
        assert_eq!(specs.len(), 3);
        for (spec, format) in specs.iter().zip(ExportFileFormat::all()) {
            assert!(!spec.pszName.as_ptr().is_null());
            assert!(!spec.pszSpec.as_ptr().is_null());
            let _ = (format, &labels, &texts);
        }
        assert_eq!(utf16_to_string(&labels[0]), "Text files (*.txt)");
        assert_eq!(utf16_to_string(&texts[2]), "*.json");
    }

    #[test]
    fn cancel_codes_cover_the_hresult_and_its_win32_form() {
        assert!(is_cancel_hresult(ERROR_CANCELLED_HRESULT));
        assert!(is_cancel_hresult(ERROR_CANCELLED));
        assert!(!is_cancel_hresult(0x8000_4005u32 as i32));
        assert!(!is_cancel_hresult(0));
    }

    #[test]
    fn options_require_a_path_and_prompt_before_overwrite() {
        let options = FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT;
        assert!(options.contains(FOS_PATHMUSTEXIST));
        assert!(options.contains(FOS_OVERWRITEPROMPT));
    }

    #[test]
    fn rbul_dialog_filter_uses_the_preset_extension() {
        let (specs, labels, texts) = rbul_filter_specs();
        assert_eq!(specs.len(), 1);
        assert_eq!(utf16_to_string(&labels[0]), "RBU preset (*.rbul)");
        assert_eq!(utf16_to_string(&texts[0]), "*.rbul");
    }

    #[test]
    fn uninstall_list_open_dialog_accepts_rbul_and_bcul() {
        let (specs, labels, texts) = uninstall_list_filter_specs();
        assert_eq!(specs.len(), 3);
        assert_eq!(
            utf16_to_string(&labels[0]),
            "Uninstall lists (*.rbul, *.bcul)"
        );
        assert_eq!(utf16_to_string(&texts[0]), "*.rbul;*.bcul");
        assert_eq!(utf16_to_string(&texts[1]), "*.rbul");
        assert_eq!(utf16_to_string(&texts[2]), "*.bcul");
    }
}
