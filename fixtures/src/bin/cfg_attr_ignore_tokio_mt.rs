//! A `#[cfg_attr(cond, ignore)]` on a test fn must be respected when `cond`
//! is true. `all()` is vacuously true and `any()` is vacuously false, so this
//! fixture deterministically exercises both the ignored and the run path
//! without a toggled feature.

use rudzio::common::context::{Suite, Test};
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
mod tests {
    use super::Test;

    // `all()` is always true → this test is always ignored.
    #[cfg_attr(all(), ignore = "always ignored via cfg_attr(all())")]
    #[rudzio::test]
    async fn cfg_attr_ignored(_ctx: &Test) -> anyhow::Result<()> {
        Ok(())
    }

    // `any()` is always false → the `ignore` never applies, so the test runs.
    #[cfg_attr(any(), ignore)]
    #[rudzio::test]
    async fn cfg_attr_runs(_ctx: &Test) -> anyhow::Result<()> {
        Ok(())
    }
}

#[rudzio::main]
fn main() {}
