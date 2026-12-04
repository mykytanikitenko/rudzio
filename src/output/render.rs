//! The drawer thread — single owner of all terminal output.
//!
//! The drawer consumes [`LifecycleEvent`]s from runtime threads and
//! [`PipeChunk`]s from the pipe reader threads, plus a redraw timer
//! and a shutdown signal. It maintains in-flight [`TestState`],
//! attributes captured bytes to tests via the `thread_to_test` table
//! populated from lifecycle events, and renders either:
//!
//! - **Live mode** ([`OutputMode::Live`]): a two-row-per-thread
//!   status region pinned to the bottom of the terminal. Completed
//!   tests' full blocks emit into the append-only history region
//!   above on every `TestCompleted`.
//! - **Plain mode** ([`OutputMode::Plain`]): linear append-only
//!   output — `started` line on `TestStarted`, `[name] line` for
//!   every captured line, final status line on `TestCompleted`.

use std::collections::HashMap;
use std::fmt::Write as _;
// TODO(lint/no-std-fs): forbidden `use std::fs::File;`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs::File;`; use `compio::fs` instead
// TODO(lint/no-std-io): forbidden `use std::io::{Result as IoResult, Write as _};`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::fs::File;
// TODO(lint/no-std-io): forbidden `use std::io::{Result as IoResult, Write as _};`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io::{Result as IoResult, Write as _};
use std::mem;
use std::str;
use std::thread::{self, JoinHandle, ThreadId};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use crossbeam_channel::{Receiver, Sender, select};

use super::color::Policy as ColorPolicy;
use super::events::{LifecycleEvent, PipeChunk, StdStream, TestId, TestState, TestStateKind};
use crate::bench::{HISTOGRAM_BUCKETS, ProgressSnapshot};
use crate::common::time::fmt_duration;
use crate::config::{Format, OutputMode};
use crate::errors::TypedError;
use crate::runner::{normalize_module_path, qualified_test_name};
use crate::suite::{TeardownResult, TestOutcome};

/// Maximum visible width for the cached `last_output_line` hint
/// shown alongside a running test's status row.
const HINT_MAX_WIDTH: usize = 120;
/// Number of viewport rows reserved for everything other than a
/// single test's output stream — the status row itself, the runner's
/// own progress markers, and a safety margin so a final completion
/// line doesn't trigger a scroll while the live region is being
/// cleared.
const LIVE_REGION_RESERVED_ROWS: usize = 4;
/// The minimum gap between the left side and the right-aligned
/// trailing `<...>` block when the line would otherwise be shorter
/// than the terminal.
const MIN_TRAILING_PAD: usize = 2;
/// How often the live region repaints while tests run.
const REDRAW_INTERVAL: Duration = Duration::from_millis(50);
/// Fixed visible width of the runtime-name prefix column on each
/// live-region row, so columns line up across runtimes.
const RUNTIME_PREFIX_WIDTH: usize = 14;
/// Fixed visible width of the status-tag column (including trailing
/// pad so the rest of the line starts at a stable column).
pub const STATUS_TAG_WIDTH: usize = 9;

/// Type alias for the lifecycle channel Sender — used by runner
/// and macro-generated code that publishes events.
pub type LifecycleSender = Sender<LifecycleEvent>;

/// Persistent drawer state. Constructed and handed to
/// [`spawn_drawer`]; the main loop lives in [`Drawer::run`].
#[derive(Debug)]
pub struct Drawer {
    /// Colour-rendering policy for status tags and captured output.
    color: ColorPolicy,
    /// Output format selector (e.g. terse vs full live region).
    format: Format,
    /// Row count of the most recent live-region paint, used to drive
    /// the cursor-up clear before the next paint.
    last_live_rows: usize,
    /// Inbound lifecycle events (test start/finish, suite hooks).
    lifecycle_rx: Receiver<LifecycleEvent>,
    /// Whether output is rendered live (interactive) or in plain
    /// append-only mode.
    output_mode: OutputMode,
    /// Captured stdout/stderr bytes attributed to the active test.
    pipe_rx: Receiver<PipeChunk>,
    /// Signal that the runner has finished; drains and exits.
    shutdown_rx: Receiver<()>,
    /// Test-only override for the terminal size queries. Production
    /// uses `None`, falling through to the ioctl-driven
    /// [`terminal_width`] / [`terminal_height`].
    size_override: Option<(usize, usize)>,
    /// Display order of runtime slots (first-seen `ThreadId`s).
    slot_order: Vec<ThreadId>,
    /// Per-thread runtime slot state keyed by the runtime's worker
    /// thread.
    slots: HashMap<ThreadId, RuntimeSlot>,
    /// Aggregated counters and failure records for the final summary.
    summary: Summary,
    /// Saved-original terminal handle; all writes go here so capture
    /// redirection of stdout/stderr doesn't loop back into ourselves.
    terminal: File,
    /// In-flight test states keyed by test id.
    tests: HashMap<TestId, TestState>,
    /// Map from runtime thread to the test currently running on it,
    /// used to attribute pipe bytes to the right test.
    thread_to_test: HashMap<ThreadId, TestId>,
}

/// Per-runtime-thread slot tracking the test (or suite hook) that
/// owns the live-region row.
#[derive(Debug)]
struct RuntimeSlot {
    /// Test currently running on this slot, if any.
    current: Option<TestId>,
    /// Suite-lifecycle activity occupying this slot. While a suite's
    /// setup or teardown is in flight, no test runs on the slot's
    /// thread, so the live region renders this in place of the
    /// usual running-test row.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    lifecycle: Option<SlotLifecycle>,
    /// Display name of the runtime owning this slot (e.g. `tokio`).
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    runtime_name: &'static str,
}

/// A suite-level operation currently occupying a runtime slot. The
/// drawer paints this in the live region with an elapsed counter
/// just like a running test.
#[derive(Debug, Clone, Copy)]
struct SlotLifecycle {
    /// Whether this slot is mid-setup or mid-teardown.
    kind: LifecyclePhase,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    /// When the phase started, used to render an elapsed counter.
    started_at: Instant,
    /// The suite whose lifecycle hook is running.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    suite: &'static str,
}

/// How a fixed-overhead subtraction against an available width resolves:
/// either a concrete remaining budget, or an explicit overflow (the content
/// is wider than the terminal). Callers render the overflow case deliberately
/// — minimum pad, or clipped to nothing — instead of defaulting a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fit {
    /// Concrete remaining width after all overheads were subtracted.
    Budget(usize),
    /// The overheads exceed the available width.
    Overflow,
}

/// What went wrong in a suite-lifecycle finish event.
#[derive(Debug)]
enum LifecycleFailure {
    /// Hook returned `Err`.
    Error(String),
    /// Phase escalated past `--phase-hang-grace`. The wrapper fired
    /// the abort handle; on tokio the spawned task drops on next
    /// poll, on other runtimes it leaks until process exit.
    Hung(String),
    /// Hook panicked; payload is the panic message.
    Panicked(String),
    /// Hook exceeded its configured timeout but had not yet escalated
    /// to hang.
    TimedOut(String),
}

/// Which suite lifecycle hook is running on a given slot.
#[derive(Debug, Clone, Copy)]
enum LifecyclePhase {
    /// `Suite::setup` is in flight.
    Setup,
    /// `Suite::teardown` is in flight.
    Teardown,
}

/// Status tag rendered as `[OK]`, `[FAIL]`, etc. on a result line.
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
    /// Test or teardown blew its budget AND remained pending past the
    /// Layer-2 grace window. The wrapper has fired its abort handle
    /// and moved on. Painted **red** (failure-class) so it's distinct
    /// from `Timeout`'s yellow (warn-class).
    Hang,
    /// Test marked `#[ignore]` and not run.
    Ignore,
    /// Test passed.
    Ok,
    /// Test panicked.
    Panic,
    /// Test currently in progress.
    Run,
    /// Failed test outcome where the per-test context (`Suite::context`)
    /// returned `Err` before the body could run. Distinct from `Fail`
    /// so the user sees that the test never executed.
    Setup,
    /// Suite-level setup completed successfully — bright variant of
    /// `Ok` reserved for lifecycle lines so they stand apart from the
    /// per-test stream.
    SetupOk,
    /// Test exceeded its configured timeout.
    Timeout,
}

/// Aggregated counters and detailed failure records used to print the
/// final post-run summary block.
#[derive(Debug)]
struct Summary {
    /// Successful benchmark count.
    benched: usize,
    /// Tests cancelled before completion.
    cancelled: usize,
    /// Tests with a standard failure.
    failed: usize,
    /// Detailed records used to print per-failure stdout/stderr blocks.
    failures: Vec<FailureRecord>,
    /// Tests escalated past `--phase-hang-grace`. Counted separately
    /// so the summary line can show `N hung` distinct from `N timed
    /// out` and the renderer can paint a red `[HANG]` tag.
    hung: usize,
    /// Tests skipped via `#[ignore]`.
    ignored: usize,
    /// Tests that panicked.
    panicked: usize,
    /// Tests that passed.
    passed: usize,
    /// When the run started, used for the wall-clock total elapsed.
    started_at: Instant,
    /// Suite or test teardown failures.
    teardown_failures: usize,
    /// Tests that exceeded their timeout.
    timed_out: usize,
}

impl Summary {
    /// All-zero counters, no failures, start time captured now. Replaces
    /// `Default::default()` per P-1 (no `Default` impls in
    /// workspace-internal types).
    fn empty() -> Self {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        Self {
            benched: 0,
            cancelled: 0,
            failed: 0,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            failures: Vec::new(),
            hung: 0,
            ignored: 0,
            panicked: 0,
            passed: 0,
            started_at: Instant::now(),
            teardown_failures: 0,
            timed_out: 0,
        }
    }
}

/// One failure entry surfaced in the post-run failures section.
#[derive(Debug)]
struct FailureRecord {
    /// Captured stderr bytes for the failing item.
    captured_stderr: String,
    /// Captured stdout bytes for the failing item.
    captured_stdout: String,
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    /// Human-readable identifier for the failing test or hook.
    display_name: String,
    /// Failure message body printed under the header.
    message: String,
    /// Short label appended to the section header (e.g. `FAILED`).
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    outcome_label: &'static str,
}

impl Drawer {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("\x1b[{n}A\x1b[J", n = self.last_live_rows)`; use a memory-mapped, reused-buffer, or borrowed alternative
    /// Erase the previously painted live region using a cursor-up + clear
    /// escape sequence so the next paint overwrites it cleanly.
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    fn clear_live_region(&mut self) -> Result<(), TypedError> {
        if self.last_live_rows == 0 {
            return Ok(());
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("\x1b[{n}A\x1b[J", n = self.last_live_rows)`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
        let esc = format!("\x1b[{n}A\x1b[J", n = self.last_live_rows);
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        self.write_terminal(esc.as_bytes())?;
        self.last_live_rows = 0;
        Ok(())
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    }

    /// Drain any pending lifecycle and pipe events at shutdown so the
    /// final summary reflects every test's outcome.
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn drain_remaining(&mut self) -> Result<()> {
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        while let Ok(ev) = self.lifecycle_rx.try_recv() {
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            self.handle_lifecycle(ev)?;
        }
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        while let Ok(chunk) = self.pipe_rx.try_recv() {
            self.handle_pipe(&chunk)?;
        }
        Ok(())
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = STATUS_TAG_WIDTH)`; use a memory-mapped, reused-buffer, or borrowed alternative

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    /// Print the header, failure message, and captured output for a
    /// completed test.
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn emit_completion_block(&mut self, state: &TestState, outcome: &TestOutcome) -> Result<()> {
        if matches!(self.output_mode, OutputMode::Live) {
            self.clear_live_region()?;
        }
        let display = qualified_test_name(state.module_path, state.test_name);
        let label = status_label_from_outcome(outcome);
        let tag_rendered = render_status_tag(label, self.color);
        let trailing = trailing_info(outcome, state.runtime_name);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = STATUS_TAG_WIDTH)`; use a memory-mapped, reused-buffer, or borrowed alternative
        let lhs_naked = format!("{:width$} {display}", "", width = STATUS_TAG_WIDTH);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        let lhs_rendered = format!("{tag_rendered} {display}");
        let term_cols = self.line_width()?;
        let header = render_line(&lhs_naked, &lhs_rendered, &trailing, term_cols)?;
        self.write_terminal(header.as_bytes())?;
        self.write_terminal(b"\n")?;

        // Surface the failure message right under the header so the
        // user sees WHY a test failed/setup-failed/etc. without
        // scrolling to the end-of-run failures section. One line per
        // newline in the message; each indented to line up under the
        // test display, painted in the tag's color.
        let msg = outcome_message(outcome);
        if !msg.is_empty() {
            for line in msg.lines() {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
                let body = format!("  {line}\n");
                let painted = match label {
                    StatusLabel::Fail
                    | StatusLabel::Panic
                    | StatusLabel::Setup
                    | StatusLabel::Timeout
                    | StatusLabel::Cancel
                    | StatusLabel::Hang => self.color.red(&body),
                    StatusLabel::Bench
                    | StatusLabel::BenchErr
                    | StatusLabel::Ignore
                    | StatusLabel::Ok
                    | StatusLabel::Run
                    | StatusLabel::SetupOk => body,
                };
                self.write_terminal(painted.as_bytes())?;
            }
        }

        // In plain mode we already printed bytes live; in live mode
        // this is the first time captured output hits the terminal.
        if matches!(self.output_mode, OutputMode::Live) {
            emit_captured_block(&mut self.terminal, state, self.color)?;
        }

        if let TestOutcome::Benched {
            report,
            elapsed: _elapsed,
        } = outcome
        {
            let detail = report.detailed_summary()?;
            // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
            self.write_terminal(detail.as_bytes())?;
            if report.failures.is_empty() && report.panics == 0 {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "test {} ... started [{}]\n",
                let hist = report.ascii_histogram(10, 30)?;
                if !hist.is_empty() {
                    self.write_terminal(b"  histogram:\n")?;
                    self.write_terminal(hist.as_bytes())?;
                }
            }
        }
        self.write_terminal(b"\n")?;
        self.last_live_rows = 0;
        Ok(())
    }

    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    /// Emit the plain-mode `... started` line for a freshly started test.
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    fn emit_plain_started(&mut self, test_id: TestId) -> Result<(), TypedError> {
        if let Some(state) = self.tests.get(&test_id) {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "test {} ... started [{}]\n",
            let line = format!(
                // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
                "test {} ... started [{}]\n",
                qualified_test_name(state.module_path, state.test_name),
                state.runtime_name,
            );
            self.write_terminal(line.as_bytes())?;
        }
        Ok(())
    }

    /// Flush the saved-original terminal, surfacing the I/O error as
    /// [`TypedError::Io`] instead of dropping it.
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    fn flush_terminal(&mut self) -> Result<(), TypedError> {
        self.terminal.flush().map_err(TypedError::Io)
    }

    /// Dispatch a lifecycle event to the appropriate state-update path
    /// (start, finish, ignore, suite hooks).
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn handle_lifecycle(&mut self, ev: LifecycleEvent) -> Result<()> {
        match ev {
            LifecycleEvent::TestStarted {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(snapshot)`; use a memory-mapped, reused-buffer, or borrowed alternative
                test_id,
                module_path,
                test_name,
                runtime_name,
                thread,
                at,
            } => {
                self.handle_test_started(
                    test_id,
                    module_path,
                    test_name,
                    runtime_name,
                    thread,
                    at,
                )?;
            }
            LifecycleEvent::BenchProgress { test_id, snapshot } => {
                if let Some(state) = self.tests.get_mut(&test_id) {
                    state.kind = TestStateKind::Bench {
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Box::new(snapshot)`; use a memory-mapped, reused-buffer, or borrowed alternative
                        snapshot: Box::new(snapshot),
                    };
                }
            }
            LifecycleEvent::TestIgnored {
                module_path,
                test_name,
                runtime_name,
                reason,
            } => self.handle_test_ignored(module_path, test_name, runtime_name, reason)?,
            LifecycleEvent::SuiteSetupStarted {
                runtime_name,
                suite,
                thread,
                at,
            } => {
                self.handle_suite_lifecycle_start(
                    LifecyclePhase::Setup,
                    runtime_name,
                    suite,
                    thread,
                    at,
                )?;
            }
            LifecycleEvent::SuiteSetupFinished {
                runtime_name,
                suite,
                thread,
                elapsed,
                error,
            } => {
                self.handle_suite_lifecycle_finish(
                    LifecyclePhase::Setup,
                    runtime_name,
                    suite,
                    thread,
                    elapsed,
                    error.map(LifecycleFailure::Error),
                )?;
            }
            LifecycleEvent::SuiteTeardownStarted {
                runtime_name,
                suite,
                thread,
                at,
            } => {
                self.handle_suite_lifecycle_start(
                    LifecyclePhase::Teardown,
                    runtime_name,
                    suite,
                    thread,
                    at,
                )?;
            }
            LifecycleEvent::SuiteTeardownFinished {
                runtime_name,
                suite,
                thread,
                // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
                elapsed,
                result,
            } => {
                self.handle_suite_teardown_finished(runtime_name, suite, thread, elapsed, result)?;
            }
            LifecycleEvent::TestTeardownFailed {
                module_path,
                test_name,
                runtime_name,
                result,
            } => self.handle_test_teardown_failed(module_path, test_name, runtime_name, result)?,
            LifecycleEvent::TestCompleted { test_id, outcome } => {
                self.handle_test_completed(test_id, &outcome)?;
            }
        }
        Ok(())
    }

    /// Attribute a captured pipe chunk to the appropriate in-flight test
    /// and either buffer or pass it through to the terminal.
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn handle_pipe(&mut self, chunk: &PipeChunk) -> Result<()> {
        // Attribution: the reader thread has no producer-thread info.
        // When exactly one test is running, attribute to it. When
        // multiple are running concurrently, attribute to the
        // earliest-started (deterministic fallback — doc'd as
        // best-effort for concurrent output).
        let chosen: Option<TestId> = if self.tests.len() == 1 {
            self.tests.keys().copied().next()
        } else {
            self.thread_to_test
                .values()
                .copied()
                .min_by_key(|id| self.tests.get(id).map(|state| state.started_at))
        };
        if let Some(id) = chosen
            && let Some(state) = self.tests.get_mut(&id)
        {
            match chunk.stream {
                StdStream::Stdout => state.stdout_buffer.extend_from_slice(&chunk.bytes),
                StdStream::Stderr => state.stderr_buffer.extend_from_slice(&chunk.bytes),
            }
            update_last_line(&mut state.last_output_line, &chunk.bytes);
            append_complete_lines(&mut state.recent_output, &chunk.bytes);
            if matches!(self.output_mode, OutputMode::Plain) {
                let display = qualified_test_name(state.module_path, state.test_name);
                emit_plain_lines(
                    &mut self.terminal,
                    &chunk.bytes,
                    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                    &display,
                    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                    chunk.stream,
                    self.color,
                )?;
            }
            return Ok(());
        }
        // Orphan bytes (no mapped test): pass through unprefixed.
        // Live mode: clear live region first; next redraw re-paints.
        if matches!(self.output_mode, OutputMode::Live) {
            self.clear_live_region()?;
        }
        self.write_terminal(&chunk.bytes)?;
        Ok(())
    }

    /// Render the result line for a suite setup or teardown that just
    /// finished, recording any failure for the final summary.
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 59 functions; give each function its own error type and wrap shared causes as variants
    fn handle_suite_lifecycle_finish(
        &mut self,
        kind: LifecyclePhase,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        runtime_name: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        suite: &'static str,
        thread: ThreadId,
        elapsed: Duration,
        failure: Option<LifecycleFailure>,
    ) -> Result<(), TypedError> {
        if let Some(slot) = self.slots.get_mut(&thread) {
            slot.lifecycle = None;
        }
        if matches!(self.output_mode, OutputMode::Live) {
            self.clear_live_region()?;
        }
        let phase_word = match kind {
            LifecyclePhase::Setup => "setup",
            LifecyclePhase::Teardown => "teardown",
        };
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{phase_word} {suite_disp}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        let label = match (kind, &failure) {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}, {elapsed:.2?}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
            (
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = STATUS_TAG_WIDTH)`; use a memory-mapped, reused-buffer, or borrowed alternative
                LifecyclePhase::Setup | LifecyclePhase::Teardown,
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                Some(LifecycleFailure::TimedOut(_)),
            ) => StatusLabel::Timeout,
            (LifecyclePhase::Setup | LifecyclePhase::Teardown, Some(LifecycleFailure::Hung(_))) => {
                StatusLabel::Hang
            }
            (LifecyclePhase::Setup, None) => StatusLabel::SetupOk,
            // Suite-level setup failure renders as [FAIL]; the
            // [SETUP] tag is reserved for per-test SetupFailed.
            (
                LifecyclePhase::Setup | LifecyclePhase::Teardown,
                Some(LifecycleFailure::Error(_)),
            ) => StatusLabel::Fail,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {label_text}: {message}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            (
                LifecyclePhase::Setup | LifecyclePhase::Teardown,
                Some(LifecycleFailure::Panicked(_)),
            ) => StatusLabel::Panic,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{phase_word} {suite_disp}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            (LifecyclePhase::Teardown, None) => StatusLabel::Ok,
        };
        let tag_rendered = render_status_tag(label, self.color);
        let suite_disp = normalize_module_path(suite);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{phase_word} {suite_disp}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        let display = format!("{phase_word} {suite_disp}");
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}, {elapsed:.2?}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
        let trailing = format!("<{runtime_name}, {elapsed:.2?}>");
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = STATUS_TAG_WIDTH)`; use a memory-mapped, reused-buffer, or borrowed alternative
        let lhs_naked = format!("{:width$} {display}", "", width = STATUS_TAG_WIDTH);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        let lhs_rendered = format!("{tag_rendered} {display}");
        let header = render_line(&lhs_naked, &lhs_rendered, &trailing, self.line_width()?)?;
        self.write_terminal(header.as_bytes())?;
        self.write_terminal(b"\n")?;

        if let Some(failure_kind) = failure {
            let (label_text, message) = match failure_kind {
                LifecycleFailure::Error(msg) => ("error", msg),
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                LifecycleFailure::Panicked(msg) => ("panic", msg),
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                LifecycleFailure::TimedOut(msg) => ("timeout", msg),
                LifecycleFailure::Hung(msg) => ("hang", msg),
            };
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {label_text}: {message}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            let body = format!("  {label_text}: {message}\n");
            let painted = self.color.red(&body);
            self.write_terminal(painted.as_bytes())?;
            self.summary.failures.push(FailureRecord {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{phase_word} {suite_disp}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                display_name: format!("{phase_word} {suite_disp}"),
                outcome_label: match kind {
                    LifecyclePhase::Setup => "SUITE SETUP FAILED",
                    LifecyclePhase::Teardown => "SUITE TEARDOWN FAILED",
                },
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{label_text}: {message}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                message: format!("{label_text}: {message}"),
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                captured_stderr: String::new(),
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                captured_stdout: String::new(),
            });
        }
        self.last_live_rows = 0;
        Ok(())
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{phase_word:<8} {suite_disp} ... started <{runtime_name}>\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
    }

    /// Mark the slot owning `thread` as running a suite setup or
    /// teardown so the live region renders the lifecycle row.
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn handle_suite_lifecycle_start(
        &mut self,
        kind: LifecyclePhase,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        runtime_name: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        suite: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        thread: ThreadId,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        at: Instant,
    ) -> Result<()> {
        if !self.slots.contains_key(&thread) {
            self.slot_order.push(thread);
        }
        let entry = self.slots.entry(thread).or_insert(RuntimeSlot {
            runtime_name,
            current: None,
            lifecycle: None,
        });
        // TODO(lint/no-to-string): owned-string conversion via `"teardown timed out".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        entry.runtime_name = runtime_name;
        entry.lifecycle = Some(SlotLifecycle {
            kind,
            // TODO(lint/no-to-string): owned-string conversion via `"teardown hung; abort signal sent".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            suite,
            started_at: at,
        });
        if matches!(self.output_mode, OutputMode::Plain) {
            let phase_word = match kind {
                LifecyclePhase::Setup => "setup",
                LifecyclePhase::Teardown => "teardown",
            };
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            let suite_disp = normalize_module_path(suite);
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{phase_word:<8} {suite_disp} ... started <{runtime_name}>\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            let line = format!("{phase_word:<8} {suite_disp} ... started <{runtime_name}>\n");
            self.write_terminal(line.as_bytes())?;
        }
        Ok(())
    }

    /// Translate a [`TeardownResult`] from a suite teardown into a
    /// possibly-recorded lifecycle failure and forward it to the
    /// shared lifecycle-finish handler.
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn handle_suite_teardown_finished(
        &mut self,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        runtime_name: &'static str,
        // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        suite: &'static str,
        thread: ThreadId,
        elapsed: Duration,
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        result: TeardownResult,
    ) -> Result<()> {
        let failure = match result {
            TeardownResult::Ok => None,
            TeardownResult::Err(msg) => Some(LifecycleFailure::Error(msg)),
            TeardownResult::Panicked(msg) => Some(LifecycleFailure::Panicked(msg)),
            TeardownResult::TimedOut => {
                // TODO(lint/no-to-string): owned-string conversion via `"teardown timed out".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                Some(LifecycleFailure::TimedOut("teardown timed out".to_owned()))
            }
            TeardownResult::Hung => Some(LifecycleFailure::Hung(
                // TODO(lint/no-to-string): owned-string conversion via `"teardown hung; abort signal sent".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                "teardown hung; abort signal sent".to_owned(),
            )),
        };
        if failure.is_some() {
            self.summary.teardown_failures = self
                .summary
                .teardown_failures
                .checked_add(1)
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                .ok_or_else(|| anyhow!("summary: teardown_failures counter overflow"))?;
        }
        self.handle_suite_lifecycle_finish(
            LifecyclePhase::Teardown,
            runtime_name,
            suite,
            thread,
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            elapsed,
            failure,
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        )?;
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        Ok(())
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    }
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead

    /// Drain late pipe bytes, record the outcome, emit the completion
    /// block, and clear the thread/slot mapping for a finished test.
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn handle_test_completed(&mut self, test_id: TestId, outcome: &TestOutcome) -> Result<()> {
        // Drain the pipe aggressively so any bytes the test wrote
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        // just before the runtime thread flushed land in the correct
        // test's buffer.
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        while let Ok(chunk) = self.pipe_rx.try_recv() {
            self.handle_pipe(&chunk)?;
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = STATUS_TAG_WIDTH)`; use a memory-mapped, reused-buffer, or borrowed alternative
        self.summary.record_outcome(outcome)?;
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        if let Some(state) = self.tests.remove(&test_id) {
            if is_failure(outcome) {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
                self.summary.failures.push(FailureRecord {
                    display_name: qualified_test_name(state.module_path, state.test_name),
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}, {reason}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
                    outcome_label: outcome_label(outcome),
                    message: outcome_message(outcome),
                    captured_stderr: String::from_utf8_lossy(&state.stderr_buffer).into_owned(),
                    captured_stdout: String::from_utf8_lossy(&state.stdout_buffer).into_owned(),
                });
            }
            self.emit_completion_block(&state, outcome)?;
            // Clear the thread and slot mappings *after* emission so
            // late-drained bytes attributed via the thread map are
            // already flushed.
            let _removed_thread_test: Option<TestId> = self.thread_to_test.remove(&state.thread);
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            if let Some(slot) = self.slots.get_mut(&state.thread)
                && slot.current == Some(test_id)
            {
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
                slot.current = None;
                // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            }
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        }
        Ok(())
    }

    /// Render the `[IGNORE]` status line for a test skipped via
    /// `#[ignore]` and bump the ignored counter.
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn handle_test_ignored(
        &mut self,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        module_path: &'static str,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        test_name: &'static str,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        runtime_name: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        reason: &'static str,
    ) -> Result<()> {
        self.summary.ignored = self
            .summary
            .ignored
            .checked_add(1)
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .ok_or_else(|| anyhow!("summary: ignored counter overflow"))?;
        let display = qualified_test_name(module_path, test_name);
        if matches!(self.output_mode, OutputMode::Live) {
            self.clear_live_region()?;
        }
        let tag_rendered = render_status_tag(StatusLabel::Ignore, self.color);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {display}", "", width = STATUS_TAG_WIDTH)`; use a memory-mapped, reused-buffer, or borrowed alternative
        let lhs_naked = format!("{:width$} {display}", "", width = STATUS_TAG_WIDTH);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        let lhs_rendered = format!("{tag_rendered} {display}");
        let trailing = if reason.is_empty() {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
            format!("<{runtime_name}>")
        } else {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}, {reason}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            format!("<{runtime_name}, {reason}>")
        };
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        let line = render_line(&lhs_naked, &lhs_rendered, &trailing, self.line_width()?)?;
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        self.write_terminal(line.as_bytes())?;
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        self.write_terminal(b"\n")?;
        self.last_live_rows = 0;
        Ok(())
    }

    /// Register a freshly-started test in the lifecycle maps and emit
    /// the plain-mode `... started` line if applicable.
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn handle_test_started(
        &mut self,
        test_id: TestId,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        module_path: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-to-string): owned-string conversion via `"teardown timed out".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        test_name: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        runtime_name: &'static str,
        thread: ThreadId,
        at: Instant,
        // TODO(lint/no-to-string): owned-string conversion via `"teardown hung; abort signal sent".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    ) -> Result<()> {
        let state = TestState {
            module_path,
            test_name,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("teardown {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            runtime_name,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
            thread,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {lhs_display}", "", width = STATUS_TAG_WIDTH)`; use a memory-mapped, reused-buffer, or borrowed alternative
            started_at: at,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {lhs_display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            kind: TestStateKind::Running,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            stdout_buffer: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            stderr_buffer: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            last_output_line: String::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            recent_output: Vec::new(),
        };
        drop(self.tests.insert(test_id, state));
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        let _previous_thread_test: Option<TestId> = self.thread_to_test.insert(thread, test_id);
        let had_slot = self.slots.contains_key(&thread);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("teardown {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        if !had_slot {
            self.slot_order.push(thread);
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{label_text}: {message}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let entry = self.slots.entry(thread).or_insert(RuntimeSlot {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            runtime_name,
            current: None,
            lifecycle: None,
        });
        entry.runtime_name = runtime_name;
        entry.current = Some(test_id);
        if matches!(self.output_mode, OutputMode::Plain) {
            self.emit_plain_started(test_id)?;
        }
        Ok(())
        // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    }

    /// Render the `teardown <name>` failure block for a per-test
    /// teardown that didn't return `Ok`, and record the failure for
    /// the end-of-run summary.
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn handle_test_teardown_failed(
        &mut self,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        module_path: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        test_name: &'static str,
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
        runtime_name: &'static str,
        result: TeardownResult,
    ) -> Result<()> {
        if matches!(self.output_mode, OutputMode::Live) {
            self.clear_live_region()?;
        }
        let display = qualified_test_name(module_path, test_name);
        let (label, label_text, message) = match result {
            TeardownResult::Ok => return Ok(()),
            TeardownResult::Err(msg) => (StatusLabel::Fail, "error", msg),
            TeardownResult::Panicked(msg) => (StatusLabel::Panic, "panic", msg),
            TeardownResult::TimedOut => (
                StatusLabel::Timeout,
                "timeout",
                // TODO(lint/no-to-string): owned-string conversion via `"teardown timed out".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                "teardown timed out".to_owned(),
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            ),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `HashMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            TeardownResult::Hung => (
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `HashMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                StatusLabel::Hang,
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `HashMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                "hang",
                // TODO(lint/no-to-string): owned-string conversion via `"teardown hung; abort signal sent".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                "teardown hung; abort signal sent".to_owned(),
            ),
        };
        let tag_rendered = render_status_tag(label, self.color);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("teardown {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        let lhs_display = format!("teardown {display}");
        // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
        let trailing = format!("<{runtime_name}>");
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$} {lhs_display}", "", width = STATUS_TAG_WIDTH)`; use a memory-mapped, reused-buffer, or borrowed alternative
        let lhs_naked = format!("{:width$} {lhs_display}", "", width = STATUS_TAG_WIDTH);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{tag_rendered} {lhs_display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        let lhs_rendered = format!("{tag_rendered} {lhs_display}");
        let header = render_line(&lhs_naked, &lhs_rendered, &trailing, self.line_width()?)?;
        self.write_terminal(header.as_bytes())?;
        self.write_terminal(b"\n")?;
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {label_text}: {message}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
        let body = format!("  {label_text}: {message}\n");
        let painted = self.color.red(&body);
        self.write_terminal(painted.as_bytes())?;
        self.summary.teardown_failures = self
            .summary
            .teardown_failures
            .checked_add(1)
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .ok_or_else(|| anyhow!("summary: teardown_failures counter overflow"))?;
        self.summary.failures.push(FailureRecord {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("teardown {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            display_name: format!("teardown {display}"),
            outcome_label: "TEST TEARDOWN FAILED",
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{label_text}: {message}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            message: format!("{label_text}: {message}"),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            captured_stderr: String::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            captured_stdout: String::new(),
        });
        self.last_live_rows = 0;
        Ok(())
    }

    /// Column budget for right-aligning status-line trailers. Plain mode
    /// is append-only and chosen precisely when no terminal exists, so
    /// it never queries one: a zero budget makes `render_line` use the
    /// minimum trailing pad. Live mode requires a real terminal size.
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn line_width(&self) -> Result<usize, TypedError> {
        match self.output_mode {
            OutputMode::Plain => Ok(0),
            OutputMode::Live => self.render_size().map(|(cols, _rows)| cols),
        }
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "\ntest result: {overall}. {} passed; {failed_total} failed; \

    /// Build a drawer. Slots are allocated lazily as `TestStarted`
    /// events come in — one per distinct `ThreadId`, in first-seen
    /// order — so the runner doesn't have to know runtime names
    /// up-front.
    #[must_use]
    #[inline]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub fn new(
        lifecycle_rx: Receiver<LifecycleEvent>,
        pipe_rx: Receiver<PipeChunk>,
        shutdown_rx: Receiver<()>,
        terminal: File,
        output_mode: OutputMode,
        format: Format,
        color: ColorPolicy,
    ) -> Self {
        // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
        Self {
            lifecycle_rx,
            pipe_rx,
            shutdown_rx,
            terminal,
            output_mode,
            format,
            color,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            slot_order: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `HashMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            slots: HashMap::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `HashMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            tests: HashMap::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `HashMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            thread_to_test: HashMap::new(),
            last_live_rows: 0,
            summary: Summary::empty(),
            size_override: None,
        }
    }

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    /// Print the failures section followed by the one-line totals at
    /// the very end of the run.
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn print_final_summary(&mut self) -> Result<()> {
        let total_elapsed = self.summary.started_at.elapsed();
        if !self.summary.failures.is_empty() {
            self.write_terminal(b"\nfailures:\n\n")?;
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            let mut block = String::new();
            for fr in &self.summary.failures {
                writeln!(block, "---- {} {} ----", fr.display_name, fr.outcome_label)?;
                if !fr.message.is_empty() {
                    block.push_str(&fr.message);
                    if !fr.message.ends_with('\n') {
                        block.push('\n');
                    }
                }
                if !fr.captured_stdout.is_empty() {
                    block.push_str("---- stdout ----\n");
                    block.push_str(&fr.captured_stdout);
                    if !fr.captured_stdout.ends_with('\n') {
                        block.push('\n');
                    }
                }
                if !fr.captured_stderr.is_empty() {
                    block.push_str("---- stderr ----\n");
                    block.push_str(&self.color.red(&fr.captured_stderr));
                    if !fr.captured_stderr.ends_with('\n') {
                        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                        block.push('\n');
                    }
                }
                block.push('\n');
            }
            self.write_terminal(block.as_bytes())?;
        }
        let failed_total = self
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .summary
            .failed
            .checked_add(self.summary.panicked)
            .and_then(|value| value.checked_add(self.summary.timed_out))
            .and_then(|value| value.checked_add(self.summary.hung))
            .and_then(|value| value.checked_add(self.summary.cancelled))
            .and_then(|value| value.checked_add(self.summary.teardown_failures))
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .ok_or_else(|| anyhow!("summary: failed total overflow"))?;
        let overall = if failed_total == 0 {
            self.color.green("ok")
        } else {
            self.color.red("FAILED")
        };
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "\ntest result: {overall}. {} passed; {failed_total} failed; \
        let summary_line = format!(
            "\ntest result: {overall}. {} passed; {failed_total} failed; \
             {} benched; {} hung; {} ignored; {} teardown failed; finished in {:.2}s\n",
            // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
            self.summary.passed,
            self.summary.benched,
            self.summary.hung,
            self.summary.ignored,
            self.summary.teardown_failures,
            total_elapsed.as_secs_f64(),
        );
        self.write_terminal(summary_line.as_bytes())?;
        self.flush_terminal()?;
        Ok(())
    }
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants

    /// Erase and repaint the live region with the current per-slot
    /// activity; called on every redraw tick in live mode.
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn redraw_live_region(&mut self) -> Result<()> {
        if !matches!(self.output_mode, OutputMode::Live) || matches!(self.format, Format::Terse) {
            return Ok(());
        }
        // Build the live region from slots that have *actual* activity
        // — an in-flight test or a suite setup/teardown. Idle slots
        // contribute no row. When every slot is idle the live region
        // collapses to nothing on the next clear, instead of stamping
        // a `── running ──` header + `[IDLE]` rows on every 50ms tick
        // — which reads as "we're announcing 'running' while nothing
        // is running" and bloats the scrollback once the user pages
        // back through it.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut buf = String::new();
        let mut rows = 0_usize;
        for thread in &self.slot_order {
            let Some(slot) = self.slots.get(thread) else {
                continue;
            };
            let (cols, rows_cap) = self.render_size()?;
            let (status_line, output_lines) = if let Some(lifecycle) = slot.lifecycle {
                (
                    lifecycle_line(slot.runtime_name, &lifecycle, self.color, cols)?,
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                    Vec::new(),
                )
            } else if let Some(state) = slot.current.and_then(|id| self.tests.get(&id)) {
                let mut output_lines = running_output_lines(state, self.color, cols, rows_cap)?;
                if let TestStateKind::Bench { snapshot } = &state.kind {
                    let used = output_lines
                        .len()
                        .checked_add(1)
                        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                        // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
                        .ok_or_else(|| anyhow!("live region: output line count overflow"))?;
                    let remaining = match fit(rows_cap, &[LIVE_REGION_RESERVED_ROWS, used]) {
                        Fit::Budget(budget) => budget,
                        Fit::Overflow => 0,
                    };
                    output_lines.extend(bench_histogram_lines(
                        snapshot, self.color, cols, remaining,
                    )?);
                    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
                }
                (
                    running_line(slot.runtime_name, state, self.color, cols)?,
                    output_lines,
                )
            } else {
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                continue;
            };
            buf.push_str(&status_line);
            buf.push('\n');
            rows = rows
                .checked_add(1)
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                .ok_or_else(|| anyhow!("live region: row count overflow"))?;
            // Stream the test's stdout/stderr live below the status
            // row, untruncated, in source order.
            for line in &output_lines {
                buf.push_str(line);
                buf.push('\n');
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                rows = rows
                    .checked_add(1)
                    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                    .ok_or_else(|| anyhow!("live region: row count overflow"))?;
            }
        }
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        // Clear last frame regardless of whether we have something new
        // to paint — this is what makes the region collapse cleanly
        // when the active-slot count drops to zero.
        self.clear_live_region()?;
        if rows == 0 {
            return Ok(());
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        }
        self.write_terminal(buf.as_bytes())?;
        self.flush_terminal()?;
        self.last_live_rows = rows;
        Ok(())
    }
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`

    /// Return the `(cols, rows)` size to render against, honouring any
    /// test-only override before falling back to the ioctl probe.
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    fn render_size(&self) -> Result<(usize, usize), TypedError> {
        if let Some(size) = self.size_override {
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            return Ok(size);
        }
        Ok((terminal_width()?, terminal_height()?))
    }

    /// Main loop: `select!` over all input channels plus a redraw
    /// timer until shutdown. On exit, drain pending events, clear
    /// the live region, and print the final summary.
    #[inline]
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    pub fn run(mut self) -> Result<()> {
        self.summary.started_at = Instant::now();
        let timer = crossbeam_channel::tick(REDRAW_INTERVAL);
        loop {
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            select! {
                recv(self.lifecycle_rx) -> msg => match msg {
                    Ok(ev) => self.handle_lifecycle(ev)?,
                    Err(_) => break,
                },
                recv(self.pipe_rx) -> msg => match msg {
                    Ok(chunk) => self.handle_pipe(&chunk)?,
                    Err(_) => break,
                },
                recv(timer) -> _ => self.redraw_live_region()?,
                recv(self.shutdown_rx) -> _ => break,
            }
        }
        self.drain_remaining()?;
        self.clear_live_region()?;
        self.print_final_summary()?;
        Ok(())
    }
    // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)

    /// Force the drawer to render against a fixed terminal size,
    /// bypassing the ioctl probe. Hidden from the public API surface
    /// — only the in-tree integration tests use this to pin the
    /// "row never wraps" invariant against synthetic widths.
    #[doc(hidden)]
    #[must_use]
    #[inline]
    pub const fn with_size_override(mut self, cols: usize, height: usize) -> Self {
        self.size_override = Some((cols, height));
        self
    }

    /// Write raw bytes to the saved-original terminal, surfacing the I/O
    /// error as [`TypedError::Io`] instead of dropping it.
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    fn write_terminal(&mut self, bytes: &[u8]) -> Result<(), TypedError> {
        self.terminal.write_all(bytes).map_err(TypedError::Io)
    }
}

impl Summary {
    /// Bump the counter that matches `outcome` so the final summary
    /// totals stay in sync with completed tests.
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fn record_outcome(&mut self, outcome: &TestOutcome) -> Result<()> {
        match outcome {
            TestOutcome::Passed { elapsed: _elapsed } => {
                self.passed = self
                    .passed
                    .checked_add(1)
                    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                    .ok_or_else(|| anyhow!("summary: passed counter overflow"))?;
            }
            TestOutcome::Failed {
                elapsed: _elapsed,
                message: _message,
            }
            | TestOutcome::SetupFailed {
                elapsed: _elapsed,
                message: _message,
            } => {
                self.failed = self
                    .failed
                    .checked_add(1)
                    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                    .ok_or_else(|| anyhow!("summary: failed counter overflow"))?;
            }
            TestOutcome::Panicked { elapsed: _elapsed } => {
                self.panicked = self
                    .panicked
                    .checked_add(1)
                    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                    .ok_or_else(|| anyhow!("summary: panicked counter overflow"))?;
            }
            TestOutcome::TimedOut => {
                self.timed_out = self
                    .timed_out
                    .checked_add(1)
                    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                    .ok_or_else(|| anyhow!("summary: timed_out counter overflow"))?;
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("[{word}]")`; use a memory-mapped, reused-buffer, or borrowed alternative
            }
            TestOutcome::Hung { elapsed: _elapsed } => {
                self.hung = self
                    .hung
                    .checked_add(1)
                    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                    .ok_or_else(|| anyhow!("summary: hung counter overflow"))?;
            }
            TestOutcome::Cancelled => {
                self.cancelled = self
                    .cancelled
                    .checked_add(1)
                    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                    .ok_or_else(|| anyhow!("summary: cancelled counter overflow"))?;
            }
            TestOutcome::Benched {
                report,
                elapsed: _elapsed,
            } => {
                self.benched = self
                    .benched
                    .checked_add(1)
                    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                    .ok_or_else(|| anyhow!("summary: benched counter overflow"))?;
                if !report.is_success() {
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(", p50 {median:.2?}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                    self.failed = self
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "<{runtime_name}, {elapsed:.2?}, {}{median}>",
                        .failed
                        .checked_add(1)
                        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                        .ok_or_else(|| anyhow!("summary: failed counter overflow"))?;
                }
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            } // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}, {elapsed:.2?}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
        Ok(())
    }
}

/// Subtract a sequence of fixed overheads from `available`, returning
/// [`Fit::Overflow`] the moment any subtraction underflows (content wider
/// than the terminal). Pure so the budget-vs-overflow decision is testable
/// without a terminal.
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
#[inline]
pub(crate) fn fit(available: usize, overheads: &[usize]) -> Fit {
    let mut remaining = available;
    for &overhead in overheads {
        match remaining.checked_sub(overhead) {
            Some(value) => remaining = value,
            // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
            None => return Fit::Overflow,
        }
    }
    Fit::Budget(remaining)
}

// TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(capacity)`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Return `true` when `outcome` should be recorded in the failures
/// list (any non-passing variant or a bench with errors).
const fn is_failure(outcome: &TestOutcome) -> bool {
    !matches!(
        status_label_from_outcome(outcome),
        StatusLabel::Ok | StatusLabel::Bench
    )
}

/// Map a [`TestOutcome`] to the [`StatusLabel`] used to paint the
/// header tag.
const fn status_label_from_outcome(outcome: &TestOutcome) -> StatusLabel {
    match outcome {
        TestOutcome::Passed { elapsed: _elapsed } => StatusLabel::Ok,
        // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
        TestOutcome::Failed {
            elapsed: _elapsed,
            message: _message,
        } => StatusLabel::Fail,
        TestOutcome::Panicked { elapsed: _elapsed } => StatusLabel::Panic,
        TestOutcome::SetupFailed {
            elapsed: _elapsed,
            message: _message,
        } => StatusLabel::Setup,
        TestOutcome::TimedOut => StatusLabel::Timeout,
        TestOutcome::Hung { elapsed: _elapsed } => StatusLabel::Hang,
        TestOutcome::Cancelled => StatusLabel::Cancel,
        TestOutcome::Benched {
            report,
            elapsed: _elapsed,
            // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
        } => {
            if report.failures.is_empty() && report.panics == 0 {
                StatusLabel::Bench
            } else {
                StatusLabel::BenchErr
            }
        }
    }
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
}

/// Produce the coloured, padded status tag — pad to
/// [`STATUS_TAG_WIDTH`] characters visible width so subsequent
/// columns line up across every status kind.
fn render_status_tag(label: StatusLabel, color: ColorPolicy) -> String {
    let word = match label {
        StatusLabel::Ok | StatusLabel::SetupOk => "OK",
        StatusLabel::Fail => "FAIL",
        // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
        StatusLabel::Panic => "PANIC",
        StatusLabel::Timeout => "TIMEOUT",
        StatusLabel::Ignore => "IGNORE",
        StatusLabel::Cancel => "CANCEL",
        StatusLabel::Bench | StatusLabel::BenchErr => "BENCH",
        StatusLabel::Run => "RUN",
        StatusLabel::Setup => "SETUP",
        StatusLabel::Hang => "HANG",
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("[{word}]")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let naked = format!("[{word}]");
    let visible = naked.chars().count();
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    let painted = match label {
        // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
        StatusLabel::Ok | StatusLabel::Bench | StatusLabel::SetupOk => color.green(&naked),
        StatusLabel::Fail
        | StatusLabel::Panic
        | StatusLabel::BenchErr
        | StatusLabel::Setup
        | StatusLabel::Hang => color.red(&naked),
        StatusLabel::Timeout | StatusLabel::Cancel | StatusLabel::Run => color.yellow(&naked),
        StatusLabel::Ignore => color.dim(&naked),
    };
    let mut out = painted;
    for _ in visible..STATUS_TAG_WIDTH {
        // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
        out.push(' ');
    }
    out
}

/// Build the trailing `<runtime, elapsed[, bench info]>` block for a
/// finished test.
fn trailing_info(outcome: &TestOutcome, runtime_name: &str) -> String {
    if let TestOutcome::Benched { elapsed, report } = outcome {
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let median = report
            .median()
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(", p50 {median:.2?}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            .map_or_else(String::new, |median| format!(", p50 {median:.2?}"));
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "<{runtime_name}, {elapsed:.2?}, {}{median}>",
        return format!(
            "<{runtime_name}, {elapsed:.2?}, {}{median}>",
            report.strategy,
            // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
        );
    }
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    outcome.elapsed().map_or_else(
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
        || format!("<{runtime_name}>"),
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{runtime_name}, {elapsed:.2?}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
        |elapsed| format!("<{runtime_name}, {elapsed:.2?}>"),
    )
}

// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
/// Right-align `trailing` to `term_cols` with at least
/// [`MIN_TRAILING_PAD`] spaces between the left side and it. When
/// `lhs + trailing` already overflow the line, falls back to the
/// minimum pad (line overflows cleanly to the right).
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
fn render_line(
    lhs_naked: &str,
    lhs_rendered: &str,
    trailing: &str,
    term_cols: usize,
) -> Result<String, TypedError> {
    let lhs_visible = lhs_naked.chars().count();
    let trailing_visible = trailing.chars().count();
    let pad = match fit(term_cols, &[lhs_visible, trailing_visible]) {
        Fit::Budget(value) => value.max(MIN_TRAILING_PAD),
        Fit::Overflow => MIN_TRAILING_PAD,
    };
    let capacity = status_line_capacity(lhs_rendered.len(), pad, trailing.len())?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(capacity)`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = String::with_capacity(capacity);
    out.push_str(lhs_rendered);
    for _ in 0..pad {
        out.push(' ');
    }
    out.push_str(trailing);
    Ok(out)
}

/// Checked `lhs_len + pad + trailing_len` for a status-line `String`
/// capacity hint. Isolated so the (in-practice unreachable) overflow path
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// is unit-testable with a boundary input such as `usize::MAX`.
#[doc(hidden)]
#[inline]
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
pub fn status_line_capacity(
    lhs_len: usize,
    pad: usize,
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("test setup failed: {message}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    trailing_len: usize,
) -> Result<usize, TypedError> {
    lhs_len
        // TODO(lint/no-to-string): owned-string conversion via `"test exceeded its timeout".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .checked_add(pad)
        .and_then(|value| value.checked_add(trailing_len))
        .ok_or(TypedError::StatusLineCapacityOverflow)
    // TODO(lint/no-to-string): owned-string conversion via `"hung; abort signal sent".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
}

/// Terminal column count for right-aligning, resolved via `TIOCGWINSZ`
// TODO(lint/no-to-string): owned-string conversion via `"test was cancelled before completion".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// against the saved-original stdout. Errors with [`TypedError::NoTerminal`]
/// when no terminal FD answers or the reported size is zero.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
#[cfg(unix)]
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
fn terminal_width() -> Result<usize, TypedError> {
    terminal_size_unix().map(|(cols, _rows)| cols)
}
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants

/// Terminal height, used to bound the live region so it never grows
/// taller than the viewport. Errors with [`TypedError::NoTerminal`] when no
/// terminal FD answers or the reported size is zero.
#[cfg(unix)]
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
fn terminal_height() -> Result<usize, TypedError> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
    terminal_size_unix().map(|(_cols, rows)| rows)
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" <{err:#}>\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
}

/// Classify a raw `winsize` ioctl answer into a terminal size. A zero
/// `ws_col`/`ws_row` is `TypedError::NoTerminal`, not a fallback size.
/// Pure so tests can exercise the no-terminal branch without a tty.
#[doc(hidden)]
#[inline]
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
pub fn classify_winsize(ws_col: u16, ws_row: u16) -> Result<(usize, usize), TypedError> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" <{err:#}>\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
    if ws_col > 0 && ws_row > 0 {
        Ok((usize::from(ws_col), usize::from(ws_row)))
    } else {
        Err(TypedError::NoTerminal)
    }
}

/// Read the terminal `(cols, rows)` via `TIOCGWINSZ`, walking
/// likely-terminal FDs. A non-terminal FD (or a zero `ws_col`/`ws_row`)
/// is an error, not a hardcoded fallback size.
#[cfg(unix)]
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
fn terminal_size_unix() -> Result<(usize, usize), TypedError> {
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        unsafe_code,
        reason = "zero-initialised winsize for FFI; see SAFETY comment below"
    )]
    // SAFETY: zeroing a libc::winsize is safe — it's a plain C struct
    // of integers with no validity invariants beyond bit-pattern.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut ws: libc::winsize = unsafe { mem::zeroed() };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" <{err:#}>\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
    // The drawer doesn't redirect FD 2 after the capture swap (FD 2
    // points at the write end of the stderr capture pipe, so it's not
    // useful) — we walk likely-terminal FDs until one answers.
    for fd in [libc::STDERR_FILENO, libc::STDIN_FILENO, libc::STDOUT_FILENO] {
        // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
        #[expect(
            unsafe_code,
            reason = "ioctl TIOCGWINSZ FFI call; see SAFETY comment below"
        )]
        // SAFETY: ioctl TIOCGWINSZ writes into the `winsize` we
        // allocated above; the pointer is properly aligned and
        // exclusively owned. Result is read only on success.
        let ioctl_ret = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &raw mut ws) };
        if ioctl_ret == 0_i32
            && let Ok(size) = classify_winsize(ws.ws_col, ws.ws_row)
        {
            return Ok(size);
        }
    }
    Err(TypedError::NoTerminal)
}

#[cfg(not(unix))]
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
fn terminal_width() -> Result<usize, TypedError> {
    Err(TypedError::NoTerminal)
}

#[cfg(not(unix))]
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn terminal_height() -> Result<usize, TypedError> {
    Err(TypedError::NoTerminal)
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("split_lines: bytes are not valid UTF-8 ({byte_len} bytes suppressed)")`; use a memory-mapped, reused-buffer, or borrowed alternative
}

/// Short uppercase label for the `---- name LABEL ----` header in the
/// failures section.
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
const fn outcome_label(outcome: &TestOutcome) -> &'static str {
    match outcome {
        TestOutcome::Failed {
            elapsed: _elapsed,
            message: _message,
        } => "FAILED",
        TestOutcome::Panicked { elapsed: _elapsed } => "PANICKED",
        TestOutcome::SetupFailed {
            elapsed: _elapsed,
            message: _message,
        } => "SETUP FAILED",
        TestOutcome::TimedOut => "TIMED OUT",
        TestOutcome::Hung { elapsed: _elapsed } => "HUNG",
        TestOutcome::Cancelled => "CANCELLED",
        TestOutcome::Benched {
            elapsed: _elapsed,
            report: _report,
        } => "bench had errors",
        TestOutcome::Passed { elapsed: _elapsed } => "",
    }
}

/// Human-readable failure message extracted from `outcome` for
/// printing under the result header.
fn outcome_message(outcome: &TestOutcome) -> String {
    // TODO(lint/no-to-string): owned-string conversion via `line.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    if let TestOutcome::Failed {
        message,
        elapsed: _elapsed,
    } = outcome
    {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return message.clone();
    }
    if let TestOutcome::SetupFailed {
        // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
        message,
        elapsed: _elapsed,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    } = outcome
    {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("test setup failed: {message}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        return format!("test setup failed: {message}");
    }
    if matches!(outcome, TestOutcome::TimedOut) {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        // TODO(lint/no-to-string): owned-string conversion via `"test exceeded its timeout".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        return "test exceeded its timeout".to_owned();
    }
    if let TestOutcome::Hung { elapsed: _elapsed } = outcome {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity( width
        // TODO(lint/no-to-string): owned-string conversion via `"hung; abort signal sent".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return "hung; abort signal sent".to_owned();
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    }
    if matches!(outcome, TestOutcome::Cancelled) {
        // TODO(lint/no-to-string): owned-string conversion via `"test was cancelled before completion".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return "test was cancelled before completion".to_owned();
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    String::new()
}

/// Print a test's buffered stdout/stderr underneath its completion
/// header in live mode.
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
fn emit_captured_block(
    terminal: &mut File,
    state: &TestState,
    color: ColorPolicy,
) -> Result<(), TypedError> {
    for entry in split_lines(&state.stdout_buffer) {
        let formatted = match entry {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            Ok(line) => format!("  {line}\n"),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" <{err:#}>\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            Err(err) => format!("  <{err:#}>\n"),
        };
        terminal
            .write_all(formatted.as_bytes())
            .map_err(TypedError::Io)?;
    }
    for entry in split_lines(&state.stderr_buffer) {
        // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
        let formatted = match entry {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            Ok(line) => format!("  {line}\n"),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" <{err:#}>\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            Err(err) => format!("  <{err:#}>\n"),
        };
        terminal
            .write_all(color.red(&formatted).as_bytes())
            .map_err(TypedError::Io)?;
    }
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    Ok(())
}
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`

/// Print captured bytes line-by-line in plain mode, colouring stderr
/// red while leaving stdout uncoloured.
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
fn emit_plain_lines(
    terminal: &mut File,
    bytes: &[u8],
    _display: &str,
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    stream: StdStream,
    color: ColorPolicy,
) -> Result<(), TypedError> {
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    for entry in split_lines(bytes) {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "<{bar} {pct}% {}/{}  p50={p50:.0?}  p95={p95:.0?}  cov={cov_int}.{cov_frac}%>",
        let formatted = match entry {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" {line}\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            Ok(line) => format!("  {line}\n"),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(" <{err:#}>\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            Err(err) => format!("  <{err:#}>\n"),
        };
        let styled = match stream {
            StdStream::Stdout => formatted,
            StdStream::Stderr => color.red(&formatted),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "<{bar} {pct}% {}/{} p50={p50:.0?} p95={p95:.0?}>",
        };
        terminal
            .write_all(styled.as_bytes())
            .map_err(TypedError::Io)?;
    }
    Ok(())
}

/// Iterate over non-empty lines of UTF-8 in `bytes`.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "<{pct}% {}/{} p50={p50:.0?}>",
///
/// On valid UTF-8, yields `Ok(line)` for each non-empty `\n`-split
/// line. On invalid UTF-8, yields a single `Err` containing the
/// failed-byte count, then terminates — the caller is responsible
/// for surfacing the failure (e.g. by writing a diagnostic marker
/// to the terminal) instead of silently dropping the output. The
/// previous contract, which silently dropped non-UTF-8 output, has
/// been replaced because it concealed real test output from the
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{pct}% {}/{}>", snap.done, snap.total)`; use a memory-mapped, reused-buffer, or borrowed alternative
/// operator without any visible signal.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{pct}%>")`; use a memory-mapped, reused-buffer, or borrowed alternative
fn split_lines(bytes: &[u8]) -> impl Iterator<Item = Result<&str>> {
    let (text, parse_err) = match str::from_utf8(bytes) {
        Ok(text) => (text, None),
        Err(err) => ("", Some(err)),
    };
    let byte_len = bytes.len();
    parse_err
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        .map(move |err| {
            // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
            Err(err).with_context(|| {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("split_lines: bytes are not valid UTF-8 ({byte_len} bytes suppressed)")`; use a memory-mapped, reused-buffer, or borrowed alternative
                format!("split_lines: bytes are not valid UTF-8 ({byte_len} bytes suppressed)")
            })
        })
        .into_iter()
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{runtime:<RUNTIME_PREFIX_WIDTH$}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        .chain(text.split('\n').filter(|line| !line.is_empty()).map(Ok))
}

/// Replace `dst` with the last complete (non-empty) line in `bytes`,
/// truncated to [`HINT_MAX_WIDTH`] characters.
fn update_last_line(dst: &mut String, bytes: &[u8]) {
    let Ok(text) = str::from_utf8(bytes) else {
        return;
    };
    for line in text.split('\n') {
        if !line.is_empty() {
            dst.clear();
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{elapsed_text}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
            dst.extend(line.chars().take(HINT_MAX_WIDTH));
        }
    }
}

/// Append every complete, non-empty line in `bytes` to `dst`, oldest
/// first. Used to maintain `TestState::recent_output` for the live
/// streaming of test stdio under the running status row.
fn append_complete_lines(dst: &mut Vec<String>, bytes: &[u8]) {
    let Ok(text) = str::from_utf8(bytes) else {
        return;
    };
    for line in text.split('\n') {
        if !line.is_empty() {
            // TODO(lint/no-to-string): owned-string conversion via `line.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            dst.push(line.to_owned());
        }
    }
}

/// Render a horizontal progress bar of `width` characters showing
/// `done / total` filled. Solid block `█` for filled cells, light shade
/// `░` for empty. Used by [`bench_progress_trailing`] for the inline
/// trailing-block bar.
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn bar_render(done: usize, total: usize, width: usize) -> Result<String> {
    if width == 0 {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(String::new());
    }
    let filled = if total == 0 {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{prefix}{pad} {display}",
        0_usize
    } else {
        done.checked_mul(width)
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{prefix}{tag} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            .ok_or_else(|| anyhow!("bar: width overflow"))?
            .checked_div(total)
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .ok_or_else(|| anyhow!("bar: zero total"))?
            .min(width)
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity( width
    let mut out = String::with_capacity(
        width
            .checked_add(2)
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .ok_or_else(|| anyhow!("bar: capacity overflow"))?,
    );
    out.push('[');
    for _ in 0..filled {
        out.push('\u{2588}');
    }
    for _ in filled..width {
        out.push('\u{2591}');
    }
    out.push(']');
    Ok(out)
}

/// Build the trailing `<…>` block that follows a `[BENCH]` running
/// row. The block adapts to the available terminal width so a narrow
/// terminal still shows a useful summary instead of letting the row
/// wrap (which would corrupt the live-region geometry).
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
///
/// Width thresholds (the `cols` here is the full terminal width, so
/// the trailing budget is reduced internally by the runtime+tag
/// prefix overhead):
/// - `cols ≥ 100`: progress bar + percent + done/total + p50 + p95 + cov
/// - `cols ≥  80`: progress bar + percent + done/total + p50 + p95
/// - `cols ≥  60`: percent + done/total + p50
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// - `cols ≥  50`: percent + done/total
/// - else:         percent only (`<42%>`)
///
/// `cov` is silently dropped when non-finite (n < 2 or mean = 0).
#[doc(hidden)]
#[inline]
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
pub fn bench_progress_trailing(
    snap: &ProgressSnapshot,
    cols: usize,
    _elapsed: Duration,
) -> Result<String> {
    let pct = if snap.total == 0 {
        0_usize
    } else {
        snap.done
            .checked_mul(100)
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .ok_or_else(|| anyhow!("bench progress: pct overflow"))?
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `state .recent_output
            .checked_div(snap.total)
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .ok_or_else(|| anyhow!("bench progress: zero total"))?
    };
    let bar = bar_render(snap.done, snap.total, 10)?;
    if let Some(cov_permille) = snap.cov_permille.filter(|_| cols >= 100) {
        // cov_permille = cov × 1000; we render cov × 100 with one
        // decimal, i.e. cov_permille / 10 . cov_permille % 10.
        let cov_int = cov_permille
            .checked_div(10_u16)
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .ok_or_else(|| anyhow!("bench progress: cov division"))?;
        let cov_frac = cov_permille
            .checked_rem(10_u16)
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .ok_or_else(|| anyhow!("bench progress: cov remainder"))?;
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "<{bar} {pct}% {}/{}  p50={p50:.0?}  p95={p95:.0?}  cov={cov_int}.{cov_frac}%>",
        return Ok(format!(
            "<{bar} {pct}% {}/{}  p50={p50:.0?}  p95={p95:.0?}  cov={cov_int}.{cov_frac}%>",
            snap.done,
            snap.total,
            p50 = snap.p50,
            // TODO(lint/shared-error-types): error type `Vec<String>` is returned by 5 functions; give each function its own error type and wrap shared causes as variants
            p95 = snap.p95,
        ));
    }
    if cols >= 80 {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "<{bar} {pct}% {}/{} p50={p50:.0?} p95={p95:.0?}>",
        return Ok(format!(
            "<{bar} {pct}% {}/{} p50={p50:.0?} p95={p95:.0?}>",
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            snap.done,
            snap.total,
            p50 = snap.p50,
            p95 = snap.p95,
        ));
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    }
    if cols >= 60 {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "<{pct}% {}/{} p50={p50:.0?}>",
        return Ok(format!(
            "<{pct}% {}/{} p50={p50:.0?}>",
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            snap.done,
            snap.total,
            p50 = snap.p50,
        ));
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    }
    if cols >= 50 {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{pct}% {}/{}>", snap.done, snap.total)`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(format!("<{pct}% {}/{}>", snap.done, snap.total));
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{pct}%>")`; use a memory-mapped, reused-buffer, or borrowed alternative
    Ok(format!("<{pct}%>"))
}

// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Build the live-region status row for a running test. Public for
/// in-tree integration tests that want to pin the "row never wraps"
/// invariant against synthetic widths; production callers go through
/// the `Drawer` which queries the terminal via [`terminal_width`].
#[doc(hidden)]
#[inline]
// TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
pub fn running_line(
    runtime: &str,
    state: &TestState,
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    color: ColorPolicy,
    cols: usize,
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
) -> Result<String> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{runtime:<RUNTIME_PREFIX_WIDTH$}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let prefix = format!("{runtime:<RUNTIME_PREFIX_WIDTH$}");
    let label = match &state.kind {
        TestStateKind::Running => StatusLabel::Run,
        TestStateKind::Bench {
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            snapshot: _snapshot,
        } => StatusLabel::Bench,
    };
    let tag = render_status_tag(label, color);
    let elapsed = state.started_at.elapsed();
    let trailing = match &state.kind {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        TestStateKind::Running => {
            let elapsed_text = fmt_duration(elapsed)?;
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{elapsed_text}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
            format!("<{elapsed_text}>")
        }
        TestStateKind::Bench { snapshot } => bench_progress_trailing(snapshot, cols, elapsed)?,
    };
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    // Clip `display` so the rendered row stays *strictly* inside
    // `cols` (we leave 1 col slack at the right edge): a row that
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    // ends exactly at `cols` chars can still wrap on terminals with
    // DECAWM (auto-wrap) on, because the cursor sits "in" the right
    // margin and the implicit newline lands one row down. The
    // tracked `last_live_rows` would then undercount by 1 and the
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    // cursor-up clear would strand the wrap-overflow row in the
    // user's scrollback as a stale `[RUN]` stripe.
    let display = {
        let raw = qualified_test_name(state.module_path, state.test_name);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$}{bars}", "", width = indent_width)`; use a memory-mapped, reused-buffer, or borrowed alternative
        let prefix_visible = prefix.chars().count();
        let trailing_visible = trailing.chars().count();
        let budget = match fit(
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:.0?} … {:.0?}", snap.min, snap.max)`; use a memory-mapped, reused-buffer, or borrowed alternative
            cols,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$}{axis_text}", "", width = indent_width)`; use a memory-mapped, reused-buffer, or borrowed alternative
            &[
                1, // 1 col of right-edge slack
                prefix_visible,
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![color.dim(&bars_line), color.dim(&axis_line)]`; use a memory-mapped, reused-buffer, or borrowed alternative
                STATUS_TAG_WIDTH,
                1, // space between tag and display
                MIN_TRAILING_PAD,
                trailing_visible,
            ],
        ) {
            Fit::Budget(budget) => budget,
            Fit::Overflow => 0, // clipped to nothing
        };
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        clip_to_cols(&raw, budget)
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{prefix}{pad} {display}",
    let lhs_naked = format!(
        // TODO(lint/no-to-string): owned-string conversion via `text.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        "{prefix}{pad} {display}",
        pad = " ".repeat(STATUS_TAG_WIDTH),
    );
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{prefix}{tag} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let lhs_rendered = format!("{prefix}{tag} {display}");
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `text.chars().take(take).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    Ok(render_line(
        &lhs_naked,
        &lhs_rendered,
        &trailing,
        match fit(cols, &[1]) {
            Fit::Budget(term_cols) => term_cols,
            Fit::Overflow => 0,
            // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
        },
    )?)
}

/// Lines emitted below a running test's status row — the test's
/// stdout/stderr appearing live, in source order. The drawer clears
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{runtime:<RUNTIME_PREFIX_WIDTH$}")`; use a memory-mapped, reused-buffer, or borrowed alternative
/// + repaints these every 50ms tick alongside the status row.
///
/// Two soft caps keep the live region inside the viewport so the
/// cursor-up clear escape can actually reach what we painted:
/// - vertical: at most `terminal_height - LIVE_REGION_RESERVED_ROWS`
///   lines (showing the most recent tail when capped);
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{phase_word} {}", normalize_module_path(lifecycle.suite))`; use a memory-mapped, reused-buffer, or borrowed alternative
/// - horizontal: each line truncated to `terminal_width` chars so it
///   doesn't wrap onto a second viewport row.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{elapsed:.2?}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Without these bounds the row count we track in `last_live_rows`
/// stops matching the actual viewport rows occupied by the paint —
/// the overflow scrolls permanently into scrollback and leaves stale
/// stripes in the user's scroll history.
#[doc(hidden)]
#[inline]
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
pub fn running_output_lines(
    state: &TestState,
    color: ColorPolicy,
    cols: usize,
    height: usize,
) -> Result<Vec<String>, TypedError> {
    if state.recent_output.is_empty() {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(Vec::new());
    }
    let cap_rows = match fit(height, &[LIVE_REGION_RESERVED_ROWS]) {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{prefix}{pad} {display}",
        Fit::Budget(rows) => rows,
        Fit::Overflow => 0, // clipped to nothing
    };
    // 1 col of right-edge slack — same DECAWM defence as
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{prefix}{tag} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    // `running_line`'s display clip.
    let line_budget = match fit(cols, &[1]) {
        Fit::Budget(budget) => budget,
        Fit::Overflow => 0, // clipped to nothing
    };
    // Skip the head so only the most recent `cap_rows` lines are painted.
    // The subtrahend is clamped to the buffer length, so the subtraction
    // never underflows and the `ok_or` guard is unreachable in practice.
    let len = state.recent_output.len();
    let skip = len
        .checked_sub(len.min(cap_rows))
        .ok_or(TypedError::Offset)?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `state .recent_output
    Ok(state
        .recent_output
        .iter()
        .skip(skip)
        .map(|line| color.dim(&clip_to_cols(line, line_budget)))
        .collect())
}

/// Mini-histogram rows painted under a `[BENCH]` status row: a row
/// of `▁▂▃▄▅▆▇█` block-drawing chars (one per histogram bin, scaled
// TODO(lint/no-to-string): owned-string conversion via `"rudzio-output-drawer".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// to bin height) plus an axis row showing the rendered range
/// `min … max`.
///
/// Same vertical-budget contract as [`running_output_lines`]: caller
/// passes `height_budget` (rows still available below the running
/// row + any stdout lines), this function returns at most 2 rows and
/// nothing when there isn't room. Each row is prefixed with the
/// runtime+tag indent so the histogram visually nests under the
/// test name, and clipped to `cols-1` (DECAWM rule) so a paint never
/// strands a wrap-overflow row in scrollback.
#[doc(hidden)]
#[inline]
// TODO(lint/shared-error-types): error type `Vec<String>` is returned by 5 functions; give each function its own error type and wrap shared causes as variants
pub fn bench_histogram_lines(
    snap: &ProgressSnapshot,
    color: ColorPolicy,
    cols: usize,
    height_budget: usize,
) -> Result<Vec<String>> {
    if height_budget < 2 || cols < 20 || snap.done == 0 || snap.max == snap.min {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(Vec::new());
    }
    let max_count = match snap.histogram.iter().copied().max() {
        Some(max_count) if max_count > 0 => max_count,
        // Empty or all-zero histogram: nothing to render.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        Some(_) | None => return Ok(Vec::new()),
    };
    let indent_width = RUNTIME_PREFIX_WIDTH
        .checked_add(STATUS_TAG_WIDTH)
        .and_then(|value| value.checked_add(1))
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        .ok_or_else(|| anyhow!("histogram: indent width overflow"))?;
    let line_budget = match fit(cols, &[1]) {
        Fit::Budget(budget) => budget,
        // No columns at all; clipped to nothing.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        Fit::Overflow => return Ok(Vec::new()),
    };
    let body_budget = match fit(line_budget, &[indent_width]) {
        Fit::Budget(budget) => budget,
        // Histogram doesn't fit; clipped to nothing.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        Fit::Overflow => return Ok(Vec::new()),
    };
    let bars_width = body_budget.min(HISTOGRAM_BUCKETS);
    if bars_width == 0 {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(Vec::new());
    }
    let levels: [char; 8] = [
        '\u{2581}', '\u{2582}', '\u{2583}', '\u{2584}', '\u{2585}', '\u{2586}', '\u{2587}',
        '\u{2588}',
    ];
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut bars = String::new();
    for col in 0..bars_width {
        let bin = col
            .checked_mul(HISTOGRAM_BUCKETS)
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .ok_or_else(|| anyhow!("histogram: bin overflow"))?
            .checked_div(bars_width)
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .ok_or_else(|| anyhow!("histogram: zero bars width"))?
            .min(HISTOGRAM_BUCKETS - 1);
        let count = snap
            .histogram
            .get(bin)
            .copied()
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .ok_or_else(|| anyhow!("histogram: bin {bin} out of range"))?;
        if count == 0 {
            bars.push(' ');
        } else {
            let scaled = count
                .checked_mul(8)
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                .ok_or_else(|| anyhow!("histogram: level overflow"))?
                .checked_div(max_count)
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                .ok_or_else(|| anyhow!("histogram: zero max count"))?
                // A non-empty bin always draws at least the lowest glyph.
                .clamp(1, 8);
            let level = scaled
                .checked_sub(1)
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                .ok_or_else(|| anyhow!("histogram: scaled count underflow"))?;
            let level_index = usize::try_from(level)
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                .map_err(|_parse_error| anyhow!("histogram: level {level} does not fit usize"))?;
            let glyph = levels
                .get(level_index)
                .copied()
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                .ok_or_else(|| anyhow!("histogram: level {level} out of range"))?;
            bars.push(glyph);
        }
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$}{bars}", "", width = indent_width)`; use a memory-mapped, reused-buffer, or borrowed alternative
    let bars_line_raw = format!("{:width$}{bars}", "", width = indent_width);
    let bars_line = clip_to_cols(&bars_line_raw, line_budget);

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:.0?} … {:.0?}", snap.min, snap.max)`; use a memory-mapped, reused-buffer, or borrowed alternative
    let axis_text = format!("{:.0?} … {:.0?}", snap.min, snap.max);
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{:width$}{axis_text}", "", width = indent_width)`; use a memory-mapped, reused-buffer, or borrowed alternative
    let axis_line_raw = format!("{:width$}{axis_text}", "", width = indent_width);
    let axis_line = clip_to_cols(&axis_line_raw, line_budget);

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![color.dim(&bars_line), color.dim(&axis_line)]`; use a memory-mapped, reused-buffer, or borrowed alternative
    Ok(vec![color.dim(&bars_line), color.dim(&axis_line)])
}

/// Clip `s` to `cols` visible characters; appends `…` when truncated
/// so the user can see the line was cut. `s` is expected to be raw
/// (no embedded ANSI escapes) — colour wrapping happens by the
/// caller after the clip.
fn clip_to_cols(text: &str, cols: usize) -> String {
    if cols == 0 {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return String::new();
    }
    let count = text.chars().count();
    if count <= cols {
        // TODO(lint/no-to-string): owned-string conversion via `text.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return text.to_owned();
    }
    let Some(take) = cols.checked_sub(1) else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return String::new();
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `text.chars().take(take).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: String = text.chars().take(take).collect();
    out.push('\u{2026}');
    out
}

/// Build the live-region status row for an in-flight suite setup or
/// teardown.
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
fn lifecycle_line(
    runtime: &str,
    lifecycle: &SlotLifecycle,
    color: ColorPolicy,
    cols: usize,
) -> Result<String, TypedError> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{runtime:<RUNTIME_PREFIX_WIDTH$}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let prefix = format!("{runtime:<RUNTIME_PREFIX_WIDTH$}");
    let tag = render_status_tag(StatusLabel::Run, color);
    let phase_word = match lifecycle.kind {
        LifecyclePhase::Setup => "setup",
        LifecyclePhase::Teardown => "teardown",
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{phase_word} {}", normalize_module_path(lifecycle.suite))`; use a memory-mapped, reused-buffer, or borrowed alternative
    let raw_display = format!("{phase_word} {}", normalize_module_path(lifecycle.suite));
    let elapsed = lifecycle.started_at.elapsed();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("<{elapsed:.2?}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let trailing = format!("<{elapsed:.2?}>");
    let prefix_visible = prefix.chars().count();
    let trailing_visible = trailing.chars().count();
    let budget = match fit(
        cols,
        &[
            1, // DECAWM right-edge slack
            prefix_visible,
            STATUS_TAG_WIDTH,
            1,
            MIN_TRAILING_PAD,
            trailing_visible,
        ],
    ) {
        Fit::Budget(budget) => budget,
        Fit::Overflow => 0, // clipped to nothing
    };
    let display = clip_to_cols(&raw_display, budget);
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{prefix}{pad} {display}",
    let lhs_naked = format!(
        "{prefix}{pad} {display}",
        pad = " ".repeat(STATUS_TAG_WIDTH),
    );
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{prefix}{tag} {display}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let lhs_rendered = format!("{prefix}{tag} {display}");
    render_line(
        &lhs_naked,
        &lhs_rendered,
        &trailing,
        match fit(cols, &[1]) {
            Fit::Budget(term_cols) => term_cols,
            Fit::Overflow => 0,
        },
    )
}

/// Spawn the drawer thread. Returns the join handle; the caller
/// (the [`crate::output::CaptureGuard`]) is responsible for joining
/// it during its drop.
///
/// # Errors
///
/// Returns an error when the OS refuses to spawn the named drawer
/// thread (e.g. resource exhaustion).
#[inline]
pub fn spawn_drawer(drawer: Drawer) -> IoResult<JoinHandle<Result<()>>> {
    thread::Builder::new()
        // TODO(lint/no-to-string): owned-string conversion via `"rudzio-output-drawer".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .name("rudzio-output-drawer".to_owned())
        .spawn(move || drawer.run())
}
