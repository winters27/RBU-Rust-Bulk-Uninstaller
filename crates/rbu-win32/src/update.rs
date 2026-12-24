//! Handing a verified update to Inno Setup, or swapping a portable copy.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use rbu_core::ports::{ElevationError, ElevationService};
use rbu_core::update::InstallScope;

use crate::elevation::Win32Elevation;
use crate::error::Win32Error;
use crate::process::spawn_detached;

pub use rbu_core::footprint::{
    is_update_temp_entry, UPDATE_APPLY_PREFIX as APPLY_PREFIX, UPDATE_TEMP_PREFIX as TEMP_PREFIX,
};

/// How long the file swap waits for the old GUI to exit.
pub const PORTABLE_WAIT_SECONDS: u32 = 60;

/// How an installer must be started for the detected install scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallerLaunch {
    /// Launch directly: RBU already has the rights it needs.
    Direct,
    /// All-users install from an unelevated process: `ShellExecuteExW` with the
    /// `runas` verb so Windows raises a normal UAC prompt.
    Elevated,
}

/// Decide the launch path for an installer update.
///
/// A per-user install is always launched unelevated, even when RBU happens to be
/// running as administrator, so the update keeps writing to the same hive.
pub fn installer_launch(scope: InstallScope, elevated: bool) -> InstallerLaunch {
    match scope {
        InstallScope::PerUser => InstallerLaunch::Direct,
        InstallScope::Machine if elevated => InstallerLaunch::Direct,
        InstallScope::Machine => InstallerLaunch::Elevated,
    }
}

/// Why an installer update could not be started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateLaunchError {
    /// The user dismissed the UAC prompt; the update is retryable as-is.
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for UpdateLaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Administrator approval was cancelled"),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl From<Win32Error> for UpdateLaunchError {
    fn from(error: Win32Error) -> Self {
        Self::Failed(format!("could not start the installer: {error}"))
    }
}

impl From<ElevationError> for UpdateLaunchError {
    fn from(error: ElevationError) -> Self {
        match error {
            ElevationError::Cancelled => Self::Cancelled,
            other => Self::Failed(format!("could not start the installer: {other}")),
        }
    }
}

/// Inno Setup switches for an in-place update: silent, close and reopen RBU,
/// never reboot, and the same install scope so the update does not duplicate the
/// installation next to the existing one.
pub fn installer_arguments(scope: InstallScope) -> Vec<&'static str> {
    vec![
        "/SILENT",
        "/CLOSEAPPLICATIONS",
        "/RESTARTAPPLICATIONS",
        "/NORESTART",
        match scope {
            InstallScope::Machine => "/ALLUSERS",
            InstallScope::PerUser => "/CURRENTUSER",
        },
    ]
}

/// Start the verified installer and return its process id.
///
/// The caller exits afterwards so Inno Setup can replace the binaries it owns.
pub fn launch_installer(setup: &Path, scope: InstallScope) -> Result<u32, Win32Error> {
    let arguments = installer_arguments(scope);
    let arguments: Vec<&OsStr> = arguments.iter().map(OsStr::new).collect();
    spawn_detached(setup, &arguments)
}

/// Launch a verified installer, raising UAC for an all-users update when RBU is
/// unelevated.
///
/// The elevated path goes through `ShellExecuteExW` + `runas` rather than
/// `CreateProcess`, because only the shell verb raises the consent prompt. A
/// dismissed prompt returns [`UpdateLaunchError::Cancelled`] so the update modal
/// can stay open and offer a retry instead of exiting.
pub fn launch_installer_checked(
    setup: &Path,
    scope: InstallScope,
    elevated: bool,
) -> Result<Option<u32>, UpdateLaunchError> {
    match installer_launch(scope, elevated) {
        InstallerLaunch::Direct => Ok(Some(launch_installer(setup, scope)?)),
        InstallerLaunch::Elevated => {
            let arguments: Vec<String> = installer_arguments(scope)
                .into_iter()
                .map(str::to_owned)
                .collect();
            Win32Elevation::new()
                .spawn_elevated(setup, &arguments)
                .map_err(UpdateLaunchError::from)?;
            // The elevated process handle is owned by the shell handoff, not RBU.
            Ok(None)
        }
    }
}

/// Remove leftover updater staging from earlier runs.
///
/// Best effort by design: a locked or in-use entry is skipped silently, and the
/// count of removed entries is returned for logging. Entries that are not updater
/// staging are never touched, and the helper script belonging to `current_pid` is
/// kept so a running apply is not disturbed.
pub fn cleanup_stale_update_temp_in(root: &Path, current_pid: u32) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let own_script_prefix = format!("{APPLY_PREFIX}{current_pid}-");
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !is_update_temp_entry(name) || name.starts_with(&own_script_prefix) {
            continue;
        }
        let path = entry.path();
        let ok = match entry.file_type() {
            Ok(kind) if kind.is_dir() => std::fs::remove_dir_all(&path).is_ok(),
            Ok(_) => std::fs::remove_file(&path).is_ok(),
            Err(_) => false,
        };
        if ok {
            removed += 1;
        }
    }
    removed
}

/// Remove leftover updater staging from the private `%LOCALAPPDATA%` root.
pub fn cleanup_stale_update_temp() -> usize {
    let Some(root) = rbu_core::staging::staging_root() else {
        return 0;
    };
    cleanup_stale_update_temp_in(&root, std::process::id())
}

/// Removes its directory on drop unless [`keep`](Self::keep) was called, so
/// every early return in an update flow cleans up its staging directory while
/// a successful handoff (installer or portable helper) keeps it.
pub struct StagingGuard {
    dir: PathBuf,
    armed: bool,
}

impl StagingGuard {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, armed: true }
    }

    /// Disarm the guard: the caller (or the detached helper) owns the directory now.
    pub fn keep(mut self) {
        self.armed = false;
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// A PowerShell literal: single quotes, with embedded quotes doubled.
fn ps_literal(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "''"))
}

/// The detached helper that replaces a portable copy once the old process exits.
///
/// Windows locks running executables, so the copy happens after the process is
/// gone. Everything is a single-quoted literal, and the script is run with
/// `-File` so no shell ever parses a path. When `relaunch_exe` is `Some`, the
/// helper relaunches that executable after the swap (the GUI); when it is
/// `None` (the CLI) there is no relaunch at all.
pub fn portable_update_script(
    staged: &Path,
    target: &Path,
    relaunch_exe: Option<&Path>,
    pid: u32,
) -> String {
    let gui_line =
        relaunch_exe.map_or_else(String::new, |gui| format!("$gui = {}\n", ps_literal(gui)));
    let relaunch_line = if relaunch_exe.is_some() {
        "\n    Start-Process -FilePath $gui -WorkingDirectory $target\n"
    } else {
        ""
    };
    format!(
        r#"# RBU portable update helper.
$ErrorActionPreference = 'Stop'
$targetPid = {pid}
$staged = {staged}
$target = {target}
{gui_line}
try {{
    $deadline = [DateTime]::UtcNow.AddSeconds({wait})
    while ([DateTime]::UtcNow -lt $deadline) {{
        if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{ break }}
        Start-Sleep -Milliseconds 200
    }}

    Get-ChildItem -LiteralPath $staged -Force | ForEach-Object {{
        Copy-Item -LiteralPath $_.FullName -Destination $target -Recurse -Force
    }}
{relaunch_line}}}
finally {{
    Remove-Item -LiteralPath (Split-Path -Parent $staged) -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $MyInvocation.MyCommand.Path -Force -ErrorAction SilentlyContinue
}}
"#,
        staged = ps_literal(staged),
        target = ps_literal(target),
        gui_line = gui_line,
        relaunch_line = relaunch_line,
        wait = PORTABLE_WAIT_SECONDS,
    )
}

fn powershell() -> PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
    Path::new(&root)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe")
}

/// Write the file-swap script and start it detached. Returns the script path.
pub fn spawn_portable_update(
    staged: &Path,
    target: &Path,
    relaunch_exe: Option<&Path>,
    pid: u32,
) -> Result<PathBuf, Win32Error> {
    let script = portable_update_script(staged, target, relaunch_exe, pid);
    let script_path = write_powershell_helper(&format!("{APPLY_PREFIX}{pid}"), &script)?;
    spawn_powershell_helper(&script_path)?;
    Ok(script_path)
}

/// The detached helper that removes an installer update's staging directory
/// after Setup exits. The installer runs from that directory, so it cannot be
/// removed before Setup releases the executable.
pub fn installer_update_cleanup_script(staging: &Path) -> String {
    format!(
        r#"# RBU installer update cleanup helper.
$ErrorActionPreference = 'SilentlyContinue'
$staging = {staging}
$deadline = [DateTime]::UtcNow.AddMinutes(30)
Start-Sleep -Milliseconds 750
while ([DateTime]::UtcNow -lt $deadline) {{
    if (-not (Test-Path -LiteralPath $staging)) {{ break }}
    Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue
    if (-not (Test-Path -LiteralPath $staging)) {{ break }}
    Start-Sleep -Milliseconds 500
}}
Remove-Item -LiteralPath $MyInvocation.MyCommand.Path -Force -ErrorAction SilentlyContinue
"#,
        staging = ps_literal(staging),
    )
}

/// Write and start the detached cleanup helper for an installer update.
pub fn spawn_installer_update_cleanup(staging: &Path, pid: u32) -> Result<PathBuf, Win32Error> {
    let script = installer_update_cleanup_script(staging);
    let script_path = write_powershell_helper(&format!("{APPLY_PREFIX}{pid}"), &script)?;
    spawn_powershell_helper(&script_path)?;
    Ok(script_path)
}

fn write_powershell_helper(prefix: &str, script: &str) -> Result<PathBuf, Win32Error> {
    let root = rbu_core::staging::staging_root().ok_or_else(|| {
        Win32Error::Message("could not resolve %LOCALAPPDATA% for the updater script".into())
    })?;
    // PowerShell 5.1 reads a BOM-less script as ANSI, which mangles non-ASCII
    // user names in the paths above.
    let mut body = Vec::with_capacity(script.len() + 3);
    body.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    body.extend_from_slice(script.as_bytes());
    Ok(rbu_core::staging::write_new_staged_file(
        &root, prefix, ".ps1", &body,
    )?)
}

fn spawn_powershell_helper(script_path: &Path) -> Result<(), Win32Error> {
    let program = powershell();
    let script_arg = script_path.as_os_str();
    let arguments: [&OsStr; 8] = [
        OsStr::new("-NoProfile"),
        OsStr::new("-NonInteractive"),
        OsStr::new("-ExecutionPolicy"),
        OsStr::new("Bypass"),
        OsStr::new("-WindowStyle"),
        OsStr::new("Hidden"),
        OsStr::new("-File"),
        script_arg,
    ];
    spawn_detached(&program, &arguments)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_switch_set_matches_the_scope() {
        let per_user = installer_arguments(InstallScope::PerUser);
        assert_eq!(
            per_user[..4],
            [
                "/SILENT",
                "/CLOSEAPPLICATIONS",
                "/RESTARTAPPLICATIONS",
                "/NORESTART"
            ]
        );
        assert_eq!(per_user[4], "/CURRENTUSER");
        assert_eq!(installer_arguments(InstallScope::Machine)[4], "/ALLUSERS");
    }

    #[test]
    fn script_uses_quoted_literals_and_the_running_pid() {
        let script = portable_update_script(
            Path::new(r"C:\Temp\rbu-update-0.4.0\staged"),
            Path::new(r"C:\Users\ana\AppData\Local\Programs\RBU"),
            Some(Path::new(r"C:\Program Files\RBU\rbu-gui.exe")),
            4242,
        );
        assert!(script.contains("$targetPid = 4242"));
        assert!(script.contains(r"$staged = 'C:\Temp\rbu-update-0.4.0\staged'"));
        assert!(script.contains(r"$gui = 'C:\Program Files\RBU\rbu-gui.exe'"));
        assert!(script.contains("AddSeconds(60)"));
        assert!(script.contains("Start-Process -FilePath $gui"));
    }

    #[test]
    fn script_without_relaunch_skips_gui_and_start_process() {
        let script = portable_update_script(
            Path::new(r"C:\Temp\rbu-update-0.4.0\staged"),
            Path::new(r"C:\Users\ana\AppData\Local\Programs\RBU"),
            None,
            4242,
        );
        assert!(!script.contains("Start-Process"), "{script}");
        assert!(!script.contains("$gui"), "{script}");
        // The swap itself is unchanged: wait for the old pid, copy, clean up.
        assert!(script.contains("$targetPid = 4242"));
        assert!(script.contains("AddSeconds(60)"));
        assert!(script.contains("Copy-Item"));
        assert!(script.contains("Remove-Item"));
    }

    #[test]
    fn script_escapes_quotes_in_paths() {
        let script = portable_update_script(
            Path::new(r"C:\Temp\o'brien\staged"),
            Path::new(r"C:\Temp\o'brien\rbu"),
            Some(Path::new(r"C:\Temp\o'brien\rbu\rbu-gui.exe")),
            7,
        );
        assert!(script.contains(r"$target = 'C:\Temp\o''brien\rbu'"));
        assert!(!script.contains(r"'C:\Temp\o'brien\rbu'"));
    }

    #[test]
    fn installer_cleanup_script_removes_only_the_staging_literal() {
        let script = installer_update_cleanup_script(Path::new(
            r"C:\Users\o'brien\AppData\Local\rbu\staging\rbu-update-0.7.0-deadbeef",
        ));
        assert!(script.contains(
            r"$staging = 'C:\Users\o''brien\AppData\Local\rbu\staging\rbu-update-0.7.0-deadbeef'"
        ));
        assert!(script.contains("Remove-Item -LiteralPath $staging -Recurse -Force"));
        assert!(script.contains("$MyInvocation.MyCommand.Path"));
        assert!(!script.contains("rbu\\staging'"));
    }

    #[test]
    fn elevation_decision_matrix_covers_scope_and_token() {
        // Per-user stays unelevated in both token states so the update keeps
        // writing to the same hive.
        assert_eq!(
            installer_launch(InstallScope::PerUser, false),
            InstallerLaunch::Direct
        );
        assert_eq!(
            installer_launch(InstallScope::PerUser, true),
            InstallerLaunch::Direct
        );
        // All-users uses the direct path only when RBU already holds the rights.
        assert_eq!(
            installer_launch(InstallScope::Machine, true),
            InstallerLaunch::Direct
        );
        assert_eq!(
            installer_launch(InstallScope::Machine, false),
            InstallerLaunch::Elevated
        );
    }

    #[test]
    fn elevated_all_users_install_passes_the_expected_switch_set() {
        let arguments = installer_arguments(InstallScope::Machine);
        assert_eq!(
            arguments,
            vec![
                "/SILENT",
                "/CLOSEAPPLICATIONS",
                "/RESTARTAPPLICATIONS",
                "/NORESTART",
                "/ALLUSERS",
            ]
        );
        // The elevated path forwards exactly these switches to ShellExecuteExW.
        assert!(arguments.contains(&"/ALLUSERS"));
        assert!(!installer_arguments(InstallScope::PerUser).contains(&"/ALLUSERS"));
    }

    #[test]
    fn cancellation_display_is_retryable_wording() {
        let cancelled = UpdateLaunchError::from(ElevationError::Cancelled);
        assert_eq!(cancelled, UpdateLaunchError::Cancelled);
        assert_eq!(
            cancelled.to_string(),
            "Administrator approval was cancelled"
        );
        let failed = UpdateLaunchError::from(ElevationError::Failed("boom".into()));
        assert!(matches!(failed, UpdateLaunchError::Failed(_)));
    }

    #[test]
    fn temp_prefix_is_strict() {
        for name in [
            "rbu-update-0.4.0",
            "rbu-update-apply-1234.ps1",
            "rbu-update-x",
            "apply-1234-abcd.ps1",
        ] {
            assert!(is_update_temp_entry(name), "rejected {name:?}");
        }
        for name in [
            "rbu-update-",
            "rbu-update",
            "xrbu-update-1",
            "apply-",
            "rbu-restart-1.json",
            "rbu-signature-cache",
            "unrelated.tmp",
            "",
        ] {
            assert!(!is_update_temp_entry(name), "accepted {name:?}");
        }
    }

    #[test]
    fn stale_temp_cleanup_only_touches_updater_staging() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        std::fs::create_dir(root.join("rbu-update-0.3.1-abc")).expect("old staging dir");
        std::fs::write(root.join("rbu-update-0.3.1-abc").join("staged.zip"), b"x")
            .expect("staged payload");
        std::fs::create_dir(root.join("rbu-update-0.3.2-def")).expect("newer staging dir");
        std::fs::write(root.join("apply-999-dead.ps1"), b"# helper").expect("old helper");
        // Kept: the current process helper, another RBU family, and a stranger.
        std::fs::write(root.join("apply-4242-beef.ps1"), b"# ours").expect("own helper");
        std::fs::write(root.join("rbu-restart-1.json"), b"{}").expect("restart handoff");
        std::fs::create_dir(root.join("not-rbu")).expect("foreign dir");
        std::fs::write(root.join("rbu-update"), b"no dash").expect("near miss file");

        let removed = cleanup_stale_update_temp_in(root, 4242);

        assert_eq!(removed, 3, "two staging dirs and the stale helper");
        assert!(!root.join("rbu-update-0.3.1-abc").exists());
        assert!(!root.join("rbu-update-0.3.2-def").exists());
        assert!(!root.join("apply-999-dead.ps1").exists());
        assert!(
            root.join("apply-4242-beef.ps1").exists(),
            "the running helper must survive"
        );
        assert!(root.join("rbu-restart-1.json").exists());
        assert!(root.join("not-rbu").exists());
        assert!(root.join("rbu-update").exists());
    }

    #[test]
    fn stale_temp_cleanup_is_harmless_without_a_temp_dir() {
        let temp = tempfile::tempdir().expect("temp dir");
        let missing = temp.path().join("no-such-directory");
        assert_eq!(cleanup_stale_update_temp_in(&missing, 1), 0);
    }

    #[test]
    fn staging_guard_removes_its_directory_on_drop() {
        let temp = tempfile::tempdir().expect("temp dir");
        let staging = temp.path().join("staging");
        std::fs::create_dir_all(staging.join("nested")).expect("staging dir");
        std::fs::write(staging.join("nested").join("payload"), b"x").expect("payload");

        drop(StagingGuard::new(staging.clone()));

        assert!(
            !staging.exists(),
            "an armed guard must remove its directory"
        );
    }

    #[test]
    fn kept_staging_guard_leaves_its_directory() {
        let temp = tempfile::tempdir().expect("temp dir");
        let staging = temp.path().join("staging");
        std::fs::create_dir_all(&staging).expect("staging dir");

        StagingGuard::new(staging.clone()).keep();

        assert!(staging.exists(), "a kept guard must leave its directory");
    }
}
