//! Exact plain-mode runner-summary parsing and assertion helpers.
//!
//! Every test that spawns a child test binary (a standalone
//! `#[rudzio::main]` fixture, or a nested `cargo rudzio test`) and
//! inspects its output must assert the runner's *exact* result — not a
//! loose `contains("N passed")` or `>= N`. The fixture-isolation bug
//! (a fixture running the entire registry instead of its own tests)
//! slipped past loose assertions; these helpers make any leak or lost
//! test fail loudly.
//!
//! # Output format assumed
//!
//! The parser targets rudzio's **plain pretty** output (what a child
//! binary emits when stdout is a pipe / `CI` is set / `--output=plain`),
//! which is the mode every fixture and spec runs under via
//! `Command::output()` + `NO_COLOR=1`. The two shapes consumed are:
//!
//! * the summary line:
//!   `test result: {ok|FAILED}. {passed} passed; {failed} failed; \
//!   {panicked} panicked; {timed_out} timed out; {cancelled} cancelled; \
//!   {ignored} ignored; {teardown_failed} teardown failed; 0 measured; \
//!   {total} total; {filtered_out} filtered out; finished in {elapsed}`
//! * per-test result lines: `[{TAG}]    {qualified::name}    <runtime, elapsed>`
//!   where `TAG` ∈ `OK`, `FAIL`, `PANIC`, `TIMEOUT`, `CANCEL`,
//!   `IGNORE`, `BENCH`, `SETUP`, `HANG`. Suite lifecycle lines render
//!   as `setup <suite>` / `teardown <suite>` with the same tags and are
//!   excluded from the test-name set.

use std::process::Output;

use anyhow::{Context as _, Result};

/// Result-line status tags the runner paints. `SETUP` is the per-test
/// context-failure tag (distinct from the `setup <suite>` lifecycle
/// lines this filter excludes).
const STATUS_TAGS: &[&str] = &[
    "OK", "FAIL", "PANIC", "TIMEOUT", "CANCEL", "IGNORE", "BENCH", "SETUP", "HANG",
];

/// Exact counters from a plain-mode `test result: …` summary line.
///
/// No `Default` impl exists: a caller must name every field, so a
/// counter that should be non-zero can never silently fall back to
/// zero via `..Default::default()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunSummary {
    /// Tests cancelled before completion.
    pub cancelled: usize,
    /// Tests that failed (assertion / `Err`) or whose per-test context
    /// (`Suite::context`) returned `Err` — both land in `failed`.
    pub failed: usize,
    /// Tests filtered out by a CLI filter (always `0` when no filter
    /// is passed).
    pub filtered_out: usize,
    /// Tests skipped via `#[ignore]`.
    pub ignored: usize,
    /// Benchmark count — always `0` in plain mode (the runner prints
    /// the literal `0 measured`), kept for shape-completeness.
    pub measured: usize,
    /// Tests that panicked.
    pub panicked: usize,
    /// Tests that passed.
    pub passed: usize,
    /// Combined suite-level + per-test teardown failures.
    pub teardown_failed: usize,
    /// Tests that exceeded their timeout.
    pub timed_out: usize,
    /// Total tests considered, including ignored.
    pub total: usize,
}

/// Builder for [`RunSummary`] that refuses to build unless every counter
/// was set explicitly: a counter that should be non-zero can never
/// silently fall back to zero.
#[derive(Debug, Clone, Copy)]
pub struct RunSummaryBuilder {
    /// Cancelled counter, unset until [`Self::cancelled`].
    cancelled: Option<usize>,
    /// Failed counter, unset until [`Self::failed`].
    failed: Option<usize>,
    /// Filtered-out counter, unset until [`Self::filtered_out`].
    filtered_out: Option<usize>,
    /// Ignored counter, unset until [`Self::ignored`].
    ignored: Option<usize>,
    /// Measured counter, unset until [`Self::measured`].
    measured: Option<usize>,
    /// Panicked counter, unset until [`Self::panicked`].
    panicked: Option<usize>,
    /// Passed counter, unset until [`Self::passed`].
    passed: Option<usize>,
    /// Teardown-failed counter, unset until [`Self::teardown_failed`].
    teardown_failed: Option<usize>,
    /// Timed-out counter, unset until [`Self::timed_out`].
    timed_out: Option<usize>,
    /// Total counter, unset until [`Self::total`].
    total: Option<usize>,
}

impl RunSummaryBuilder {
    /// Finish the summary.
    ///
    /// # Errors
    ///
    /// Fails naming the first counter that was never set.
    #[inline]
    // TODO(lint/shared-error-types): error type `RunSummary` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/shared-error-types): error type `RunSummary` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
    pub fn build(self) -> Result<RunSummary> {
        Ok(RunSummary {
            cancelled: self
                .cancelled
                .ok_or_else(|| anyhow::anyhow!("RunSummary builder: `cancelled` was never set"))?,
            failed: self
                .failed
                .ok_or_else(|| anyhow::anyhow!("RunSummary builder: `failed` was never set"))?,
            filtered_out: self.filtered_out.ok_or_else(|| {
                anyhow::anyhow!("RunSummary builder: `filtered_out` was never set")
            })?,
            ignored: self
                .ignored
                .ok_or_else(|| anyhow::anyhow!("RunSummary builder: `ignored` was never set"))?,
            measured: self
                .measured
                .ok_or_else(|| anyhow::anyhow!("RunSummary builder: `measured` was never set"))?,
            panicked: self
                .panicked
                .ok_or_else(|| anyhow::anyhow!("RunSummary builder: `panicked` was never set"))?,
            passed: self
                .passed
                .ok_or_else(|| anyhow::anyhow!("RunSummary builder: `passed` was never set"))?,
            teardown_failed: self.teardown_failed.ok_or_else(|| {
                anyhow::anyhow!("RunSummary builder: `teardown_failed` was never set")
            })?,
            timed_out: self
                .timed_out
                .ok_or_else(|| anyhow::anyhow!("RunSummary builder: `timed_out` was never set"))?,
            total: self
                .total
                .ok_or_else(|| anyhow::anyhow!("RunSummary builder: `total` was never set"))?,
        })
    }

    /// Set the cancelled counter.
    #[inline]
    #[must_use]
    pub const fn cancelled(mut self, count: usize) -> Self {
        self.cancelled = Some(count);
        self
    }

    /// Start a builder with every counter unset.
    const fn empty() -> Self {
        Self {
            cancelled: None,
            failed: None,
            filtered_out: None,
            ignored: None,
            measured: None,
            panicked: None,
            passed: None,
            teardown_failed: None,
            timed_out: None,
            total: None,
        }
    }

    /// Set the failed counter.
    #[inline]
    #[must_use]
    pub const fn failed(mut self, count: usize) -> Self {
        self.failed = Some(count);
        self
    }

    /// Set the filtered-out counter.
    #[inline]
    #[must_use]
    pub const fn filtered_out(mut self, count: usize) -> Self {
        self.filtered_out = Some(count);
        self
    }

    /// Set the ignored counter.
    #[inline]
    #[must_use]
    pub const fn ignored(mut self, count: usize) -> Self {
        self.ignored = Some(count);
        self
    }

    /// Set the measured counter.
    #[inline]
    #[must_use]
    pub const fn measured(mut self, count: usize) -> Self {
        self.measured = Some(count);
        self
    }

    /// Set the panicked counter.
    #[inline]
    #[must_use]
    pub const fn panicked(mut self, count: usize) -> Self {
        self.panicked = Some(count);
        self
    }

    /// Set the passed counter.
    #[inline]
    #[must_use]
    pub const fn passed(mut self, count: usize) -> Self {
        self.passed = Some(count);
        self
    }

    /// Set the teardown-failed counter.
    #[inline]
    #[must_use]
    pub const fn teardown_failed(mut self, count: usize) -> Self {
        self.teardown_failed = Some(count);
        self
    }

    /// Set the timed-out counter.
    #[inline]
    #[must_use]
    pub const fn timed_out(mut self, count: usize) -> Self {
        self.timed_out = Some(count);
        self
    }

    /// Set the total counter.
    #[inline]
    #[must_use]
    pub const fn total(mut self, count: usize) -> Self {
        self.total = Some(count);
        self
    }
}

impl RunSummary {
    /// Start a [`RunSummaryBuilder`]; every counter must be set before
    /// [`RunSummaryBuilder::build`] succeeds.
    #[inline]
    #[must_use]
    pub const fn builder() -> RunSummaryBuilder {
        RunSummaryBuilder::empty()
    }
}

/// Merge a child's stdout and stderr into one lossy string — the
/// runner prints the summary and result lines to stdout, while some
/// diagnostics land on stderr, so exact-summary lookups scan the union.
#[inline]
#[must_use]
pub fn combined_output(output: &Output) -> String {
    let mut buf = String::from_utf8_lossy(&output.stdout).into_owned();
    buf.push_str(&String::from_utf8_lossy(&output.stderr));
    buf
}

/// Parse the plain-mode summary counters from `output`.
///
/// `output` is the combined (stdout + stderr) text of a child run.
/// The first `test result:` line is parsed.
///
/// # Errors
///
/// Fails loudly when no summary line is present, or when any counter
/// is missing or not a non-negative integer — never returns a
/// partially-filled summary.
// TODO(lint/shared-error-types): error type `RunSummary` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
#[inline]
// TODO(lint/shared-error-types): error type `RunSummary` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
pub fn parse_summary(output: &str) -> Result<RunSummary> {
    let tail = summary_tail(output)?;
    RunSummary::builder()
        .passed(counter(tail, "passed")?)
        .failed(counter(tail, "failed")?)
        .panicked(counter(tail, "panicked")?)
        .timed_out(counter(tail, "timed out")?)
        .cancelled(counter(tail, "cancelled")?)
        .ignored(counter(tail, "ignored")?)
        .teardown_failed(counter(tail, "teardown failed")?)
        .measured(counter(tail, "measured")?)
        .total(counter(tail, "total")?)
        .filtered_out(counter(tail, "filtered out")?)
        .build()
}

/// Assert that `output`'s summary counters equal `expected` exactly.
///
/// # Errors
///
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
/// Fails when the summary cannot be parsed or any counter differs.
#[inline]
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing runner summary from:\n{output}")`; use a memory-mapped, reused-buffer, or borrowed alternative
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
pub fn assert_summary(output: &str, expected: RunSummary) -> Result<()> {
    let actual =
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing runner summary from:\n{output}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        parse_summary(output).with_context(|| format!("parsing runner summary from:\n{output}"))?;
    anyhow::ensure!(
        actual == expected,
        "runner summary mismatch.\n  expected: {expected:?}\n  actual:   {actual:?}\n--- output ---\n{output}",
    );
    Ok(())
}

/// Assert that `output` reports exactly the given set of executed test
/// names — nothing missing, nothing extra, no foreign names.
///
/// `expected` is the full list of executed test names *with
/// multiplicity*: a test that runs once under each of two runtimes is
/// listed twice. The comparison is order-independent and
/// multiplicity-sensitive, so a lost test, a leaked test, and a
/// double-executed test all fail.
///
/// Names are compared by their qualified form (`module::path::test`),
/// extracted from every `[{TAG}]` result line. Suite `setup`/`teardown`
/// lifecycle lines are excluded.
///
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
/// # Errors
// TODO(lint/no-implicit-alloc): implicit heap allocation via `output .lines()
///
/// Fails when the executed-name multiset differs from `expected`.
#[inline]
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
pub fn assert_exact_test_names(output: &str, expected: &[&str]) -> Result<()> {
    // TODO(lint/no-to-string): owned-string conversion via `(*name).to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `expected.iter().map(|name| (*name).to_owned()).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `output .lines()
    let mut actual: Vec<String> = output
        .lines()
        .filter_map(test_name_from_result_line)
        .collect();
    actual.sort();
    // TODO(lint/no-to-string): owned-string conversion via `(*name).to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `expected.iter().map(|name| (*name).to_owned()).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let mut wanted: Vec<String> = expected.iter().map(|name| (*name).to_owned()).collect();
    wanted.sort();
    anyhow::ensure!(
        actual == wanted,
        "executed-test-name set mismatch.\n  expected: {wanted:?}\n  actual:   {actual:?}\n--- output ---\n{output}",
    );
    Ok(())
}

/// Locate the first `test result:` line and return the counter tail —
/// the text after the `ok.` / `FAILED.` label.
fn summary_tail(output: &str) -> Result<&str> {
    let line = output
        .lines()
        .find(|candidate| candidate.contains("test result:"))
        .ok_or_else(|| anyhow::anyhow!("no `test result:` summary line in output"))?;
    let after_label = line
        .trim()
        .strip_prefix("test result:")
        .ok_or_else(|| anyhow::anyhow!("summary line lacks `test result:` prefix: {line:?}"))?
        .trim();
    let (_verdict, tail) = after_label
        .split_once('.')
        .ok_or_else(|| anyhow::anyhow!("summary line lacks `ok.`/`FAILED.` label: {line:?}"))?;
    // TODO(lint/shared-error-types): error type `usize` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
    Ok(tail.trim())
}

/// Extract one counter by its full key from the summary tail
/// (`"3 passed; 0 failed; …; finished in 1.2s"`). Each `key value`
/// pair is `split(';')`; the key is everything after the first space
/// in each segment, so multi-word keys (`timed out`, `teardown
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("summary counter `{key}` has non-integer value `{number:?}`")`; use a memory-mapped, reused-buffer, or borrowed alternative
/// failed`, `filtered out`) match exactly and single-word keys never
/// collide with them.
// TODO(lint/shared-error-types): error type `usize` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
fn counter(tail: &str, key: &str) -> Result<usize> {
    for segment in tail.split(';') {
        let Some((number, rest_key)) = segment.trim().split_once(' ') else {
            continue;
        };
        if rest_key.trim() == key {
            return number.trim().parse::<usize>().with_context(|| {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("summary counter `{key}` has non-integer value `{number:?}`")`; use a memory-mapped, reused-buffer, or borrowed alternative
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                format!("summary counter `{key}` has non-integer value `{number:?}`")
            });
        }
    }
    anyhow::bail!("summary tail is missing the `{key}` counter: {tail}")
}

/// Extract the qualified test name from a `[{TAG}] {name} <…>` result
/// line, skipping suite `setup`/`teardown` lifecycle lines and any
/// non-result line. Returns `None` for lines that are not per-test
/// result lines.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn test_name_from_result_line(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    let after_bracket = trimmed.strip_prefix('[')?;
    let (tag, rest) = after_bracket.split_once(']')?;
    if !STATUS_TAGS.contains(&tag) {
        return None;
    // TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    }
    let display = rest.trim();
    // Suite lifecycle lines (`[OK] setup <suite>` / `[OK] teardown
    // <suite>`) carry a status tag but are not test bodies.
    if display.starts_with("setup ") || display.starts_with("teardown ") {
        return None;
    }
    // The trailing `<runtime, elapsed>` block always follows the name.
    let name = display.split('<').next()?.trim();
    if name.is_empty() {
        None
    } else {
        // TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Some(name.to_owned())
    }
}
