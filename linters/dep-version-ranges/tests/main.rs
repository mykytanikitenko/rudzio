//! ndjson conversion tests for dep-version-ranges.

use rudzio::common::context::{Suite, Test};
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;

#[path = "../src/locate.rs"]
mod locate;

#[rudzio::main]
fn main() {}

#[rudzio::suite([
    (runtime = Multithread::new, suite = Suite, test = Test),
])]
mod tests {
    use super::Test;
    use super::locate::{LocateError, Site, locate_dep, to_finding};

    const TOML: &str = "[package]\nname = \"x\"\n\n[dependencies]\nserde = \"1\"\nanyhow.version = \"1\"\n\n[dev-dependencies.tokio]\nversion = \"1\"\n\n[target.'cfg(unix)'.dependencies]\nlibc = \"0.2\"\n\n[workspace.dependencies]\nsyn = { version = \"2\" }\n";

    #[rudzio::test]
    async fn locates_each_entry_form(_ctx: &Test) -> anyhow::Result<()> {
        anyhow::ensure!(locate_dep(TOML, "[dependencies]", "serde") == Some(5));
        anyhow::ensure!(locate_dep(TOML, "[dependencies]", "anyhow") == Some(6));
        anyhow::ensure!(locate_dep(TOML, "[dev-dependencies]", "tokio") == Some(8));
        anyhow::ensure!(locate_dep(TOML, "[dependencies]", "libc") == Some(12));
        anyhow::ensure!(locate_dep(TOML, "[workspace.dependencies]", "syn") == Some(15));
        anyhow::ensure!(locate_dep(TOML, "[dependencies]", "syn").is_none());
        anyhow::ensure!(locate_dep(TOML, "[dev-dependencies]", "serde").is_none());
        Ok(())
    }

    #[rudzio::test]
    async fn finding_serializes_full_shape(_ctx: &Test) -> anyhow::Result<()> {
        let finding = to_finding(&Site {
            manifest: "crate/Cargo.toml",
            location: "[dependencies]",
            key: "serde",
            detail: "bare version",
            manifest_text: TOML,
        })?;
        anyhow::ensure!(
            finding.to_line()?
                == r#"{"file":"crate/Cargo.toml","line":5,"ruleId":"dep-version-ranges","message":"[dependencies] serde: bare version"}"#
        );
        Ok(())
    }

    #[rudzio::test]
    async fn unlocatable_entry_is_typed_error(_ctx: &Test) -> anyhow::Result<()> {
        let result = to_finding(&Site {
            manifest: "Cargo.toml",
            location: "[dependencies]",
            key: "nope",
            detail: "d",
            manifest_text: TOML,
        });
        anyhow::ensure!(matches!(result, Err(LocateError::NotFound { .. })));
        Ok(())
    }
}
