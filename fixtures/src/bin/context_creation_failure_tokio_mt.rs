//! Exercises the per-test branch where `Suite::context(...)` returns `Err`.
//!
//! Per the macro: every test whose context creation fails is reported
//! with the distinct `[SETUP]` status tag (it never executed the body)
//! and counted toward the `failed` summary bucket; the run exits with
//! code 1.

use std::error::Error;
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

/// Error type used to fail context creation on purpose.
#[derive(Debug)]
struct ContextErr;
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Display for ContextErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("context_creation_failed_by_design")
    }
}

impl Error for ContextErr {}

/// Suite context that always fails to produce a per-test context.
struct BrokenContextSuite<'suite_context, R>
where
    R: Runtime<'suite_context> + Sync,
{
    /// Per-suite cancellation token; child of the runner's root token.
    cancel: CancellationToken,
    /// Borrow of the async runtime driving this suite.
    rt: &'suite_context R,
    /// Suite-shared task tracker.
    tracker: TaskTracker,
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl<'suite_context, R> fmt::Debug for BrokenContextSuite<'suite_context, R>
where
    R: Runtime<'suite_context> + Sync,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrokenContextSuite").finish_non_exhaustive()
    }
}

impl<'suite_context, R> context::Suite<'suite_context, R> for BrokenContextSuite<'suite_context, R>
where
    R: for<'rt> Runtime<'rt> + Sync,
{
    type ContextError = ContextErr;
    type SetupError = ContextErr;
    type TeardownError = ContextErr;
    type Test<'test_context>
        = NeverBuiltTest<'test_context, R>
    where
        Self: 'test_context;

    fn cancel_token(&self) -> &CancellationToken {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        &self.cancel
    }

    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn context<'test_context>(
        &'test_context self,
        _cancel: CancellationToken,
        _config: &'test_context Config,
    ) -> impl Future<Output = Result<Self::Test<'test_context>, Self::ContextError>> + Send + 'test_context
    {
        ready(Err(ContextErr))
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
        ready(Ok(Self {
            cancel: cancel.child_token(),
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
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

/// Test context placeholder; never actually constructed because
/// [`BrokenContextSuite::context`] always errors.
struct NeverBuiltTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    /// Per-test cancellation token.
    cancel: CancellationToken,
    /// Resolved CLI/env configuration.
    config: &'test_context Config,
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
    /// Borrow of the async runtime driving this test.
    rt: &'test_context R,
    /// Suite-shared task tracker.
    tracker: TaskTracker,
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl<'test_context, R> fmt::Debug for NeverBuiltTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NeverBuiltTest").finish_non_exhaustive()
    }
}

impl<'test_context, R> context::Test<'test_context, R> for NeverBuiltTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    type TeardownError = ContextErr;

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

    fn tracker(&self) -> &TaskTracker {
        &self.tracker
    }
}

#[rudzio::suite([
    (
        runtime = Multithread::new,
        // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
        suite = BrokenContextSuite,
        test = NeverBuiltTest,
    ),
])]
mod tests {
    // TODO(lint/panic-macros): `unreachable!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
    use super::NeverBuiltTest;

    #[rudzio::test]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        clippy::unreachable,
        reason = "this fixture exercises Suite::context returning Err; the body must be unreachable to confirm the runner reports SETUP without invoking it"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn first(_ctx: &NeverBuiltTest) -> anyhow::Result<()> {
        // TODO(lint/panic-macros): `unreachable!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        // TODO(lint/panic-macros): `unreachable!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        unreachable!("body must not run when context() fails")
    }

    #[rudzio::test]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        clippy::unreachable,
        reason = "this fixture exercises Suite::context returning Err; the body must be unreachable to confirm the runner reports SETUP without invoking it"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn second(_ctx: &NeverBuiltTest) -> anyhow::Result<()> {
        // TODO(lint/panic-macros): `unreachable!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        unreachable!("body must not run when context() fails")
    }
}

#[rudzio::main]
fn main() {}
