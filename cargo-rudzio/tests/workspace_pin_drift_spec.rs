//! Guard: the hard-pinned `anyhow` in every generated fixture manifest
//! stays in lockstep with the workspace's own `anyhow` pins.
//!
//! Fixtures emit `anyhow = "={ANYHOW_VERSION}"` (via
//! `cargo_rudzio_test_helpers::ANYHOW_VERSION`), so a bump that updates the
//! root `Cargo.toml` `[workspace.dependencies].anyhow` /
//! `[dev-dependencies].anyhow` without touching the const leaves ~50 specs
//! cancelling on a resolver conflict. This spec fails loudly at the bump
//! instead, so the const and every fixture manifest are updated together.

use std::path::PathBuf;

use cargo_rudzio_test_helpers::ANYHOW_VERSION;
use rudzio::common::context::Suite;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread as TokioMultithread;

/// Workspace root of the rudzio repo (the directory holding the root
/// `Cargo.toml` whose `[workspace.dependencies]` we assert against).
fn rudzio_source_root() -> PathBuf {
    rudzio::manifest_dir!().join("..")
}

#[rudzio::suite([
    (runtime = TokioMultithread::new, suite = Suite, test = Test),
])]
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
mod tests {
    // TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
    use std::fs;

    use super::{ANYHOW_VERSION, rudzio_source_root};

    #[rudzio::test]
    fn workspace_anyhow_pin_tracks_const() -> anyhow::Result<()> {
        let root_toml = rudzio_source_root().join("Cargo.toml");
        let content = fs::read_to_string(&root_toml)
            .map_err(|err| anyhow::anyhow!("reading {}: {err}", root_toml.display()))?;
        let doc: toml_edit::DocumentMut = content.parse()?;

        // `[workspace.dependencies].anyhow` carries the caret floor that the
        // resolver reconciles against the exact `=X.Y.Z` the fixtures pin.
        // Compare the version *number* (tolerate `^`/`=`/`~`/range prefixes).
        let ws_anyhow = doc
            .get("workspace")
            .and_then(toml_edit::Item::as_table)
            .and_then(|table| table.get("dependencies"))
            .and_then(toml_edit::Item::as_table)
            .and_then(|table| table.get("anyhow"))
            .and_then(toml_edit::Item::as_str)
            .ok_or_else(|| {
                anyhow::anyhow!("[workspace.dependencies].anyhow is missing or not a string")
            })?;
        let ws_version = ws_anyhow.trim_start_matches(['^', '=', '~', '>', '<']);
        anyhow::ensure!(
            ws_version == ANYHOW_VERSION,
            "[workspace.dependencies].anyhow = {ws_anyhow:?} drifted from ANYHOW_VERSION = \
             {ANYHOW_VERSION:?}; update the const and every fixture manifest together",
        );

        // `[dev-dependencies].anyhow` is the exact `=X.Y.Z` the fixtures
        // mirror verbatim, so require an exact match.
        let dev_anyhow = doc
            .get("dev-dependencies")
            .and_then(toml_edit::Item::as_table)
            .and_then(|table| table.get("anyhow"))
            .and_then(toml_edit::Item::as_str)
            .ok_or_else(|| {
                anyhow::anyhow!("[dev-dependencies].anyhow is missing or not a string")
            })?;
        anyhow::ensure!(
            dev_anyhow == format!("={ANYHOW_VERSION}"),
            "[dev-dependencies].anyhow = {dev_anyhow:?} drifted from \"={ANYHOW_VERSION}\"; \
             update the const and every fixture manifest together",
        );

        Ok(())
    }
}
