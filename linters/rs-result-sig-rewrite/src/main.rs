//! `rs-result-sig-rewrite` CLI shell.
//!
//! Thin wrapper around `rs_result_sig_rewrite::transform`. Parses
//! flags, reads the target file, runs the transformer, emits either a
//! diff (default `--dry-run`) or writes the result back when the user
//! pairs `--write` with `--confirm-write`.
//!
//! Exit codes:
//! - `0` — transformation produced output (or nothing to do).
//! - `1` — argument or IO error, or `--write` without
//!   `--confirm-write`, or unknown flag.
//! - `2` — `syn` could not parse the source file.
//! - `3` — transformer encountered an unsupported case (currently
//!   only `const fn`) that requires human review.

use std::env;
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use rs_result_sig_rewrite::{TransformOutcome, render_diff, transform_with_options};

/// Parsed command-line flags.
struct Cli {
    file: String,
    dry_run: bool,
    write: bool,
    confirm_write: bool,
    pub_only: bool,
}

impl Cli {
    const fn empty() -> Self {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        Self {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            file: String::new(),
            dry_run: true,
            write: false,
            confirm_write: false,
            pub_only: false,
        }
    }
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
}

// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn parse_cli(args: &[String]) -> Result<Cli, String> {
    let mut cli = Cli::empty();
    let mut idx = 0;
    while idx < args.len() {
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        let Some(arg) = args.get(idx) else { break };
        match arg.as_str() {
            // TODO(lint/no-to-string): owned-string conversion via `"--file requires a value".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            "--file" => {
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                let value_idx = idx.saturating_add(1);
                let Some(value) = args.get(value_idx) else {
                    // TODO(lint/no-to-string): owned-string conversion via `"--file requires a value".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    return Err("--file requires a value".to_owned());
                };
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                cli.file = value.clone();
                idx = value_idx;
            }
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("unknown flag {other:?}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            "--dry-run" => cli.dry_run = true,
            "--write" => {
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                cli.write = true;
                cli.dry_run = false;
            }
            // TODO(lint/no-to-string): owned-string conversion via `"--file <PATH> is required".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            "--confirm-write" => cli.confirm_write = true,
            "--pub-only" => cli.pub_only = true,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("unknown flag {other:?}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            other => return Err(format!("unknown flag {other:?}")),
        }
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        idx = idx.saturating_add(1);
    }
    if cli.file.is_empty() {
        // TODO(lint/no-to-string): owned-string conversion via `"--write requires --confirm-write".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-to-string): owned-string conversion via `"--file <PATH> is required".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return Err("--file <PATH> is required".to_owned());
    }
    if !Path::new(&cli.file).is_absolute() {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "--file requires an absolute path, got {path:?}",
        return Err(format!(
            "--file requires an absolute path, got {path:?}",
            path = cli.file,
        ));
    }
    if cli.write && !cli.confirm_write {
        // TODO(lint/no-to-string): owned-string conversion via `"--write requires --confirm-write".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return Err("--write requires --confirm-write".to_owned());
    }
    Ok(cli)
}

// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn run() -> ExitCode {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `env::args().skip(1).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let argv: Vec<String> = env::args().skip(1).collect();
    let cli = match parse_cli(&argv) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rs-result-sig-rewrite: {e}");
            return ExitCode::from(1);
        }
    };

    eprintln!("processing {file}", file = cli.file);

    let source = match fs::read_to_string(&cli.file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("rs-result-sig-rewrite: read failed: {path}: {e}", path = cli.file);
            return ExitCode::from(1);
        }
    };
// TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)

    let outcome: TransformOutcome = match transform_with_options(&source, cli.pub_only) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("rs-result-sig-rewrite: {e}");
            return ExitCode::from(2);
        }
    };

    for line in &outcome.logs {
        eprintln!("{line}");
    }

    if cli.write {
        if outcome.new_source == source {
            eprintln!("rs-result-sig-rewrite: no changes; file untouched");
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        } else if let Err(e) = fs::write(&cli.file, &outcome.new_source) {
            eprintln!("rs-result-sig-rewrite: write failed: {path}: {e}", path = cli.file);
            return ExitCode::from(1);
        }
    } else {
        // Dry-run: emit the diff to stdout.
        let diff = render_diff(&source, &outcome.new_source);
        print!("{diff}");
    }

    eprintln!(
        "rs-result-sig-rewrite: {t} fns transformed, {s} skipped, {h} hazard TODOs inserted, {c} FIXME callsites flagged",
        t = outcome.transformed,
        s = outcome.skipped,
        h = outcome.hazard_todos,
        c = outcome.fixme_callsites,
    );

    ExitCode::from(outcome.exit_code)
}

fn main() -> ExitCode {
    run()
}
