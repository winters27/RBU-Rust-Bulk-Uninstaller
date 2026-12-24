//! Process execution ports used by the uninstall queue.
//!
//! All operating-system work lives behind these traits so the queue can be
//! tested without spawning anything.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::command::CommandSpec;

/// Failure from the process layer.
#[derive(Debug, thiserror::Error)]
pub enum RunnerError {
    #[error("{0}")]
    Message(String),
    #[error("process launch failed: {0}")]
    Launch(String),
    #[error("process wait failed: {0}")]
    Wait(String),
    #[error("process termination failed: {0}")]
    Terminate(String),
    #[error("locking process scan failed: {0}")]
    Locks(String),
    #[error("restore point failed: {0}")]
    Restore(String),
    #[error("AppX removal failed: {0}")]
    Appx(String),
    #[error("operation aborted")]
    Aborted,
    #[error("operation terminated by user")]
    Terminated,
    #[error("operation timed out")]
    TimedOut,
}

impl RunnerError {
    pub fn message(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }

    pub fn launch(message: impl Into<String>) -> Self {
        Self::Launch(message.into())
    }

    pub fn wait(message: impl Into<String>) -> Self {
        Self::Wait(message.into())
    }

    pub fn terminate(message: impl Into<String>) -> Self {
        Self::Terminate(message.into())
    }

    pub fn locks(message: impl Into<String>) -> Self {
        Self::Locks(message.into())
    }

    pub fn restore(message: impl Into<String>) -> Self {
        Self::Restore(message.into())
    }

    pub fn appx(message: impl Into<String>) -> Self {
        Self::Appx(message.into())
    }

    pub fn aborted() -> Self {
        Self::Aborted
    }

    pub fn terminated() -> Self {
        Self::Terminated
    }

    pub fn timed_out() -> Self {
        Self::TimedOut
    }
}

/// Cooperative cancellation state shared by queue controls, hooks, Force
/// stages and the AppX remover.
#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    aborted: Arc<AtomicBool>,
    terminated: Arc<AtomicBool>,
}

/// One observation of a [`CancellationToken`]. `Terminated` is one-shot so a
/// stale Terminate Hung request never kills a later process.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CancelSignal {
    #[default]
    None,
    Aborted,
    Terminated,
}

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// A child operation id that shares the parent's Abort state but owns its
    /// own one-shot Terminate Hung signal.
    pub fn fork(&self) -> Self {
        Self {
            aborted: Arc::clone(&self.aborted),
            terminated: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn abort(&self) {
        self.aborted.store(true, Ordering::SeqCst);
    }

    pub fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::SeqCst)
    }

    pub fn request_terminate(&self) {
        self.terminated.store(true, Ordering::SeqCst);
    }

    pub fn clear_terminate(&self) {
        self.terminated.store(false, Ordering::SeqCst);
    }

    /// Poll once. Abort wins over a pending Terminate Hung request.
    pub fn signal(&self) -> CancelSignal {
        if self.is_aborted() {
            CancelSignal::Aborted
        } else if self.terminated.swap(false, Ordering::SeqCst) {
            CancelSignal::Terminated
        } else {
            CancelSignal::None
        }
    }
}

/// Outcome of waiting for a launched process and its job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessOutcome {
    Exited(i32),
    TimedOut,
}

/// A process that has been launched and assigned to a job object.
pub trait RunningProcess: Send {
    fn id(&self) -> u32;
    fn wait(&mut self, timeout: Duration) -> Result<ProcessOutcome, RunnerError>;
    fn terminate(&mut self) -> Result<(), RunnerError>;
}

/// Launches a command with its children tracked as one unit.
pub trait ProcessLauncher: Send + Sync {
    fn launch(&self, command: &CommandSpec) -> Result<Box<dyn RunningProcess>, RunnerError>;
}

/// A process holding files in an installation directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockingProcess {
    pub pid: u32,
    pub name: String,
}

/// Finds and terminates processes that lock an installation directory.
pub trait ProcessControl: Send + Sync {
    fn find_locking(&self, path: &Path) -> Result<Vec<LockingProcess>, RunnerError>;
    fn terminate(&self, pid: u32) -> Result<(), RunnerError>;
}

/// Delay abstraction so retry timing is deterministic in tests.
pub trait Sleeper: Send + Sync {
    fn sleep(&self, duration: Duration);
}

/// Real thread sleep used by the CLI and GUI.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemSleeper;

impl Sleeper for SystemSleeper {
    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// Removes an AppX/MSIX package by full package name.
pub trait AppxRemover: Send + Sync {
    fn remove(&self, package_full_name: &str) -> Result<(), RunnerError>;

    /// Remove one package while cooperatively polling `cancel`. `poll` advances
    /// the caller's control channel and must be cheap and non-blocking.
    ///
    /// The default keeps older mock implementations source-compatible and only
    /// checks cancellation before starting; process-backed implementations
    /// override this to terminate the child tree mid-removal.
    fn remove_with_cancel(
        &self,
        package_full_name: &str,
        _timeout: Duration,
        cancel: &CancellationToken,
        poll: &dyn Fn(),
    ) -> Result<(), RunnerError> {
        poll();
        match cancel.signal() {
            CancelSignal::Aborted => Err(RunnerError::aborted()),
            CancelSignal::Terminated => Err(RunnerError::terminated()),
            CancelSignal::None => self.remove(package_full_name),
        }
    }
}
