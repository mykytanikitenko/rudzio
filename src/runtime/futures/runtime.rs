//! `futures::executor::ThreadPool` runtime implementation.

use std::any::Any;
use std::cell::RefCell;
use std::fmt;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::time::Duration;

use ::futures_executor::{
    LocalPool, LocalSpawner, ThreadPool as FuturesThreadPool, ThreadPoolBuilder,
};
use ::futures_timer::Delay;
use ::futures_util::FutureExt as _;
use ::futures_util::task::{LocalSpawnExt as _, SpawnExt as _};
use send_wrapper::SendWrapper;

use crate::config::Config;
use crate::runtime::{JoinError, Runtime};

pub struct ThreadPool {
    /// Resolved [`Config`] this runtime was constructed from.
    config: Config,
    /// Per-runtime `LocalPool` driving `spawn_local` tasks. `!Send`, so
    /// wrapped in `SendWrapper` — only ever touched on the group thread
    /// that owns the runtime.
    local: SendWrapper<RefCell<LocalPool>>,
    /// Cached handle used to enqueue `!Send` futures onto `local`.
    local_spawner: SendWrapper<LocalSpawner>,
    /// Shared Send thread pool used by `spawn` / `spawn_blocking`.
    pool: FuturesThreadPool,
}
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Debug for ThreadPool {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThreadPool").finish_non_exhaustive()
    }
}

impl ThreadPool {
    /// Build a `futures::executor::ThreadPool`-backed runtime.
    ///
    /// Fields consulted from [`Config`]:
    /// - [`Config::threads`] → `ThreadPoolBuilder::pool_size`.
    ///
    /// # Errors
    ///
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    /// Returns an error if the underlying `ThreadPool` cannot be built.
    #[inline]
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub fn new(config: &Config) -> io::Result<Self> {
        let pool = ThreadPoolBuilder::new()
            .pool_size(config.threads)
            .create()
            // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
            .map_err(io::Error::other)?;
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let local = LocalPool::new();
        let local_spawner = local.spawner();
        Ok(Self {
            pool,
            local: SendWrapper::new(RefCell::new(local)),
            local_spawner: SendWrapper::new(local_spawner),
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            config: config.clone(),
        })
    }
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
}

impl<'rt> Runtime<'rt> for ThreadPool {
    #[inline]
    fn block_on<F>(&self, fut: F) -> F::Output
    where
        F: Future + 'rt,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F::Output: 'static,
    {
        // `run_until` drives every queued LocalPool task alongside `fut`,
        // so `spawn_local` futures make progress for free.
        self.local.borrow_mut().run_until(fut)
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    }

    #[inline]
    fn config(&self) -> &Config {
        &self.config
    }

    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn name(&self) -> &'static str {
        // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        "futures::ThreadPool"
    }
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead

    #[inline]
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> + Send + 'rt {
        Delay::new(duration)
    }

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn spawn<F>(&self, fut: F) -> impl Future<Output = Result<F::Output, JoinError>> + Send + 'rt
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        F: Future + Send + 'static,
        F::Output: Send,
    {
        let handle = self
            .pool
            .spawn_with_handle(AssertUnwindSafe(fut).catch_unwind());
        // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        async move {
            match handle {
                Ok(remote) => match remote.await {
                    Ok(value) => Ok(value),
                    Err(payload) => Err(JoinError::panicked(panic_payload_to_io_error(&*payload))),
                    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                },
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                Err(err) => Err(JoinError::cancelled(io::Error::other(err.to_string()))),
            }
        }
    }

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn spawn_blocking<F, T>(
        &self,
        func: F,
        // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    ) -> impl Future<Output = Result<T, JoinError>> + Send + 'rt
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: FnOnce() -> T + Send + 'static,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        T: Send + 'static,
        // TODO(lint/shared-error-types): error type `JoinError>> + 'rt` is returned by 10 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    {
        // No dedicated blocking pool; delegate to the main ThreadPool. Heavy
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // blocking workloads can starve executor threads — pick a different
        // runtime for those.
        let handle = self
            .pool
            .spawn_with_handle(async move { panic::catch_unwind(AssertUnwindSafe(func)) });
        async move {
            match handle {
                Ok(remote) => match remote.await {
                    Ok(value) => Ok(value),
                    Err(payload) => Err(JoinError::panicked(panic_payload_to_io_error(&*payload))),
                },
                // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                Err(err) => Err(JoinError::cancelled(io::Error::other(err.to_string()))),
            }
        }
    }

    #[inline]
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/shared-error-types): error type `JoinError>> + 'rt` is returned by 10 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn spawn_local<F>(&self, fut: F) -> impl Future<Output = Result<F::Output, JoinError>> + 'rt
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    where
        // TODO(lint/no-to-string): owned-string conversion via `"task panicked".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("task panicked: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        F: Future + 'static,
    {
        let handle = self
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("task panicked: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            .local_spawner
            .spawn_local_with_handle(AssertUnwindSafe(fut).catch_unwind());
        // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        async move {
            match handle {
                Ok(remote) => match remote.await {
                    Ok(value) => Ok(value),
                    Err(payload) => Err(JoinError::panicked(panic_payload_to_io_error(&*payload))),
                },
                // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                Err(err) => Err(JoinError::cancelled(io::Error::other(err.to_string()))),
            }
        }
    }
}

/// Map a `catch_unwind` panic payload to [`JoinError::Panicked`]'s underlying
/// `io::Error`, preserving the original panic message when it's a string.
#[inline]
// TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
fn panic_payload_to_io_error(payload: &(dyn Any + Send)) -> io::Error {
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let message = payload.downcast_ref::<&'static str>().map_or_else(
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
    );
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    io::Error::other(message)
}
