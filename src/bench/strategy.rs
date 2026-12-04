//! Composable benchmark [`Strategy`] trait plus primitive implementations.
//!
//! [`Sequential`] runs the body N times one after another; [`Concurrent`]
//! keeps `M` bodies in flight at once, running each `K` times, driven
//! cooperatively on the same task (scheduler-level concurrency, not
//! thread-parallelism). Both are stateless — holding them behind `&self`
//! in `run` is zero-cost and allows their constructors
//! (`Sequential::new(1000)`, `Concurrent::new(1000)`,
//! `Concurrent::with_concurrency(M, K)`) to be evaluated directly at the
//! `benchmark = ...` attribute site.

use std::panic::AssertUnwindSafe;
use std::time::{Duration, Instant};

use futures_util::FutureExt as _;
use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;

use super::{ProgressSnapshot, Report};
use crate::errors::TypedError;
use crate::test_case::BoxError;

/// Composable benchmark strategy.
///
/// A strategy decides how many times, and with what concurrency, to call
/// the test body. `body` is a closure that produces a fresh future per
/// call; the strategy invokes it repeatedly and aggregates per-iteration
/// timings into a [`Report`].
///
/// The trait is deliberately minimal: writing a new strategy is just a
/// new `impl`. Composition (warm-up then measure, repeat K rounds,
/// sequence A-then-B) is a matter of wrapping one or more inner
/// strategies in a new type and delegating. No runtime registry, no
/// magic — whatever the user writes at `benchmark = <expr>` is the
/// concrete type the macro-generated code calls `.run(...)` on.
pub trait Strategy {
    /// Run the body according to this strategy, collecting per-iteration
    /// timings into a [`Report`].
    ///
    /// `body` is called afresh for every iteration — the future it
    /// returns is polled to completion (or panic) inside a
    /// [`std::panic::catch_unwind`] boundary so one bad iteration
    /// doesn't abort the whole bench.
    ///
    /// `on_progress` is invoked at strategy entry (with a zero-progress
    /// placeholder so the live-region renderer can flip the row tag
    /// from `[RUN]` to `[BENCH]` immediately) and roughly every 1% of
    /// iterations thereafter, with the latest [`ProgressSnapshot`].
    /// Implementations that omit progress should still call it once
    /// at entry — a `|_| ()` no-op closure is acceptable from callers
    /// that don't care.
    fn run<B, Fut, P>(
        &self,
        body: B,
        on_progress: P,
    ) -> impl Future<Output = Result<Report, TypedError>>
    where
        B: FnMut() -> Fut,
        Fut: Future<Output = Result<(), BoxError>>,
        P: FnMut(ProgressSnapshot);
}

/// Run the body `N` times sequentially, awaiting each iteration before
/// starting the next.
///
/// Use when you want a clean latency distribution without contention —
/// every iteration gets the full runtime to itself and samples reflect
/// the body's isolated cost. `Sequential::new(1)` degenerates to a
/// single extra invocation, useful as a smoke-bench baseline.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Sequential(pub usize);

impl Sequential {
    /// Construct a `Sequential` strategy that runs the body `iterations`
    /// times one after another.
    #[inline]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    #[must_use]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub const fn new(iterations: usize) -> Self {
        Self(iterations)
    }
}

// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
impl Strategy for Sequential {
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    #[inline]
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 59 functions; give each function its own error type and wrap shared causes as variants
    async fn run<B, Fut, P>(&self, mut body: B, mut on_progress: P) -> Result<Report, TypedError>
    where
        B: FnMut() -> Fut,
        Fut: Future<Output = Result<(), BoxError>>,
        P: FnMut(ProgressSnapshot),
    {
        let iterations = self.0;
        // Progress granularity: report every ~1% of iterations. The divisor
        // is a non-zero literal so `checked_div` cannot fail; `.max(1)` floors
        // the stride at one tick per iteration for tiny budgets.
        let stride = iterations
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(iterations)`; use a memory-mapped, reused-buffer, or borrowed alternative
            .checked_div(100)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            .ok_or(TypedError::IterationCount)?
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(iterations)`; use a memory-mapped, reused-buffer, or borrowed alternative
            .max(1);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut samples = Vec::with_capacity(iterations);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut failures = Vec::new();
        let mut panics: usize = 0;
        let start = Instant::now();
        // Iter 0: paint [BENCH] tag immediately, before any sample lands.
        on_progress(ProgressSnapshot::initial(iterations));
        for idx in 0..iterations {
            let fut = body();
            // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            let iter_start = Instant::now();
            let result = AssertUnwindSafe(fut).catch_unwind().await;
            let iter_elapsed = iter_start.elapsed();
            match result {
                // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                Ok(Ok(())) => samples.push(iter_elapsed),
                // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                Ok(Err(err)) => failures.push(err.to_string()),
                Err(_payload) => panics = iteration_increment(panics)?,
            }
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("Sequential({iterations})")`; use a memory-mapped, reused-buffer, or borrowed alternative
            let done = iteration_increment(idx)?;
            if done.checked_rem(stride).is_some_and(|rem| rem == 0) || done == iterations {
                let snapshot = snapshot_or_initial(&samples, done, iterations);
                on_progress(snapshot);
            }
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("Sequential({iterations})")`; use a memory-mapped, reused-buffer, or borrowed alternative
        Ok(Report {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("Sequential({iterations})")`; use a memory-mapped, reused-buffer, or borrowed alternative
            strategy: format!("Sequential({iterations})"),
            iterations,
            samples,
            failures,
            panics,
            total_elapsed: start.elapsed(),
        })
    }
}

/// Keep `M` bodies in flight at once, running each `K` times, on the same
/// task via a refilling [`futures_util::stream::FuturesUnordered`] window.
///
/// The strategy is scheduler-level concurrency, not thread parallelism —
/// every iteration shares one executor task. That's what makes it cheap
/// (no spawn, no Send bound) and lets it work under `!Send` runtimes
/// (compio, embassy, tokio `Local`, futures `LocalPool`). The window never
/// holds more than `concurrency` bodies at once, so peak memory and
/// scheduler pressure stay bounded even for a large `M * K` budget.
/// Per-iteration latency is measured from the moment each inner future is
/// first polled, so samples capture time spent awaiting I/O / timers /
// TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
/// other iterations rather than the cost of setting up the fan-out.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Concurrent {
    /// Bodies in flight at once (`M`).
    pub concurrency: usize,
    /// Iterations per body-in-flight (`K`).
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub per_looper: usize,
}

impl Concurrent {
    /// Construct a `Concurrent` strategy that drives `iterations` copies
    /// of the body on the same task, one iteration each — single-shot
    /// fan-out, preserving the historical tuple constructor's behavior.
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    #[inline]
    #[must_use]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub const fn new(iterations: usize) -> Self {
        Self {
            concurrency: iterations,
            per_looper: 1,
        }
    }

    /// Construct a `Concurrent` strategy that keeps `concurrency` bodies in
    /// flight at once, running each `per_looper` times, for
    /// `concurrency * per_looper` total samples.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `iter::repeat_with(|| {
    #[inline]
    #[must_use]
    pub const fn with_concurrency(concurrency: usize, per_looper: usize) -> Self {
        Self {
            concurrency,
            per_looper,
        }
    }
}
// TODO(lint/no-implicit-alloc): implicit heap allocation via `iter::repeat_with(|| {

// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(iterations)`; use a memory-mapped, reused-buffer, or borrowed alternative
impl Strategy for Concurrent {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    #[inline]
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 59 functions; give each function its own error type and wrap shared causes as variants
    async fn run<B, Fut, P>(&self, mut body: B, mut on_progress: P) -> Result<Report, TypedError>
    where
        B: FnMut() -> Fut,
        Fut: Future<Output = Result<(), BoxError>>,
        P: FnMut(ProgressSnapshot),
    {
        // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let concurrency = self.concurrency;
        let per_looper = self.per_looper;
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(iterations)`; use a memory-mapped, reused-buffer, or borrowed alternative
        let total = concurrency
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            .checked_mul(per_looper)
            .ok_or(TypedError::IterationCount)?;
        // Progress granularity: report every ~1% of iterations. The divisor
        // is a non-zero literal so `checked_div` cannot fail; `.max(1)` floors
        // the stride at one tick per iteration for tiny budgets.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("Concurrent({iterations})")`; use a memory-mapped, reused-buffer, or borrowed alternative
        let stride = total
            .checked_div(100)
            // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            .ok_or(TypedError::IterationCount)?
            .max(1);
        let start = Instant::now();
        // `body` is `FnMut`; the driver calls it strictly sequentially and
        // never shares it across tasks, so no `Arc`/`Mutex`/`Send` bound is
        // needed. Each call yields a fresh future; `iter_start` is captured
        // inside the wrapped future so the sample measures the body's actual
        // polling time, not the fan-out overhead.
        let mut make_iter = || {
            let fut = body();
            // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("Concurrent({iterations})")`; use a memory-mapped, reused-buffer, or borrowed alternative
            async move {
                let iter_start = Instant::now();
                let result = AssertUnwindSafe(fut).catch_unwind().await;
                (iter_start.elapsed(), result)
            }
        };

        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(total)`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut samples = Vec::with_capacity(total);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut failures = Vec::new();
        let mut panics: usize = 0;
        // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
        let mut done: usize = 0;

        // Seed the window with `concurrency` bodies (capped at `total` for
        // degenerate zero budgets), then refill one slot per completion
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        // until all `total` iterations have been launched.
        let mut in_flight: FuturesUnordered<_> =
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `(0..concurrency.min(total)).map(|_| make_iter()).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/clippy::map_with_unused_argument_over_ranges): map of a closure that does not depend on its parameter over a range
            (0..concurrency.min(total)).map(|_| make_iter()).collect();
        let mut launched = concurrency.min(total);
        on_progress(ProgressSnapshot::initial(total));
        while let Some((iter_elapsed, result)) = in_flight.next().await {
            match result {
                Ok(Ok(())) => samples.push(iter_elapsed),
                // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                Ok(Err(err)) => failures.push(err.to_string()),
                Err(_payload) => panics = iteration_increment(panics)?,
            }
            // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
            done = iteration_increment(done)?;
            if launched < total {
                in_flight.push(make_iter());
                launched = iteration_increment(launched)?;
            }
            if done.is_multiple_of(stride) || done == total {
                let snapshot = snapshot_or_initial(&samples, done, total);
                on_progress(snapshot);
            }
        }
        Ok(Report {
            strategy: if per_looper == 1 {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("Concurrent({concurrency})")`; use a memory-mapped, reused-buffer, or borrowed alternative
                format!("Concurrent({concurrency})")
            } else {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("Concurrent({concurrency}x{per_looper})")`; use a memory-mapped, reused-buffer, or borrowed alternative
                format!("Concurrent({concurrency}x{per_looper})")
            },
            iterations: total,
            samples,
            failures,
            panics,
            total_elapsed: start.elapsed(),
        })
    }
}

/// Build the progress snapshot for `done` samples out of `iterations`,
/// falling back to the initial (zero-filled) snapshot when the sample
/// set is too small or inconsistent to produce a real one.
fn snapshot_or_initial(samples: &[Duration], done: usize, iterations: usize) -> ProgressSnapshot {
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    if let Ok(snapshot) = ProgressSnapshot::from_samples(samples, done, iterations) {
        return snapshot;
    }
    ProgressSnapshot::initial(iterations)
}

/// Checked `n + 1` for a benchmark iteration / panic counter. Isolated so
/// the (in-practice unreachable) overflow path is unit-testable with a
/// boundary input such as `usize::MAX`.
#[doc(hidden)]
#[inline]
// TODO(lint/shared-error-types): error type `TypedError` is returned by 59 functions; give each function its own error type and wrap shared causes as variants
pub fn iteration_increment(n: usize) -> Result<usize, TypedError> {
    n.checked_add(1).ok_or(TypedError::IterationCount)
}
