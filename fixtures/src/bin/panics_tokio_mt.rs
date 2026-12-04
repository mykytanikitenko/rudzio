//! Reproduces the panic-in-test bug.
//!
//! Expected behavior (how `#[test]` / other test harnesses handle this):
//!   - `before_panic` runs and passes
//!   - `panics` panics and is recorded as 1 panicked test
//!   - `after_panic` still runs and passes
//!   - summary: passed=2, panicked=1, total=3
//!
//! Actual behavior today:
//!   The macro imports `FutureExt` but never calls `catch_unwind`, so the
//!   panic unwinds the entire runtime thread. `after_panic` never executes
//!   and the partial summary computed inside `rt.block_on` is lost.

use rudzio::common::context::Test;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;

#[rudzio::suite([
    (
        runtime = Multithread::new,
        suite = rudzio::common::context::Suite,
        test = rudzio::common::context::Test,
    ),
])]
mod tests {
    use super::Test;

    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[rudzio::test]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "this fixture asserts panic-in-test isolation by sandwiching a panicking test between two passing ones; the surrounding pass tests must succeed without doing anything else, and the framework requires the test fn signature to return anyhow::Result<()>"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn before_panic(_ctx: &Test) -> anyhow::Result<()> {
        Ok(())
    }
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.

    #[rudzio::test]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        clippy::panic,
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        reason = "this fixture deliberately triggers a panic to verify the runner isolates it (records 1 panicked test) and continues running subsequent tests; panicking is the test scenario being exercised"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn panics(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
        panic!("intentional panic to exercise the isolation bug");
    }

    #[rudzio::test]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "this fixture asserts panic-in-test isolation by sandwiching a panicking test between two passing ones; the surrounding pass tests must succeed without doing anything else, and the framework requires the test fn signature to return anyhow::Result<()>"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn after_panic(_ctx: &Test) -> anyhow::Result<()> {
        Ok(())
    }
}

#[rudzio::main]
fn main() {}
