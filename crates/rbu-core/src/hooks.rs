//! User-configured pre/post uninstall hooks.
//!
//! Commands are tokenized directly into argv; no shell is ever invoked.
//! Hook definitions are local settings, never part of `.rbul` presets.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::command::{parse_command, CommandArgument, CommandSpec};
use crate::model::AppEntry;
use crate::ports::FileSystem;
use crate::{CancelSignal, CancellationToken, ProcessLauncher, ProcessOutcome};

/// Local settings for the two optional hook phases.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookConfig {
    #[serde(default)]
    pub pre_uninstall: Option<String>,
    #[serde(default)]
    pub post_uninstall: Option<String>,
}

impl HookConfig {
    pub fn command_for(&self, phase: HookPhase) -> Option<&str> {
        match phase {
            HookPhase::Pre => self.pre_uninstall.as_deref(),
            HookPhase::Post => self.post_uninstall.as_deref(),
        }
        .map(str::trim)
        .filter(|command| !command.is_empty())
    }

    pub fn is_empty(&self) -> bool {
        self.pre_uninstall
            .as_deref()
            .is_none_or(|value| value.trim().is_empty())
            && self
                .post_uninstall
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookPhase {
    Pre,
    Post,
}

impl HookPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pre => "pre",
            Self::Post => "post",
        }
    }
}

impl std::fmt::Display for HookPhase {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookOutcome {
    pub phase: HookPhase,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub message: Option<String>,
}

impl HookOutcome {
    pub fn succeeded(&self) -> bool {
        !self.timed_out && self.exit_code == Some(0)
    }

    pub fn failed(&self) -> bool {
        !self.succeeded()
    }
}

/// Validate and tokenize one hook command. Blank/absent input is allowed.
///
/// `parse_command` performs the same argv parsing the uninstaller runner uses;
/// no shell or interpolation is involved. Bare program names are allowed so
/// Windows can resolve them from PATH/System32 (for example `powershell.exe`).
pub fn validate_hook(
    raw: Option<&str>,
    fs: &dyn FileSystem,
) -> Result<Option<CommandSpec>, String> {
    let Some(command) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if command.contains('\0') || command.contains('\r') || command.contains('\n') {
        return Err("hook command must be a single line without control characters".into());
    }
    if crate::command::has_unclosed_quote(command) {
        return Err("unclosed quote in hook command".into());
    }
    let parsed = parse_command(command, fs);
    if parsed.program.as_os_str().is_empty() {
        return Err("hook command has no executable program".into());
    }
    if !parsed.program_exists
        && parsed.program.components().count() > 1
        && !parsed.program.is_relative()
    {
        return Err(format!(
            "hook program was not found: {}",
            parsed.program.display()
        ));
    }
    Ok(Some(CommandSpec::from_parsed(&parsed)))
}

fn substitute_placeholders(value: &str, app: &AppEntry, phase: HookPhase) -> String {
    value
        .replace("{app_id}", &app.id)
        .replace("{app_name}", &app.display_name)
        .replace("{phase}", phase.as_str())
}

fn resolve_placeholders(spec: &CommandSpec, app: &AppEntry, phase: HookPhase) -> CommandSpec {
    let mut resolved = spec.clone();
    resolved.arguments = resolved
        .arguments
        .into_iter()
        .map(|argument| match argument {
            CommandArgument::Quoted(value) => {
                CommandArgument::Quoted(substitute_placeholders(&value, app, phase))
            }
            CommandArgument::Raw(value) => {
                CommandArgument::Raw(substitute_placeholders(&value, app, phase))
            }
        })
        .collect();
    resolved
}

/// Run one validated hook with RBU environment variables and literal
/// placeholder substitution. The process is waited on only up to `timeout`.
pub fn run_hook(
    launcher: &dyn ProcessLauncher,
    spec: &CommandSpec,
    app: &AppEntry,
    phase: HookPhase,
    timeout: Duration,
) -> Result<HookOutcome, String> {
    let cancel = CancellationToken::new();
    run_hook_cancellable(launcher, spec, app, phase, timeout, &cancel, &|| {})
}

/// Like [`run_hook`], while polling `cancel` and `poll` between short waits.
/// Abort and Terminate Hung both terminate the hook's job object immediately,
/// so the queue never waits for the hook timeout.
pub fn run_hook_cancellable(
    launcher: &dyn ProcessLauncher,
    spec: &CommandSpec,
    app: &AppEntry,
    phase: HookPhase,
    timeout: Duration,
    cancel: &CancellationToken,
    poll: &dyn Fn(),
) -> Result<HookOutcome, String> {
    let mut command = resolve_placeholders(spec, app, phase);
    let mut env: BTreeMap<String, String> = command.env.clone();
    env.insert("RBU_APP_ID".into(), app.id.clone());
    env.insert("RBU_APP_NAME".into(), app.display_name.clone());
    env.insert("RBU_PHASE".into(), phase.as_str().into());
    command.env = env;

    poll();
    match cancel.signal() {
        CancelSignal::Aborted => return Err("hook aborted by user".into()),
        CancelSignal::Terminated => return Err("hook terminated by user".into()),
        CancelSignal::None => {}
    }
    let mut process = launcher
        .launch(&command)
        .map_err(|error| format!("hook launch failed: {error}"))?;
    let started = Instant::now();
    loop {
        poll();
        match cancel.signal() {
            CancelSignal::Aborted => {
                let _ = process.terminate();
                return Err("hook aborted by user".into());
            }
            CancelSignal::Terminated => {
                let _ = process.terminate();
                return Err("hook terminated by user".into());
            }
            CancelSignal::None => {}
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        let slice = remaining.min(Duration::from_millis(50));
        match process
            .wait(slice)
            .map_err(|error| format!("hook wait failed: {error}"))?
        {
            ProcessOutcome::Exited(0) => {
                poll();
                if cancel.is_aborted() {
                    return Err("hook aborted by user".into());
                }
                return Ok(HookOutcome {
                    phase,
                    exit_code: Some(0),
                    timed_out: false,
                    message: None,
                });
            }
            ProcessOutcome::Exited(code) => {
                poll();
                if cancel.is_aborted() {
                    return Err("hook aborted by user".into());
                }
                return Ok(HookOutcome {
                    phase,
                    exit_code: Some(code),
                    timed_out: false,
                    message: Some(format!("hook exited with code {code}")),
                });
            }
            ProcessOutcome::TimedOut if started.elapsed() >= timeout || remaining.is_zero() => {
                let terminate_error = process.terminate().err();
                let message = match terminate_error {
                    Some(error) => format!("hook timed out; termination failed: {error}"),
                    None => "hook timed out".into(),
                };
                return Ok(HookOutcome {
                    phase,
                    exit_code: None,
                    timed_out: true,
                    message: Some(message),
                });
            }
            ProcessOutcome::TimedOut => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AppSource;
    use crate::ports::RealFileSystem;
    use crate::test_support::InMemoryFileSystem;
    use crate::{ProcessOutcome, RunnerError, RunningProcess};
    use std::sync::{Arc, Mutex};

    struct MockProcess {
        outcome: ProcessOutcome,
        terminated: Arc<Mutex<bool>>,
    }

    impl RunningProcess for MockProcess {
        fn id(&self) -> u32 {
            42
        }

        fn wait(&mut self, _timeout: Duration) -> Result<ProcessOutcome, RunnerError> {
            Ok(self.outcome)
        }

        fn terminate(&mut self) -> Result<(), RunnerError> {
            *self.terminated.lock().unwrap() = true;
            Ok(())
        }
    }

    struct MockLauncher {
        outcome: ProcessOutcome,
        captured: Arc<Mutex<Vec<CommandSpec>>>,
        terminated: Arc<Mutex<bool>>,
    }

    impl ProcessLauncher for MockLauncher {
        fn launch(&self, command: &CommandSpec) -> Result<Box<dyn RunningProcess>, RunnerError> {
            self.captured.lock().unwrap().push(command.clone());
            Ok(Box::new(MockProcess {
                outcome: self.outcome,
                terminated: self.terminated.clone(),
            }))
        }
    }

    fn app() -> AppEntry {
        let mut app = AppEntry::new("app-1", "Example App", AppSource::Registry);
        app.publisher = Some("Example Corp".into());
        app
    }

    #[test]
    fn validate_hook_accepts_blank_and_rejects_multiline() {
        let fs = RealFileSystem;
        assert_eq!(validate_hook(None, &fs), Ok(None));
        assert_eq!(validate_hook(Some("   "), &fs), Ok(None));
        assert!(validate_hook(Some("powershell.exe -File a.ps1\ncalc.exe"), &fs).is_err());
        let spec = validate_hook(Some(r#""C:\Windows\System32\cmd.exe" /C exit 0"#), &fs)
            .unwrap()
            .unwrap();
        assert!(spec.program.ends_with("cmd.exe"));
        assert!(!spec.arguments.is_empty());
    }

    #[test]
    fn validate_hook_rejects_unclosed_quotes_and_accepts_quoted_paths() {
        let fs = InMemoryFileSystem::new().with_file(r"C:\Program Files\tool.exe", b"MZ");
        for invalid in [r#""foo"#, r#"'foo"#, r#"""#, r#"C:\tools\hook.exe "arg"#] {
            assert_eq!(
                validate_hook(Some(invalid), &fs),
                Err("unclosed quote in hook command".into()),
                "{invalid:?} must be rejected"
            );
        }

        let spec = validate_hook(Some(r#""C:\Program Files\tool.exe" --flag"#), &fs)
            .unwrap()
            .unwrap();
        assert_eq!(
            spec.program,
            std::path::PathBuf::from(r"C:\Program Files\tool.exe")
        );
        assert_eq!(
            spec.arguments,
            vec![CommandArgument::Quoted("--flag".into())]
        );
    }

    #[test]
    fn run_hook_injects_env_and_substitutes_placeholders_literally() {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let launcher = MockLauncher {
            outcome: ProcessOutcome::Exited(0),
            captured: captured.clone(),
            terminated: Arc::new(Mutex::new(false)),
        };
        let mut spec = validate_hook(
            Some(r#""powershell.exe" -File C:\hooks\run.ps1 {app_id}"#),
            &RealFileSystem,
        )
        .unwrap()
        .unwrap();
        spec.arguments
            .push(CommandArgument::Quoted("{phase}".into()));
        let outcome = run_hook(
            &launcher,
            &spec,
            &app(),
            HookPhase::Pre,
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(outcome.succeeded());
        let captured = captured.lock().unwrap();
        assert_eq!(captured.len(), 1);
        let command = &captured[0];
        assert_eq!(
            command.env.get("RBU_APP_ID").map(String::as_str),
            Some("app-1")
        );
        assert_eq!(
            command.env.get("RBU_APP_NAME").map(String::as_str),
            Some("Example App")
        );
        assert_eq!(
            command.env.get("RBU_PHASE").map(String::as_str),
            Some("pre")
        );
        let args: Vec<&str> = command
            .arguments
            .iter()
            .map(CommandArgument::as_str)
            .collect();
        assert!(args.contains(&"app-1"));
        assert!(args.contains(&"pre"));
    }

    #[test]
    fn nonzero_and_timeout_outcomes_report_failure_and_timeout_terminates() {
        let launcher = MockLauncher {
            outcome: ProcessOutcome::Exited(3),
            captured: Arc::new(Mutex::new(Vec::new())),
            terminated: Arc::new(Mutex::new(false)),
        };
        let spec = validate_hook(Some("powershell.exe -File a.ps1"), &RealFileSystem)
            .unwrap()
            .unwrap();
        let outcome = run_hook(
            &launcher,
            &spec,
            &app(),
            HookPhase::Post,
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(outcome.failed());
        assert_eq!(outcome.exit_code, Some(3));

        let terminated = Arc::new(Mutex::new(false));
        let launcher = MockLauncher {
            outcome: ProcessOutcome::TimedOut,
            captured: Arc::new(Mutex::new(Vec::new())),
            terminated: terminated.clone(),
        };
        let outcome = run_hook(
            &launcher,
            &spec,
            &app(),
            HookPhase::Post,
            Duration::from_millis(5),
        )
        .unwrap();
        assert!(outcome.timed_out);
        assert!(outcome.failed());
        assert!(*terminated.lock().unwrap());
    }

    #[test]
    fn cancelled_hook_terminates_process_without_waiting_for_timeout() {
        let terminated = Arc::new(Mutex::new(false));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let launcher = MockLauncher {
            outcome: ProcessOutcome::TimedOut,
            captured: captured.clone(),
            terminated: terminated.clone(),
        };
        let spec = validate_hook(Some("powershell.exe -File a.ps1"), &RealFileSystem)
            .unwrap()
            .unwrap();
        let abort = CancellationToken::new();
        abort.abort();
        let error = run_hook_cancellable(
            &launcher,
            &spec,
            &app(),
            HookPhase::Pre,
            Duration::from_secs(60),
            &abort,
            &|| {},
        )
        .unwrap_err();
        assert_eq!(error, "hook aborted by user");
        assert!(captured.lock().unwrap().is_empty());
        assert!(!*terminated.lock().unwrap());

        let abort = CancellationToken::new();
        let polls = std::sync::atomic::AtomicUsize::new(0);
        let error = run_hook_cancellable(
            &launcher,
            &spec,
            &app(),
            HookPhase::Pre,
            Duration::from_secs(60),
            &abort,
            &|| {
                if polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0 {
                    abort.abort();
                }
            },
        )
        .unwrap_err();
        assert_eq!(error, "hook aborted by user");
        assert_eq!(captured.lock().unwrap().len(), 1);
        assert!(*terminated.lock().unwrap());

        *terminated.lock().unwrap() = false;
        captured.lock().unwrap().clear();
        let terminate = CancellationToken::new();
        let polls = std::sync::atomic::AtomicUsize::new(0);
        let error = run_hook_cancellable(
            &launcher,
            &spec,
            &app(),
            HookPhase::Pre,
            Duration::from_secs(60),
            &terminate,
            &|| {
                if polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0 {
                    terminate.request_terminate();
                }
            },
        )
        .unwrap_err();
        assert_eq!(error, "hook terminated by user");
        assert_eq!(captured.lock().unwrap().len(), 1);
        assert!(*terminated.lock().unwrap());
    }
}
