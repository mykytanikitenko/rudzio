//! Behavioral spec: the vendored `example-projects/record-processor` workspace
//! (an import of <https://github.com/mykytanikitenko/record-processor-rs>) must
//! run as a first-class member of the rudzio test suite — `cargo rudzio test`
//! against it must compile the whole workspace against the *current* rudzio
//! tree (path dep, not the pinned upstream rev) and execute every one of its
//! `#[rudzio::test]`s green.
//!
//! # Why a path dep, not a git pin
//!
//! The example ships with `rudzio = { path = "../.." }`, so it exercises the
//! code under test (this checkout's HEAD), not a frozen upstream commit. Any
//! API drift between the example's source and rudzio HEAD therefore surfaces
//! here as a compile or runtime failure.
//!
//! # Offline / registry note
//!
//! The example's real dependency graph (`compio 0.19.2` facade, `csv`,
//! `rust_decimal`, `mockall`, `derive_more`, …) is NOT part of the
//! `IsolatedCargoSuite` pre-warmed registry (which only covers `anyhow`,
//! `tokio`, and rudzio's own transitive graph). Those crates must be fetched,
//! so every subprocess below pins `CARGO_NET_OFFLINE=false` — mirroring
//! `downstream_compio_0_19_2_single_runtime_e2e_spec.rs`.
#![cfg(target_os = "linux")]

use std::env;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use cargo_rudzio_test_helpers::{
    IsolatedCargoSuite, IsolatedCargoTest, assert_fresh_binary, repo_root,
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
};
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread as TokioMultithread;

/// The vendored example workspace, relative to the repo root.
fn example_workspace() -> anyhow::Result<PathBuf> {
    Ok(repo_root()?
        .join("example-projects")
        .join("record-processor"))
}
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted

// TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
/// Spawn `cargo rudzio test` against `root` with the isolated cargo env.
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
fn run_cargo_rudzio(root: &Path, cargo_home: &Path, cargo_target_dir: &Path) -> io::Result<Output> {
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    Command::new(assert_fresh_binary(env!("CARGO_BIN_EXE_cargo-rudzio")).map_err(io::Error::other)?)
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        .arg("test")
        .current_dir(root)
        .env(
            "CARGO",
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            env::var_os("CARGO").unwrap_or_else(|| "cargo".into()),
        )
        .env("CARGO_HOME", cargo_home)
        .env("CARGO_TARGET_DIR", cargo_target_dir)
        .env("CARGO_NET_OFFLINE", "false")
        .env("NO_COLOR", "1")
        .output()
}

#[rudzio::suite([(
    runtime = TokioMultithread::new,
    suite = IsolatedCargoSuite,
    test = IsolatedCargoTest
)])]
mod tests {
    use super::{IsolatedCargoTest, example_workspace, run_cargo_rudzio};
    use cargo_rudzio_test_helpers::{RunSummary, assert_summary, combined_output};

    /// The vendored record-processor workspace must run every one of its
    /// `#[rudzio::test]`s green: 158 passed, 0 failed, 158 total.
    #[rudzio::test]
    fn vendored_record_processor_runs_full_suite_green(
        ctx: &IsolatedCargoTest,
    ) -> anyhow::Result<()> {
        let root = example_workspace()?;

        let output = run_cargo_rudzio(&root, ctx.cargo_home(), ctx.cargo_target_dir())?;
        let text = combined_output(&output);
        anyhow::ensure!(
            output.status.success(),
            "`cargo rudzio test` must succeed on example-projects/record-processor:\n{text}"
        );
        assert_summary(
            &text,
            RunSummary::builder()
                .passed(158)
                .failed(0)
                .panicked(0)
                .timed_out(0)
                .cancelled(0)
                .ignored(0)
                .teardown_failed(0)
                .measured(0)
                .total(158)
                .filtered_out(0)
                .build()?,
        )?;
        Ok(())
    }
}
