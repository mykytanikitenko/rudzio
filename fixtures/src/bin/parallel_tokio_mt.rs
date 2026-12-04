//! Proves the runner dispatches tests concurrently.
//!
//! Three tests synchronise on a shared `tokio::sync::Barrier::new(3)` under
//! a 2s `tokio::time::timeout`. If the runner serialises, the first test
//! hits the barrier and times out before the others arrive — every test
//! fails. If the runner dispatches all three to the runtime together, the
//! barrier releases and all pass.

use std::error::Error;
use std::fmt;
use std::future::ready;
use std::sync::Arc;
use std::time::Duration;

use rudzio::Config;
use rudzio::context;
use rudzio::runtime::Runtime;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;
use rudzio::tokio_util::sync::CancellationToken;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::tokio_util::task::TaskTracker;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use tokio::sync::{Barrier, BarrierWaitResult};
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use tokio::time::timeout;

/// Number of tests that must hit the barrier before anyone proceeds.
const PARTIES: usize = 3;
/// Budget each test has to reach the barrier before failing the fixture.
const BARRIER_TIMEOUT: Duration = Duration::from_secs(2);

/// Sentinel error type that never occurs in practice.
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
#[derive(Debug)]
struct NeverFails;

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Display for NeverFails {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NeverFails")
    }
}

impl Error for NeverFails {}

/// Suite context that owns the shared barrier.
struct ParallelSuite<'suite_context, R>
where
    R: Runtime<'suite_context> + Sync,
{
    /// Barrier shared across every per-test context in this group.
    barrier: Arc<Barrier>,
    /// Per-suite cancellation token.
    cancel: CancellationToken,
    /// Borrow of the async runtime driving this suite.
    rt: &'suite_context R,
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
    /// Suite-shared task tracker.
    tracker: TaskTracker,
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl<'suite_context, R> fmt::Debug for ParallelSuite<'suite_context, R>
where
    R: Runtime<'suite_context> + Sync,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParallelSuite").finish_non_exhaustive()
    }
}

impl<'suite_context, R> context::Suite<'suite_context, R> for ParallelSuite<'suite_context, R>
where
    R: for<'rt> Runtime<'rt> + Sync,
{
    type ContextError = NeverFails;
    type SetupError = NeverFails;
    type TeardownError = NeverFails;
    type Test<'test_context>
        = ParallelTest<'test_context, R>
    where
        Self: 'test_context;
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`

    fn cancel_token(&self) -> &CancellationToken {
        &self.cancel
    }

    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn context<'test_context>(
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        &'test_context self,
        cancel: CancellationToken,
        config: &'test_context Config,
    ) -> impl Future<Output = Result<Self::Test<'test_context>, Self::ContextError>> + Send + 'test_context
    {
        ready(Ok(ParallelTest {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            barrier: Arc::clone(&self.barrier),
            cancel,
            config,
            rt: self.rt,
            tracker: self.tracker.clone(),
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        }))
    }

    fn rt(&self) -> &'suite_context R {
        self.rt
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Arc::new(Barrier::new(PARTIES))`; use a memory-mapped, reused-buffer, or borrowed alternative

    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn setup(
        rt: &'suite_context R,
        cancel: CancellationToken,
        _config: &'suite_context Config,
    ) -> impl Future<Output = Result<Self, Self::SetupError>> + Send + 'suite_context {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        ready(Ok(Self {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Arc::new(Barrier::new(PARTIES))`; use a memory-mapped, reused-buffer, or borrowed alternative
            barrier: Arc::new(Barrier::new(PARTIES)),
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

/// Per-test context handing out a clone of the shared barrier.
struct ParallelTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    /// Shared barrier from the suite context.
    barrier: Arc<Barrier>,
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
    /// Per-test cancellation token.
    cancel: CancellationToken,
    /// Resolved CLI/env configuration.
    config: &'test_context Config,
    /// Borrow of the async runtime driving this test.
    rt: &'test_context R,
    /// Suite-shared task tracker.
    tracker: TaskTracker,
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl<'test_context, R> fmt::Debug for ParallelTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParallelTest").finish_non_exhaustive()
    }
}

impl<'test_context, R> ParallelTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    /// Hand out a clone of the shared barrier.
    fn barrier(&self) -> Arc<Barrier> {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Arc::clone(&self.barrier)
    }
}

impl<'test_context, R> context::Test<'test_context, R> for ParallelTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    type TeardownError = NeverFails;

    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn cancel_token(&self) -> &CancellationToken {
        &self.cancel
    }

    fn config(&self) -> &Config {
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

    fn tracker(&self) -> &TaskTracker {
        &self.tracker
    }
}

#[rudzio::suite([
    (
        runtime = Multithread::new,
        suite = ParallelSuite,
        test = ParallelTest,
    ),
])]
mod tests {
    use super::{BARRIER_TIMEOUT, BarrierWaitResult, ParallelTest, timeout};

    #[rudzio::test]
    async fn first_hits_barrier(ctx: &ParallelTest) -> anyhow::Result<()> {
        let barrier = ctx.barrier();
        let _wait: BarrierWaitResult =
            timeout(BARRIER_TIMEOUT, barrier.wait())
                .await
                .map_err(|_elapsed| {
                    anyhow::anyhow!(
                        "barrier timed out \u{2014} runner did not dispatch concurrently"
                    )
                })?;
        Ok(())
    }

    #[rudzio::test]
    async fn second_hits_barrier(ctx: &ParallelTest) -> anyhow::Result<()> {
        let barrier = ctx.barrier();
        let _wait: BarrierWaitResult =
            timeout(BARRIER_TIMEOUT, barrier.wait())
                .await
                .map_err(|_elapsed| {
                    anyhow::anyhow!(
                        "barrier timed out \u{2014} runner did not dispatch concurrently"
                    )
                })?;
        Ok(())
    }

    #[rudzio::test]
    async fn third_hits_barrier(ctx: &ParallelTest) -> anyhow::Result<()> {
        let barrier = ctx.barrier();
        let _wait: BarrierWaitResult =
            timeout(BARRIER_TIMEOUT, barrier.wait())
                .await
                .map_err(|_elapsed| {
                    anyhow::anyhow!(
                        "barrier timed out \u{2014} runner did not dispatch concurrently"
                    )
                })?;
        Ok(())
    }
}

#[rudzio::main]
fn main() {}
