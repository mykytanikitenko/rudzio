//! Verifies that `rudzio::common::context::Suite::teardown` drains the shared
//! `TaskTracker` before returning. If it didn't, the runtime would be
//! dropped while the tracked task is still sleeping, the task would be
//! cancelled, and the marker log would never reach stdout.
//!
//! Structure:
//!   - The test body spawns a tracked future and returns immediately
//!     (we explicitly drop the `JoinHandle` wrapper so we don't await it).
//!   - The future sleeps 60ms, then emits the marker log.
//!   - The integration test asserts that the marker is present.

use std::time::Duration;

use rudzio::common::context::Test;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use tokio::time::sleep;

#[rudzio::suite([
    (
        runtime = Multithread::new,
        suite = rudzio::common::context::Suite,
        test = rudzio::common::context::Test,
    ),
])]
mod tests {
    use rudzio::context::Test as _;

    use super::{Duration, Test, sleep};
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.

    #[rudzio::test]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        clippy::print_stdout,
        clippy::unnecessary_wraps,
        reason = "this fixture verifies Suite::teardown drains the shared TaskTracker before returning; the tracked task prints a marker that integration tests grep for, and the framework requires the test fn signature to return anyhow::Result<()>"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn returns_before_tracked_task_completes(ctx: &Test) -> anyhow::Result<()> {
        let _join = ctx.spawn_tracked(async move {
            sleep(Duration::from_millis(60)).await;
            println!("tracker_drain_marker");
        });
        Ok(())
    }
}

#[rudzio::main]
fn main() {}
