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

impl<T: Send + 'static> TaskOutcome<T> {
    /// Runs `f` on the async compute pool inside `span`, timing it and
    /// turning a panic into `Err` so one bad chunk cannot kill the game.
    pub fn spawn(
        span: tracing::Span,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Task<Self> {
        AsyncComputeTaskPool::get().spawn(async move {
            let _entered = span.enter();
            let start = Instant::now();
            let value = std::panic::catch_unwind(AssertUnwindSafe(f)).map_err(
                |payload| {
                    payload
                        .downcast_ref::<&str>()
                        .map(|s| (*s).to_owned())
                        .or_else(|| payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "unknown panic".to_owned())
                },
            );
            TaskOutcome {
                value,
                elapsed: start.elapsed(),
            }
        })
    }
}
