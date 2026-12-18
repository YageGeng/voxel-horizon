//! Timed, panic-safe background tasks.

use std::panic::AssertUnwindSafe;
use std::time::{Duration, Instant};

use bevy::tasks::{AsyncComputeTaskPool, Task};

/// Result of a background task with its run time.
#[derive(Debug)]
pub struct TaskOutcome<T> {
    /// The value, or a recoverable worker error or panic message.
    pub value: Result<T, String>,
    /// Time spent running the task body.
    pub elapsed: Duration,
}

/// Only workers that report queue delay carry it alongside their successful result.
pub type QueuedOutcome<T> = TaskOutcome<(Duration, T)>;

impl<T: Send + 'static> TaskOutcome<T> {
    /// Runs `f` on the async compute pool inside `span`, timing it and
    /// turning a panic into `Err` so one bad chunk cannot kill the game.
    pub fn spawn(
        span: tracing::Span,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Task<Self> {
        // Infallible workers only fail at the shared panic boundary.
        Self::spawn_at_start(span, move |_| Ok(f()))
    }

    /// Measure submission to task-body start without including the wait for the next poll.
    pub fn spawn_with_wait(
        span: tracing::Span,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Task<QueuedOutcome<T>> {
        // Keep ordinary generation and encoding on the same clock as disk restores.
        Self::try_spawn_with_wait(span, move || Ok(f()))
    }

    /// Send expected I/O failures to the same retry path as failed generation workers.
    pub(crate) fn try_spawn_with_wait(
        span: tracing::Span,
        f: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Task<QueuedOutcome<T>> {
        let queued = Instant::now();
        TaskOutcome::spawn_at_start(span, move |start| {
            f().map(|value| (start.duration_since(queued), value))
        })
    }

    /// Share one boundary between queue wait and execution without an extra worker clock read.
    fn spawn_at_start(
        span: tracing::Span,
        f: impl FnOnce(Instant) -> Result<T, String> + Send + 'static,
    ) -> Task<Self> {
        AsyncComputeTaskPool::get().spawn(async move {
            let _entered = span.enter();
            let start = Instant::now();
            let value = std::panic::catch_unwind(AssertUnwindSafe(|| f(start)))
                .map_err(|payload| {
                    payload
                        .downcast_ref::<&str>()
                        .map(|s| (*s).to_owned())
                        .or_else(|| payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "unknown panic".to_owned())
                })
                // Preserve normal worker failures without manufacturing a panic.
                .flatten();
            TaskOutcome {
                value,
                elapsed: start.elapsed(),
            }
        })
    }
}
