//! Gradual cancellation fixture.
//!
//! The test spawns a tracked background task that awaits the context's cancel
//! token, prints a cleanup marker once the token fires, and then returns. The
//! run is driven with `--run-timeout=1`, so the root token is cancelled while
//! the task is still in-flight. Suite teardown calls `tracker.wait()`, which
//! cannot return until the tracked task finishes — the marker therefore
//! always appears in the output before the process exits.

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
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        reason = "this fixture verifies that a tracked task's cleanup marker reaches stdout before the process exits even when the root cancel token fires mid-task; integration tests grep for the marker"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    async fn task_cleans_up_on_cancel(ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/drop-call): `drop(<call>)` discards a freshly-computed value (often a `Result` from `.write_all`/`.flush`/`.remove_file`/`.send`/`.spawn`) — propagate or handle it instead; `drop(ident)` for an explicit guard and `drop(x.take())`/`drop(x.insert(..))` (discarding a non-error Option value) are allowed
        let token = ctx.cancel_token().clone();
        // `spawn_tracked` is eager: the inner `rt.spawn` runs synchronously,
        // so dropping the returned join future is fine — the task is already
        // in the pool and tracked.
        // TODO(lint/drop-call): `drop(<call>)` discards a freshly-computed value (often a `Result` from `.write_all`/`.flush`/`.remove_file`/`.send`/`.spawn`) — propagate or handle it instead; `drop(ident)` for an explicit guard and `drop(x.take())`/`drop(x.insert(..))` (discarding a non-error Option value) are allowed
        drop(ctx.spawn_tracked(async move {
            token.cancelled().await;
            // Simulate a little graceful shutdown work before the marker.
            sleep(Duration::from_millis(50)).await;
            println!("gradual_cancel_cleanup_marker");
        }));

        // Hold the test open until cancellation arrives so the tracked task
        // is still running when the root token fires.
        let _unused = ctx
            .cancel_token()
            .run_until_cancelled(async {
                sleep(Duration::from_secs(30)).await;
            })
            .await;

        Ok(())
    }
}

#[rudzio::main]
fn main() {}
