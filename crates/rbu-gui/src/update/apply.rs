//! Applying a verified update to the running copy.

use std::fs;

use rbu_core::update::{extract_zip, AssetKind};
use rbu_win32::{StagingGuard, UpdateLaunchError};

use super::PreparedUpdate;

/// Start the update that replaces this copy.
///
/// The caller must flush state and exit afterwards: the installer replaces the
/// binaries it owns, and the portable helper waits for this process to end
/// before it copies over locked executables.
pub fn apply_update(prepared: &PreparedUpdate, elevated: bool) -> Result<(), String> {
    let result = match prepared.plan.kind {
        AssetKind::Installer => launch_installer(prepared, elevated),
        AssetKind::Portable => launch_portable(prepared, elevated),
    };
    if result.is_err() {
        let _ = fs::remove_dir_all(&prepared.temp_dir);
    }
    result
}

/// Wording for a failed handoff. A dismissed UAC prompt is a retryable state, not
/// a dead end, so it says so explicitly.
pub(crate) fn launch_error_message(error: UpdateLaunchError) -> String {
    match error {
        UpdateLaunchError::Cancelled => {
            "Administrator approval was cancelled. Choose Retry to install the update.".to_owned()
        }
        UpdateLaunchError::Failed(message) => message,
    }
}

fn launch_installer(prepared: &PreparedUpdate, elevated: bool) -> Result<(), String> {
    // rbu-win32 owns the decision: an all-users update from an unelevated process
    // goes through ShellExecuteExW + `runas` so Windows raises the UAC prompt
    // instead of CreateProcess failing with ERROR_ELEVATION_REQUIRED.
    rbu_win32::launch_installer_checked(&prepared.payload, prepared.scope, elevated)
        .map(drop)
        .map_err(launch_error_message)?;
    if let Err(error) =
        rbu_win32::spawn_installer_update_cleanup(&prepared.temp_dir, std::process::id())
    {
        tracing::warn!(%error, "could not start the update staging cleanup helper");
    }
    Ok(())
}

fn launch_portable(prepared: &PreparedUpdate, elevated: bool) -> Result<(), String> {
    if prepared.scope == rbu_core::update::InstallScope::Machine && !elevated {
        return Err(
            "This copy lives under Program Files. Restart RBU as administrator to update it."
                .to_owned(),
        );
    }
    let staged = prepared.staged_dir();
    let _ = fs::remove_dir_all(&staged);
    // The guard cleans the extracted tree if extraction fails; a failed
    // handoff is cleaned up as a whole by `apply_update`.
    let staging_guard = StagingGuard::new(staged.clone());
    fs::create_dir_all(&staged)
        .map_err(|error| format!("could not create {}: {error}", staged.display()))?;
    extract_zip(&prepared.payload, &staged)
        .map_err(|error| format!("could not unpack the update archive: {error}"))?;
    let gui = prepared.target_dir.join("rbu-gui.exe");
    rbu_win32::spawn_portable_update(
        &staged,
        &prepared.target_dir,
        Some(&gui),
        std::process::id(),
    )
    .map(drop)
    .map_err(|error| format!("could not start the file update: {error}"))?;
    staging_guard.keep();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbu_core::update::{Arch, ReleaseAsset};
    use rbu_win32::UpdateLaunchError;

    #[test]
    fn a_cancelled_prompt_is_retryable_not_fatal() {
        let message = launch_error_message(UpdateLaunchError::Cancelled);
        assert!(message.contains("cancelled"));
        assert!(
            message.contains("Retry"),
            "the update modal must offer a retry: {message}"
        );
    }

    #[test]
    fn other_failures_keep_their_detail() {
        assert_eq!(
            launch_error_message(UpdateLaunchError::Failed("could not start".into())),
            "could not start"
        );
    }

    #[test]
    fn failed_extract_cleans_only_the_staged_subdirectory() {
        let dir = tempfile::tempdir().expect("temp dir");
        let temp_dir = dir.path().join("prepared");
        std::fs::create_dir_all(&temp_dir).expect("prepared dir");
        let payload = temp_dir.join("rbu.zip");
        std::fs::write(&payload, b"not a zip").expect("payload");
        let prepared = PreparedUpdate {
            plan: rbu_core::update::UpdatePlan {
                version: "0.5.0".into(),
                arch: Arch::X86_64,
                kind: AssetKind::Portable,
                download: ReleaseAsset {
                    name: "rbu.zip".into(),
                    browser_download_url: "https://example.invalid/rbu.zip".into(),
                },
                checksums: ReleaseAsset {
                    name: "SHA256SUMS.txt".into(),
                    browser_download_url: "https://example.invalid/SHA256SUMS.txt".into(),
                },
            },
            scope: rbu_core::update::InstallScope::PerUser,
            target_dir: dir.path().join("target"),
            temp_dir: temp_dir.clone(),
            payload: payload.clone(),
        };
        let staged = prepared.staged_dir();

        let error = apply_update(&prepared, false).expect_err("bad zip must fail");

        assert!(error.contains("could not unpack"), "{error}");
        assert!(!staged.exists(), "extract failure must clean staged");
        assert!(
            !temp_dir.exists(),
            "a failed handoff must clean the whole prepared staging directory"
        );
        assert!(!payload.exists(), "payload must not be left behind");
    }
}
