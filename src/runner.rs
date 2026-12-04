use std::collections::HashMap;
use std::env;
use std::fmt;
use std::fmt::Write as _;
// TODO(lint/no-std-io): forbidden `use std::io::{self, IsTerminal as _, Write as _};`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-std-io): forbidden `use std::io::{self, IsTerminal as _, Write as _};`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io::{self, IsTerminal as _, Write as _};
#[cfg(unix)]
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio_util::sync::CancellationToken;

use crate::common::time::fmt_duration;
use crate::config::{
    CargoMeta, ColorMode, Config, EnsureTimeViolation, EnsureTimes, Format, OutputMode, PrintOnly,
    RUNNER_ARGS_ENV, RunIgnoredMode, USAGE,
};
use crate::errors::TypedError;
use crate::output;
use crate::output::events::LifecycleEvent;
use crate::output::logfile::Writer as LogfileWriter;
use crate::output::render::{Fit, fit};
use crate::output::{write_stderr, write_stdout};
use crate::shuffle::permute_with_seed;
use crate::suite::{
    Reporter as SuiteReporter, RunRequest as SuiteRunRequest, RuntimeGroupKey, RuntimeGroupOwner,
    Summary as SuiteSummary, TeardownResult, TestOutcome, validate_dispatch_table,
};
use crate::token::{TEST_TOKENS, Token as TestToken};
// TODO(lint/no-banner-comments): separator banner comment

// TODO(lint/no-banner-comments): separator banner comment
// ---------------------------------------------------------------------------
// Constants for new-format rendering
// TODO(lint/no-banner-comments): separator banner comment
// ---------------------------------------------------------------------------
//
// Target output:
//
//   [OK]      module::path::test_name                 <runtime, 142ms>
//   [FAIL]    module::path::other_test                <runtime, 50ms>
//   [BENCH]   module::path::bench                     <runtime, 312ms, Sequential(1000), p50 1.4µs>
//
// Status labels sit in a fixed-width left column so names align; the
// trailing `<...>` block is right-aligned to the terminal width.

/// Minimum column padding between name and `<...>` info block when
/// nothing forces a wider layout.
const MIN_TRAILING_PAD: usize = 2;

/// Column budget for right-aligning trailers in plain (append-only)
/// output. Plain mode is chosen when no terminal exists, so no terminal
/// is queried: a zero budget makes `render_status_line` use the minimum
/// trailing pad.
const PLAIN_LINE_WIDTH: usize = 0;

/// Max visible width (brackets inclusive) of any status label we emit,
// TODO(lint/no-banner-comments): separator banner comment
/// used to pad so everything after lines up.
const STATUS_TAG_WIDTH: usize = 9; // `[TIMEOUT]` / `[CANCEL] ` / `[IGNORE] `
// TODO(lint/no-banner-comments): separator banner comment

// TODO(lint/no-banner-comments): separator banner comment
// ---------------------------------------------------------------------------
// Types
// TODO(lint/no-banner-comments): separator banner comment
// ---------------------------------------------------------------------------

/// One captured failure used by the plain-mode reporter to print the
/// post-run summary block.
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
#[derive(Debug)]
struct FailureInfo {
    /// Human-readable failure message.
    message: String,
    /// Test display name.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    name: &'static str,
}

/// Reporter used by the runner. Behaviour depends on
/// [`OutputMode`] captured at construction:
///
/// - [`OutputMode::Plain`]: renders cargo-test-style lines directly
///   to stdout; accumulates failure details for the end-of-run
///   summary.
/// - [`OutputMode::Live`]: forwards events to the drawer via the
///   lifecycle channel (for `report_ignored` / `report_cancelled`);
///   `report_outcome` is a no-op because the macro-generated
///   dispatch already emits `TestCompleted` with the full outcome.
struct ModeReporter {
    /// Resolved `--ensure-time` thresholds (libtest compat). `None` when
    /// the flag wasn't passed; otherwise [`Self::report_outcome`]
    /// classifies each `TestOutcome::Passed`'s elapsed time and emits a
    /// stderr notice for `Warn` / `Critical` violations.
    ensure_time: Option<EnsureTimes>,
    /// Count of `TestOutcome::Passed` elapses that hit
    /// [`EnsureTimeViolation::Critical`]. Per-test
    /// [`Self::report_outcome`] runs without the per-thread
    /// `SuiteSummary` in scope, so the runner folds this atomic into
    /// the grand-total `TestSummary.ensure_time_exceeded` after
    /// dispatch — same pattern as `test_teardown_failures` below.
    ensure_time_exceeded: AtomicUsize,
    /// Libtest `--logfile <PATH>` sink. Disabled (no-op) when the user
    /// did not pass the flag or the file failed to open.
    logfile: LogfileWriter,
    /// Count of `TestOutcome::Benched` outcomes (benchmark cases that
    /// actually ran through a strategy). Per-test
    /// [`Self::report_outcome`] runs without the per-thread
    /// `SuiteSummary` in scope, so the runner folds this atomic into
    /// the grand-total `TestSummary.measured` after dispatch — same
    /// pattern as `ensure_time_exceeded` and `test_teardown_failures`.
    measured: AtomicUsize,
    /// Plain-mode rendering state; `None` when running in live mode.
    plain: Option<PlainState>,
    /// Count of per-test teardown failures (Err or panic). The codegen
    /// calls [`Self::report_test_teardown_failure`] from inside each
    /// test's dispatch fn, where the per-thread `SuiteSummary` is not
    /// in scope; this atomic lets the runner fold them into the
    /// final `TestSummary.teardown_failures` so the run exits non-zero
    /// when any per-test teardown failed.
    test_teardown_failures: AtomicUsize,
}

// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
/// Mutable state used while rendering plain-mode output to stdout.
struct PlainState {
    /// Whether ANSI colour escapes should be emitted.
    colored: bool,
    /// Failures collected during the run, printed at the end.
    failures: Mutex<Vec<FailureInfo>>,
    /// Render format (terse `.` characters vs full pretty lines).
    fmt: Format,
}

impl PlainState {
    /// Append a failure record to the shared list, holding the mutex
    /// only for the duration of the push.
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn record_failure(&self, info: FailureInfo) {
        let mut guard = match self.failures.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.push(info);
    }
}

/// Status tag rendered before each result line in the plain-mode
/// renderer.
#[derive(Debug, Clone, Copy)]
enum StatusLabel {
    /// Successful benchmark run.
    Bench,
    /// Benchmark with failures or panics.
    BenchErr,
    /// Test cancelled before completion.
    Cancel,
    /// Standard test failure.
    Fail,
    /// Test exceeded its phase-hang-grace window.
    Hang,
    /// Test marked `#[ignore]` and skipped.
    Ignore,
    /// Test passed.
    Ok,
    /// Test panicked.
    Panic,
    /// Per-test setup returned `Err`.
    Setup,
    /// Test exceeded its timeout.
    Timeout,
}

/// Results of a test run.
#[non_exhaustive]
#[derive(Debug, Clone, Copy)]
pub struct TestSummary {
    /// Tests cancelled before completion.
    pub cancelled: usize,
    /// Tests whose elapsed time reached the `--ensure-time` critical
    /// threshold. Counted as failures for [`TestSummary::is_success`] so the run
    /// exits non-zero whenever any test was slower than the configured
    /// hard limit.
    pub ensure_time_exceeded: usize,
    /// Tests that failed via assertion or returned `Err`.
    pub failed: usize,
    /// Tests escalated from `TimedOut` to `Hung` because they ignored
    /// cooperative cancellation past `--phase-hang-grace`. Counted
    /// alongside `failed`/`panicked`/`timed_out` for `is_success`.
    pub hung: usize,
    /// Tests skipped via `#[ignore]`.
    pub ignored: usize,
    // TODO(lint/no-banner-comments): separator banner comment
    /// Benchmark cases actually measured (dispatched through a strategy).
    /// Distinct from [`Self::passed`]: a successful benchmark is counted
    // TODO(lint/no-banner-comments): separator banner comment
    /// in both, but `measured` reflects only benchmark cases.
    pub measured: usize,
    /// Tests that panicked.
    pub panicked: usize,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    /// Tests that passed.
    pub passed: usize,
    /// Combined count of suite-level + per-test teardown failures
    /// (Err *or* panic *or* Hung). Drives [`TestSummary::is_success`] so a botched
    /// cleanup fails the run even when every test body passed.
    pub teardown_failures: usize,
    /// Tests that exceeded their timeout but did not escalate to hang.
    pub timed_out: usize,
    /// Total number of tests considered (including ignored).
    pub total: usize,
}

// TODO(lint/no-banner-comments): separator banner comment
// ---------------------------------------------------------------------------
// Impls
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
// TODO(lint/no-banner-comments): separator banner comment
// ---------------------------------------------------------------------------

impl ModeReporter {
    /// Map a [`TestOutcome`] to its libtest-format logfile status word.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    const fn logfile_status_for(outcome: &TestOutcome) -> &'static str {
        match StatusLabel::from_outcome(outcome) {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            StatusLabel::Ok | StatusLabel::Bench => "ok",
            StatusLabel::Cancel | StatusLabel::Ignore => "ignored",
            StatusLabel::Fail
            | StatusLabel::Panic
            | StatusLabel::Setup
            | StatusLabel::Timeout
            | StatusLabel::Hang
            | StatusLabel::BenchErr => "failed",
        }
    }

    /// Construct a reporter wired for either plain or live output mode
    /// based on `config.output_mode`.
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    fn new(config: &Config) -> Result<Self, TypedError> {
        let logfile = LogfileWriter::open(config.logfile.as_deref())?;
        Ok(match config.output_mode {
            OutputMode::Plain => Self {
                ensure_time: config.ensure_time,
                ensure_time_exceeded: AtomicUsize::new(0),
                logfile,
                measured: AtomicUsize::new(0),
                plain: Some(PlainState {
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                    failures: Mutex::new(Vec::new()),
                    fmt: config.format,
                    colored: use_color(config.color),
                }),
                test_teardown_failures: AtomicUsize::new(0),
            },
            OutputMode::Live => Self {
                ensure_time: config.ensure_time,
                ensure_time_exceeded: AtomicUsize::new(0),
                logfile,
                measured: AtomicUsize::new(0),
                plain: None,
                test_teardown_failures: AtomicUsize::new(0),
            },
        })
    }
}

impl StatusLabel {
    /// Map a [`TestOutcome`] to the matching status label.
    const fn from_outcome(outcome: &TestOutcome) -> Self {
        match outcome {
            TestOutcome::Passed { elapsed: _elapsed } => Self::Ok,
            TestOutcome::Failed {
                // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
                elapsed: _elapsed,
                message: _message,
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            } => Self::Fail,
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            TestOutcome::Panicked { elapsed: _elapsed } => Self::Panic,
            TestOutcome::SetupFailed {
                elapsed: _elapsed,
                message: _message,
            } => Self::Setup,
            TestOutcome::TimedOut => Self::Timeout,
            TestOutcome::Hung { elapsed: _elapsed } => Self::Hang,
            TestOutcome::Cancelled => Self::Cancel,
            TestOutcome::Benched {
                report,
                elapsed: _elapsed,
            } => {
                if report.failures.is_empty() && report.panics == 0 {
                    Self::Bench
                } else {
                    Self::BenchErr
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = tag_visible)`; use a memory-mapped, reused-buffer, or borrowed alternative
                }
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            }
        }
    }
}
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative

impl SuiteReporter for ModeReporter {
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn report_cancelled(
        &self,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        token: &'static TestToken,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        runtime_name: &'static str,
    ) -> anyhow::Result<()> {
        if self.logfile.is_enabled() {
            let qualified = qualified_test_name(token.module_path, token.name);
            self.logfile.write_line("ignored", &qualified);
        }
        // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
        if let Some(plain) = &self.plain {
            match plain.fmt {
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                Format::Terse => {
                    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                    write_stdout(&yellow("c", plain.colored));
                    let _flush = io::stdout().flush();
                }
                Format::Pretty => {
                    let (tag_rendered, tag_visible) =
                        status_tag(StatusLabel::Cancel, plain.colored);
                    let display = qualified_test_name(token.module_path, token.name);
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = tag_visible)`; use a memory-mapped, reused-buffer, or borrowed alternative
                    let lhs_naked = format!("{:width$} {display}", "", width = tag_visible);
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                    let lhs_rendered = format!("{tag_rendered} {display}");
                    let trailing = runtime_only_info(runtime_name);
                    let line =
                        render_status_line(&lhs_naked, &lhs_rendered, &trailing, PLAIN_LINE_WIDTH)?;
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
                    write_stdout(&format!("{line}\n"));
                }
            }
            return Ok(());
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}, {}>", token.ignore_reason)`; use a memory-mapped, reused-buffer, or borrowed alternative
        }
        output::send_lifecycle(LifecycleEvent::TestIgnored {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = tag_visible)`; use a memory-mapped, reused-buffer, or borrowed alternative
            module_path: token.module_path,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            test_name: token.name,
            runtime_name,
            reason: "cancelled before dispatch",
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
        });
        Ok(())
    }

    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn report_ignored(
        &self,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        token: &'static TestToken,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        runtime_name: &'static str,
    ) -> anyhow::Result<()> {
        if self.logfile.is_enabled() {
            let qualified = qualified_test_name(token.module_path, token.name);
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            self.logfile.write_line("ignored", &qualified);
        }
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        if let Some(plain) = &self.plain {
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            match plain.fmt {
                Format::Terse => {
                    write_stdout(&yellow("i", plain.colored));
                    let _flush = io::stdout().flush();
                }
                Format::Pretty => {
                    let (tag_rendered, tag_visible) =
                        status_tag(StatusLabel::Ignore, plain.colored);
                    let display = qualified_test_name(token.module_path, token.name);
                    let trailing = if token.ignore_reason.is_empty() {
                        runtime_only_info(runtime_name)
                    } else {
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}, {}>", token.ignore_reason)`; use a memory-mapped, reused-buffer, or borrowed alternative
                        format!("<{runtime_name}, {}>", token.ignore_reason)
                    };
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = tag_visible)`; use a memory-mapped, reused-buffer, or borrowed alternative
                    let lhs_naked = format!("{:width$} {display}", "", width = tag_visible);
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                    let lhs_rendered = format!("{tag_rendered} {display}");
                    let line =
                        render_status_line(&lhs_naked, &lhs_rendered, &trailing, PLAIN_LINE_WIDTH)?;
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
                    write_stdout(&format!("{line}\n"));
                }
            }
            return Ok(());
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
        }
        output::send_lifecycle(LifecycleEvent::TestIgnored {
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            module_path: token.module_path,
            test_name: token.name,
            runtime_name,
            reason: token.ignore_reason,
        });
        Ok(())
    }

    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn report_outcome(
        &self,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        token: &'static TestToken,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        runtime_name: &'static str,
        outcome: TestOutcome,
    ) -> anyhow::Result<()> {
        if self.logfile.is_enabled() {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("setup {}", normalize_module_path(suite))`; use a memory-mapped, reused-buffer, or borrowed alternative
            let qualified = qualified_test_name(token.module_path, token.name);
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}, {}>", format_elapsed(elapsed))`; use a memory-mapped, reused-buffer, or borrowed alternative
            self.logfile
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = tag_visible)`; use a memory-mapped, reused-buffer, or borrowed alternative
                .write_line(Self::logfile_status_for(&outcome), &qualified);
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        }
        // A benchmark case that actually ran counts toward the plain-mode
        // `measured` total regardless of whether its report was clean —
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
        // mirroring the live-mode drawer's `benched` counter (which is
        // incremented for every `TestOutcome::Benched`).
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
        // TODO(lint/clippy::rest_pattern_accessible_field): struct destructuring with rest (`..`)
        if matches!(&outcome, TestOutcome::Benched { .. }) {
            let _prev = self.measured.fetch_add(1, Ordering::Relaxed);
        }
        if let (Some(thresholds), TestOutcome::Passed { elapsed }) = (self.ensure_time, &outcome)
            && let Some(level) = thresholds.violation(*elapsed)
        {
            let qualified = qualified_test_name(token.module_path, token.name);
            let notice = format_ensure_time_notice(&qualified, *elapsed, level, &thresholds);
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{notice}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            write_stderr(&format!("{notice}\n"));
            if matches!(level, EnsureTimeViolation::Critical) {
                let _prev = self.ensure_time_exceeded.fetch_add(1, Ordering::Relaxed);
            }
        }
        // Live mode (`plain` is `None`): macro-generated dispatch already
        // emitted TestCompleted with the full outcome; nothing to do.
        if let Some(plain) = &self.plain {
            report_plain_outcome(plain, token, runtime_name, &outcome)?;
        }
        Ok(())
    }

    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn report_suite_setup_finished(
        &self,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        runtime_name: &'static str,
        // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        suite: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        elapsed: Duration,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        error: Option<&str>,
    ) -> anyhow::Result<()> {
        if let Some(plain) = &self.plain {
            if matches!(plain.fmt, Format::Pretty) {
                // Suite-level setup failure: render as [FAIL]. The
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "setup    {suite_disp} ... started <{runtime_name}>\n"
                // [SETUP] tag is reserved for per-test
                // SetupFailed outcomes, where it visually
                // distinguishes a context-creation miss from a
                // body-level [FAIL].
                let label = if error.is_some() {
                    StatusLabel::Fail
                } else {
                    StatusLabel::Ok
                };
                let (tag_rendered, tag_visible) = status_tag(label, plain.colored);
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("setup {}", normalize_module_path(suite))`; use a memory-mapped, reused-buffer, or borrowed alternative
                let display = format!("setup {}", normalize_module_path(suite));
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}, {}>", format_elapsed(elapsed))`; use a memory-mapped, reused-buffer, or borrowed alternative
                let trailing = format!("<{runtime_name}, {}>", format_elapsed(elapsed));
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = tag_visible)`; use a memory-mapped, reused-buffer, or borrowed alternative
                // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
                let lhs_naked = format!("{:width$} {display}", "", width = tag_visible);
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                let lhs_rendered = format!("{tag_rendered} {display}");
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                let line =
                    render_status_line(&lhs_naked, &lhs_rendered, &trailing, PLAIN_LINE_WIDTH)?;
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
                write_stdout(&format!("{line}\n"));
                if let Some(msg) = error {
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
                    write_stdout(&format!(
                        "  {}\n",
                        red(&format!("error: {msg}"), plain.colored)
                    ));
                }
            }
            if let Some(msg) = error {
                plain.record_failure(FailureInfo {
                    name: "<suite setup>",
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("teardown {suite_disp}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "setup {} [{runtime_name}]: {msg}",
                    message: format!(
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = tag_visible)`; use a memory-mapped, reused-buffer, or borrowed alternative
                        "setup {} [{runtime_name}]: {msg}",
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                        normalize_module_path(suite)
                    ),
                });
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            }
            return Ok(());
        }
        output::send_lifecycle(LifecycleEvent::SuiteSetupFinished {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
            runtime_name,
            suite,
            thread: thread::current().id(),
            elapsed,
            error: error.map(str::to_owned),
        });
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
        Ok(())
    }

    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn report_suite_setup_started(
        &self,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        runtime_name: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        suite: &'static str,
    ) -> anyhow::Result<()> {
        if let Some(plain) = &self.plain {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
            if matches!(plain.fmt, Format::Pretty) {
                let suite_disp = normalize_module_path(suite);
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "setup    {suite_disp} ... started <{runtime_name}>\n"
                write_stdout(&format!(
                    "setup    {suite_disp} ... started <{runtime_name}>\n"
                ));
            }
            return Ok(());
        }
        output::send_lifecycle(LifecycleEvent::SuiteSetupStarted {
            runtime_name,
            suite,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("teardown {suite_disp} [{runtime_name}]: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            thread: thread::current().id(),
            at: Instant::now(),
        });
        Ok(())
    }

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("teardown {suite_disp} [{runtime_name}]: panic: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn report_suite_teardown_finished(
        &self,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        runtime_name: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        suite: &'static str,
        elapsed: Duration,
        result: TeardownResult,
    ) -> anyhow::Result<()> {
        if let Some(plain) = &self.plain {
            let suite_disp = normalize_module_path(suite);
            if matches!(plain.fmt, Format::Pretty) {
                let label = match result {
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "teardown {suite_disp} [{runtime_name}]: hang: teardown hung; abort signal sent"
                    TeardownResult::Ok => StatusLabel::Ok,
                    TeardownResult::Err(_) => StatusLabel::Fail,
                    TeardownResult::Panicked(_) => StatusLabel::Panic,
                    TeardownResult::TimedOut => StatusLabel::Timeout,
                    TeardownResult::Hung => StatusLabel::Hang,
                };
                let (tag_rendered, tag_visible) = status_tag(label, plain.colored);
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("teardown {suite_disp}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                let display = format!("teardown {suite_disp}");
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}, {}>", format_elapsed(elapsed))`; use a memory-mapped, reused-buffer, or borrowed alternative
                let trailing = format!("<{runtime_name}, {}>", format_elapsed(elapsed));
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = tag_visible)`; use a memory-mapped, reused-buffer, or borrowed alternative
                let lhs_naked = format!("{:width$} {display}", "", width = tag_visible);
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                let lhs_rendered = format!("{tag_rendered} {display}");
                let line =
                    render_status_line(&lhs_naked, &lhs_rendered, &trailing, PLAIN_LINE_WIDTH)?;
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
                write_stdout(&format!("{line}\n"));
                match &result {
                    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                    TeardownResult::Ok => {}
                    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                    TeardownResult::Err(msg) => {
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
                        write_stdout(&format!(
                            "  {}\n",
                            red(&format!("error: {msg}"), plain.colored) // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "teardown {suite_disp} ... started <{runtime_name}>\n"
                        ));
                    }
                    TeardownResult::Panicked(msg) => {
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
                        write_stdout(&format!(
                            "  {}\n",
                            red(&format!("panic: {msg}"), plain.colored)
                        ));
                    }
                    TeardownResult::TimedOut => {
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
                        write_stdout(&format!(
                            "  {}\n",
                            red("timeout: teardown timed out", plain.colored)
                        ));
                    }
                    TeardownResult::Hung => {
                        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
                        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                        write_stdout(&format!(
                            "  {}\n",
                            red("hang: teardown hung; abort signal sent", plain.colored)
                        ));
                    }
                }
            }
            match result {
                TeardownResult::Ok => {}
                TeardownResult::Err(msg) => {
                    plain.record_failure(FailureInfo {
                        name: "<suite teardown>",
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("teardown {suite_disp} [{runtime_name}]: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                        message: format!("teardown {suite_disp} [{runtime_name}]: {msg}"),
                    });
                }
                TeardownResult::Panicked(msg) => {
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("teardown {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                    plain.record_failure(FailureInfo {
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
                        name: "<suite teardown>",
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {lhs_display}", "", width = tag_visible)`; use a memory-mapped, reused-buffer, or borrowed alternative
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("teardown {suite_disp} [{runtime_name}]: panic: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                        message: format!("teardown {suite_disp} [{runtime_name}]: panic: {msg}"),
                    });
                }
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
                TeardownResult::TimedOut => {
                    plain.record_failure(FailureInfo {
                        name: "<suite teardown>",
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "teardown {suite_disp} [{runtime_name}]: timeout: teardown timed out"
                        message: format!(
                            "teardown {suite_disp} [{runtime_name}]: timeout: teardown timed out"
                        ),
                    });
                }
                TeardownResult::Hung => {
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
                    plain.record_failure(FailureInfo {
                        name: "<suite teardown>",
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "teardown {suite_disp} [{runtime_name}]: hang: teardown hung; abort signal sent"
                        message: format!(
                            "teardown {suite_disp} [{runtime_name}]: hang: teardown hung; abort signal sent"
                        ),
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
                    });
                }
            }
            return Ok(());
        }
        output::send_lifecycle(LifecycleEvent::SuiteTeardownFinished {
            runtime_name,
            suite,
            thread: thread::current().id(),
            elapsed,
            result,
        });
        Ok(())
    }

    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn report_suite_teardown_started(
        &self,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("test teardown failed [{runtime_name}]: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        runtime_name: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        suite: &'static str,
    ) -> anyhow::Result<()> {
        if let Some(plain) = &self.plain {
            if matches!(plain.fmt, Format::Pretty) {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("test teardown panicked [{runtime_name}]: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                let suite_disp = normalize_module_path(suite);
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "teardown {suite_disp} ... started <{runtime_name}>\n"
                write_stdout(&format!(
                    "teardown {suite_disp} ... started <{runtime_name}>\n"
                ));
            }
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "test teardown timed out [{runtime_name}]: teardown timed out"
            return Ok(());
        }
        output::send_lifecycle(LifecycleEvent::SuiteTeardownStarted {
            runtime_name,
            suite,
            thread: thread::current().id(),
            at: Instant::now(),
        });
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "test teardown hung [{runtime_name}]: hang: teardown hung; abort signal sent"
        Ok(())
    }

    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn report_test_teardown_failure(
        &self,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        token: &'static TestToken,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        runtime_name: &'static str,
        result: TeardownResult,
    ) -> anyhow::Result<()> {
        if !matches!(result, TeardownResult::Ok) {
            let _prev = self.test_teardown_failures.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(plain) = &self.plain {
            let display = qualified_test_name(token.module_path, token.name);
            if matches!(plain.fmt, Format::Pretty) {
                // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
                let label = match result {
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("warning: {message}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
                    TeardownResult::Ok => return Ok(()),
                    TeardownResult::Err(_) => StatusLabel::Fail,
                    TeardownResult::Panicked(_) => StatusLabel::Panic,
                    TeardownResult::TimedOut => StatusLabel::Timeout,
                    TeardownResult::Hung => StatusLabel::Hang,
                };
                let (tag_rendered, tag_visible) = status_tag(label, plain.colored);
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("teardown {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                let lhs_display = format!("teardown {display}");
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
                let trailing = format!("<{runtime_name}>");
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {lhs_display}", "", width = tag_visible)`; use a memory-mapped, reused-buffer, or borrowed alternative
                let lhs_naked = format!("{:width$} {lhs_display}", "", width = tag_visible);
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {lhs_display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                let lhs_rendered = format!("{tag_rendered} {lhs_display}");
                let line =
                    render_status_line(&lhs_naked, &lhs_rendered, &trailing, PLAIN_LINE_WIDTH)?;
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
                write_stdout(&format!("{line}\n"));
                match &result {
                    TeardownResult::Ok => {}
                    TeardownResult::Err(msg) => {
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
                        write_stdout(&format!(
                            "  {}\n",
                            // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
                            red(&format!("error: {msg}"), plain.colored)
                        ));
                    }
                    TeardownResult::Panicked(msg) => {
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
                        write_stdout(&format!(
                            "  {}\n",
                            red(&format!("panic: {msg}"), plain.colored)
                        ));
                    }
                    TeardownResult::TimedOut => {
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
                        write_stdout(&format!(
                            "  {}\n",
                            red("timeout: teardown timed out", plain.colored)
                        ));
                    }
                    TeardownResult::Hung => {
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "  {}\n",
                        write_stdout(&format!(
                            "  {}\n",
                            red("hang: teardown hung; abort signal sent", plain.colored)
                        ));
                    }
                }
            }
            match result {
                TeardownResult::Ok => {}
                TeardownResult::Err(msg) => {
                    plain.record_failure(FailureInfo {
                        name: token.name,
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("test teardown failed [{runtime_name}]: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                        message: format!("test teardown failed [{runtime_name}]: {msg}"),
                    });
                }
                TeardownResult::Panicked(msg) => {
                    plain.record_failure(FailureInfo {
                        name: token.name,
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("test teardown panicked [{runtime_name}]: {msg}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                        message: format!("test teardown panicked [{runtime_name}]: {msg}"),
                    });
                }
                TeardownResult::TimedOut => {
                    plain.record_failure(FailureInfo {
                        name: token.name,
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "test teardown timed out [{runtime_name}]: teardown timed out"
                        message: format!(
                            "test teardown timed out [{runtime_name}]: teardown timed out"
                        ),
                    });
                }
                TeardownResult::Hung => {
                    plain.record_failure(FailureInfo {
                        name: token.name,
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "test teardown hung [{runtime_name}]: hang: teardown hung; abort signal sent"
                        // TODO(lint/no-banner-comments): separator banner comment
                        message: format!(
                            "test teardown hung [{runtime_name}]: hang: teardown hung; abort signal sent" // TODO(lint/no-banner-comments): separator banner comment
                        ),
                    });
                }
            }
            return Ok(());
        }
        output::send_lifecycle(LifecycleEvent::TestTeardownFailed {
            module_path: token.module_path,
            test_name: token.name,
            runtime_name,
            result,
        });
        Ok(())
    }
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.

    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn report_warning(&self, message: &str) -> anyhow::Result<()> {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("warning: {message}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
        write_stderr(&format!("warning: {message}\n"));
        Ok(())
    }
}

impl TestSummary {
    #[inline]
    #[must_use]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    pub const fn exit_code(&self) -> i32 {
        if self.is_success() { 0 } else { 1 }
    }

    #[inline]
    #[must_use]
    pub const fn is_success(&self) -> bool {
        self.failed == 0
            && self.timed_out == 0
            && self.hung == 0
            && self.panicked == 0
            && self.cancelled == 0
            && self.teardown_failures == 0
            && self.ensure_time_exceeded == 0
    }

    #[inline]
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    pub fn merge(self, other: Self) -> anyhow::Result<Self> {
        let sum = |left: usize, right: usize| -> anyhow::Result<usize> {
            left.checked_add(right)
                // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
                .ok_or_else(|| anyhow::anyhow!("summary merge: counter overflow"))
        };
        Ok(Self {
            cancelled: sum(self.cancelled, other.cancelled)?,
            ensure_time_exceeded: sum(self.ensure_time_exceeded, other.ensure_time_exceeded)?,
            failed: sum(self.failed, other.failed)?,
            hung: sum(self.hung, other.hung)?,
            ignored: sum(self.ignored, other.ignored)?,
            measured: sum(self.measured, other.measured)?,
            panicked: sum(self.panicked, other.panicked)?,
            passed: sum(self.passed, other.passed)?,
            timed_out: sum(self.timed_out, other.timed_out)?,
            total: sum(self.total, other.total)?,
            teardown_failures: sum(self.teardown_failures, other.teardown_failures)?,
            // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        })
    }

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{elapsed:?}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    #[inline]
    #[must_use]
    pub const fn zero() -> Self {
        Self {
            cancelled: 0,
            ensure_time_exceeded: 0,
            failed: 0,
            hung: 0,
            ignored: 0,
            measured: 0,
            panicked: 0,
            passed: 0,
            timed_out: 0,
            total: 0,
            teardown_failures: 0,
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "note: ensure-time {label}: test {qualified} took {}, exceeds threshold {}",
    }
}

impl From<SuiteSummary> for TestSummary {
    #[inline]
    fn from(summary: SuiteSummary) -> Self {
        Self {
            cancelled: summary.cancelled,
            ensure_time_exceeded: 0,
            failed: summary.failed,
            hung: summary.hung,
            ignored: summary.ignored,
            measured: 0,
            panicked: summary.panicked,
            passed: summary.passed,
            timed_out: summary.timed_out,
            total: summary.total,
            teardown_failures: summary.teardown_failures,
        }
    }
}

// TODO(lint/no-banner-comments): separator banner comment
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rudzio: warning: {count} unrecognised CLI {plural}: {joined}\n  \
// ---------------------------------------------------------------------------
// Free functions (alphabetical)
// TODO(lint/no-banner-comments): separator banner comment
// ---------------------------------------------------------------------------

/// Wrap `text` with the bold ANSI SGR code when `colored` is true.
fn bold(text: &str, colored: bool) -> String {
    paint(text, "1", colored)
}

/// Set `RUST_BACKTRACE=full` and `RUST_LIB_BACKTRACE=full` if neither
/// is already in the env, so panic messages always carry an actionable
/// backtrace under the rudzio runner. When the binary is launched
/// directly (no rudzio runner), this fn is never called and stdlib's
/// normal env-var lookup applies.
fn enable_full_backtrace_default() {
    if env::var_os("RUST_BACKTRACE").is_none() {
        // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
        #[expect(
            unsafe_code,
            reason = "single-threaded entry point; see SAFETY comment below"
        )]
        // SAFETY: rudzio's entry point runs before any test threads spawn,
        // TODO(lint/no-to-string): owned-string conversion via `"rudzio-signal-handler".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // so no other thread is mutating the environment concurrently.
        // `env::set_var` is sound under that single-threaded invariant.
        unsafe {
            env::set_var("RUST_BACKTRACE", "full");
        }
    }
    if env::var_os("RUST_LIB_BACKTRACE").is_none() {
        // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("\nreceived {name}, cancelling run...\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
        #[expect(
            unsafe_code,
            reason = "single-threaded entry point; see SAFETY comment below"
        )]
        // SAFETY: rudzio's entry point runs before any test threads spawn,
        // so no other thread is mutating the environment concurrently.
        // `env::set_var` is sound under that single-threaded invariant.
        unsafe {
            env::set_var("RUST_LIB_BACKTRACE", "full");
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
        }
    }
}

/// Export the operator's explicitly-set portable flags to
/// [`RUNNER_ARGS_ENV`] so descendant rudzio runners (nested
/// `cargo rudzio test` runs, fixture bins spawned by e2e specs) apply them
/// as their lowest-precedence layer (see `Config::from_argv_and_env`).
/// With no such flags the variable holds an empty list, which a
/// descendant reads as an empty layer.
fn set_runner_args_env(config: &Config) {
    let joined = config.runner_args.join(" ");
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        unsafe_code,
        reason = "single-threaded entry point; see SAFETY comment below"
    )]
    // SAFETY: called from `run` before any test threads or runtimes spawn,
    // so no other thread mutates the environment concurrently.
    unsafe {
        env::set_var(RUNNER_ARGS_ENV, joined);
    }
}

/// Format `elapsed` for the trailing `<runtime, …>` block using a
/// short `1.23s`-style representation.
fn format_elapsed(elapsed: Duration) -> String {
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    if let Ok(text) = fmt_duration(elapsed) {
        return text;
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{elapsed:?}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    format!("{elapsed:?}")
}

/// Format the libtest-shape stderr notice for a `--ensure-time`
/// violation. Pure helper so the message wording is testable without
/// driving the whole reporter.
fn format_ensure_time_notice(
    qualified: &str,
    elapsed: Duration,
    level: EnsureTimeViolation,
    thresholds: &EnsureTimes,
) -> String {
    let (label, threshold) = match level {
        EnsureTimeViolation::Critical => ("critical", thresholds.critical),
        EnsureTimeViolation::Warn => ("warn", thresholds.warn),
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "note: ensure-time {label}: test {qualified} took {}, exceeds threshold {}",
    format!(
        "note: ensure-time {label}: test {qualified} took {}, exceeds threshold {}",
        format_elapsed(elapsed),
        format_elapsed(threshold),
    )
}

// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{head}__")`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Print a one-shot stderr notice listing every CLI argument the rudzio
/// parser did not consume. The args are still available to downstream
/// code via [`crate::Config::unparsed`]; this notice exists so a typo of
/// a known flag (e.g. `--treads-parallel-hardlimit=none`) doesn't
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// silently no-op while looking like the real flag was honored.
///
/// No-op when `unparsed` is empty, so legitimate runs don't see noise.
fn warn_on_unparsed_args(unparsed: &[String]) {
    if unparsed.is_empty() {
        return;
    }
    let plural = if unparsed.len() == 1_usize {
        "argument"
    } else {
        "arguments"
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rudzio: warning: {count} unrecognised CLI {plural}: {joined}\n  \
    write_stderr(&format!(
        "rudzio: warning: {count} unrecognised CLI {plural}: {joined}\n  \
         (preserved in Config::unparsed for downstream parsers; if a typo, \
         run with --help to see supported flags)\n",
        count = unparsed.len(),
        joined = unparsed.join(", "),
    ));
}

/// Wrap `text` with the green ANSI SGR code when `colored` is true.
fn green(text: &str, colored: bool) -> String {
    paint(text, "32", colored)
}

/// Install SIGINT/SIGTERM handlers that flip `token`, giving in-flight
/// tests a chance to observe cooperative cancellation.
#[cfg(unix)]
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn install_signal_handler(token: CancellationToken) -> anyhow::Result<()> {
    use signal_hook::consts::{SIGINT, SIGTERM};
    use signal_hook::iterator::Signals;

    let mut signals = Signals::new([SIGINT, SIGTERM]).map_err(TypedError::Io)?;
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    let _handle = thread::Builder::new()
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-to-string): owned-string conversion via `"rudzio-signal-handler".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .name("rudzio-signal-handler".to_owned())
        .spawn(move || {
            if let Some(signal) = signals.forever().next() {
                let name = match signal {
                    SIGINT => "SIGINT",
                    SIGTERM => "SIGTERM",
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = tag_visible)`; use a memory-mapped, reused-buffer, or borrowed alternative
                    _ => "unknown signal",
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                };
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("\nreceived {name}, cancelling run...\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
                write_stderr(&format!("\nreceived {name}, cancelling run...\n"));
                token.cancel();
            }
        })
        .map_err(TypedError::Io)?;
    Ok(())
}

#[cfg(not(unix))]
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn install_signal_handler(_token: CancellationToken) -> anyhow::Result<()> {
    Ok(())
}

/// Strip rudzio-autogenerated segments from a `module_path!()` string
/// so the displayed test path begins at the user's crate or module
/// name.
///
/// Two display modes, distinguished by the presence of a
/// `__rudzio_test_<id>` segment anywhere in the path:
///
/// **Aggregator mode** (path contains `__rudzio_test_<id>`). The
/// member crate is the bridge whose name matches the user's package,
/// and each integration-test binary lives at
/// `<member>::__rudzio_test_<binary_id>::<user-mod>::<test-name>`.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {line}")`; use a memory-mapped, reused-buffer, or borrowed alternative
/// The crate name carries member identity (which member contributed
/// this test) and must survive. The `__rudzio_test_<id>` wrapper is
/// unwrapped to surface the binary id (`alpha`, `integration`, ...).
/// The binary id itself is `<member>__<test-stem>` (see
/// `compute_test_binary_id` in cargo-rudzio's generate.rs); the
/// `<member>__` prefix is dropped here so the displayed segment
/// matches the user-visible test name rather than repeating the
/// member crate already at the head of the path. Other `__rudzio*`
/// segments — `__rudzio__<id>__<helper>` synth sandboxes, the legacy
/// `__rudzio_member_tests` wrapper, etc. — are dropped entirely.
///
/// **Per-crate mode** (no `__rudzio_test_*` segment). The leading
/// segment is the cargo `[[test]]` binary name (typically `main` or
/// the test target's `name`), which is redundant — the user knows
/// which binary they ran. Drop it. The `tests` segment immediately
/// following the dropped crate is the conventional `mod tests {}`
/// wrapper used by the suite macro callers, also dropped so the
/// rendered name surfaces the user's first real module. Any further
/// `main` segment (cargo's `tests/main.rs` shim convention) is
/// dropped. Any `__rudzio*` segment is dropped.
///
/// Empty input or fully-stripped paths return `""`.
#[doc(hidden)]
#[must_use]
#[inline]
pub fn normalize_module_path(mp: &str) -> String {
    // Discriminator: aggregator mode is signalled by the bridge-mount
    // wrapper `__rudzio_test_<id>` appearing somewhere in the path.
    // Without it we are in per-crate mode (single cargo `[[test]]`
    // binary, no bridge wrapper) and must preserve v1 strip semantics
    // so display names stay bare.
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let is_aggregator = mp.split("::").any(|seg| seg.starts_with("__rudzio_test_"));
    // In aggregator mode the head segment is the bridge crate name
    // (= sanitised member ident). `compute_test_binary_id` produces
    // `<member>__<stem>`, so the binary id always starts with that
    // ident plus `__`. Capture the prefix once so we can dedupe the
    // member name out of every unwrapped binary id in this pass.
    let member_prefix = if is_aggregator {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("test setup failed: {message}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        mp.split("::")
            .next()
            .filter(|head| !head.is_empty())
            // TODO(lint/no-to-string): owned-string conversion via `"test exceeded its timeout".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{head}__")`; use a memory-mapped, reused-buffer, or borrowed alternative
            .map(|head| format!("{head}__"))
    } else {
        // TODO(lint/no-to-string): owned-string conversion via `"hung; abort signal sent".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        None
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-to-string): owned-string conversion via `"test was cancelled before completion".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let mut out: Vec<&str> = Vec::new();
    let mut just_dropped_crate = false;
    for (i, seg) in mp.split("::").enumerate() {
        if !is_aggregator && i == 0 {
            just_dropped_crate = true;
            continue;
        }
        if !is_aggregator && just_dropped_crate && seg == "tests" {
            just_dropped_crate = false;
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("\x1b[{code}m{text}\x1b[0m")`; use a memory-mapped, reused-buffer, or borrowed alternative
            continue;
        }
        // TODO(lint/no-to-string): owned-string conversion via `text.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        just_dropped_crate = false;
        if !is_aggregator && seg == "main" {
            continue;
        }
        if let Some(test_id) = seg.strip_prefix("__rudzio_test_") {
            // If the member prefix doesn't match, keep the raw binary id.
            // Not a failure: a binary id without the member prefix is shown raw.
            let kept = strip_member_prefix(test_id, member_prefix.as_deref());
            if !kept.is_empty() {
                out.push(kept);
            }
            continue;
        }
        if seg.starts_with("__rudzio") {
            // TODO(lint/no-to-string): owned-string conversion via `test_name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            continue;
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{normalized}::{test_name}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        out.push(seg);
    }
    out.join("::")
}

/// Build the multi-line Pretty-mode block for a finished test
/// (status line + optional bench stats + histogram or inlined failure
/// message). The trailing newline is added by the caller.
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn pretty_outcome_block(
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    token: &'static TestToken,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    runtime_name: &'static str,
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    outcome: &TestOutcome,
    colored: bool,
) -> anyhow::Result<String> {
    let label = StatusLabel::from_outcome(outcome);
    let (tag_rendered, tag_visible) = status_tag(label, colored);
    let display = qualified_test_name(token.module_path, token.name);
    let trailing = trailing_info(outcome, runtime_name);
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = tag_visible)`; use a memory-mapped, reused-buffer, or borrowed alternative
    let lhs_naked = format!("{:width$} {display}", "", width = tag_visible);
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let lhs_rendered = format!("{tag_rendered} {display}");
    let header = render_status_line(&lhs_naked, &lhs_rendered, &trailing, PLAIN_LINE_WIDTH)?;
    let mut buf = header;
    if let TestOutcome::Benched {
        report,
        elapsed: _elapsed,
    } = outcome
    {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(capacity)`; use a memory-mapped, reused-buffer, or borrowed alternative
        // Bench status line + detailed stats + histogram, emitted as
        // a single atomic write so concurrent runtime threads can't
        // interleave each other's blocks.
        buf.push('\n');
        buf.push_str(report.detailed_summary()?.trim_end_matches('\n'));
        if report.failures.is_empty() && report.panics == 0 {
            let histogram = report.ascii_histogram(10, 30)?;
            if !histogram.is_empty() {
                buf.push('\n');
                buf.push_str("  histogram:\n");
                buf.push_str(histogram.trim_end_matches('\n'));
            }
        }
    } else if let Some(msg) = outcome_inline_message(outcome) {
        // Single atomic write: header + inlined failure message,
        // rendered in the tag's color for failing outcomes so the
        // reason is visible alongside the status line.
        for line in msg.lines() {
            buf.push('\n');
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {line}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            let body = format!("  {line}");
            let painted = if matches!(
                label,
                StatusLabel::Fail
                    | StatusLabel::Panic
                    | StatusLabel::Setup
                    | StatusLabel::Timeout
                    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
                    | StatusLabel::Cancel
            ) {
                red(&body, colored)
            } else {
                body
            };
            buf.push_str(&painted);
        }
    } else {
        // Passed / Ignored / etc.; the status line is the whole payload.
    }
    Ok(buf)
}

/// One-shot diagnostic message for a finished test — rendered
/// indented right under its status line so the reason for failure
/// (test body error, setup error, panic payload, timeout note)
/// is visible without scrolling to the end-of-run failures section.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("---- {} ----\n", failure.name)`; use a memory-mapped, reused-buffer, or borrowed alternative
fn outcome_inline_message(outcome: &TestOutcome) -> Option<String> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{}\n\n", failure.message)`; use a memory-mapped, reused-buffer, or borrowed alternative
    if let TestOutcome::Failed {
        message,
        elapsed: _elapsed,
    } = outcome
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {}\n", failure.name)`; use a memory-mapped, reused-buffer, or borrowed alternative
    {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return Some(message.clone());
    }
    if let TestOutcome::SetupFailed {
        message,
        elapsed: _elapsed,
    } = outcome
    {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("test setup failed: {message}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Some(format!("test setup failed: {message}"));
    }
    if matches!(outcome, TestOutcome::TimedOut) {
        // TODO(lint/no-to-string): owned-string conversion via `"test exceeded its timeout".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return Some("test exceeded its timeout".to_owned());
    }
    if let TestOutcome::Hung { elapsed: _elapsed } = outcome {
        // TODO(lint/no-to-string): owned-string conversion via `"hung; abort signal sent".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return Some("hung; abort signal sent".to_owned());
    }
    if matches!(outcome, TestOutcome::Cancelled) {
        // TODO(lint/no-to-string): owned-string conversion via `"test was cancelled before completion".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return Some("test was cancelled before completion".to_owned());
    }
    None
}

/// Wrap `text` with the given ANSI SGR `code` when `colored` is true,
/// otherwise return `text` unchanged.
fn paint(text: &str, code: &str, colored: bool) -> String {
    if colored {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("\x1b[{code}m{text}\x1b[0m")`; use a memory-mapped, reused-buffer, or borrowed alternative
        format!("\x1b[{code}m{text}\x1b[0m")
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    } else {
        // TODO(lint/no-to-string): owned-string conversion via `text.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        text.to_owned()
    }
}

/// Format a token's display name as the runner shows it everywhere:
/// the normalized module path joined to the test name with `::`.
/// When normalization strips the path to nothing, returns just the
/// test name (no leading separator).
#[doc(hidden)]
#[must_use]
#[inline]
pub fn qualified_test_name(module_path: &str, test_name: &str) -> String {
    let normalized = normalize_module_path(module_path);
    if normalized.is_empty() {
        // TODO(lint/no-to-string): owned-string conversion via `test_name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `HashMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        test_name.to_owned()
    } else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{normalized}::{test_name}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        format!("{normalized}::{test_name}")
    }
}
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`

/// Wrap `text` with the red ANSI SGR code when `colored` is true.
fn red(text: &str, colored: bool) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    paint(text, "31", colored)
}

/// Right-align `trailing` to the terminal width, with at least
/// [`MIN_TRAILING_PAD`] spaces between `lhs` and `trailing`. `lhs`
/// already includes the status tag + space + display name; its
/// visible width is passed separately so ANSI escapes don't skew the
/// column math.
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
fn render_status_line(
    lhs_naked: &str,
    lhs_rendered: &str,
    trailing: &str,
    term_cols: usize,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
) -> Result<String, TypedError> {
    let lhs_visible = lhs_naked.chars().count();
    let trailing_visible = trailing.chars().count();
    let pad = match fit(term_cols, &[lhs_visible, trailing_visible]) {
        Fit::Budget(value) => value.max(MIN_TRAILING_PAD),
        // Line wider than the terminal: render with the minimum pad.
        Fit::Overflow => MIN_TRAILING_PAD,
    };
    let capacity = lhs_rendered
        .len()
        .checked_add(pad)
        .and_then(|value| value.checked_add(trailing.len()))
        .ok_or(TypedError::StatusLineCapacityOverflow)?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(capacity)`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = String::with_capacity(capacity);
    out.push_str(lhs_rendered);
    for _ in 0..pad {
        out.push(' ');
    }
    out.push_str(trailing);
    Ok(out)
}

/// Collect all registered [`TestToken`]s and dispatch them.
///
/// Groups them by `runtime_group_key`, runs each group in its own OS
/// thread via its [`RuntimeGroupOwner`](crate::suite::RuntimeGroupOwner),
/// and renders per-test output according to [`Config::output_mode`]:
///
/// - [`OutputMode::Live`]: the bottom-of-terminal live region + append
///   history (see `crate::output::render`).
/// - [`OutputMode::Plain`]: classic cargo-test-style lines; the
///   runner prints them directly from its reporter.
///
/// `cargo` comes from the caller (the `#[rudzio::main]` macro expands
/// `cargo_meta!()` at the user's crate site so the `env!(...)` values
/// belong to that crate, not rudzio).
#[inline]
/// Plain-mode end-of-run summary: failures section followed by the
/// `test result: …` line. Live mode emits its own summary from the
/// drawer instead.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn print_plain_summary(
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "\nrun timeout ({dur_text}) exceeded, cancelling run...\n"
    plain: &PlainState,
    grand_total: TestSummary,
    total_count: usize,
    filtered_out: usize,
    elapsed: Duration,
    colored_plain: bool,
) -> anyhow::Result<()> {
    if plain.fmt == Format::Terse && total_count > 0 {
        write_stdout("\n");
    }
    let guard = match plain.failures.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if !guard.is_empty() {
        write_stdout("\nfailures:\n\n");
        // TODO(lint/no-to-string): owned-string conversion via `"rudzio-cancel-grace-watchdog".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        for failure in guard.iter() {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("---- {} ----\n", failure.name)`; use a memory-mapped, reused-buffer, or borrowed alternative
            write_stdout(&format!("---- {} ----\n", failure.name));
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{}\n\n", failure.message)`; use a memory-mapped, reused-buffer, or borrowed alternative
            write_stdout(&format!("{}\n\n", failure.message));
        }
        write_stdout("failures:\n");
        for failure in guard.iter() {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {}\n", failure.name)`; use a memory-mapped, reused-buffer, or borrowed alternative
            write_stdout(&format!("    {}\n", failure.name));
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "\nrudzio: {grace_text} grace period exceeded after cancellation, \
        write_stdout("\n");
    }
    drop(guard);

    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    let result_label = if grand_total.is_success() {
        bold(&green("ok", colored_plain), colored_plain)
    } else {
        bold(&red("FAILED", colored_plain), colored_plain)
    };
    let elapsed_text = fmt_duration(elapsed)?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "test result: {}. {} passed; {} failed; {} panicked; {} timed out; \
    write_stdout(&format!(
        "test result: {}. {} passed; {} failed; {} panicked; {} timed out; \
         {} cancelled; {} ignored; {} teardown failed; {} measured; {} total; \
         {} filtered out; finished in {elapsed_text}\n",
        result_label,
        grand_total.passed,
        grand_total.failed,
        grand_total.panicked,
        grand_total.timed_out,
        grand_total.cancelled,
        grand_total.ignored,
        grand_total.teardown_failures,
        grand_total.measured,
        // TODO(lint/shared-error-types): error type `u64` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
        grand_total.total,
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        filtered_out,
    ));
    Ok(())
}

/// Group `tokens` by `(runtime_group_key)` and dispatch one OS thread
/// per group via `thread::scope`, joining them all at scope exit. Each
/// thread borrows `&config`/`&reporter` directly instead of cloning an
/// `Arc` — the rule against `'static` substitution where stack
/// borrows suffice.
// TODO(lint/shared-error-types): error type `u64` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn dispatch_test_groups(
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    tokens: &[&'static TestToken],
    config: &Config,
    root_token: &CancellationToken,
    reporter: &ModeReporter,
) -> anyhow::Result<TestSummary> {
    // Defense-in-depth: confirm macro-generated owner and token agree on
    // the (Runtime, Suite) identity before any cross-type pointer cast
    // can happen inside `RuntimeGroupOwner::run_group`. With the
    // TypeId-based `RuntimeGroupKey::of::<R, S<'static, R>>()` emission
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    // this is a tautology under correct macro expansion — but a
    // historical macro bug (string-based hashing where two different
    // concrete `Suite` types under the same identifier produced
    // colliding keys) led to a wild SEGV in downstream test binaries.
    // Short-circuiting here with a precise stderr diagnostic and a
    // sentinel `panicked` summary (so the non-zero exit code surfaces
    // through the runner's normal "tests failed" path) is strictly
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    // better than SEGVing in a runtime allocator's memcpy.
    validate_dispatch_table(tokens).map_err(|msg| anyhow::anyhow!("{msg}"))?;
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `TEST_TOKENS.iter().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `HashMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut groups: HashMap<RuntimeGroupKey, Vec<&'static TestToken>> = HashMap::new();
    for token in tokens {
        groups
            .entry(token.runtime_group_key)
            .or_default()
            .push(token);
    }
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    thread::scope(|scope| {
        // Spawn every group's thread first; a lazy iterator + fold
        // would serialize spawn-join-spawn-join.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut handles = Vec::new();
        for mut group_tokens in groups.into_values() {
            group_tokens.sort_by_key(|token| (token.file, token.line));
            if config.shuffle {
                // Shuffle within each `(runtime, suite)` group only —
                // cross-group order is irrelevant because every group
                // runs on its own thread and its own runtime, so
                // reordering across groups wouldn't change interleaving
                // in any user-visible way.
                permute_with_seed(&mut group_tokens, resolved_shuffle_seed(config)?)?;
            }
            let Some(first) = group_tokens.first() else {
                // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
                continue;
            };
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            let owner: &'static dyn RuntimeGroupOwner = first.runtime_group_owner;
            let req_root = root_token.child_token();
            handles.push(scope.spawn(move || {
                let req = SuiteRunRequest {
                    tokens: &group_tokens,
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    config,
                    root_token: req_root,
                };
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                owner.run_group(req, reporter)
            }));
        }
        let mut total = TestSummary::zero();
        for handle in handles {
            match handle.join() {
                Ok(Ok(suite_summary)) => {
                    total = total.merge(TestSummary::from(suite_summary))?;
                }
                Ok(Err(error)) => {
                    return Err(anyhow::anyhow!("run group failed: {error}"));
                }
                Err(payload) => {
                    let msg = payload
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                        .ok_or_else(|| {
                            anyhow::anyhow!("runtime thread panicked with a non-string payload")
                        })?;
                    return Err(anyhow::anyhow!("runtime thread panicked: {msg}"));
                }
            }
        }
        Ok(total)
    })
}

/// Run-timeout watchdog: cancels `token` once `dur` elapses unless
/// the token has already been cancelled (SIGINT/SIGTERM, etc.).
fn spawn_run_timeout_watchdog(token: CancellationToken, dur: Duration) {
    let _watchdog = thread::spawn(move || {
        thread::sleep(dur);
        if !token.is_cancelled() {
            let dur_text = format_elapsed(dur);
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "\nrun timeout ({dur_text}) exceeded, cancelling run...\n"
            write_stderr(&format!(
                "\nrun timeout ({dur_text}) exceeded, cancelling run...\n"
            ));
            token.cancel();
        }
    });
}

/// Layer-1 process-exit watchdog. Listens for `token` cancellation
/// (SIGINT / SIGTERM / --run-timeout / explicit user cancel) and,
/// after `grace`, force-exits the process with code 2. The universal
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
/// safety net for sync-blocked tasks that ignore every cooperative
/// cancellation signal — no amount of token-listening or `abort()`
/// will free the worker, but `_exit` lets the OS reap every thread.
fn spawn_grace_force_exit_watchdog(token: CancellationToken, grace: Duration) {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("rudzio: {error:#}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let _watchdog = thread::Builder::new()
        // TODO(lint/no-to-string): owned-string conversion via `"rudzio-cancel-grace-watchdog".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .name("rudzio-cancel-grace-watchdog".to_owned())
        .spawn(move || {
            // Sync poll-loop until the token is cancelled. Avoids an
            // executor dep — the watchdog runs no rudzio test code
            // itself, just times out and force-exits. 50ms tick is
            // TODO(lint/shared-error-types): error type `ExitCode` is returned by 6 functions; give each function its own error type and wrap shared causes as variants
            // fine: this is fault-tolerance plumbing, not a hot path.
            while !token.is_cancelled() {
                thread::sleep(Duration::from_millis(50));
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            }
            thread::sleep(grace);
            let grace_text = format_elapsed(grace);
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "\nrudzio: {grace_text} grace period exceeded after cancellation, \
            // TODO(lint/shared-error-types): error type `ExitCode` is returned by 6 functions; give each function its own error type and wrap shared causes as variants
            write_stderr(&format!(
                "\nrudzio: {grace_text} grace period exceeded after cancellation, \
                 force-exiting (some phase ignored cooperative cancel)\n"
            ));
            // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
            #[expect(
                unsafe_code,
                reason = "watchdog runs on a spawned thread; \
                main may be sync-blocked, so cooperative ExitCode return cannot \
                reach the process exit. _exit avoids the clippy::exit lint while \
                preserving the deliberate force-exit semantics."
            )]
            // SAFETY: libc::_exit immediately terminates the process
            // without running destructors. It has no preconditions and
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{}: test\n",
            // never returns; force-exit semantics are intentional.
            unsafe {
                libc::_exit(2);
            }
        });
}

/// Resolve the shuffle seed for a `Config`: the user's explicit
/// `--shuffle-seed=N` if present, otherwise a clock-derived value via
/// [`derive_shuffle_seed`]. Both branches return the same `u64` so the
/// caller can pass it to `permute_with_seed` and print it for repro.
// TODO(lint/shared-error-types): error type `u64` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "running {} {}\n",
fn resolved_shuffle_seed(config: &Config) -> anyhow::Result<u64> {
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    config.shuffle_seed.map_or_else(derive_shuffle_seed, Ok)
}

/// Build a fresh shuffle seed from the wall clock. Used when the user
/// passed `--shuffle` without `--shuffle-seed`. Falls back to `0` if the
/// clock is somehow before `UNIX_EPOCH` — that branch only happens with
/// a deeply broken system clock and a 0 seed is still a valid (if
/// boring) permutation. Computed as `secs * 1e9 + subsec_nanos` with
/// checked arithmetic so the year-2554 u64 overflow surfaces as an
/// error instead of silently wrapping the seed.
// TODO(lint/shared-error-types): error type `u64` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn derive_shuffle_seed() -> anyhow::Result<u64> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("shuffle seed: {seed}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(dur) => {
            let seed = dur
                .as_secs()
                .checked_mul(1_000_000_000)
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                .ok_or_else(|| anyhow::anyhow!("shuffle seed: seconds overflow"))?
                .checked_add(u64::from(dur.subsec_nanos()))
                .ok_or_else(|| anyhow::anyhow!("shuffle seed: nanos overflow"))?;
            Ok(seed)
        }
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        Err(_) => Ok(0),
    }
}

#[inline]
/// Collect every registered test token and return the subset passing the
/// CLI filters, plus the count that was filtered out.
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
fn collect_filtered_tokens(
    config: &Config,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
) -> Result<(Vec<&'static TestToken>, usize), TypedError> {
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `TEST_TOKENS.iter().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let all_tokens: Vec<&'static TestToken> = TEST_TOKENS.iter().collect();
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `all_tokens .iter()
    let filtered_tokens: Vec<&'static TestToken> = all_tokens
        .iter()
        .copied()
        .filter(|token| {
            let qualified = qualified_test_name(token.module_path, token.name);
            token_passes_filters(
                &qualified,
                token.ignored,
                config.filter.as_deref(),
                &config.skip_filters,
                config.run_ignored,
                config.exact_match,
            )
        })
        .collect();
    let filtered_out = filtered_out_count(all_tokens.len(), filtered_tokens.len())?;
    Ok((filtered_tokens, filtered_out))
}

/// Checked `total - kept` for the filtered-out token count. Isolated so the
/// (in-practice unreachable) underflow path is unit-testable with boundary
/// inputs.
#[doc(hidden)]
#[inline]
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
pub fn filtered_out_count(total: usize, kept: usize) -> Result<usize, TypedError> {
    total.checked_sub(kept).ok_or(TypedError::Offset)
}

/// Spawn the run-timeout and grace-force-exit watchdog threads for the
/// configured durations, both keyed off `root_token`.
fn spawn_watchdogs(config: &Config, root_token: &CancellationToken) {
    if let Some(dur) = config.run_timeout {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rudzio: {bg_panics} background-thread panic(s) detected outside any test boundary; \
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        spawn_run_timeout_watchdog(root_token.clone(), dur);
    }
    if let Some(grace) = config.cancel_grace_period {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        spawn_grace_force_exit_watchdog(root_token.clone(), grace);
    }
}

/// Parse the runner config and handle the early-exit paths (`--help`,
/// config-parse errors) before output capture is installed. Returns the
/// resolved config, or an exit code to return immediately.
fn parse_config(cargo: CargoMeta) -> anyhow::Result<Option<Config>> {
    // Default `RUST_BACKTRACE=full` (and `RUST_LIB_BACKTRACE`) **only
    // when the user hasn't set them**. Backtraces are essential for
    // diagnosing panics in async test bodies — the libtest harness
    // defaults to "short" but our drawer + capture pipeline often
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
    // rewrites the panic line such that the short-backtrace heuristic
    // (look-for-test-fn-name) misses, leaving the user with two lines
    // of "note: run with `RUST_BACKTRACE=...`". Set both vars so the
    // value applies to direct panics and to library code (e.g. tokio's
    // worker-thread panics) alike. Skip the override entirely when the
    // user has expressed any preference, including `RUST_BACKTRACE=0`.
    enable_full_backtrace_default();

    let config = Config::parse(cargo)?;
    set_runner_args_env(&config);

    // Surface anything the rudzio parser didn't recognise. The args are
    // still preserved in `Config::unparsed` for downstream consumers
    // (custom runtimes, test helpers), so this is a notice rather than
    // an error — but emitting it prevents typos like
    // `--treads-parallel-hardlimit=none` from silently no-opping. Goes
    // to stderr before the help check so `--help --foo` still flags the
    // typo, and before the output-capture pipe is installed so it
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("[{word}]")`; use a memory-mapped, reused-buffer, or borrowed alternative
    // reaches the user's terminal directly.
    warn_on_unparsed_args(&config.unparsed);

    // --help / -h: print USAGE to real stdout and exit before the
    // output-capture pipe is installed, so the help text reaches the
    // user's terminal directly.
    if matches!(config.print_only, PrintOnly::Help) {
        write_stdout(USAGE);
        return Ok(None);
    }

    Ok(Some(config))
}

/// Run the test binary. This is the single place a runner error is
/// reported: it is written to stderr and the process exits with code 2.
#[inline]
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
pub fn run(cargo: CargoMeta) -> ExitCode {
    match run_inner(cargo) {
        Ok(code) => code,
        Err(error) => {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("rudzio: {error:#}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            write_stderr(&format!("rudzio: {error:#}\n"));
            ExitCode::from(2)
        }
    }
}

/// Fallible body of [`run`]: every error propagates to `run`, which is the
/// only place errors are printed.
// TODO(lint/shared-error-types): error type `ExitCode` is returned by 6 functions; give each function its own error type and wrap shared causes as variants
fn run_inner(cargo: CargoMeta) -> anyhow::Result<ExitCode> {
    // `parse_config` returns `None` once `--help` has been printed;
    // there is nothing left to run in that case.
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    parse_config(cargo)?.map_or_else(|| Ok(ExitCode::SUCCESS), run_with_config)
}

/// Run all selected tests under the resolved `config`.
// TODO(lint/shared-error-types): error type `ExitCode` is returned by 6 functions; give each function its own error type and wrap shared causes as variants
fn run_with_config(mut config: Config) -> anyhow::Result<ExitCode> {
    let colored_plain = matches!(config.output_mode, OutputMode::Plain) && use_color(config.color);

    // Output capture + render. In Plain mode returns a no-op guard
    // and the reporter below prints directly. In Live mode returns
    // the real drawer-driving guard.
    let capture_guard = output::init(&config)
        .map_err(|err| anyhow::anyhow!("failed to initialise output capture: {err}"))?;

    let (filtered_tokens, filtered_out) = collect_filtered_tokens(&config)?;

    if matches!(config.print_only, PrintOnly::List) {
        drop(capture_guard);
        for token in &filtered_tokens {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{}: test\n",
            write_stdout(&format!(
                "{}: test\n",
                qualified_test_name(token.module_path, token.name)
            ));
        }
        return Ok(ExitCode::SUCCESS);
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{runtime_name}, {}, {}",

    let total_count = filtered_tokens.len();
    // Only print the "running N tests" header in Plain mode — the
    // Live drawer has its own banner inside the live region.
    if matches!(config.output_mode, OutputMode::Plain) {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "running {} {}\n",
        write_stdout(&format!(
            "running {} {}\n",
            total_count,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{inner}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
            if total_count == 1 { "test" } else { "tests" }
        ));
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}>")`; use a memory-mapped, reused-buffer, or borrowed alternative

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}, {}>", format_elapsed(elapsed))`; use a memory-mapped, reused-buffer, or borrowed alternative
    // Resolve the shuffle seed once up front (so the printed seed and
    // the per-group permutations all agree) and announce it on stdout
    // in libtest-compatible form: a re-run with `--shuffle-seed=<N>`
    // reproduces the same order.
    if config.shuffle {
        let seed = resolved_shuffle_seed(&config)?;
        config.shuffle_seed = Some(seed);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("shuffle seed: {seed}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
        write_stdout(&format!("shuffle seed: {seed}\n"));
    }

    // Root cancellation token: cancelled on run-timeout, SIGINT, or SIGTERM.
    let root_token = CancellationToken::new();
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    install_signal_handler(root_token.clone())?;

    spawn_watchdogs(&config, &root_token);

    let reporter = ModeReporter::new(&config)?;
    let start = Instant::now();

    let total = dispatch_test_groups(&filtered_tokens, &config, &root_token, &reporter)
        .map_err(|error| anyhow::anyhow!("dispatch failed: {error:#}"))?;

    // Per-test teardown failures aren't visible to the per-thread
    // SuiteSummary (the per-test fn doesn't have it in scope), so fold
    // the reporter's atomic counter in here.
    let grand_total = total
        .merge(TestSummary {
            teardown_failures: reporter.test_teardown_failures.load(Ordering::Relaxed),
            ensure_time_exceeded: reporter.ensure_time_exceeded.load(Ordering::Relaxed),
            measured: reporter.measured.load(Ordering::Relaxed),
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            ..TestSummary::zero()
        })
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        .map_err(|error| anyhow::anyhow!("summary merge failed: {error:#}"))?;
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead

    let elapsed = start.elapsed();

    // Plain-mode summary rendering. Live mode lets the drawer handle
    // it during its shutdown path.
    if let Some(plain) = &reporter.plain {
        // TODO(lint/no-to-string): owned-string conversion via `".".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        print_plain_summary(
            // TODO(lint/no-to-string): owned-string conversion via `"b".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            plain,
            grand_total,
            total_count,
            filtered_out,
            elapsed,
            colored_plain,
        )
        .map_err(|error| anyhow::anyhow!("summary render failed: {error:#}"))?;
    }

    // Flush the libtest-format logfile (no-op when --logfile was not
    // passed) before the process winds down, so a buffered tail isn't
    // lost on early exit.
    reporter.logfile.flush();

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{block}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
    // Drop the guard — in Live mode this signals and joins the drawer
    // (which prints its own summary + restores FDs). In Plain mode
    // the guard is a no-op.
    drop(capture_guard);

    // Background-thread panic safety net: if the panic hook caught a
    // panic that no test outcome accounts for (e.g. user setup spawned
    // a thread that panicked, then the future returned Ok), surface
    // it. Otherwise a hung crypto-provider init or similar would
    // produce a "test result: ok" that silently lies. Done after the
    // capture guard drop so the warning lands on the real terminal,
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // never inside the live region.
    let bg_panics = output::panic_hook::unattributed_panic_count();
    if bg_panics > 0 && grand_total.is_success() {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rudzio: {bg_panics} background-thread panic(s) detected outside any test boundary; \
        write_stderr(&format!(
            "rudzio: {bg_panics} background-thread panic(s) detected outside any test boundary; \
             marking run as FAILED. Re-run with RUST_BACKTRACE=full for the panic location.\n"
        ));
        return Ok(ExitCode::from(1));
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("test setup failed: {message}")`; use a memory-mapped, reused-buffer, or borrowed alternative

    Ok(if grand_total.is_success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Format the `<runtime>` info block for events that don't carry an
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "benchmark {} reported {} failed iterations and {} panics:\n{}",
/// elapsed or outcome (ignored / cancelled-before-dispatch).
fn runtime_only_info(runtime_name: &str) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
    format!("<{runtime_name}>")
}

/// Build the padded, coloured status tag for an outcome.
/// Returns `(rendered_with_color, visible_width)`.
fn status_tag(outcome_label: StatusLabel, colored: bool) -> (String, usize) {
    let (word, code) = match outcome_label {
        StatusLabel::Ok => ("OK", "32"),
        StatusLabel::Fail => ("FAIL", "31"),
        StatusLabel::Panic => ("PANIC", "31"),
        StatusLabel::Timeout => ("TIMEOUT", "33"),
        StatusLabel::Ignore => ("IGNORE", "2"),
        StatusLabel::Cancel => ("CANCEL", "33"),
        StatusLabel::Bench => ("BENCH", "32"),
        StatusLabel::BenchErr => ("BENCH", "31"),
        StatusLabel::Setup => ("SETUP", "31"),
        StatusLabel::Hang => ("HANG", "31"),
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("[{word}]")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let naked = format!("[{word}]");
    let visible = naked.chars().count();
    let painted = paint(&naked, code, colored);
    // Pad with trailing spaces so the status column has uniform width.
    let mut out = painted;
    for _ in visible..STATUS_TAG_WIDTH {
        out.push(' ');
    }
    (out, STATUS_TAG_WIDTH)
}

/// Decide whether a single test should run, given the user-supplied
/// filter, `--skip` substrings, and `--ignored` / `--include-ignored`
/// mode.
///
/// `qualified_name` is the same string the runner displays in its
/// output (see [`qualified_test_name`]). When `exact_match` is `false`
/// (the default), the filter and every skip entry are matched as
/// substrings of the qualified name — anything a user can copy out of
/// the runner's output is a valid filter. When `exact_match` is `true`
/// (the libtest `--exact` flag), they must match the qualified name in
/// full.
#[inline]
#[must_use]
pub fn token_passes_filters(
    qualified_name: &str,
    ignored: bool,
    filter: Option<&str>,
    skip_filters: &[String],
    run_ignored: RunIgnoredMode,
    exact_match: bool,
) -> bool {
    if let Some(needle) = filter
        && !name_matches(qualified_name, needle, exact_match)
    {
        return false;
    }
    for skip in skip_filters {
        if name_matches(qualified_name, skip.as_str(), exact_match) {
            return false;
        }
    }
    match run_ignored {
        RunIgnoredMode::Normal | RunIgnoredMode::Include => true,
        RunIgnoredMode::Only => ignored,
    }
}

/// Test-name predicate shared by the positional filter and every
/// `--skip` entry: substring match by default, exact-equality match
/// under the libtest `--exact` flag.
#[inline]
fn name_matches(qualified_name: &str, needle: &str, exact_match: bool) -> bool {
    if exact_match {
        qualified_name == needle
    } else {
        qualified_name.contains(needle)
    }
}

/// Format the trailing `<...>` info block for an outcome. Runtime
/// name comes first, then elapsed, then bench-specific details.
fn trailing_info(outcome: &TestOutcome, runtime_name: &str) -> String {
    if let TestOutcome::Benched { elapsed, report } = outcome {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{runtime_name}, {}, {}",
        let mut inner = format!(
            "{runtime_name}, {}, {}",
            format_elapsed(*elapsed),
            report.strategy,
        );
        if let Some(p50) = report.median() {
            let p50_text = format_elapsed(p50);
            let _write_ret: Result<(), fmt::Error> = write!(inner, ", p50 {p50_text}");
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{inner}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
        return format!("<{inner}>");
    }
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    outcome.elapsed().map_or_else(
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
        || format!("<{runtime_name}>"),
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}, {}>", format_elapsed(elapsed))`; use a memory-mapped, reused-buffer, or borrowed alternative
        |elapsed| format!("<{runtime_name}, {}>", format_elapsed(elapsed)),
    )
}

/// Decide whether ANSI colour escapes should be emitted in plain
/// mode, honouring `--color`, `NO_COLOR`, and the stdout-TTY check.
fn use_color(mode: ColorMode) -> bool {
    match mode {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => env::var_os("NO_COLOR").is_none() && io::stdout().is_terminal(),
    }
}

/// Wrap `text` with the yellow ANSI SGR code when `colored` is true.
fn yellow(text: &str, colored: bool) -> String {
    paint(text, "33", colored)
}

/// Strip `member_prefix` from the front of `test_id`. When there is no
/// prefix, or `test_id` does not start with it, the id is returned
/// unchanged: a binary id without the member prefix is shown raw.
fn strip_member_prefix<'id>(test_id: &'id str, member_prefix: Option<&str>) -> &'id str {
    if let Some(prefix) = member_prefix
        && let Some(cleaned) = test_id.strip_prefix(prefix)
    {
        return cleaned;
    }
    test_id
}

/// Plain-mode rendering and failure recording for one test outcome.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn report_plain_outcome(
    plain: &PlainState,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    token: &'static TestToken,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    runtime_name: &'static str,
    outcome: &TestOutcome,
) -> anyhow::Result<()> {
    match plain.fmt {
        Format::Terse => {
            let glyph = match StatusLabel::from_outcome(outcome) {
                // TODO(lint/no-to-string): owned-string conversion via `".".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                StatusLabel::Ok => ".".to_owned(),
                // TODO(lint/no-to-string): owned-string conversion via `"b".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                StatusLabel::Bench => "b".to_owned(),
                StatusLabel::BenchErr => red("B", plain.colored),
                StatusLabel::Cancel => yellow("c", plain.colored),
                StatusLabel::Ignore => yellow("i", plain.colored),
                StatusLabel::Fail
                | StatusLabel::Panic
                | StatusLabel::Setup
                | StatusLabel::Timeout
                | StatusLabel::Hang => red("F", plain.colored),
            };
            write_stdout(&glyph);
            let _flush = io::stdout().flush();
        }
        Format::Pretty => {
            let block = pretty_outcome_block(token, runtime_name, outcome, plain.colored)?;
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{block}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            write_stdout(&format!("{block}\n"));
        }
    }

    if let TestOutcome::Failed {
        message,
        elapsed: _elapsed,
    } = outcome
    {
        plain.record_failure(FailureInfo {
            name: token.name,
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            message: message.clone(),
        });
    }
    if let TestOutcome::SetupFailed {
        message,
        elapsed: _elapsed,
    } = outcome
    {
        plain.record_failure(FailureInfo {
            name: token.name,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("test setup failed: {message}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            message: format!("test setup failed: {message}"),
        });
    }
    if let TestOutcome::Benched {
        report,
        elapsed: _elapsed,
    } = outcome
        && !report.is_success()
    {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "benchmark {} reported {} failed iterations and {} panics:\n{}",
        let message = format!(
            "benchmark {} reported {} failed iterations and {} panics:\n{}",
            report.strategy,
            report.failures.len(),
            report.panics,
            report.failures.join("\n"),
        );
        plain.record_failure(FailureInfo {
            name: token.name,
            message,
        });
    }
    Ok(())
}
