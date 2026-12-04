//! ndjson conversion tests for expect-allow-ban.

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
    use super::ndjson::{ConvertError, OrphanSite, UnmatchedSite, locate_orphan, to_findings};

    const ALLOW: &str = "# header\n[[entry]]\npath = \"a.rs\"\nkey = \"f\"\nkind = \"allow\"\n\n[[entry]]\npath = \"b.rs\"\nkey = \"g\"\nkind = \"expect\"\n";

    #[rudzio::test]
    async fn locate_orphan_returns_one_based_path_line(_ctx: &Test) -> anyhow::Result<()> {
        anyhow::ensure!(locate_orphan(ALLOW, "a.rs", "f") == Some(3));
        anyhow::ensure!(locate_orphan(ALLOW, "b.rs", "g") == Some(8));
        anyhow::ensure!(locate_orphan(ALLOW, "b.rs", "f").is_none());
        Ok(())
    }

    #[rudzio::test]
    async fn unmatched_and_orphan_serialize_full_shape(_ctx: &Test) -> anyhow::Result<()> {
        let lints = vec!["dead_code".to_owned(), "unused".to_owned()];
        let unmatched = [UnmatchedSite { path: "src/x.rs", line: 12, kind: "allow", key: "m::f", lints: &lints }];
        let orphans = [OrphanSite { path: "b.rs", key: "g", kind: "expect" }];
        let lines: Vec<String> = to_findings(&unmatched, &orphans, ALLOW)?
            .iter()
            .map(|f| f.to_line())
            .collect::<Result<_, _>>()?;
        anyhow::ensure!(lines == [
            r#"{"file":"src/x.rs","line":12,"ruleId":"expect-allow-ban","message":"allow(dead_code, unused) at key `m::f` is not in linters/expect-allow-ban/allowlist.toml — remove the suppression or fix the code"}"#,
            r#"{"file":"linters/expect-allow-ban/allowlist.toml","line":8,"ruleId":"expect-allow-ban-orphan","message":"allowlist entry for expect b.rs at key `g` has no matching attribute — delete the entry"}"#,
        ]);
        Ok(())
    }

    #[rudzio::test]
    async fn unlocatable_orphan_is_typed_error(_ctx: &Test) -> anyhow::Result<()> {
        let orphans = [OrphanSite { path: "zz.rs", key: "k", kind: "allow" }];
        anyhow::ensure!(matches!(
            to_findings(&[], &orphans, ALLOW),
            Err(ConvertError::OrphanNotLocated { .. })
        ));
        Ok(())
    }
}
