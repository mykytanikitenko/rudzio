use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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
    use rudzio::context::Test as _;

    use super::{Arc, AtomicBool, Ordering, Test};

    #[rudzio::test]
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Arc::new(AtomicBool::new(false))`; use a memory-mapped, reused-buffer, or borrowed alternative
    async fn spawn_awaits_result(ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Arc::new(AtomicBool::new(false))`; use a memory-mapped, reused-buffer, or borrowed alternative
        let ran = Arc::new(AtomicBool::new(false));
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let marker = Arc::clone(&ran);
        let handle = ctx.spawn(async move {
            marker.store(true, Ordering::SeqCst);
            42_u32
        });
        let value = handle.await?;
        if value != 42_u32 {
            anyhow::bail!("unexpected spawn result: {value}");
        }
        if !ran.load(Ordering::SeqCst) {
            anyhow::bail!("spawn body never ran");
        }
        Ok(())
    }

    #[rudzio::test]
    fn cancel_token_is_child(ctx: &Test) -> anyhow::Result<()> {
        if ctx.cancel_token().is_cancelled() {
            anyhow::bail!("per-test cancel token was already cancelled");
        }
        Ok(())
    }
}

#[rudzio::main]
fn main() {}
