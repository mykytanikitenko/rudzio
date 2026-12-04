//! Compio runtime wrapper implementing the [`Runtime`](crate::runtime::Runtime) trait.

use std::any::Any;
use std::fmt;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::time::Duration;

use compio_runtime::time::sleep as compio_sleep;
use send_wrapper::SendWrapper;

use crate::config::Config;
use crate::runtime::JoinError;
use crate::runtime::Runtime as RuntimeTrait;

pub struct Runtime {
    /// Resolved [`Config`] this runtime was constructed from.
    config: Config,
    /// Underlying compio runtime. `compio_runtime::Runtime` is `!Send`/`!Sync`;
    /// `SendWrapper` promotes it to `Send + Sync` so user context types that
    /// borrow the runtime (e.g. `rudzio::common::context::Suite<R>`) can themselves
    /// satisfy the framework's `Send + Sync` bound on context traits. Access
    /// always happens on the group thread, so `SendWrapper`'s thread-locality
    /// check is never triggered in practice.
    rt: SendWrapper<::compio_runtime::Runtime>,
}
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Debug for Runtime {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Runtime").finish_non_exhaustive()
    }
}

impl Runtime {
    /// Build a compio runtime.
    ///
    /// Fields consulted from [`Config`]: **none** — compio's `io_uring`
    /// driver is single-threaded. The full config is still stored and
    /// exposed via [`RuntimeTrait::config`](crate::runtime::Runtime::config).
    ///
    /// # Errors
    ///
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    /// Returns an error if the compio runtime cannot be created.
    #[inline]
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub fn new(config: &Config) -> io::Result<Self> {
        let rt = ::compio_runtime::Runtime::new()?;
        Ok(Self {
            rt: SendWrapper::new(rt),
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            config: config.clone(),
        })
    }
}
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead

impl<'rt> RuntimeTrait<'rt> for Runtime {
    #[inline]
    fn block_on<F>(&self, fut: F) -> F::Output
    where
        F: Future + 'rt,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F::Output: 'static,
    {
        self.rt.block_on(fut)
    }
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead

    #[inline]
    fn config(&self) -> &Config {
        &self.config
    }

    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn name(&self) -> &'static str {
        "compio::Runtime"
    }

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> + Send + 'rt {
        // compio's timer is single-threaded; `SendWrapper` makes the future
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // `Send` while the runtime ensures it is always polled on the one
        // thread that owns the compio runtime.
        SendWrapper::new(compio_sleep(duration))
    }

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn spawn<F>(&self, fut: F) -> impl Future<Output = Result<F::Output, JoinError>> + Send + 'rt
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: Future<Output: Send> + Send + 'static,
        // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    {
        let handle = self.rt.spawn(fut);
        async move {
            match handle.await {
                Ok(result) => Ok(result),
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                Err(payload) => Err(compio_join_error_to_join_error(payload)),
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            }
        }
    }

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn spawn_blocking<F, T>(
        &self,
        func: F,
    ) -> impl Future<Output = Result<T, JoinError>> + Send + 'rt
    where
        // TODO(lint/shared-error-types): error type `JoinError>> + 'rt` is returned by 10 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: FnOnce() -> T + Send + 'static,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        T: Send + 'static,
    {
        let handle = self.rt.spawn_blocking(func);
        async move {
            match handle.await {
                Ok(result) => Ok(result),
                Err(payload) => Err(compio_join_error_to_join_error(payload)),
            }
        }
    }

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + 'rt` is returned by 10 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn spawn_local<F>(&self, fut: F) -> impl Future<Output = Result<F::Output, JoinError>> + 'rt
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: Future + 'static,
    {
        // compio's `spawn` natively accepts `!Send` futures.
        let handle = self.rt.spawn(fut);
        async move {
            // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
            match handle.await {
                Ok(result) => Ok(result),
                Err(payload) => Err(compio_join_error_to_join_error(payload)),
            }
        }
    }
}

// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
/// Convert a compio [`JoinError`](::compio_runtime::JoinError) into a
/// [`JoinError`]. In compio 0.12 the join handle resolves to a dedicated
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
/// error enum (`Cancelled` / `Panicked`) instead of a raw
// TODO(lint/no-to-string): owned-string conversion via `"task panicked".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// `Box<dyn Any + Send>` panic payload.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("task panicked: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
#[inline]
fn compio_join_error_to_join_error(error: ::compio_runtime::JoinError) -> JoinError {
    match error {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("task panicked: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        ::compio_runtime::JoinError::Cancelled => JoinError::cancelled_simple(),
        ::compio_runtime::JoinError::Panicked(payload) => {
            let message = panic_payload_message(&*payload);
            // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
            JoinError::panicked(io::Error::other(message))
        }
    }
}

/// Extract a human-readable message from a `Box<dyn Any + Send>` panic payload.
// TODO(lint/shared-error-types): error type `Runtime` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
#[inline]
fn panic_payload_message(payload: &(dyn Any + Send)) -> String {
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    payload.downcast_ref::<&'static str>().map_or_else(
        || {
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            payload.downcast_ref::<String>().map_or_else(
                // TODO(lint/no-to-string): owned-string conversion via `"task panicked".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                || "task panicked".to_owned(),
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("task panicked: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                |msg| format!("task panicked: {msg}"),
            )
        },
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("task panicked: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        |msg| format!("task panicked: {msg}"),
    )
}

/// Create a new compio runtime instance.
///
/// # Errors
///
/// Returns an error if the compio runtime cannot be created.
#[inline]
// TODO(lint/shared-error-types): error type `Runtime` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
pub fn new(config: &Config) -> io::Result<Runtime> {
    Runtime::new(config)
}
