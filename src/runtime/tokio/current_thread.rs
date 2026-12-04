//! Current-thread tokio runtime paired with a `LocalSet` for `!Send` futures.

use std::fmt;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::time::Duration;

// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use send_wrapper::SendWrapper;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use tokio::runtime::{Builder, Runtime as TokioRuntime};
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use tokio::task::LocalSet;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use tokio::time::sleep;

use crate::config::Config;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use crate::runtime::tokio::error::tokio_join_error_to_join_error;
use crate::runtime::{JoinError, Runtime};

pub struct CurrentThread {
    /// Resolved [`Config`] this runtime was constructed from.
    config: Config,
    /// Thread-local executor used to drive `!Send` futures. `LocalSet` is
    /// `!Send`/`!Sync`; `SendWrapper` promotes this struct to `Send + Sync`
    /// so context types borrowing `&CurrentThread` can meet the framework's
    /// `Send + Sync` bounds. The runtime is only ever touched from its
    /// owning group thread, so `SendWrapper`'s thread-locality check does
    /// not trigger in practice.
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
    local_set: SendWrapper<LocalSet>,
    /// Underlying tokio current-thread runtime.
    rt: TokioRuntime,
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Debug for CurrentThread {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CurrentThread").finish_non_exhaustive()
    }
}

impl CurrentThread {
    /// Build a current-thread tokio runtime.
    ///
    /// Fields consulted from [`Config`]: **none** — this runtime is
    /// single-threaded by design, so `config.threads` would be misleading
    /// here. The full config is still stored and exposed via
    /// [`Runtime::config`](super::super::Runtime::config) so test bodies
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    /// can read whatever they like (e.g. `config.env`, `config.unparsed`).
    ///
    /// # Errors
    ///
    /// Returns an error if the tokio runtime cannot be built.
    #[inline]
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub fn new(config: &Config) -> io::Result<Self> {
        let rt = Builder::new_current_thread().enable_all().build()?;
        let local_set = SendWrapper::new(LocalSet::new());
        Ok(Self {
            local_set,
            rt,
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            config: config.clone(),
        })
    }
}

impl<'rt> Runtime<'rt> for CurrentThread {
    #[inline]
    fn block_on<F>(&self, fut: F) -> F::Output
    where
        F: Future + 'rt,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F::Output: 'static,
    {
        self.local_set.block_on(&self.rt, fut)
    }

    #[inline]
    fn config(&self) -> &Config {
        &self.config
    }

    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn name(&self) -> &'static str {
        "tokio::CurrentThread"
    }

    #[inline]
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> + Send + 'rt {
        sleep(duration)
    }
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn spawn<F>(&self, fut: F) -> impl Future<Output = Result<F::Output, JoinError>> + Send + 'rt
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: Future + Send + 'static,
        F::Output: Send,
    {
        let handle = self.rt.spawn(fut);
        async move { handle.await.map_err(tokio_join_error_to_join_error) }
    }
    // TODO(lint/shared-error-types): error type `JoinError>> + 'rt` is returned by 10 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`

    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn spawn_blocking<F, T>(
        &self,
        func: F,
    ) -> impl Future<Output = Result<T, JoinError>> + Send + 'rt
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: FnOnce() -> T + Send + 'static,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        T: Send + 'static,
    {
        let handle = self.rt.spawn_blocking(func);
        async move { handle.await.map_err(tokio_join_error_to_join_error) }
    }

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + 'rt` is returned by 10 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn spawn_local<F>(&self, fut: F) -> impl Future<Output = Result<F::Output, JoinError>> + 'rt
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: Future + 'static,
    {
        let handle = self.local_set.spawn_local(fut);
        async move { handle.await.map_err(tokio_join_error_to_join_error) }
    }
}
