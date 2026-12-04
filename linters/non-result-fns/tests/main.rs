//! ndjson conversion tests for non-result-fns.

use rudzio::common::context::{Suite, Test};
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;

#[path = "../src/ndjson.rs"]
mod ndjson;

#[rudzio::main]
fn main() {}

#[rudzio::suite([
    (runtime = Multithread::new, suite = Suite, test = Test),
])]
mod tests {
    use super::Test;
    use super::ndjson::{Breakdown, Site, to_finding};

    #[rudzio::test]
    async fn finding_serializes_full_shape(_ctx: &Test) -> anyhow::Result<()> {
        let hazards = Breakdown {
            unwrap: 1,
            expect: 2,
            silencing: 3,
            arithmetic: 4,
            indexing: 5,
            panic_macros: 6,
            numeric_cast: 7,
            masking_arith: 8,
        };
        let finding = to_finding(&Site {
            path: "src/a.rs",
            line: 42,
            qualified_path: "rudzio::a::f",
            return_type: "()",
            hazards: &hazards,
        })?;
        anyhow::ensure!(
            finding.to_line()?
                == r#"{"file":"src/a.rs","line":42,"ruleId":"non-result-fns","message":"non-Result fn `rudzio::a::f` -> () has 36 hazard op(s) (unwrap=1 expect=2 silencing=3 arith=4 index=5 panic=6 cast=7 masking-arith=8) — return Result and propagate, or justify in allowlist.toml"}"#
        );
        Ok(())
    }

    #[rudzio::test]
    async fn zero_line_is_error(_ctx: &Test) -> anyhow::Result<()> {
        let hazards = Breakdown {
            unwrap: 1, expect: 0, silencing: 0, arithmetic: 0,
            indexing: 0, panic_macros: 0, numeric_cast: 0, masking_arith: 0,
        };
        let result = to_finding(&Site {
            path: "a.rs", line: 0, qualified_path: "f", return_type: "()", hazards: &hazards,
        });
        anyhow::ensure!(result.is_err());
        Ok(())
    }
}
