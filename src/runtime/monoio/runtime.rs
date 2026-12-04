//! Monoio runtime wrapper implementing the [`Runtime`](crate::runtime::Runtime) trait.

use std::any::Any;
use std::cell::RefCell;
use std::fmt;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use ::futures_util::FutureExt as _;
#[cfg(target_os = "linux")]
use ::monoio::IoUringDriver;
use ::monoio::LegacyDriver;
use ::monoio::time::TimeDriver;
use ::monoio::time::sleep as monoio_sleep;
use ::monoio::{FusionDriver, FusionRuntime, RuntimeBuilder, spawn as monoio_spawn};
use send_wrapper::SendWrapper;

use crate::config::Config;
use crate::runtime::JoinError;
use crate::runtime::Runtime as RuntimeTrait;

/// Concrete monoio runtime type produced by `RuntimeBuilder::<FusionDriver>::build`.
/// The shape is platform-conditional because monoio's `iouring` driver only
/// builds on linux; on macos the `FusionRuntime` collapses to a single legacy
/// branch.
#[cfg(target_os = "linux")]
type MonoioFusion = FusionRuntime<TimeDriver<IoUringDriver>, TimeDriver<LegacyDriver>>;

/// macos-side concrete monoio runtime type — legacy driver only (no iouring).
#[cfg(target_os = "macos")]
type MonoioFusion = FusionRuntime<TimeDriver<LegacyDriver>>;

pub struct Runtime {
    /// Resolved [`Config`] this runtime was constructed from.
    config: Config,
    /// Underlying monoio runtime. Monoio's runtime is `!Send`/`!Sync` and
    /// `block_on` takes `&mut self`, so this lives behind a `RefCell` for
    /// interior mutation; `SendWrapper` then promotes the whole cell to
    /// `Send + Sync` for the framework's `DynRuntime` adapter (mirrors the
    /// compio adapter's pattern). Access always happens on the group thread.
    rt: SendWrapper<RefCell<MonoioFusion>>,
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
    /// Build a monoio runtime with the timer driver enabled.
    ///
    /// Fields consulted from [`Config`]: **none** — monoio is single-threaded
    /// per instance (thread-per-core). The full config is still stored and
    /// exposed via [`RuntimeTrait::config`](crate::runtime::Runtime::config).
    ///
    /// # Errors
    ///
    /// Returns an error if the monoio runtime cannot be created (e.g. when
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    /// the kernel does not support `io_uring` on linux).
    #[inline]
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    pub fn new(config: &Config) -> io::Result<Self> {
        let rt = RuntimeBuilder::<FusionDriver>::new()
            .enable_timer()
            .build()?;
        Ok(Self {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            config: config.clone(),
            rt: SendWrapper::new(RefCell::new(rt)),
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
        self.rt.borrow_mut().block_on(fut)
    }
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead

    #[inline]
    fn config(&self) -> &Config {
        &self.config
    }

    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn name(&self) -> &'static str {
        "monoio::Runtime"
    }

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> + Send + 'rt {
        // monoio's timer is single-threaded; SendWrapper makes the future
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // Send while the runtime ensures it is always polled on the one
        // thread that owns the monoio runtime.
        SendWrapper::new(monoio_sleep(duration))
    }

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn spawn<F>(&self, fut: F) -> impl Future<Output = Result<F::Output, JoinError>> + Send + 'rt
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: Future<Output: Send> + Send + 'static,
    {
        // monoio::spawn must be called inside the runtime's CURRENT scope,
        // which is set while block_on is polling. Test code reaches this
        // method through ctx.spawn, which is itself awaited under
        // block_on, so CURRENT is live here. Spawning eagerly mirrors the
        // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        // compio adapter and side-steps clippy::manual_async_fn.
        let handle = monoio_spawn(AssertUnwindSafe(fut).catch_unwind());
        async move {
            match handle.await {
                Ok(value) => Ok(value),
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                Err(payload) => Err(JoinError::panicked(panic_payload_to_io_error(&*payload))),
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
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: FnOnce() -> T + Send + 'static,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        T: Send + 'static,
    {
        // monoio (built without the `sync` feature) has no native blocking
        // pool. Delegate to a freshly-spawned OS thread + std mpsc, mirroring
        // the embassy adapter's pattern.
        // TODO(lint/shared-error-types): error type `JoinError>> + 'rt` is returned by 10 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        let (tx, rx) = mpsc::channel::<thread::Result<T>>();
        let _join: thread::JoinHandle<()> = thread::spawn(move || {
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            let result = panic::catch_unwind(AssertUnwindSafe(func));
            let _send: Result<(), mpsc::SendError<thread::Result<T>>> = tx.send(result);
        });
        async move {
            match rx.recv() {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(payload)) => Err(JoinError::panicked(panic_payload_to_io_error(&*payload))),
                Err(err) => Err(JoinError::cancelled(err)),
            }
        }
    }

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + 'rt` is returned by 10 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn spawn_local<F>(&self, fut: F) -> impl Future<Output = Result<F::Output, JoinError>> + 'rt
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        F: Future + 'static,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    {
        // monoio::spawn natively accepts !Send futures. Same eager-spawn
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        // rationale as `spawn` above.
        // TODO(lint/no-to-string): owned-string conversion via `"task panicked".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let handle = monoio_spawn(AssertUnwindSafe(fut).catch_unwind());
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("task panicked: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        async move {
            match handle.await {
                Ok(value) => Ok(value),
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("task panicked: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                Err(payload) => Err(JoinError::panicked(panic_payload_to_io_error(&*payload))),
            }
            // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        }
    }
}

/// Convert a `catch_unwind` panic payload into an [`io::Error`] suitable for
/// [`JoinError::panicked`], preserving the original panic message when it's
/// a string.
#[inline]
// TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/shared-error-types): error type `Runtime` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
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

/// Create a new monoio runtime instance.
///
/// # Errors
///
/// Returns an error if the monoio runtime cannot be created.
#[inline]
// TODO(lint/shared-error-types): error type `Runtime` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
pub fn new(config: &Config) -> io::Result<Runtime> {
    Runtime::new(config)
}
