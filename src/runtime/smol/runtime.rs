//! `smol` runtime implementation.

use std::any::Any;
use std::fmt;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use ::futures_util::FutureExt as _;
use ::smol::channel::{self, Receiver, RecvError, Sender};
use ::smol::{Executor, LocalExecutor, Timer, unblock};
use send_wrapper::SendWrapper;

use crate::config::Config;
use crate::runtime::{JoinError, Runtime as RuntimeTrait};

/// `smol`-backed runtime adapter.
///
/// Owns a shared [`Executor`] driven by `config.threads` worker OS threads
/// and a per-runtime [`LocalExecutor`] for `!Send` futures. Workers run
/// `smol::block_on(executor.run(shutdown_rx.recv()))` and exit on
/// [`Drop`](Self::drop) when the shutdown sender is closed.
pub struct Runtime {
    /// Resolved [`Config`] this runtime was constructed from.
    config: Config,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    /// Shared `Send` executor; cloned into each worker thread.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    executor: Arc<Executor<'static>>,
    /// Per-runtime `!Send` executor for `spawn_local`. Wrapped because the
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    /// framework requires `Send + Sync` runtimes; the wrapper's thread check
    /// never trips because all access happens on the group thread.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    local: SendWrapper<LocalExecutor<'static>>,
    /// Shutdown sender held by the runtime; dropping it on
    /// [`Drop`](Self::drop) closes the channel and lets each worker future
    /// resolve so `executor.run(_)` returns.
    shutdown: Option<Sender<()>>,
    /// Worker thread join handles; `Option` so [`Drop`](Self::drop) can take
    /// them out one-by-one and join.
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
    workers: Vec<Option<thread::JoinHandle<()>>>,
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Debug for Runtime {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Runtime").finish_non_exhaustive()
    }
}

impl Runtime {
    /// Build a `smol`-backed runtime.
    ///
    /// Spawns `config.threads` OS threads, each pumping the shared
    /// [`Executor`] until the shutdown channel closes on
    /// [`Drop`](Self::drop). The local executor is created up front and
    /// wrapped in [`SendWrapper`].
    ///
    /// Fields consulted from [`Config`]:
    /// - [`Config::threads`] → number of worker OS threads.
    ///
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    /// # Errors
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Arc::new(Executor::new())`; use a memory-mapped, reused-buffer, or borrowed alternative
    ///
    /// Returns an error if a worker [`thread::Builder::spawn`] call fails.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(config.threads)`; use a memory-mapped, reused-buffer, or borrowed alternative
    #[inline]
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub fn new(config: &Config) -> io::Result<Self> {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("rudzio-smol-worker-{index}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Arc::new(Executor::new())`; use a memory-mapped, reused-buffer, or borrowed alternative
        let executor: Arc<Executor<'static>> = Arc::new(Executor::new());
        let (shutdown_tx, shutdown_rx) = channel::bounded::<()>(1);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(config.threads)`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut workers: Vec<Option<thread::JoinHandle<()>>> = Vec::with_capacity(config.threads);
        for index in 0..config.threads {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            let executor_for_worker = Arc::clone(&executor);
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            let shutdown_for_worker = shutdown_rx.clone();
            let handle = thread::Builder::new()
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("rudzio-smol-worker-{index}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                .name(format!("rudzio-smol-worker-{index}"))
                .spawn(move || {
                    drive_worker(&executor_for_worker, shutdown_for_worker);
                })?;
            workers.push(Some(handle));
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        }
        Ok(Self {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            config: config.clone(),
            executor,
            local: SendWrapper::new(LocalExecutor::new()),
            shutdown: Some(shutdown_tx),
            workers,
        })
    }
}

impl Drop for Runtime {
    #[inline]
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn drop(&mut self) {
        // Closing the shutdown sender lets every worker's `recv().await`
        // resolve, which in turn lets `executor.run(_)` return so the
        // worker thread exits.
        drop(self.shutdown.take());
        for slot in &mut self.workers {
            if let Some(handle) = slot.take() {
                match handle.join() {
                    Ok(()) => {}
                    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                    Err(_payload) => {
                        // A worker thread panicked. There is no caller-facing
                        // path to surface this from `Drop`; ignore.
                    }
                }
            }
        }
    }
}

impl<'rt> RuntimeTrait<'rt> for Runtime {
    #[inline]
    fn block_on<F>(&self, fut: F) -> F::Output
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    where
        F: Future + 'rt,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F::Output: 'static,
    {
        // `local.run(fut)` drives any pending `spawn_local` tasks alongside
        // `fut`; the global executor is driven concurrently by worker threads.
        ::smol::block_on(self.local.run(fut))
    }

    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    #[inline]
    fn config(&self) -> &Config {
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        &self.config
    }

    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn name(&self) -> &'static str {
        "smol::Runtime"
    }

    #[inline]
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> + Send + 'rt {
        Timer::after(duration).map(drop)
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
        let task = self.executor.spawn(AssertUnwindSafe(fut).catch_unwind());
        async move {
            match task.await {
                Ok(value) => Ok(value),
                Err(payload) => Err(JoinError::panicked(panic_payload_to_io_error(&*payload))),
            }
        }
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
        let task = unblock(move || panic::catch_unwind(AssertUnwindSafe(func)));
        async move {
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            match task.await {
                Ok(value) => Ok(value),
                Err(payload) => Err(JoinError::panicked(panic_payload_to_io_error(&*payload))),
            }
        }
    }

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + 'rt` is returned by 10 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn spawn_local<F>(&self, fut: F) -> impl Future<Output = Result<F::Output, JoinError>> + 'rt
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: Future + 'static,
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    {
        // TODO(lint/no-to-string): owned-string conversion via `"task panicked".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let task = self.local.spawn(AssertUnwindSafe(fut).catch_unwind());
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("task panicked: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        async move {
            match task.await {
                Ok(value) => Ok(value),
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("task panicked: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                Err(payload) => Err(JoinError::panicked(panic_payload_to_io_error(&*payload))),
            }
            // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        }
    }
}

/// Run a single worker thread: pump `executor` until the shutdown channel
/// closes, then return so the OS thread exits cleanly.
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
fn drive_worker(executor: &Executor<'static>, shutdown: Receiver<()>) {
    ::smol::block_on(executor.run(async move {
        // `recv()` returns `Err` once the sender is dropped; either outcome
        // ends the worker future.
        let _ignored: Result<(), RecvError> = shutdown.recv().await;
    }));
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
