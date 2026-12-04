//! Verifies the suite macro supports `&mut TestCtx` as the test parameter.
//!
//! The `MutableTest` context carries a plain `u32` counter (no interior
//! mutability). A `&mut MutableTest` test mutates it and asserts the new
//! value, which only compiles + runs correctly if the macro:
//!   1. transforms `&mut MutableTest` → `&'a mut MutableTest<'a, R>` while
//!      preserving the `mut` qualifier;
//!   2. binds the per-test ctx as `let mut ctx = ...` so `&mut ctx` is
//!      borrowable;
//!   3. dispatches with `&mut ctx`, not `&ctx`.

use std::convert::Infallible;
use std::fmt;
use std::future::ready;

use rudzio::Config;
use rudzio::context;
use rudzio::runtime::Runtime;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;
use rudzio::tokio_util::sync::CancellationToken;
use rudzio::tokio_util::task::TaskTracker;

/// Suite context with no shared state beyond a runtime borrow.
struct MutableSuite<'suite_context, R>
where
    R: Runtime<'suite_context> + Sync,
{
    /// Per-suite cancellation token.
    cancel: CancellationToken,
    /// Borrow of the async runtime driving this suite.
    rt: &'suite_context R,
    /// Suite-shared task tracker.
    tracker: TaskTracker,
}

/// Per-test context exposing a private `u32` counter mutated by the test
/// body via `&mut self` accessors. The fixture verifies the suite macro
/// preserves the `mut` qualifier when binding the per-test context.
struct MutableTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    /// Per-test cancellation token.
    cancel: CancellationToken,
    /// Resolved CLI/env configuration.
    config: &'test_context Config,
    /// Counter mutated by the test body; reset to 0 by every fresh
    /// `Suite::context` invocation so per-test isolation can be asserted.
    counter: u32,
    /// Borrow of the async runtime driving this test.
    rt: &'test_context R,
    /// Suite-shared task tracker.
    tracker: TaskTracker,
}
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl<'suite_context, R> fmt::Debug for MutableSuite<'suite_context, R>
where
    R: Runtime<'suite_context> + Sync,
{
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MutableSuite").finish_non_exhaustive()
    }
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl<'test_context, R> fmt::Debug for MutableTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MutableTest")
            .field("counter", &self.counter)
            .finish_non_exhaustive()
    }
}

impl<'suite_context, R> context::Suite<'suite_context, R> for MutableSuite<'suite_context, R>
where
    R: for<'rt> Runtime<'rt> + Sync,
{
    type ContextError = Infallible;
    type SetupError = Infallible;
    type TeardownError = Infallible;
    type Test<'test_context>
        = MutableTest<'test_context, R>
    where
        Self: 'test_context;

    #[inline]
    fn cancel_token(&self) -> &CancellationToken {
        &self.cancel
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    }

    #[inline]
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn context<'test_context>(
        &'test_context self,
        cancel: CancellationToken,
        config: &'test_context Config,
    ) -> impl Future<Output = Result<Self::Test<'test_context>, Self::ContextError>> + Send + 'test_context
    {
        ready(Ok(MutableTest {
            cancel,
            config,
            counter: 0,
            rt: self.rt,
            tracker: self.tracker.clone(),
        }))
    }

    #[inline]
    fn rt(&self) -> &'suite_context R {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        self.rt
    }

    #[inline]
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn setup(
        rt: &'suite_context R,
        cancel: CancellationToken,
        _config: &'suite_context Config,
    ) -> impl Future<Output = Result<Self, Self::SetupError>> + Send + 'suite_context {
        ready(Ok(Self {
            cancel: cancel.child_token(),
            rt,
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            tracker: TaskTracker::new(),
        }))
    }

    #[inline]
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

impl<'test_context, R> MutableTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    /// Read the current counter value (used by test bodies to assert
    /// isolation and the result of mutations).
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    const fn counter(&self) -> u32 {
        self.counter
    }

    /// Increment the counter by 1 using saturating arithmetic.
    const fn increment(&mut self) {
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        self.counter = self.counter.saturating_add(1);
    }

    /// Replace the counter with the given value.
    const fn set_counter(&mut self, value: u32) {
        self.counter = value;
    }
}

impl<'test_context, R> context::Test<'test_context, R> for MutableTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    type TeardownError = Infallible;

    #[inline]
    fn cancel_token(&self) -> &CancellationToken {
        &self.cancel
    }

    #[inline]
    fn config(&self) -> &Config {
        self.config
    }
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`

    #[inline]
    fn rt(&self) -> &'test_context R {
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
    (
        runtime = Multithread::new,
        suite = MutableSuite,
        test = MutableTest,
    ),
])]
mod tests {
    use super::MutableTest;

    /// Mutate the per-test counter via `&mut` and assert the new value.
    /// Each test gets a fresh ctx, so this should always read 0 -> 3.
    #[rudzio::test]
    async fn mutates_via_mut_borrow(ctx: &mut MutableTest) -> anyhow::Result<()> {
        anyhow::ensure!(ctx.counter() == 0, "fresh ctx should start at 0");
        ctx.increment();
        ctx.increment();
        ctx.increment();
        anyhow::ensure!(ctx.counter() == 3, "counter must reflect mutations");
        Ok(())
    }

    /// Sync test body still gets `&mut` access.
    #[rudzio::test]
    fn sync_mutates_via_mut_borrow(ctx: &mut MutableTest) -> anyhow::Result<()> {
        ctx.set_counter(42);
        anyhow::ensure!(ctx.counter() == 42, "sync &mut must work too");
        Ok(())
    }

    /// Verify isolation — a new ctx is created per test, so the counter is
    /// 0 here even though the previous tests left their ctx with non-zero
    /// values.
    #[rudzio::test]
    async fn fresh_ctx_per_test(ctx: &mut MutableTest) -> anyhow::Result<()> {
        anyhow::ensure!(
            ctx.counter() == 0,
            "each test should get a fresh ctx — got counter={}",
            ctx.counter(),
        );
        Ok(())
    }
}

#[rudzio::main]
fn main() {}
