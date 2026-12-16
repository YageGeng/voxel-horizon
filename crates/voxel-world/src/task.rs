//! Timed, panic-safe background tasks.

use std::panic::AssertUnwindSafe;
use std::time::{Duration, Instant};

use bevy::tasks::{AsyncComputeTaskPool, Task};

/// Result of a background task with its run time.
#[derive(Debug)]
pub struct TaskOutcome<T> {
    /// The value, or the panic message.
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
        // Ordinary workers need only the original execution timer and panic handling.
        Self::spawn_at_start(span, move |_| f())
    }

    /// Measure submission to task-body start without including the wait for the next poll.
    pub fn spawn_with_wait(
        span: tracing::Span,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Task<QueuedOutcome<T>> {
        let queued = Instant::now();
        TaskOutcome::spawn_at_start(span, move |start| {
            (start.duration_since(queued), f())
        })
    }

    /// Share one boundary between queue wait and execution without an extra worker clock read.
    fn spawn_at_start(
        span: tracing::Span,
        f: impl FnOnce(Instant) -> T + Send + 'static,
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
                });
            TaskOutcome {
                value,
                elapsed: start.elapsed(),
            }
        })
    }
}
