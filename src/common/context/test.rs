use std::convert::Infallible;
use std::fmt;
use std::future::ready;

use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::config::Config;
use crate::context;
use crate::runtime::Runtime;

pub struct Test<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    /// Child cancellation token scoped to this test.
    cancel: CancellationToken,
    /// Resolved CLI/env configuration, handed down from the suite.
    config: &'test_context Config,
    /// Borrow of the async runtime driving the test.
    rt: &'test_context R,
    /// Shared task tracker inherited from the suite context.
    tracker: TaskTracker,
}

impl<'test_context, R> Test<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    /// Construct a per-test context bundle.
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub(crate) const fn new(
        cancel: CancellationToken,
        rt: &'test_context R,
        tracker: TaskTracker,
        config: &'test_context Config,
    ) -> Self {
        Self {
            cancel,
            config,
            rt,
            tracker,
        }
    }
}
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl<'test_context, R> fmt::Debug for Test<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Test").finish_non_exhaustive()
    }
}

impl<'test_context, R> context::Test<'test_context, R> for Test<'test_context, R>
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

    #[inline]
    fn rt(&self) -> &'test_context R {
        self.rt
    }
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`

    #[inline]
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn teardown(
        self,
        _cancel: CancellationToken,
    ) -> impl Future<Output = Result<(), Self::TeardownError>> + Send + 'test_context {
        self.cancel.cancel();
        ready(Ok(()))
    }

    #[inline]
    fn tracker(&self) -> &TaskTracker {
        &self.tracker
    }
}
