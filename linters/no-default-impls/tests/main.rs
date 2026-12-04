//! ndjson conversion tests for no-default-impls.

use rudzio::common::context::{Suite, Test};
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;

#[path = "../src/hit.rs"]
mod hit;

#[rudzio::main]
fn main() {}

#[rudzio::suite([
    (runtime = Multithread::new, suite = Suite, test = Test),
])]
mod tests {
    use std::path::PathBuf;

    use super::Test;
    use super::hit::{Hit, HitKind, to_findings};

    #[rudzio::test]
    async fn derive_and_manual_serialize_full_shape(_ctx: &Test) -> anyhow::Result<()> {
        let hits = [
            // TODO(lint/no-to-string): owned-string conversion via `"Foo".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            Hit { path: PathBuf::from("src/a.rs"), line: 3, kind: HitKind::Derive },
            // TODO(lint/no-to-string): owned-string conversion via `"Foo".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            Hit { path: PathBuf::from("src/b.rs"), line: 9, kind: HitKind::ManualImpl("Foo".to_owned()) },
        ];
        let lines: Vec<String> = to_findings(&hits)?
            .iter()
            .map(|f| f.to_line())
            .collect::<Result<_, _>>()?;
        anyhow::ensure!(lines == [
            r#"{"file":"src/a.rs","line":3,"ruleId":"no-default-impls","message":"`#[derive(Default)]` — drop the derive and add an explicit `empty()` / `new(...)` constructor; if it's an enum, callers pick a variant explicitly."}"#,
            r#"{"file":"src/b.rs","line":9,"ruleId":"no-default-impls","message":"manual `impl Default for Foo` — remove and replace with explicit `empty()` / `new(...)` constructor."}"#,
        ]);
        Ok(())
    }

    #[rudzio::test]
    async fn zero_line_hit_errors(_ctx: &Test) -> anyhow::Result<()> {
        let hits = [Hit { path: PathBuf::from("a.rs"), line: 0, kind: HitKind::Derive }];
        anyhow::ensure!(to_findings(&hits).is_err());
        Ok(())
    }
}
