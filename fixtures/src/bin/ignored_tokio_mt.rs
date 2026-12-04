use rudzio::common::context::Suite;
use rudzio::common::context::Test;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.

// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
#[expect(
    clippy::unnecessary_wraps,
    reason = "this fixture asserts #[ignore]'d tests never run; the ignored bodies diverge so their anyhow::Result<()> wrappers are statically unreachable, and the framework requires the test fn signature to return anyhow::Result<()>"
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
    fn runs(_ctx: &Test) -> anyhow::Result<()> {
        Ok(())
    }

    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[rudzio::test]
    #[ignore = "this fixture asserts the runner skips #[ignore]'d tests; the body would panic if it ever ran"]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    #[expect(
        clippy::panic,
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        reason = "this fixture asserts #[ignore]'d tests never execute; the body panics so any regression that runs the ignored test is loudly observable"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn ignored_bare(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        panic!("must not run")
        // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    }

    #[rudzio::test]
    #[ignore = "takes too long"]
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
    #[expect(
        clippy::panic,
        reason = "this fixture asserts #[ignore]'d tests never execute; the body panics so any regression that runs the ignored test is loudly observable"
    )]
    // TODO(lint/shared-error-types): error type `()` is returned by 122 functions; give each function its own error type and wrap shared causes as variants
    fn ignored_with_reason(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/panic-macros): `panic!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        panic!("must not run")
    }
}

#[rudzio::main]
fn main() {}
