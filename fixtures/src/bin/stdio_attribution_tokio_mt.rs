//! Asserts rudzio captures stdout/stderr per test, attributes each
//! stream to the originating test in the output, and surfaces panic
//! messages to stderr.
//!
//! Three tests print distinct markers; the panicking one additionally
//! aborts via `panic!` with a unique message. The integration test
//! scrapes the binary's combined output and checks:
//!   - every per-test marker appears exactly where expected;
//!   - the panic message appears in the failing test's block, not
//!     alpha's or beta's.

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
        clippy::print_stdout,
        clippy::print_stderr,
        clippy::unnecessary_wraps,
        reason = "this fixture asserts rudzio attributes captured stdout/stderr to the originating test; the integration test greps the combined binary output for these per-test markers, so println!/eprintln! are the deliberate channels and the framework requires the test fn signature to return anyhow::Result<()>"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn alpha(_ctx: &Test) -> anyhow::Result<()> {
        println!("alpha_stdout_line_1");
        println!("alpha_stdout_line_2");
        println!("alpha_stdout_line_3");
        eprintln!("alpha_stderr_line_1");
        eprintln!("alpha_stderr_line_2");
        eprintln!("alpha_stderr_line_3");
        Ok(())
    }
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.

    #[rudzio::test]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        clippy::print_stdout,
        clippy::print_stderr,
        clippy::unnecessary_wraps,
        reason = "this fixture asserts rudzio attributes captured stdout/stderr to the originating test; the integration test greps the combined binary output for these per-test markers, so println!/eprintln! are the deliberate channels and the framework requires the test fn signature to return anyhow::Result<()>"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn beta(_ctx: &Test) -> anyhow::Result<()> {
        println!("beta_stdout_line_1");
        println!("beta_stdout_line_2");
        println!("beta_stdout_line_3");
        eprintln!("beta_stderr_line_1");
        eprintln!("beta_stderr_line_2");
        eprintln!("beta_stderr_line_3");
        Ok(())
        // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    }

    #[rudzio::test]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        clippy::panic,
        clippy::print_stdout,
        clippy::print_stderr,
        reason = "this fixture asserts rudzio attributes the panic message to the failing test (not the surrounding alpha/beta); the panic! is the test scenario being exercised and println!/eprintln! emit the markers the integration test greps"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn gamma_panics(_ctx: &Test) -> anyhow::Result<()> {
        println!("gamma_stdout_line_1");
        println!("gamma_stdout_line_2");
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        println!("gamma_stdout_line_3");
        eprintln!("gamma_stderr_line_1");
        eprintln!("gamma_stderr_line_2");
        eprintln!("gamma_stderr_line_3");
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        panic!("gamma_panic_message_line_1\ngamma_panic_message_line_2")
    }
}

#[rudzio::main]
fn main() {}
