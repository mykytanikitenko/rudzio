//! Embassy runtime built directly on `embassy_executor::raw::Executor`.
//!
//! The runtime lives on the caller's group thread. `block_on` drives the
//! executor in-place with a `poll + park` loop until the target task writes
//! its output back into a caller-owned slot. No background executor thread,
//! no cross-thread channels on the block-on path, no `ForceSend`-style
//! wrappers.

// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
#![allow(
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    unsafe_code,
    reason = "unsafe glue around embassy_executor::raw::Executor — see per-site SAFETY comments"
)]

use std::fmt;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::future;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::mem;
use std::pin::Pin;
use std::ptr;
use std::sync::mpsc;
use std::sync::{Condvar, Mutex};
use std::task::Poll;
use std::thread;
use std::time::Duration;

use embassy_executor::Spawner;
use embassy_executor::raw::{Executor, TaskStorage};
use send_wrapper::SendWrapper;

use crate::config::Config;
use crate::runtime::{JoinError, Runtime as RuntimeTrait};

/// The pender callback embassy-executor invokes when a task becomes ready.
///
/// Required by `embassy_executor::raw::Executor`; must be an exported symbol
/// named `__pender`. We route the signal to the `Signaler` associated with
/// the executor via the `context` pointer that `Executor::new` stored.
#[unsafe(export_name = "__pender")]
fn __pender(context: *mut ()) {
    // SAFETY: `context` is the `&'static Signaler` pointer we passed to
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // `Executor::new` in `Runtime::new`; it lives for the rest of the
    // process.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    let signaler: &'static Signaler = unsafe { &*(context.cast::<Signaler>()) };
    signaler.signal();
}

/// Condvar-backed parking primitive that matches `embassy_executor::arch::std`.
///
/// The executor's pender calls `signal()` from arbitrary threads (e.g. a wake
/// issued from a timer thread inside `sleep`). `block_on` calls `wait()` on
/// the group thread to sleep until that happens.
struct Signaler {
    /// Condvar woken by `signal()` to release a parked `wait()` caller.
    condvar: Condvar,
    /// Latch set by `signal()` so a `wait()` racing against `signal()`
    /// observes the wake.
    flag: Mutex<bool>,
}
// TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point

impl Signaler {
    /// Build a signaler with the latch cleared and no waiters.
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    const fn new() -> Self {
        Self {
            flag: Mutex::new(false),
            condvar: Condvar::new(),
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        }
    }

    /// Set the latch and wake any thread parked in [`Self::wait`].
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn signal(&self) {
        {
            let mut guard = match self.flag.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            *guard = true;
        }
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        self.condvar.notify_one();
    }

    /// Block until [`Self::signal`] is observed, clearing the latch
    /// before returning so the next wait can be re-armed.
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn wait(&self) {
        let mut guard = match self.flag.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        while !*guard {
            guard = match self.condvar.wait(guard) {
                Ok(new_guard) => new_guard,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        *guard = false;
    }
}

/// Type-erased future boxed so one `TaskStorage` concrete type covers every
/// spawn. `!Send` is fine because embassy tasks run on the executor thread.
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
type ErasedTask = Pin<Box<dyn Future<Output = ()> + 'static>>;

pub struct Runtime {
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    /// Resolved [`Config`] this runtime was constructed from.
    config: Config,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    /// Raw executor leaked to `'static` so it can hand out `Spawner`s.
    ///
    /// `Executor` contains a `PhantomData<*mut ()>` which marks it `!Sync`;
    /// `SendWrapper` promotes the whole runtime to `Send + Sync`, matching
    /// what user context types borrowing `&Runtime` need.
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    executor: SendWrapper<&'static Executor>,
    /// Shared signaler driving the `block_on` parking loop.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    signaler: &'static Signaler,
    /// Cached spawner. Also `!Send` via a `*mut ()` `PhantomData`.
    spawner: SendWrapper<Spawner>,
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Debug for Runtime {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Runtime").finish_non_exhaustive()
    }
}

impl Runtime {
    /// Drive the executor until `done` returns `Some`, then return its value.
    fn drive_until<T>(&self, mut done: impl FnMut() -> Option<T>) -> T {
        loop {
            if let Some(value) = done() {
                return value;
            }
            // SAFETY: the executor was initialized by `Runtime::new` and we
            // never re-enter `poll` (this loop is the sole caller).
            unsafe {
                self.executor.poll();
            }
            if let Some(value) = done() {
                return value;
            }
            self.signaler.wait();
        }
    }

    /// Build an embassy runtime.
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    ///
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(Signaler::new())`; use a memory-mapped, reused-buffer, or borrowed alternative
    /// Fields consulted from [`Config`]: **none** — embassy's executor is
    /// single-threaded. The full config is still stored and exposed via
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(Executor::new(signaler_ctx))`; use a memory-mapped, reused-buffer, or borrowed alternative
    /// [`RuntimeTrait::config`](crate::runtime::Runtime::config).
    ///
    /// # Errors
    ///
    /// Always succeeds; the `io::Result` mirrors the sibling constructors
    /// for a uniform `MakeRuntimeFn` signature.
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    #[inline]
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub fn new(config: &Config) -> io::Result<Self> {
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(Signaler::new())`; use a memory-mapped, reused-buffer, or borrowed alternative
        let signaler: &'static Signaler = Box::leak(Box::new(Signaler::new()));
        let signaler_ctx: *mut () = ptr::from_ref(signaler).cast_mut().cast::<()>();
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(Executor::new(signaler_ctx))`; use a memory-mapped, reused-buffer, or borrowed alternative
        let executor: &'static Executor = Box::leak(Box::new(Executor::new(signaler_ctx)));
        let spawner = executor.spawner();
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(TaskStorage::new())`; use a memory-mapped, reused-buffer, or borrowed alternative
        Ok(Self {
            // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
            executor: SendWrapper::new(executor),
            signaler,
            spawner: SendWrapper::new(spawner),
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            config: config.clone(),
        })
    }

    /// Spawn `task` onto the executor; `TaskStorage` is leaked per spawn so
    /// it outlives the task. Acceptable because test processes are short.
    ///
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    /// `TaskStorage::spawn` only returns `Err(SpawnError::Busy)` when the
    /// storage already holds a task; the storage we just leaked is fresh,
    /// so the `Err` arm is unreachable. If embassy's contract ever changes
    /// the spawn becomes a no-op and `block_on` surfaces as a `--run-timeout`
    /// — preferable to a panic.
    fn spawn_erased(&self, task: ErasedTask) {
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(TaskStorage::new())`; use a memory-mapped, reused-buffer, or borrowed alternative
        let storage: &'static TaskStorage<ErasedTask> = Box::leak(Box::new(TaskStorage::new()));
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        if let Ok(token) = TaskStorage::spawn(storage, || task) {
            self.spawner.spawn(token);
        }
    }
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
}

impl<'rt> RuntimeTrait<'rt> for Runtime {
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    #[inline]
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::pin(fut)`; use a memory-mapped, reused-buffer, or borrowed alternative
    fn block_on<F>(&self, fut: F) -> F::Output
    where
        F: Future + 'rt,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::pin(async move {
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F::Output: 'static,
    {
        // The output slot lives on this thread's stack for the whole
        // `drive_until` loop. The spawned task writes into it through a raw
        // pointer carried by `SlotPtr`, which sidesteps the `Send` constraint
        // that `async move` would otherwise demand on `F::Output`.
        let mut slot: Option<F::Output> = None;
        let slot_ptr: SlotPtr<F::Output> = SlotPtr(ptr::from_mut(&mut slot));

        // SAFETY: lifetime extension from `'rt` to `'static`. The
        // `drive_until` loop below blocks this thread until the task has
        // completed, so the task can never outlive borrows captured by
        // `fut`. The transmute changes only the lifetime parameter; the
        // boxed future's layout is unchanged.
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        let fut_static: Pin<Box<dyn Future<Output = F::Output> + 'static>> = unsafe {
            mem::transmute::<
                Pin<Box<dyn Future<Output = F::Output> + 'rt>>,
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                Pin<Box<dyn Future<Output = F::Output> + 'static>>,
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::pin(fut)`; use a memory-mapped, reused-buffer, or borrowed alternative
            >(Box::pin(fut))
        };

        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::pin(async move {
        self.spawn_erased(Box::pin(async move {
            let output = fut_static.await;
            // SAFETY: `slot` is alive for the whole `drive_until` call below
            // (same stack frame) and no other code holds the pointer while
            // this write executes (single-threaded executor).
            unsafe {
                *slot_ptr.0 = Some(output);
            }
        }));

        self.drive_until(|| slot.take())
    }

    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    #[inline]
    fn config(&self) -> &Config {
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        &self.config
    }

    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn name(&self) -> &'static str {
        "embassy::Runtime"
        // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    }

    #[inline]
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> + Send + 'rt {
        // No native timer; delegate to an OS thread. Its `tx.send` wakes the
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // pending task via the receiver's future, which in turn fires
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // `__pender` and unparks the executor loop.
        let (tx, rx) = mpsc::channel::<()>();
        let _timer_handle: thread::JoinHandle<()> = thread::spawn(move || {
            thread::sleep(duration);
            let _send_ret: Result<(), mpsc::SendError<()>> = tx.send(());
        });
        async move {
            let _poll_ret: Result<(), JoinError> = poll_channel(rx).await;
        }
    }
    // TODO(lint/shared-error-types): error type `JoinError>> + 'rt` is returned by 10 functions; give each function its own error type and wrap shared causes as variants

    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
    fn spawn<F>(&self, fut: F) -> impl Future<Output = Result<F::Output, JoinError>> + Send + 'rt
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: Future + Send + 'static,
        F::Output: Send,
    {
        spawn_task(&self.spawner, fut)
    }

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + Send + 'rt` is returned by 20 functions; give each function its own error type and wrap shared causes as variants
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
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        let (tx, rx) = mpsc::channel::<T>();
        let _unused = thread::spawn(move || {
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            let _unused = tx.send(func());
        });
        poll_channel(rx)
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::pin(async move {

    #[inline]
    // TODO(lint/shared-error-types): error type `JoinError>> + 'rt` is returned by 10 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(TaskStorage::new())`; use a memory-mapped, reused-buffer, or borrowed alternative
    fn spawn_local<F>(&self, fut: F) -> impl Future<Output = Result<F::Output, JoinError>> + 'rt
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    where
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        F: Future + 'static,
    {
        spawn_task_local(&self.spawner, fut)
    }
}

/// Raw pointer to a caller-owned output slot. Wrapped so the runtime can hand
/// it to an `async move` block without dragging `Send` into the spawn
/// machinery. Dereferenced only at a single write site; see module-level
/// `unsafe_code` allow.
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
#[derive(Debug)]
struct SlotPtr<T>(*mut Option<T>);
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead

// SAFETY: `SlotPtr` is only handed off between the group thread and its own
// embassy task (same OS thread); no concurrent access ever occurs.
unsafe impl<T> Send for SlotPtr<T> {}
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::pin(async move {

/// Spawn a `Send` future onto the executor and return a `Send` future that
/// yields its output.
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(TaskStorage::new())`; use a memory-mapped, reused-buffer, or borrowed alternative
fn spawn_task<F>(
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    spawner: &Spawner,
    fut: F,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
) -> impl Future<Output = Result<F::Output, JoinError>> + Send + 'static
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
where
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    F: Future + Send + 'static,
    F::Output: Send,
{
    let (tx, rx) = mpsc::channel::<F::Output>();
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::pin(async move {
    let erased: ErasedTask = Box::pin(async move {
        let _unused = tx.send(fut.await);
    });
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(TaskStorage::new())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let storage: &'static TaskStorage<ErasedTask> = Box::leak(Box::new(TaskStorage::new()));
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    if let Ok(token) = TaskStorage::spawn(storage, || erased) {
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        spawner.spawn(token);
    }
    poll_channel(rx)
}

/// Spawn a `!Send` future onto the executor. Wraps the future and its output
/// in `SendWrapper` so the `TaskStorage`-backed spawn path and the `mpsc`
/// channel both accept them; access stays on the executor thread end to end.
fn spawn_task_local<F>(
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    spawner: &Spawner,
    fut: F,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
) -> impl Future<Output = Result<F::Output, JoinError>> + 'static
where
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    F: Future + 'static,
{
    let wrapped_fut = SendWrapper::new(async move { SendWrapper::new(fut.await) });
    let (tx, rx) = mpsc::channel::<SendWrapper<F::Output>>();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::pin(async move {
    let erased: ErasedTask = Box::pin(async move {
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        let _unused = tx.send(wrapped_fut.await);
    });
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(TaskStorage::new())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let storage: &'static TaskStorage<ErasedTask> = Box::leak(Box::new(TaskStorage::new()));
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    if let Ok(token) = TaskStorage::spawn(storage, || erased) {
        spawner.spawn(token);
    }
    async move {
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        rx.recv().map_or_else(
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            |_| {
                // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
                Err(JoinError::cancelled(io::Error::other(
                    "embassy local task dropped",
                )))
            },
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            |wrapped| Ok(wrapped.take()),
        )
    }
}

/// Poll an `mpsc::Receiver` from an async context, yielding between empty
/// attempts so the executor can make progress on the sender side.
async fn poll_channel<T>(rx: mpsc::Receiver<T>) -> Result<T, JoinError>
where
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    T: Send + 'static,
{
    loop {
        match rx.try_recv() {
            Ok(val) => return Ok(val),
            Err(mpsc::TryRecvError::Empty) => {
                yield_once().await;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
                return Err(JoinError::cancelled(io::Error::other(
                    "embassy task dropped before sending result",
                )));
            }
        }
    }
}

/// Single-tick yield implemented via `poll_fn`, used by free helpers that
/// don't have access to `&self` and therefore can't call the trait's default
/// `yield_now`.
#[inline]
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
fn yield_once() -> impl Future<Output = ()> + Send + 'static {
    let mut yielded = false;
    future::poll_fn(move |cx| {
        if yielded {
            Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
}
