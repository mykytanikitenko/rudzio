//! Shared snapshot harness for the rs-result-sig-rewrite integration
//! tests. Each test file pulls this in via `mod common;` so cargo
//! does not promote it to its own test crate. Single entry point —
//! splitting `run_case` from `run_case_with_exit` would make one of
//! them dead-code in every test binary that doesn't call it, and the
//! workspace forbids `#[allow(dead_code)]`.

use rs_result_sig_rewrite::{TransformOutcome, transform};

/// Run `transform` on `input` and assert the result equals `expected`
/// byte-for-byte AND that the suggested process exit code matches
/// `expected_exit`. On either mismatch, prints both sides for
/// inspection then panics. Returns the outcome so callers can layer
/// additional assertions (log counts, FIXME markers, etc.).
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
pub fn run_case(input: &str, expected: &str, expected_exit: u8) -> TransformOutcome {
    // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
    let outcome = match transform(input) {
        Ok(o) => o,
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        Err(e) => panic!("transform errored: {e}"),
    };
    if outcome.new_source != expected {
        eprintln!("--- expected ({} bytes) ---", expected.len());
        eprintln!("{expected}");
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        eprintln!("--- actual ({} bytes) ---", outcome.new_source.len());
        eprintln!("{out}", out = outcome.new_source);
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        eprintln!("--- end ---");
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        panic!("transform output did not match expected fixture");
    }
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    assert_eq!(
        outcome.exit_code, expected_exit,
        "exit code mismatch: got {got}, expected {want}",
        got = outcome.exit_code,
        want = expected_exit,
    );
    outcome
}
