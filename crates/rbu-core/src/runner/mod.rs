//! Uninstall execution engine built on mockable process and system ports.

mod events;
mod process;
mod queue;

pub use events::{
    QueueControl, QueueEvent, QueueEvents, QueueItemStatus, QueueResult, QueueSummary,
};
pub use process::{
    AppxRemover, CancelSignal, CancellationToken, LockingProcess, ProcessControl, ProcessLauncher,
    ProcessOutcome, RunnerError, RunningProcess, Sleeper, SystemSleeper,
};
pub use queue::{plan_queue_orders, RunnerDeps, UninstallOptions, UninstallQueue};
