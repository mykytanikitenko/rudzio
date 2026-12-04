//! Covers every return shape `#[rudzio::test]` accepts. Regression guard
//! for the claim that `#[test]` can be swapped with `#[rudzio::test]`
//! verbatim without the user thinking about `Result`: bare `fn` bodies
//! (no return) and `-> ()` bodies both type-check and run. The trait
//! doing the lifting is `rudzio::IntoRudzioResult` at
//! `src/test_case.rs:IntoRudzioResult`, invoked by the suite codegen at
//! `macro-internals/src/suite_codegen.rs`.

use std::future::ready;
// TODO(lint/no-std-io): forbidden `use std::io::Error as IoError;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-std-io): forbidden `use std::io::Error as IoError;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io::Error as IoError;

// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::common::context::Suite;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;

/// Compute one plus one; the `bare_sync_void` test asserts the result
/// equals two. Wrapping the arithmetic in a function lets the
/// `assert_eq!` arms come from distinct call sites, keeping the
/// `clippy::eq_op` and `clippy::default_numeric_fallback` lints quiet
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
/// while still exercising the bare-`fn`-with-no-return signature.
const fn one_plus_one() -> u32 {
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    1_u32.saturating_add(1_u32)
}

#[rudzio::suite([
    (
        runtime = Multithread::new,
        suite = Suite,
        test = Test,
    ),
])]
mod tests {
    use super::{IoError, one_plus_one, ready};

    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    // Implicit `()` return, zero args. The shape a user coming from
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    // stock libtest writes.
    #[rudzio::test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn bare_sync_void() {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
        assert_eq!(one_plus_one(), 2_u32, "1 + 1 must equal 2");
    }

    // Explicit `-> ()` return, zero args.
    #[rudzio::test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn explicit_unit_return() {}

    // Async + implicit `()` return, zero args — the `#[tokio::test]`
    // shape without the macro having to rewrite anything.
    #[rudzio::test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    async fn bare_async_void() {
        ready(()).await;
    }

    // Result-returning bodies continue to work — the trait dispatch
    // handles both arms of the `IntoRudzioResult` trait.
    #[rudzio::test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    async fn result_returning() -> Result<(), IoError> {
        Ok(())
    }

    // Result with a Display-but-not-Error type survives through
    // `box_error`. `String` satisfies the Display bound.
    #[rudzio::test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
    async fn result_display_only() -> Result<(), String> {
        Ok(())
    }
}

#[rudzio::main]
fn main() {}
