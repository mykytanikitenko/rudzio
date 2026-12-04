//! Module A: contributes its own suite to the distributed test slice.
//!
//! Included from the `multi_file_suite` binary via `#[path]` so tokens defined
//! here register into `rudzio::TEST_TOKENS` alongside tokens from sibling
//! modules. A single `rudzio::run()` call in the binary drives them all.

use rudzio::common::context::Suite;
use rudzio::common::context::Test;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;

#[rudzio::suite([
    (
        runtime = Multithread::new,
        suite = Suite,
        test = Test,
    ),
])]
pub mod tests_a {
    use super::Test;

    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[rudzio::test]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "this fixture exercises distributed-slice token registration across multiple files; tests simply pass and the framework requires the test fn signature to return anyhow::Result<()>"
    )]
    fn module_a_first(_ctx: &Test) -> anyhow::Result<()> {
        Ok(())
    }
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.

    #[rudzio::test]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "this fixture exercises distributed-slice token registration across multiple files; tests simply pass and the framework requires the test fn signature to return anyhow::Result<()>"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn module_a_second(_ctx: &Test) -> anyhow::Result<()> {
        Ok(())
    }
}
