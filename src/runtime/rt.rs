use std::future::poll_fn;
use std::task::Poll;
use std::time::Duration;

use crate::config::Config;
use crate::runtime::JoinError;

/// Async runtime abstraction.
///
/// Runtime implementations are not required to be `Send + Sync`. The framework
/// only ever uses a runtime from the single OS thread that created it, so
/// per-runtime structs can freely embed thread-bound primitives (e.g. compio's
/// own runtime handle, embassy's `Spawner`) without extra wrapping. The
/// `Send + Sync` assertion happens one level up, inside the `DynRuntime`
/// adapter that the runner actually holds.
pub trait Runtime<'rt>: 'rt {
    /// Block the current thread until `fut` completes.
    ///
    /// `fut` is not required to be `Send`: `block_on` drives it on the
    /// calling thread and never hands it off. Runtimes whose underlying
    /// `block_on` primitive does demand `Send` are expected to wrap the
    /// future internally with `send_wrapper::SendWrapper`.
    fn block_on<F>(&self, fut: F) -> F::Output
    where
        F: Future + 'rt,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F::Output: 'static;

    /// The [`Config`] this runtime was constructed from. Exposed so suite
    /// contexts (and anything downstream) can reach the resolved CLI and
    /// environment without re-parsing.
    fn config(&self) -> &Config;

    /// Human-readable label for this runtime, used by the default reporter
    /// in `test <name> [<runtime>] ... <outcome>` lines. Should be unique
    /// enough across runtimes the test binary mixes (e.g. `tokio::Multithread`
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    /// vs `compio::Runtime`).
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn name(&self) -> &'static str;

    /// Sleep for the given `duration` using the runtime's native timer.
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> + Send + 'rt;
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants

    /// Spawn a `Send` future onto the runtime.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    fn spawn<F>(&self, fut: F) -> impl Future<Output = Result<F::Output, JoinError>> + Send + 'rt
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
        F: Future + Send + 'static,
        F::Output: Send;

    /// Spawn a blocking closure onto a thread suitable for blocking I/O.
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn spawn_blocking<F, T>(
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        &self,
        func: F,
    ) -> impl Future<Output = Result<T, JoinError>> + Send + 'rt
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: FnOnce() -> T + Send + 'static,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/shared-error-types): error type `JoinError>> + 'rt` is returned by 10 functions; give each function its own error type and wrap shared causes as variants
        T: Send + 'static;

    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    /// Spawn a `!Send` future onto a thread-local executor.
    ///
    /// Runtimes that can only drive `Send` futures are expected to emulate
    /// local execution by wrapping `fut` (and its output where needed) with
    /// `send_wrapper::SendWrapper`.
    // TODO(lint/shared-error-types): error type `JoinError>> + 'rt` is returned by 10 functions; give each function its own error type and wrap shared causes as variants
    fn spawn_local<F>(&self, fut: F) -> impl Future<Output = Result<F::Output, JoinError>> + 'rt
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: Future + 'static;

    /// Yield control back to the runtime scheduler.
    ///
    /// Default implementation is runtime-agnostic: return `Pending` once after
    /// re-scheduling the current task, then complete on the next poll.
    #[inline]
    fn yield_now(&self) -> impl Future<Output = ()> + 'rt {
        let mut yielded = false;
        poll_fn(move |cx| {
            if yielded {
                Poll::Ready(())
            } else {
                yielded = true;
                cx.waker().wake_by_ref();
                Poll::Pending
            }
        })
    }
}
