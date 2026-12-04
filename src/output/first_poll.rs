//! Future wrapper that announces a test has actually started running.
//!
//! Wraps the test body's future (which the macro-generated dispatch has
//! already `Box::pin`ned, so it is `Unpin`). On the very first call to
//! [`Future::poll`], [`FirstPoll`] emits a
//! [`LifecycleEvent::TestStarted`] on the lifecycle channel, sets the
//! thread-local "current test id" so the panic hook can check it, then
//! delegates to the inner future. Subsequent polls delegate unchanged.
//!
//! The `F: Unpin` bound means this struct is itself `Unpin`
//! (auto-derived when every field is `Unpin`), so the implementation
//! needs no pin-projection and the workspace's
//! `unsafe_code = "deny"` lint stays satisfied.

use std::pin::Pin;
use std::task::{Context, Poll};
use std::thread;
use std::time::Instant;

use super::events::{LifecycleEvent, TestId};

/// Wrap `inner` so the first `poll` emits `TestStarted`.
///
/// `test_id` should come from [`TestId::next`] at dispatch site;
/// `module_path`, `test_name`, `runtime_name` are static strings that
/// end up in the event (and, transitively, in the drawer's
/// [`super::events::TestState`]).
#[derive(Debug)]
pub struct FirstPoll<F> {
    /// `true` once the first poll has emitted the `TestStarted` event,
    /// used to make the announcement idempotent across polls.
    fired: bool,
    /// The wrapped test-body future; subsequent polls delegate to it.
    inner: F,
    /// `module_path!()` of the test, forwarded into the event.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    module_path: &'static str,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    /// Display name of the runtime hosting this test.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    runtime_name: &'static str,
    /// Identifier used by the drawer to correlate lifecycle and pipe
    /// events for this test.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    test_id: TestId,
    /// The test's identifier within its module.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    test_name: &'static str,
}

// TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
impl<F> FirstPoll<F> {
    #[must_use]
    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    pub const fn new(
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        inner: F,
        test_id: TestId,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        module_path: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        test_name: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        runtime_name: &'static str,
    ) -> Self {
        Self {
            inner,
            fired: false,
            test_id,
            module_path,
            test_name,
            runtime_name,
        }
    }
}

impl<F: Future + Unpin> Future for FirstPoll<F> {
    type Output = F::Output;

    #[inline]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = Pin::get_mut(self);
        if !this.fired {
            this.fired = true;
            super::panic_hook::set_current_test(Some(this.test_id));
            super::send_lifecycle(LifecycleEvent::TestStarted {
                test_id: this.test_id,
                module_path: this.module_path,
                test_name: this.test_name,
                runtime_name: this.runtime_name,
                thread: thread::current().id(),
                at: Instant::now(),
            });
        }
        Pin::new(&mut this.inner).poll(cx)
    }
}
