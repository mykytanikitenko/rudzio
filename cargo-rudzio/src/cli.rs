//! Cargo-style command-line parsing for `cargo rudzio test`.
//!
//! Lives in the library (rather than `main.rs`) so integration tests can
//! drive each parser directly with synthetic argv slices and assert the
//! consumed-vs-forwarded split is correct for every flag spelling.
//!
//! The composition entry point is [`parse_test_args`]: it threads the
//! per-flag parsers in a fixed order and returns a structured result so
//! `run_test` can wire selectors into the `Plan` without re-parsing.

use std::error::Error as StdError;
use std::fmt;
use std::num::TryFromIntError;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

#[cfg(any(test, rudzio_test))]
use rudzio::common::context::{Suite, Test};
#[cfg(any(test, rudzio_test))]
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;

/// Filters applied to the aggregator's `Plan` BEFORE the binary is built.
///
/// Field order encodes the application order in `run_test`: paths
/// restrict first, packages narrow further, excludes drop last.
#[derive(Debug)]
#[non_exhaustive]
pub struct PlanFilters {
    /// Cargo package names to drop from the workspace member set
    /// (`--exclude <NAME>`, exact match, repeatable).
    pub exclude_packages: Vec<String>,
    /// Cargo package names to keep in the aggregator's member set
    /// (`-p`/`--package <NAME>`, exact match, repeatable).
    pub include_packages: Vec<String>,
    /// Path roots; only members whose manifest dir sits under one of
    /// these survive (positional path arg that resolves to a directory).
    pub include_paths: Vec<PathBuf>,
    /// `[[test]]` binary names to keep (`--test <NAME>`, repeatable).
    /// Members whose `test_files` all fall outside this set get their
    /// `test_files` filtered to empty, so the aggregator skips them.
    /// Empty = no filter applied (every binary included). Honors
    /// the cargo CLI surface that `parse_target_selection_flags`
    /// previously consumed-and-warned. Bug #3 fix.
    pub include_test_binaries: Vec<String>,
}

impl PlanFilters {
    /// Empty filter set — every workspace member passes through.
    #[inline]
    #[must_use]
    pub const fn empty() -> Self {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        Self {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            exclude_packages: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            include_packages: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            include_paths: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            include_test_binaries: Vec::new(),
        }
    }
}

/// Structured result of parsing a `cargo rudzio test` argv tail.
///
/// Splits the input into Plan filters (consumed locally to narrow the
/// aggregator) and runner args (forwarded verbatim to the rudzio test
/// binary after `--`).
#[derive(Debug)]
#[non_exhaustive]
pub struct ParsedTestArgs {
    /// Cargo-test-compat flags that rudzio silently accepts because
    /// the requested behaviour is already a rudzio default
    /// (`--workspace`, `--all`, `--nocapture`, `--show-output`,
    /// `--no-fail-fast`). Recorded in original input order so debug
    /// tooling, integration tests, and a future verbose mode can
    /// surface "we saw this flag and intentionally did nothing with
    /// it" without spamming stderr on every invocation.
    pub compat_consumed: Vec<String>,
    /// Plan-shaping selectors consumed by `cargo-rudzio` itself.
    pub filters: PlanFilters,
    /// Cargo build-graph args spliced into the spawned `cargo
    /// run`/`cargo build` invocation BEFORE the `--` separator (so
    /// they shape the build, not the runner). Order is preserved
    /// from the user's original argv; the user's flag spelling
    /// (space vs equals form) is preserved verbatim.
    pub forwarded_cargo_args: Vec<String>,
    /// Cargo target-selection flags consumed but not honoured. The
    /// aggregator is one binary, so per-target selection has no
    /// rudzio analog. The caller emits one consolidated stderr warning
    /// listing these so the user knows their flag was a no-op rather
    /// than silently honoured.
    pub ignored_target_flags: Vec<String>,
    /// `--manifest-path PATH` if the user pointed cargo-rudzio at a
    /// workspace other than CWD. `None` means "use CWD". Repeated
    /// occurrences resolve last-wins, mirroring cargo's own behaviour.
    pub manifest_path: Option<PathBuf>,
    /// `--no-run` was passed: build the aggregator binary but skip
    /// running it (mirrors `cargo test --no-run`).
    pub no_run: bool,
    /// Args forwarded verbatim to the rudzio runner after `--`.
    pub runner_args: Vec<String>,
}

impl ParsedTestArgs {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    /// Empty parse result — equivalent to passing no args at all.
    #[inline]
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    #[must_use]
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    pub const fn empty() -> Self {
        Self {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            compat_consumed: Vec::new(),
            filters: PlanFilters::empty(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            forwarded_cargo_args: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            ignored_target_flags: Vec::new(),
            manifest_path: None,
            no_run: false,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            runner_args: Vec::new(),
        }
    }
}

/// Why a runner's exit status could not be turned into a clean exit code.
#[derive(Debug)]
#[non_exhaustive]
pub enum RunnerExitError {
    /// The raw exit code did not fit in a `u8` after masking.
    CodeOutOfRange(
        /// The raw exit code reported by the OS.
        i32,
        /// The underlying conversion failure.
        // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
        TryFromIntError,
    ),
    /// The runner was terminated by a signal (e.g. SIGABRT from
    /// `[profile.*] panic = "abort"`); the top-level handler must
    /// propagate the abnormal termination by aborting rather than
    /// reporting a clean exit.
    SignalTerminated,
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Display for RunnerExitError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            Self::CodeOutOfRange(code, source) => {
                write!(f, "runner exit code {code} does not fit in a u8: {source}")
            }
            Self::SignalTerminated => write!(f, "runner was terminated by a signal"),
        }
    }
}

impl StdError for RunnerExitError {
    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::CodeOutOfRange(_, source) => Some(source),
            Self::SignalTerminated => None,
        }
    }
}

/// Translate a runner's raw `ExitStatus::code()` into a process exit code.
///
/// A `Some` code is reduced to its low byte, matching what the OS
/// reports for exit codes >= 256.
///
/// # Errors
///
/// [`RunnerExitError::SignalTerminated`] when `code` is `None` (the
/// runner was killed by a signal on Unix; the caller must abort rather
/// than mask that as a clean `exit 1`, Bug #4).
/// [`RunnerExitError::CodeOutOfRange`] if the masked code does not fit in a `u8`.
#[inline]
pub fn runner_exit(code: Option<i32>) -> Result<u8, RunnerExitError> {
    let exit_code = code.ok_or(RunnerExitError::SignalTerminated)?;
    u8::try_from(exit_code & 0xFF_i32)
        .map_err(|source| RunnerExitError::CodeOutOfRange(exit_code, source))
}

/// Build the argv we hand to `cargo` for the aggregator invocation.
///
/// Under v2 (Option B-json, per PLAN.md Decisions Log [C1]), there is
/// EXACTLY ONE cargo subprocess per `cargo rudzio test` invocation:
///
/// `cargo build --workspace --bins --manifest-path X <forwarded_cargo_args> --message-format=json-render-diagnostics`.
///
/// `--workspace --bins` is mandatory: bridge `[[bin]]` entries sit in
/// sibling workspace packages that are NOT in the aggregator runner's
/// dep graph. Without `--workspace --bins`, bridge bins are never
/// built and `env!("CARGO_BIN_EXE_<n>")` paths (emitted by bridge
/// build.rs) point at files cargo never produces. With it, every
/// workspace bin is compiled once by ONE cargo invocation — no
/// nested cargo, no cascade.
///
/// `--message-format=json-render-diagnostics` keeps human-friendly
/// diagnostics on stderr while emitting machine-readable artifact
/// records on stdout. Cargo-rudzio parses the stream to extract the
// TODO(lint/shared-error-types): error type `Vec<String>` is returned by 5 functions; give each function its own error type and wrap shared causes as variants
/// `rudzio-auto-runner` artifact path, then directly execs the runner
/// (no second cargo subprocess). Auto-injection of `--message-format`
/// is skipped when the user already supplied one (last-wins would
/// also work, but skipping keeps the spawned argv clean).
///
/// Runner args (the part after `--`) and `--no-run` are NOT encoded
/// in this argv; they're consumed by `main.rs::run_test` after the
/// build completes (it parses the JSON stream, then either execs the
/// runner with `parsed.runner_args` or prints the path for
/// `--no-run`).
#[inline]
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(capacity)`; use a memory-mapped, reused-buffer, or borrowed alternative
// TODO(lint/shared-error-types): error type `Vec<String>` is returned by 5 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-to-string): owned-string conversion via `"build".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
pub fn aggregator_cargo_args(
    // TODO(lint/no-to-string): owned-string conversion via `"--workspace".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    parsed: &ParsedTestArgs,
    // TODO(lint/no-to-string): owned-string conversion via `"--bins".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    manifest: &str,
    // TODO(lint/no-to-string): owned-string conversion via `"--manifest-path".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    panic_overrides: &[String],
    // TODO(lint/no-to-string): owned-string conversion via `manifest.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
) -> Result<Vec<String>> {
    let capacity = parsed
        .forwarded_cargo_args
        // TODO(lint/no-to-string): owned-string conversion via `"--message-format=json-render-diagnostics".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .len()
        .checked_add(8_usize)
        .and_then(|value| value.checked_add(panic_overrides.len()))
        .ok_or_else(|| anyhow::anyhow!("argv capacity overflow computing aggregator cargo args"))?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(capacity)`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut argv = Vec::with_capacity(capacity);
    // TODO(lint/no-to-string): owned-string conversion via `"build".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    argv.push("build".to_owned());
    // TODO(lint/no-to-string): owned-string conversion via `"--workspace".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    argv.push("--workspace".to_owned());
    // TODO(lint/no-to-string): owned-string conversion via `"--bins".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    argv.push("--bins".to_owned());
    // TODO(lint/no-to-string): owned-string conversion via `"--manifest-path".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    argv.push("--manifest-path".to_owned());
    // TODO(lint/no-to-string): owned-string conversion via `manifest.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    argv.push(manifest.to_owned());
    argv.extend(parsed.forwarded_cargo_args.iter().cloned());
    if !user_supplied_message_format(&parsed.forwarded_cargo_args) {
        // TODO(lint/shared-error-types): error type `Vec<String>` is returned by 5 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/no-to-string): owned-string conversion via `"--message-format=json-render-diagnostics".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        argv.push("--message-format=json-render-diagnostics".to_owned());
    }
    argv.extend(panic_overrides.iter().cloned());
    Ok(argv)
}

/// Extract the raw values of every `--config` flag from `forwarded` (the
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// already-parsed build-forwarder args), preserving order and the user's
/// spelling.
///
/// Handles both the space form (`--config <value>`) and the equals form
/// (`--config=<value>`), mirroring how [`parse_build_forwarder_flags`]
/// records them. The returned values are the verbatim `--config` payloads
// TODO(lint/no-to-string): owned-string conversion via `value.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// (`KEY=VALUE` or a config-file path); the caller feeds them to
/// `config_env::resolve` to mirror cargo's highest-precedence `[env]`
/// layer on the directly-exec'd runner.
///
/// # Errors
///
/// Returns an error if advancing the scan index overflows `usize`. This
/// cannot occur for a valid slice, but the overflow is surfaced rather
/// than silently clamped.
#[inline]
// TODO(lint/shared-error-types): error type `Vec<String>` is returned by 5 functions; give each function its own error type and wrap shared causes as variants
pub fn extract_config_values(forwarded: &[String]) -> Result<Vec<String>> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut values = Vec::new();
    let mut idx = 0_usize;
    while let Some(arg) = forwarded.get(idx) {
        if arg == "--config" {
            let next_idx = idx
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("index overflow while scanning `--config`"))?;
            if let Some(value) = forwarded.get(next_idx) {
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                values.push(value.clone());
            }
            idx = next_idx
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("index overflow while scanning `--config`"))?;
        } else if let Some(value) = arg.strip_prefix("--config=") {
            // TODO(lint/no-to-string): owned-string conversion via `value.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            values.push(value.to_owned());
            // TODO(lint/shared-error-types): error type `(Vec<String>, Vec<String>)` is returned by 3 functions; give each function its own error type and wrap shared causes as variants
            idx = idx
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                .checked_add(1)
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                .ok_or_else(|| anyhow::anyhow!("index overflow while scanning `--config=`"))?;
        } else {
            idx = idx
                .checked_add(1)
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                .ok_or_else(|| anyhow::anyhow!("index overflow while scanning forwarded args"))?;
        }
    }
    Ok(values)
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
}
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)

/// Pull `--exclude <name>` / `--exclude=<name>` out of `args`.
///
/// Returns the collected package names and the args list with those
/// entries removed. Mirrors cargo's own `--exclude` semantics:
// TODO(lint/no-to-string): owned-string conversion via `value.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// repeatable, takes one name per occurrence, name match is exact
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
/// against the Cargo package name (hyphenated form). No short form
/// (cargo doesn't define one).
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
///
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
/// Without this consumption, `--exclude` would land in the
/// aggregator's argv where the rudzio runner would warn about an
/// unrecognised flag and treat the package name as a positional
/// substring filter that almost never matches a fully-qualified test.
///
/// # Errors
///
/// Returns an error when `--exclude` is the last arg with no
/// following value, or when the equals form supplies an empty name.
#[inline]
// TODO(lint/shared-error-types): error type `(Vec<String>, Vec<String>)` is returned by 3 functions; give each function its own error type and wrap shared causes as variants
pub fn parse_exclude_filters(args: &[String]) -> Result<(Vec<String>, Vec<String>)> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut excluded = Vec::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut remaining = Vec::new();
    let mut idx = 0_usize;
    while let Some(arg) = args.get(idx) {
        if arg == "--exclude" {
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            let next_idx = idx.saturating_add(1_usize);
            let value = args
                .get(next_idx)
                .ok_or_else(|| anyhow::anyhow!("`{arg}` requires a package name"))?;
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            excluded.push(value.clone());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = next_idx.saturating_add(1_usize);
        } else if let Some(value) = arg.strip_prefix("--exclude=") {
            // TODO(lint/shared-error-types): error type `(Vec<String>, Vec<String>)` is returned by 3 functions; give each function its own error type and wrap shared causes as variants
            if value.is_empty() {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                bail!("`{arg}` requires a non-empty package name");
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            }
            // TODO(lint/no-to-string): owned-string conversion via `value.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            excluded.push(value.to_owned());
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = idx.saturating_add(1_usize);
        } else {
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            remaining.push(arg.clone());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = idx.saturating_add(1_usize);
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        }
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    }
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    Ok((excluded, remaining))
}

/// Pull cargo build-graph forwarder flags out of `args`.
///
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
/// Unit (no value): `-r`/`--release`, `--frozen`, `--locked`,
/// `--offline`, `--keep-going`, `--ignore-rust-version`, `-q`/`--quiet`,
/// `-v`/`--verbose` (repeatable), `--all-features`,
/// `--no-default-features`, `--unit-graph`, `--future-incompat-report`.
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
///
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
/// Value (next-arg or `=value` form): `-F`/`--features`, `--profile`,
/// `--target` (repeatable), `--target-dir`, `-j`/`--jobs`,
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// `--message-format`, `--config` (repeatable), `-Z` (repeatable),
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
/// `--lockfile-path`.
///
/// Forwarded args preserve the user's original spelling (space form
/// vs equals form) so the spawned cargo sees what the user intended,
/// and order is preserved within the consumed slice. The caller
/// splices them into the spawned `cargo` invocation BEFORE the `--`
/// separator (so they shape cargo's build, not the rudzio runner).
///
/// # Errors
///
/// Returns an error when a value flag is the last arg with no
/// following value, or when the equals form supplies an empty value.
#[inline]
// TODO(lint/shared-error-types): error type `(Vec<String>, Vec<String>)` is returned by 3 functions; give each function its own error type and wrap shared causes as variants
pub fn parse_build_forwarder_flags(args: &[String]) -> Result<(Vec<String>, Vec<String>)> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut forwarded = Vec::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut remaining = Vec::new();
    let mut idx = 0_usize;
    while let Some(arg) = args.get(idx) {
        if is_unit_build_flag(arg) {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            forwarded.push(arg.clone());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = idx.saturating_add(1_usize);
        } else if is_value_build_flag(arg) {
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            let next_idx = idx.saturating_add(1_usize);
            let value = args
                .get(next_idx)
                .ok_or_else(|| anyhow::anyhow!("`{arg}` requires a value"))?;
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            forwarded.push(arg.clone());
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            forwarded.push(value.clone());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = next_idx.saturating_add(1_usize);
        } else if let Some(value_pos) = arg.find('=')
            && let Some(head) = arg.get(..value_pos)
            && is_value_build_flag(head)
        {
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            let value = arg.get(value_pos.saturating_add(1_usize)..).unwrap_or("");
            if value.is_empty() {
                bail!("`{head}=` requires a non-empty value");
            }
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            forwarded.push(arg.clone());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = idx.saturating_add(1_usize);
        } else {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            remaining.push(arg.clone());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = idx.saturating_add(1_usize);
        }
    }
    Ok((forwarded, remaining))
}

/// Return `true` if `arg` is a recognised unit (no-value) cargo
/// build-graph forwarder flag.
#[inline]
fn is_unit_build_flag(arg: &str) -> bool {
    matches!(
        arg,
        "-r" | "--release"
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            | "--frozen"
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(args.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
            | "--locked"
            | "--offline"
            | "--keep-going"
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            | "--ignore-rust-version"
            | "-q"
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            | "--quiet"
            | "-v"
            | "--verbose"
            | "--all-features"
            | "--no-default-features"
            | "--unit-graph"
            | "--future-incompat-report"
    )
}

/// Return `true` if `arg` is a recognised value-bearing cargo
/// build-graph forwarder flag (matches the bare flag name; the equals
/// form is detected at the call site by stripping after `=`).
#[inline]
fn is_value_build_flag(arg: &str) -> bool {
    matches!(
        arg,
        "-F" | "--features"
            | "--profile"
            | "--target"
            | "--target-dir"
            | "-j"
            | "--jobs"
            | "--message-format"
            | "--config"
            | "-Z"
            | "--lockfile-path"
    )
}

/// Return `true` if `forwarded` already contains a `--message-format`
/// (any spelling) so the no-run auto-injection can be skipped.
#[inline]
#[must_use]
fn user_supplied_message_format(forwarded: &[String]) -> bool {
    forwarded
        .iter()
        .any(|arg| arg == "--message-format" || arg.starts_with("--message-format="))
}

// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Drop every arg matching one of `flags` from `args`, returning the
/// consumed list (in original input order) and the remaining args.
///
/// Shared engine for silent-consume compat helpers
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
/// (`parse_workspace_flag`, `parse_capture_flags`,
/// `parse_no_fail_fast_flag`). Centralising the loop keeps the
/// "honest no-op" audit trail consistent and lets `parse_test_args`
/// accumulate `compat_consumed` from one place.
#[inline]
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
fn consume_compat_flag(args: &[String], flags: &[&str]) -> (Vec<String>, Vec<String>) {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut consumed = Vec::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(args.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut remaining = Vec::with_capacity(args.len());
    for arg in args {
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        if flags.iter().any(|flag| arg == *flag) {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            consumed.push(arg.clone());
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        } else {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            remaining.push(arg.clone());
        }
    }
    (consumed, remaining)
}

/// Drop `--nocapture` and `--show-output` from `args`.
///
/// Both are libtest stdout/stderr capture toggles. rudzio's structured
/// event output already surfaces test stdout/stderr to the contributor,
/// so there's no rudzio-side knob to flip — but cargo-test users (and
/// AI agents that have memorised cargo-test's flag set) reach for them
/// reflexively, so we accept-and-discard rather than letting them fall
/// through to the runner where they'd warn about an unknown flag.
///
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(args.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Silent consumer (no warning) by design: emitting a "we ignored
/// your flag" message every time would be noise, since the user's
/// intent (see test stdout/stderr) is already satisfied. Each consumed
/// occurrence is recorded on `ParsedTestArgs::compat_consumed` for
/// debug tooling.
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
#[inline]
#[must_use]
pub fn parse_capture_flags(args: &[String]) -> Vec<String> {
    consume_compat_flag(args, &["--nocapture", "--show-output"]).1
}

/// Pull `--manifest-path <PATH>` / `--manifest-path=<PATH>` out of `args`.
///
/// Lets `cargo rudzio test` operate on a workspace other than CWD.
/// Returns the resolved path (or `None` if the flag was absent) and
/// the args list with the flag entries removed. Repeated flags
/// resolve last-wins, mirroring cargo's own semantics.
///
/// # Errors
///
/// Returns an error when `--manifest-path` is the last arg with no
/// following value, or when the equals form supplies an empty path.
#[inline]
pub fn parse_manifest_path_flag(args: &[String]) -> Result<(Option<PathBuf>, Vec<String>)> {
    let mut manifest: Option<PathBuf> = None;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut remaining = Vec::new();
    let mut idx = 0_usize;
    while let Some(arg) = args.get(idx) {
        if arg == "--manifest-path" {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            let next_idx = idx.saturating_add(1_usize);
            let value = args
                .get(next_idx)
                .ok_or_else(|| anyhow::anyhow!("`{arg}` requires a path"))?;
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            manifest = Some(PathBuf::from(value));
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = next_idx.saturating_add(1_usize);
        } else if let Some(value) = arg.strip_prefix("--manifest-path=") {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            if value.is_empty() {
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                bail!("`--manifest-path=` requires a non-empty path");
            }
            manifest = Some(PathBuf::from(value));
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = idx.saturating_add(1_usize);
        } else {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            remaining.push(arg.clone());
            // TODO(lint/no-to-string): owned-string conversion via `value.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = idx.saturating_add(1_usize);
        }
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    }
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    Ok((manifest, remaining))
}

/// Drop `--no-run` from `args` and return whether it was present.
///
/// Mirrors cargo test's `--no-run`: a unit flag (no value), repeatable
/// without semantic effect — present means "build the aggregator
/// binary but don't execute it". Consumed locally because we have to
/// branch from `cargo run` to `cargo build` ourselves; cargo can't see
/// it through the `cargo run` we'd otherwise spawn.
#[inline]
#[must_use]
pub fn parse_no_run_flag(args: &[String]) -> (bool, Vec<String>) {
    let mut found = false;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(args.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut remaining = Vec::with_capacity(args.len());
    for arg in args {
        if arg == "--no-run" {
            found = true;
        } else {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            remaining.push(arg.clone());
        }
    }
    (found, remaining)
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
}

/// Pull `-p <name>` / `-p=<name>` / `--package <name>` / `--package=<name>` out of `args`.
///
/// Returns the collected package names and the args list with those
/// entries removed (so downstream parsing — path restriction, runner
/// forwarding — only ever sees what's left).
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
///
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
/// Mirrors cargo's own `-p` semantics: repeatable, takes one name per
/// occurrence, name match is exact against the Cargo package name
/// (hyphenated form). Without this consumption, `-p` would land in
/// the aggregator's argv where the rudzio runner would warn about an
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
/// unrecognised flag and treat the package name as a positional
/// substring filter that almost never matches a fully-qualified test.
///
/// # Errors
// TODO(lint/no-to-string): owned-string conversion via `value.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
///
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
/// Returns an error when `-p` / `--package` is the last arg with no
/// following value, or when the equals form supplies an empty name.
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
#[inline]
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
pub fn parse_package_filters(args: &[String]) -> Result<(Vec<String>, Vec<String>)> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut packages = Vec::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut remaining = Vec::new();
    let mut idx = 0_usize;
    while let Some(arg) = args.get(idx) {
        if arg == "-p" || arg == "--package" {
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            let next_idx = idx.saturating_add(1_usize);
            let value = args
                .get(next_idx)
                .ok_or_else(|| anyhow::anyhow!("`{arg}` requires a package name"))?;
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            packages.push(value.clone());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = next_idx.saturating_add(1_usize);
        } else if let Some(value) = arg
            .strip_prefix("-p=")
            .or_else(|| arg.strip_prefix("--package="))
        {
            if value.is_empty() {
                bail!("`{arg}` requires a non-empty package name");
            }
            // TODO(lint/no-to-string): owned-string conversion via `value.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            packages.push(value.to_owned());
            // TODO(lint/shared-error-types): error type `(Vec<String>, Vec<String>)` is returned by 3 functions; give each function its own error type and wrap shared causes as variants
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            idx = idx.saturating_add(1_usize);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        } else {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            remaining.push(arg.clone());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = idx.saturating_add(1_usize);
        }
    }
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    Ok((packages, remaining))
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
}

/// Pull `--test <NAME>` / `--test=<NAME>` flags out of `args`.
///
/// Each occurrence appends `NAME` to the returned vector. The
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
/// `parse_target_selection_flags` parser runs AFTER this one, so
/// `--test` is already gone by the time it runs (no double-
/// consumption). Other cargo target flags (`--lib`, `--bin`,
/// `--bench`, etc.) stay for the later parser to consume-and-warn.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{arg} {value}")`; use a memory-mapped, reused-buffer, or borrowed alternative
///
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
/// # Errors
///
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
/// Returns an error when `--test` is the last arg with no following
/// value, or when the equals form supplies an empty name.
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
#[inline]
pub fn parse_test_binary_filter_flag(args: &[String]) -> Result<(Vec<String>, Vec<String>)> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut included = Vec::new();
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut remaining = Vec::new();
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let mut idx = 0_usize;
    while let Some(arg) = args.get(idx) {
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        if arg == "--test" {
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            let next_idx = idx.saturating_add(1_usize);
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            let value = args
                .get(next_idx)
                .ok_or_else(|| anyhow::anyhow!("`--test` requires a target name"))?;
            if value.is_empty() {
                bail!("`--test` requires a non-empty target name");
            }
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            included.push(value.clone());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = next_idx.saturating_add(1_usize);
        } else if let Some(value_pos) = arg.find('=')
            && arg.get(..value_pos) == Some("--test")
        {
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            let value = arg.get(value_pos.saturating_add(1_usize)..).unwrap_or("");
            if value.is_empty() {
                bail!("`--test=` requires a non-empty target name");
            }
            // TODO(lint/no-to-string): owned-string conversion via `value.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "ignored cargo target-selection flags: {joined} (the rudzio aggregator is one binary; \
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            included.push(value.to_owned());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = idx.saturating_add(1_usize);
        } else {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            remaining.push(arg.clone());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = idx.saturating_add(1_usize);
        }
    }
    Ok((included, remaining))
}

/// Pull cargo's per-target selection flags out of `args`.
///
/// Recognised: `--lib`, `--bins`, `--examples`, `--tests`, `--benches`,
/// `--all-targets`, `--doc` (unit flags) and `--bin <NAME>`, `--bin=<NAME>`,
/// `--example <NAME>`, `--example=<NAME>`, `--test <NAME>`, `--test=<NAME>`,
/// `--bench <NAME>`, `--bench=<NAME>` (value flags).
///
/// All are consumed but not honoured — the rudzio aggregator is one
/// binary, so per-target selection has no semantic analog. The
/// returned `Vec<String>` records what was consumed, in input order,
/// so the caller can emit a single consolidated warning rather than a
/// silent no-op (silence here would be confusing: the user thought
/// they were narrowing the run, and got a workspace-wide one
/// instead).
///
/// # Errors
///
/// Returns an error when `--bin` / `--example` / `--test` / `--bench`
/// is the last arg with no following value, or when the equals form
/// supplies an empty name.
#[inline]
// TODO(lint/shared-error-types): error type `(Vec<String>, Vec<String>)` is returned by 3 functions; give each function its own error type and wrap shared causes as variants
pub fn parse_target_selection_flags(args: &[String]) -> Result<(Vec<String>, Vec<String>)> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut consumed = Vec::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut remaining = Vec::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity( workspace_consumed
    let mut idx = 0_usize;
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    while let Some(arg) = args.get(idx) {
        if matches!(
            arg.as_str(),
            "--lib" | "--bins" | "--examples" | "--tests" | "--benches" | "--all-targets" | "--doc"
        ) {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            consumed.push(arg.clone());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = idx.saturating_add(1_usize);
        } else if matches!(arg.as_str(), "--bin" | "--example" | "--bench") {
            // `--test` is parsed earlier by `parse_test_binary_filter_flag`
            // and honored as a Plan filter (Bug #3); this branch only
            // sees the other target-selection value flags.
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            //
            // Bare `--bench` (no following arg, or the next arg is itself
            // a flag) is a VALELESS runner flag, not a per-target selector:
            // the rudzio runner maps `--bench` directly to `BenchMode::Full`
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{arg} {value}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            // (Bug #1). It must pass through to the runner rather than
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // error "`--bench` requires a target name". `--bin`/`--example`
            // remain value-only and still error when the value is missing.
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            let next_idx = idx.saturating_add(1_usize);
            let next = args.get(next_idx);
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            let bare_bench = arg == "--bench" && next.map_or(true, |value| value.starts_with('-'));
            if bare_bench {
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                remaining.push(arg.clone());
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                idx = next_idx;
            } else {
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                let value =
                    next.ok_or_else(|| anyhow::anyhow!("`{arg}` requires a target name"))?;
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{arg} {value}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                consumed.push(format!("{arg} {value}"));
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                idx = next_idx.saturating_add(1_usize);
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            }
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        } else if let Some(value_pos) = arg.find('=') {
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            let head = arg.get(..value_pos).unwrap_or("");
            if matches!(head, "--bin" | "--example" | "--bench") {
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                let value = arg.get(value_pos.saturating_add(1_usize)..).unwrap_or("");
                if value.is_empty() {
                    bail!("`{head}=` requires a non-empty target name");
                }
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                consumed.push(arg.clone());
            } else {
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                remaining.push(arg.clone());
            }
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = idx.saturating_add(1_usize);
        } else {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            remaining.push(arg.clone());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            idx = idx.saturating_add(1_usize);
        }
    }
    Ok((consumed, remaining))
}

// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "ignored cargo target-selection flags: {joined} (the rudzio aggregator is one binary; \
/// Render the consolidated stderr warning for ignored target flags.
///
/// Returns `None` when the input is empty (no warning to emit), so the
/// caller's print site can be a flat `if let Some(msg) =` without
/// needing its own emptiness check. Returning a single multi-line
/// `String` rather than streaming directly keeps the formatter pure
/// and unit-testable.
#[inline]
#[must_use]
pub fn format_target_flag_warning(consumed: &[String]) -> Option<String> {
    if consumed.is_empty() {
        return None;
    }
    let joined = consumed.join(", ");
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "ignored cargo target-selection flags: {joined} (the rudzio aggregator is one binary; \
    Some(format!(
        "ignored cargo target-selection flags: {joined} (the rudzio aggregator is one binary; \
         // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
         per-target selection has no analog — every workspace member's tests will run)"
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    ))
}

/// Compose every `cargo rudzio test` parser into a single structured result.
///
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// `is_dir` is injected so the path-vs-runner split is testable without
/// touching disk. Production callers pass `Path::is_dir`; tests pass a
/// closure that recognises a curated set of paths.
///
/// Parser order is: `--manifest-path` → `-p`/`--package` →
/// `--exclude` → `--no-run` → `--workspace`/`--all` →
/// `--no-fail-fast` → `--nocapture`/`--show-output` →
/// target-selection (`--lib`,
/// `--bin <NAME>`, etc.) → build-graph forwarders (`--release`,
/// `--features`, etc.) → positional paths, with everything else
/// flowing into `runner_args` in original order. Each step operates
/// on what the previous step left behind, so a flag consumed early
/// can never collide with a later one.
///
/// # Errors
///
/// Bubbles errors from any underlying parser (missing values, empty
/// equals-form values).
#[inline]
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity( workspace_consumed
pub fn parse_test_args<F>(args: &[String], is_dir: F) -> Result<ParsedTestArgs>
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
where
    F: Fn(&Path) -> bool,
{
    // `--` is the cargo separator: everything after the first bare `--`
    // belongs to the runner and must be forwarded verbatim, NOT scanned
    // for cargo-rudzio's own filters/forwarders (Bug #1). Without this
    // split, `cargo rudzio test -- --bench` let the trailing `--bench`
    // fall into `parse_target_selection_flags`, which treated it as a
    // value flag and errored "`--bench` requires a target name".
    let (head, runner_tail) = split_runner_tail(args);
    let (manifest_path, after_manifest) = parse_manifest_path_flag(head)?;
    let (include_packages, after_packages) = parse_package_filters(&after_manifest)?;
    let (exclude_packages, after_excludes) = parse_exclude_filters(&after_packages)?;
    let (no_run, after_no_run) = parse_no_run_flag(&after_excludes);
    let (workspace_consumed, after_workspace) =
        consume_compat_flag(&after_no_run, &["--workspace", "--all"]);
    let (no_fail_fast_consumed, after_no_fail_fast) =
        consume_compat_flag(&after_workspace, &["--no-fail-fast"]);
    let (capture_consumed, after_capture) =
        consume_compat_flag(&after_no_fail_fast, &["--nocapture", "--show-output"]);
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity( workspace_consumed
    let mut compat_consumed = Vec::with_capacity(
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        workspace_consumed
            // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            .len()
            .saturating_add(no_fail_fast_consumed.len())
            .saturating_add(capture_consumed.len()),
    );
    compat_consumed.extend(workspace_consumed);
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    compat_consumed.extend(no_fail_fast_consumed);
    compat_consumed.extend(capture_consumed);
    // Bug #3: pull `--test <name>` BEFORE the warn-only target-flag
    // parser so the value reaches the plan as a real filter.
    let (include_test_binaries, after_test_filter) = parse_test_binary_filter_flag(&after_capture)?;
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    let (ignored_target_flags, after_targets) = parse_target_selection_flags(&after_test_filter)?;
    let (forwarded_cargo_args, after_forwarders) = parse_build_forwarder_flags(&after_targets)?;
    let (include_paths, mut runner_args) = split_path_args(&after_forwarders, is_dir);
    runner_args.extend(runner_tail.iter().cloned());
    Ok(ParsedTestArgs {
        compat_consumed,
        filters: PlanFilters {
            exclude_packages,
            include_packages,
            include_paths,
            include_test_binaries,
        },
        forwarded_cargo_args,
        ignored_target_flags,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec!["--release".to_owned()]`; use a memory-mapped, reused-buffer, or borrowed alternative
        manifest_path,
        no_run,
        runner_args,
    })
}
// TODO(lint/no-to-string): owned-string conversion via `"--config".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

// TODO(lint/no-to-string): owned-string conversion via `"profile.dev.panic=\"abort\"".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// Split args at the first bare `--` (cargo's separator) into
/// cargo-rudzio's own argv (before) and the runner's argv (after).
///
// TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
/// Everything before `--` is parsed by the filter/forwarder pipeline;
/// everything after is forwarded verbatim to the runner. The `--` itself
/// is dropped, mirroring cargo: the separator is not passed to the test
/// binary. Returns `(head, tail)`; `tail` is empty when no `--` is present.
#[inline]
// TODO(lint/non-result-fns): non-Result fn `cargo_rudzio::cli::split_runner_tail` -> (& [String] , & [String]) has 3 hazard op(s) (unwrap=0 expect=0 silencing=0 arith=1 index=2 panic=0 cast=0 masking-arith=0) — return Result and propagate, or justify in allowlist.toml
fn split_runner_tail(args: &[String]) -> (&[String], &[String]) {
    match args.iter().position(|arg| arg == "--") {
        // TODO(lint/index-panics): Indexing `args[pos + 1..]` panics on out-of-bounds access. Use `.get()` and handle the `Option`, or check bounds before indexing.
        // TODO(lint/index-panics): Indexing `args[..pos]` panics on out-of-bounds access. Use `.get()` and handle the `Option`, or check bounds before indexing.
        Some(pos) => (&args[..pos], &args[pos + 1..]),
        // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
        None => (args, &[]),
    }
}

/// Drop `--workspace` and its `--all` alias from `args`.
///
/// `cargo rudzio test` already operates on every workspace member by
/// default (the aggregator is built from a workspace-wide `Plan`), so
/// these flags are redundant — but they're the cargo-test invocations
/// most contributors and AI agents reach for first ("run all the
/// tests"). Accepting and discarding them keeps the muscle-memory path
/// from emitting an "unrecognised flag" warning at the runner.
///
/// Silent consumer (no warning): the user got exactly what they asked
/// for, since the flag matches the default behaviour.
#[inline]
#[must_use]
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
pub fn parse_workspace_flag(args: &[String]) -> Vec<String> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    consume_compat_flag(args, &["--workspace", "--all"]).1
}

/// Drop `--no-fail-fast` from `args`.
///
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// In stock cargo test, `--no-fail-fast` keeps cargo running additional
/// test binaries after one has failed; with rudzio every test in the
/// workspace is collected into a single linkme aggregator, so there is
/// no "next binary" to gate on, and rudzio already runs every test it
/// has scheduled regardless of earlier failures. The flag is therefore
/// implicitly satisfied, and we accept-and-discard it the same way as
/// `--workspace` rather than letting it fall through to the runner.
///
/// Silent consumer (no warning): the user got exactly what they asked
/// for, since the flag matches the default behaviour.
#[inline]
#[must_use]
pub fn parse_no_fail_fast_flag(args: &[String]) -> Vec<String> {
    consume_compat_flag(args, &["--no-fail-fast"]).1
}

/// Split positional `cargo rudzio test` args into directory paths
/// (used to restrict the aggregator to a subset of workspace members)
/// and runner-bound args (filters, --skip, etc., forwarded verbatim).
///
/// An arg counts as a path iff it is path-shaped (starts with `./`,
/// `../`, `/`, or is exactly `.` / `..`) AND `is_dir` returns `true`
/// for it. The directory check guards against runner filters that
/// happen to look path-shaped — rudzio test names use `::`, so a real
/// path arg practically must exist as a directory at the time of the
/// run. `is_dir` is injected so tests can drive synthetic paths.
#[inline]
pub fn split_path_args<F>(args: &[String], is_dir: F) -> (Vec<PathBuf>, Vec<String>)
where
    F: Fn(&Path) -> bool,
{
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut paths = Vec::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut runner = Vec::new();
    for arg in args {
        if is_existing_dir_path_arg(arg, &is_dir) {
            paths.push(PathBuf::from(arg));
        } else {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            runner.push(arg.clone());
        }
    }
    (paths, runner)
}

// TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
/// Return `true` iff `arg` looks path-shaped AND `is_dir` accepts it.
// TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
#[inline]
fn is_existing_dir_path_arg<F>(arg: &str, is_dir: &F) -> bool
where
    F: Fn(&Path) -> bool,
{
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    let path_shaped = arg == "."
        || arg == ".."
        || arg.starts_with("./")
        || arg.starts_with("../")
        || arg.starts_with('/');
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    path_shaped && is_dir(Path::new(arg))
}

#[rudzio::suite([
    (runtime = Multithread::new, suite = Suite, test = Test),
])]
#[cfg(any(test, rudzio_test))]
mod tests {
    use super::{ParsedTestArgs, RunnerExitError, Test, aggregator_cargo_args, runner_exit};

    /// `None` (signal-terminated runner) is an error, not a clean exit.
    #[rudzio::test]
    async fn runner_exit_none_is_signal_terminated(_ctx: &Test) -> anyhow::Result<()> {
        let result = runner_exit(None);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec!["--release".to_owned()]`; use a memory-mapped, reused-buffer, or borrowed alternative
        anyhow::ensure!(
            matches!(result, Err(RunnerExitError::SignalTerminated)),
            "signal-terminated runner must be an error, got {result:?}"
        );
        Ok(())
        // TODO(lint/no-to-string): owned-string conversion via `"--config".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    }
    // TODO(lint/no-to-string): owned-string conversion via `"profile.dev.panic=\"abort\"".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

    /// A `Some` code is reduced to its low byte, matching what the OS
    /// reports for exit codes >= 256 (the `u8::try_from` error branch is
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    /// unreachable by construction: `& 0xFF` always yields 0..=255).
    #[rudzio::test]
    async fn runner_exit_code_is_masked_to_low_byte(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(runner_exit(Some(0_i32))?, 0, "clean exit 0 passes through");
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(
            runner_exit(Some(255_i32))?,
            255,
            "max u8 exit passes through"
        );
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(
            runner_exit(Some(256_i32))?,
            0,
            "exit codes >= 256 reduce to their low byte"
        );
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(
            runner_exit(Some(-1_i32))?,
            255,
            "negative exit code reduces to its low byte"
        );
        Ok(())
    }

    /// The aggregator argv is `build --workspace --bins --manifest-path
    /// <manifest>` with forwarded args and `--message-format` spliced in
    /// before the panic-override `--config` tail.
    #[rudzio::test]
    async fn aggregator_cargo_args_builds_argv(_ctx: &Test) -> anyhow::Result<()> {
        let mut parsed = ParsedTestArgs::empty();
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec!["--release".to_owned()]`; use a memory-mapped, reused-buffer, or borrowed alternative
        parsed.forwarded_cargo_args = vec!["--release".to_owned()];
        let argv = aggregator_cargo_args(
            &parsed,
            "/ws/Cargo.toml",
            &[
                // TODO(lint/no-to-string): owned-string conversion via `"--config".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                "--config".to_owned(),
                // TODO(lint/no-to-string): owned-string conversion via `"profile.dev.panic=\"abort\"".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                "profile.dev.panic=\"abort\"".to_owned(),
            ],
        )?;
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(
            argv,
            vec![
                "build",
                "--workspace",
                "--bins",
                "--manifest-path",
                "/ws/Cargo.toml",
                "--release",
                "--message-format=json-render-diagnostics",
                "--config",
                "profile.dev.panic=\"abort\"",
            ],
            "aggregator argv must be `build --workspace --bins --manifest-path` with forwarded args before panic overrides",
        );
        Ok(())
    }
}
