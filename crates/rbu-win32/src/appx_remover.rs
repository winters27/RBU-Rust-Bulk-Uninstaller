//! Process-backed AppX/MSIX package removal.
//!
//! `Remove-AppxPackage` runs inside a kill-on-close Job Object so Abort and
//! Terminate Hung can tear down the whole PowerShell child tree instead of
//! blocking on an uncancellable WinRT call.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rbu_core::command::{CommandArgument, CommandSpec};
use rbu_core::runner::{
    AppxRemover, CancelSignal, CancellationToken, ProcessLauncher, ProcessOutcome, RunnerError,
};

use crate::process::Win32ProcessLauncher;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Removes AppX packages through a job-owned `Remove-AppxPackage` process.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32AppxRemover;

impl Win32AppxRemover {
    pub fn new() -> Self {
        Self
    }

    fn removal_command(package_full_name: &str) -> CommandSpec {
        let escaped = package_full_name.replace('\'', "''");
        let script =
            format!("$ErrorActionPreference = 'Stop'; Remove-AppxPackage -Package '{escaped}'");
        let program = std::env::var_os("SystemRoot")
            .map(|root| {
                PathBuf::from(root)
                    .join("System32")
                    .join("WindowsPowerShell")
                    .join("v1.0")
                    .join("powershell.exe")
            })
            .filter(|path| path.is_file())
            .unwrap_or_else(|| PathBuf::from("powershell.exe"));
        CommandSpec {
            program,
            arguments: vec![
                CommandArgument::Raw("-NoLogo".into()),
                CommandArgument::Raw("-NoProfile".into()),
                CommandArgument::Raw("-NonInteractive".into()),
                CommandArgument::Raw("-ExecutionPolicy".into()),
                CommandArgument::Raw("Bypass".into()),
                CommandArgument::Raw("-Command".into()),
                CommandArgument::Quoted(script),
            ],
            working_directory: None,
            env: BTreeMap::new(),
        }
    }
}

impl AppxRemover for Win32AppxRemover {
    fn remove(&self, package_full_name: &str) -> Result<(), RunnerError> {
        self.remove_with_cancel(
            package_full_name,
            DEFAULT_TIMEOUT,
            &CancellationToken::new(),
            &|| {},
        )
    }

    fn remove_with_cancel(
        &self,
        package_full_name: &str,
        timeout: Duration,
        cancel: &CancellationToken,
        poll: &dyn Fn(),
    ) -> Result<(), RunnerError> {
        let spec = Self::removal_command(package_full_name);
        let mut process = Win32ProcessLauncher.launch(&spec)?;
        let started = Instant::now();
        loop {
            poll();
            match cancel.signal() {
                CancelSignal::Aborted => {
                    let _ = process.terminate();
                    return Err(RunnerError::aborted());
                }
                CancelSignal::Terminated => {
                    let _ = process.terminate();
                    return Err(RunnerError::terminated());
                }
                CancelSignal::None => {}
            }
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                let _ = process.terminate();
                return Err(RunnerError::timed_out());
            }
            let slice = POLL_INTERVAL.min(timeout - elapsed);
            match process.wait(slice) {
                Ok(ProcessOutcome::Exited(0)) => {
                    poll();
                    if cancel.is_aborted() {
                        return Err(RunnerError::aborted());
                    }
                    return Ok(());
                }
                Ok(ProcessOutcome::Exited(code)) => {
                    poll();
                    if cancel.is_aborted() {
                        return Err(RunnerError::aborted());
                    }
                    return Err(RunnerError::appx(format!(
                        "Remove-AppxPackage exited with code {code}"
                    )));
                }
                Ok(ProcessOutcome::TimedOut) => {}
                Err(error) => {
                    let _ = process.terminate();
                    return Err(error);
                }
            }
        }
    }
}
