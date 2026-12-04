//! Interleaves panicking and passing tests to verify:
//!   - panic isolation works for every panic, not just the first;
//!   - tests within a runtime group run sequentially in source order
//!     (the macro expands to `#(#test_executions)*` awaited one at a time);
//!   - the final summary counts across multiple panics are correct.

use rudzio::common::context::Suite;
use rudzio::common::context::Test;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.

// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
#[expect(
    clippy::unnecessary_wraps,
    reason = "this fixture interleaves panicking and passing tests; the panicking bodies diverge so their anyhow::Result<()> wrappers are statically unreachable, and the framework requires the test fn signature to return anyhow::Result<()>"
)]
#[rudzio::suite([
    (
        runtime = Multithread::new,
        suite = Suite,
        test = Test,
    ),
])]
mod tests {
    use super::Test;

    #[rudzio::test]
    fn step_1_pass(_ctx: &Test) -> anyhow::Result<()> {
        Ok(())
    }
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.

    #[rudzio::test]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        clippy::panic,
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        reason = "this fixture interleaves panicking and passing tests to verify panic isolation works for every panic, not just the first; the body must panic to exercise that path"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn step_2_panic(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        panic!("first planned panic");
    }

    #[rudzio::test]
    fn step_3_pass(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
        Ok(())
    }

    #[rudzio::test]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
    #[expect(
        clippy::panic,
        reason = "this fixture interleaves panicking and passing tests to verify panic isolation works for every panic, not just the first; the body must panic to exercise that path"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn step_4_panic(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        panic!("second planned panic");
    }

    #[rudzio::test]
    fn step_5_pass(_ctx: &Test) -> anyhow::Result<()> {
        Ok(())
    }
}

#[rudzio::main]
fn main() {}
