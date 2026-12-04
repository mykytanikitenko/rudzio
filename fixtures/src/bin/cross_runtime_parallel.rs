//! Proves the per-runtime-group std threads run concurrently.
//!
//! Two runtime groups (tokio multi-thread + compio) each have one test.
//! Both tests block on a shared `std::sync::Barrier::new(2)` via the
//! runtime's `spawn_blocking`. If the two groups run in parallel (one
//! OS thread per group) the barrier releases and both pass. If they
//! were serialised, the first group's test would wait forever — the
//! watchdog thread then exits the process with code 2.

use std::error::Error;
use std::fmt;
use std::future::ready;
use std::process::exit;
use std::sync::{Arc, Barrier, BarrierWaitResult, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rudzio::Config;
use rudzio::context;
use rudzio::runtime::Runtime;
use rudzio::runtime::compio::Runtime as CompioRuntime;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;
use rudzio::tokio_util::sync::CancellationToken;
use rudzio::tokio_util::task::TaskTracker;

/// Maximum time the watchdog thread waits before aborting the process.
const WATCHDOG_TIMEOUT: Duration = Duration::from_secs(5);

/// Shared suite context starting the watchdog once per process.
struct CrossSuite<'suite_context, R>
where
    R: Runtime<'suite_context> + Sync,
{
    /// Per-suite cancellation token.
    cancel: CancellationToken,
    /// Borrow of the async runtime driving the suite context.
    rt: &'suite_context R,
    /// Suite-shared task tracker.
    tracker: TaskTracker,
}

/// Per-test context exposing `spawn_blocking` on the group's runtime.
struct CrossTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    /// Per-test cancellation token.
    cancel: CancellationToken,
    /// Resolved CLI/env configuration.
    config: &'test_context Config,
    /// Borrow of the async runtime driving this test.
    rt: &'test_context R,
    /// Suite-shared task tracker.
    tracker: TaskTracker,
}

/// Sentinel error type that never occurs in practice.
#[derive(Debug)]
struct NeverFails;
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Display for NeverFails {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NeverFails")
    }
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl Error for NeverFails {}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl<'suite_context, R> fmt::Debug for CrossSuite<'suite_context, R>
where
    R: Runtime<'suite_context> + Sync,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CrossSuite").finish_non_exhaustive()
        // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
    }
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl<'test_context, R> fmt::Debug for CrossTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CrossTest").finish_non_exhaustive()
    }
}

impl<'suite_context, R> context::Suite<'suite_context, R> for CrossSuite<'suite_context, R>
where
    R: for<'rt> Runtime<'rt> + Sync,
{
    type ContextError = NeverFails;
    type SetupError = NeverFails;
    type TeardownError = NeverFails;
    type Test<'test_context>
        = CrossTest<'test_context, R>
    where
        Self: 'test_context;

    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn cancel_token(&self) -> &CancellationToken {
        &self.cancel
    }

    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn context<'test_context>(
        &'test_context self,
        cancel: CancellationToken,
        config: &'test_context Config,
    ) -> impl Future<Output = Result<Self::Test<'test_context>, Self::ContextError>> + Send + 'test_context
    {
        ready(Ok(CrossTest {
            cancel,
            config,
            rt: self.rt,
            tracker: self.tracker.clone(),
        }))
    }
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`

    fn rt(&self) -> &'suite_context R {
        self.rt
    }

    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn setup(
        rt: &'suite_context R,
        cancel: CancellationToken,
        _config: &'suite_context Config,
    ) -> impl Future<Output = Result<Self, Self::SetupError>> + Send + 'suite_context {
        start_watchdog();
        ready(Ok(Self {
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            cancel: cancel.child_token(),
            rt,
            tracker: TaskTracker::new(),
        }))
    }

    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn teardown(
        self,
        _cancel: CancellationToken,
    ) -> impl Future<Output = Result<(), Self::TeardownError>> + Send + 'suite_context {
        ready(Ok(()))
    }

    fn tracker(&self) -> &TaskTracker {
        &self.tracker
    }
}

impl<'test_context, R> context::Test<'test_context, R> for CrossTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    type TeardownError = NeverFails;

    fn cancel_token(&self) -> &CancellationToken {
        &self.cancel
    }

    fn config(&self) -> &Config {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        self.config
    }

    fn rt(&self) -> &'test_context R {
        self.rt
    }

    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn teardown(
        self,
        _cancel: CancellationToken,
    ) -> impl Future<Output = Result<(), Self::TeardownError>> + Send + 'test_context {
        ready(Ok(()))
    }

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Arc::new(Barrier::new(2))`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    fn tracker(&self) -> &TaskTracker {
        &self.tracker
    }
}

// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
/// Lazily construct the `Barrier` shared across the two runtime groups.
fn shared_barrier() -> Arc<Barrier> {
    static BARRIER: OnceLock<Arc<Barrier>> = OnceLock::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Arc::new(Barrier::new(2))`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    Arc::clone(BARRIER.get_or_init(|| Arc::new(Barrier::new(2))))
}

/// Spawn a one-shot watchdog thread that aborts the process if the
/// cross-runtime barrier hasn't released within [`WATCHDOG_TIMEOUT`].
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
#[expect(
    clippy::print_stderr,
    clippy::exit,
    reason = "this fixture's watchdog must abort the process with a non-zero code if the cross-runtime barrier never releases (the only way to surface a stuck-serialised run from a thread that has no async runtime), and eprintln! is the deliberate channel for the diagnostic line the integration test greps"
)]
fn start_watchdog() {
    static WATCHDOG: OnceLock<()> = OnceLock::new();
    let _init: &() = WATCHDOG.get_or_init(|| {
        let _jh: JoinHandle<()> = thread::spawn(|| {
            thread::sleep(WATCHDOG_TIMEOUT);
            eprintln!(
                "cross-runtime watchdog: > {}s elapsed without barrier release — exiting",
                WATCHDOG_TIMEOUT.as_secs(),
            );
            exit(2);
        });
    });
}

#[rudzio::suite([
    (
        runtime = Multithread::new,
        suite = CrossSuite,
        test = CrossTest,
    ),
    (
        runtime = CompioRuntime::new,
        suite = CrossSuite,
        test = CrossTest,
    ),
])]
mod tests {
    use rudzio::context::Test as _;

    use super::{BarrierWaitResult, CrossTest, shared_barrier};

    #[rudzio::test]
    async fn waits_on_cross_runtime_barrier(ctx: &CrossTest) -> anyhow::Result<()> {
        let barrier = shared_barrier();
        let _wait: BarrierWaitResult = ctx
            .spawn_blocking(move || barrier.wait())
            .await
            .map_err(|err| anyhow::anyhow!("spawn_blocking failed: {err}"))?;
        Ok(())
    }
}

#[rudzio::main]
fn main() {}
