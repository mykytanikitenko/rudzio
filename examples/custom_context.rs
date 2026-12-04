//! Hand-rolled `Suite` / `Test` implementation showing suite-level
//! shared state (a counter) that per-test contexts see.
//!
//! ```sh
//! cargo run --example custom_context
//! ```

use std::convert::Infallible;
use std::fmt;
use std::future::ready;
use std::sync::atomic::{AtomicUsize, Ordering};

use rudzio::Config;
use rudzio::context;
use rudzio::runtime::Runtime;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;
use rudzio::tokio_util::sync::CancellationToken;
use rudzio::tokio_util::task::TaskTracker;

/// Suite-level state: a shared counter bumped every time a per-test
/// context is produced.
struct CountingSuite<'suite_context, Rt>
where
    Rt: Runtime<'suite_context> + Sync,
{
    /// Per-suite cancellation token.
    cancel: CancellationToken,
    /// Borrow of the async runtime driving this suite.
    rt: &'suite_context Rt,
    /// Counter incremented once per per-test context emitted by
    /// `context()`. Each `CountingTest` reads its own 1-based ordinal
    /// from this counter.
    tests_created: AtomicUsize,
    /// Suite-shared task tracker.
    tracker: TaskTracker,
}
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl<'suite_context, Rt> fmt::Debug for CountingSuite<'suite_context, Rt>
where
    Rt: Runtime<'suite_context> + Sync,
{
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CountingSuite")
            .field("tests_created", &self.tests_created.load(Ordering::SeqCst))
            .finish()
    }
}

impl<'suite_context, Rt> context::Suite<'suite_context, Rt> for CountingSuite<'suite_context, Rt>
where
    Rt: for<'any> Runtime<'any> + Sync,
{
    type ContextError = Infallible;
    type SetupError = Infallible;
    type TeardownError = Infallible;
    type Test<'test_context>
        = CountingTest<'test_context, Rt>
    where
        Self: 'test_context;

    #[inline]
    fn cancel_token(&self) -> &CancellationToken {
        &self.cancel
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    }

    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn context<'test_context>(
        &'test_context self,
        cancel: CancellationToken,
        config: &'test_context Config,
    ) -> impl Future<Output = Result<Self::Test<'test_context>, Self::ContextError>> + Send + 'test_context
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    {
        // Each test body sees its own 1-based ordinal, and the suite's
        // counter keeps climbing across the whole group.
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        let nth = self
            .tests_created
            .fetch_add(1, Ordering::SeqCst)
            .saturating_add(1);
        ready(Ok(CountingTest::new(
            cancel,
            config,
            nth,
            self.rt,
            self.tracker.clone(),
        )))
    }

    #[inline]
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn rt(&self) -> &'suite_context Rt {
        self.rt
    }

    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn setup(
        rt: &'suite_context Rt,
        cancel: CancellationToken,
        _config: &'suite_context Config,
    ) -> impl Future<Output = Result<Self, Self::SetupError>> + Send + 'suite_context {
        ready(Ok(Self {
            cancel: cancel.child_token(),
            rt,
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            tests_created: AtomicUsize::new(0),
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

    #[inline]
    fn tracker(&self) -> &TaskTracker {
        &self.tracker
    }
}

/// Per-test context, handed the ordinal the suite assigned. Marked
/// `#[non_exhaustive]` so external callers go through the constructor;
/// new fields can be added later without breaking downstream code.
#[non_exhaustive]
pub struct CountingTest<'test_context, Rt>
where
    Rt: Runtime<'test_context> + Sync,
{
    /// Per-test cancellation token.
    cancel: CancellationToken,
    /// Resolved CLI/env configuration.
    config: &'test_context Config,
    /// 1-based ordinal of this per-test context within the suite,
    /// assigned by `CountingSuite::context()`.
    nth: usize,
    /// Borrow of the async runtime driving this test.
    rt: &'test_context Rt,
    /// Suite-shared task tracker.
    tracker: TaskTracker,
}

impl<'test_context, Rt> CountingTest<'test_context, Rt>
where
    Rt: Runtime<'test_context> + Sync,
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
{
    /// Construct a `CountingTest` with the given suite-assigned
    /// ordinal. Exposed so the suite's `context()` (which lives in
    /// the same crate as this struct in the example) can build one.
    #[inline]
    #[must_use]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub const fn new(
        cancel: CancellationToken,
        config: &'test_context Config,
        nth: usize,
        rt: &'test_context Rt,
        tracker: TaskTracker,
    ) -> Self {
        Self {
            cancel,
            config,
            nth,
            rt,
            tracker,
        }
    }

    /// 1-based ordinal of this test within its suite.
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
    #[inline]
    #[must_use]
    pub const fn nth(&self) -> usize {
        self.nth
    }
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl<'test_context, Rt> fmt::Debug for CountingTest<'test_context, Rt>
where
    Rt: Runtime<'test_context> + Sync,
{
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CountingTest")
            .field("nth", &self.nth)
            .finish()
    }
}

impl<'test_context, Rt> context::Test<'test_context, Rt> for CountingTest<'test_context, Rt>
where
    Rt: Runtime<'test_context> + Sync,
{
    type TeardownError = Infallible;

    #[inline]
    fn cancel_token(&self) -> &CancellationToken {
        &self.cancel
    }

    #[inline]
    fn config(&self) -> &Config {
        self.config
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    }

    #[inline]
    fn rt(&self) -> &'test_context Rt {
        self.rt
    }

    #[inline]
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn teardown(
        self,
        _cancel: CancellationToken,
    ) -> impl Future<Output = Result<(), Self::TeardownError>> + Send + 'test_context {
        ready(Ok(()))
    }

    #[inline]
    fn tracker(&self) -> &TaskTracker {
        &self.tracker
    }
}

#[rudzio::suite([
    (runtime = Multithread::new, suite = CountingSuite, test = CountingTest),
])]
mod tests {
    use super::CountingTest;

    #[rudzio::test]
    async fn first(ctx: &CountingTest) -> anyhow::Result<()> {
        anyhow::ensure!(ctx.nth() >= 1);
        Ok(())
    }

    #[rudzio::test]
    async fn second(ctx: &CountingTest) -> anyhow::Result<()> {
        anyhow::ensure!(ctx.nth() >= 1);
        Ok(())
    }

    #[rudzio::test]
    async fn third(ctx: &CountingTest) -> anyhow::Result<()> {
        anyhow::ensure!(ctx.nth() >= 1);
        Ok(())
    }
}

#[rudzio::main]
fn main() {}
