//! Ground-truth e2e reproducer for Bug #8: a STANDALONE bin-only crate
//! (its own workspace root, not a workspace member) never aggregates its
//! `tests/*.rs` integration tests into the runner.
//!
//! # Why standalone (not a workspace member)
//!
//! The existing `edge_bin_only_e2e_spec` drives a bin-only crate as a
//! workspace *member* (`manifest_dir != workspace_root`) and passes. The
//! operator's repro points `cargo rudzio test --manifest-path <crate>/Cargo.toml`
//! at a single standalone crate, where the crate IS its own workspace root.
//! In that shape `build_main_rs` and the aggregator's `[dependencies]`
//! emission both skip the member via the `paths_equal(manifest_dir,
//! workspace_root)` guard, so the bridge rlib is never `extern crate`d into
//! the runner and linkme's `TEST_TOKENS` slice is empty.
//!
//! # Symptom
//!
//! ```text
//! thread 'main' panicked at .../linkme-0.3.37/src/distributed_slice.rs:246:18:
//! unsafe precondition(s) violated: slice::from_raw_parts requires the
//! pointer to be aligned and non-null ...
//! ```
//! Process aborts with SIGABRT (exit 134) instead of running the test.
//!
//! # Assertion (flips GREEN once fixed)
//!
//! The runner must exit 0 and report the standalone bin-only crate's
//! integration test as passed.
//!
//! # Fresh build (no stale binary)
//!
//! This spec drives `cargo run -p cargo-rudzio -- test` (not
//! `env!("CARGO_BIN_EXE_cargo-rudzio")`), forcing cargo to rebuild the
//! cargo-rudzio binary from source before running it. `RUSTC_WRAPPER=` +
//! `SCCACHE_DISABLE=1` + a task-local `CARGO_TARGET_DIR` /
//! `CARGO_BUILD_BUILD_DIR` eliminate any shared-target or sccache
//! contamination that previously made a stale binary pass as "fixed".

use std::env;
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::fs;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use cargo_rudzio_test_helpers::ANYHOW_VERSION;
use cargo_rudzio_test_helpers::{IsolatedCargoSuite, IsolatedCargoTest};
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
use rudzio::runtime::tokio::Multithread;
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)

/// Repo root = parent of `cargo-rudzio/` (the rudzio workspace).
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
fn repo_root() -> &'static Path {
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")))
}

/// Resolve the cargo home that already holds cargo-rudzio's own dependency
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
/// set (`toml_edit`, `cargo_metadata`, clap, …). The per-test hardlinked home
/// (`IsolatedCargoTest::cargo_home`) only pre-warms anyhow/tokio/rudzio, so
/// it cannot build cargo-rudzio itself. `cargo run -p cargo-rudzio` must run
/// against a home that has the full graph.
fn cargo_home_with_full_graph() -> PathBuf {
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")))
        .unwrap_or_else(|| PathBuf::from(".cargo"))
}

/// Drive `cargo run -p cargo-rudzio -- test <args>` from the repo root with a
/// FRESH build: empty `RUSTC_WRAPPER`, `SCCACHE_DISABLE=1`, and task-local
/// `CARGO_TARGET_DIR` / `CARGO_BUILD_BUILD_DIR`. `cargo run` rebuilds the
/// cargo-rudzio binary from source, so a stale shared-target binary can never
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
/// satisfy the assertion.
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
fn run_cargo_rudzio_fresh(
    cargo_home: &Path,
    cargo_target_dir: &Path,
    cargo_build_dir: &Path,
    args: &[&str],
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
) -> io::Result<Output> {
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let cargo_bin = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    Command::new(cargo_bin)
        .arg("run")
        .arg("-p")
        .arg("cargo-rudzio")
        .arg("--")
        .arg("test")
        .args(args)
        .current_dir(repo_root())
        .env("CARGO_HOME", cargo_home)
        .env("CARGO_TARGET_DIR", cargo_target_dir)
        .env("CARGO_BUILD_BUILD_DIR", cargo_build_dir)
        .env("RUSTC_WRAPPER", "")
        .env("SCCACHE_DISABLE", "1")
        .env("NO_COLOR", "1")
        .env(
            "CARGO_NET_OFFLINE",
            cargo_rudzio_test_helpers::CARGO_NET_OFFLINE,
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
}

/// Materialise a STANDALONE bin-only crate at `crate_dir`: `src/main.rs`
/// (`fn main() {}`), a `tests/x.rs` with one `#[rudzio::test]`, and a
/// `Cargo.toml` (edition 2024) whose dev-dep on `rudzio` uses the
/// `runtime-tokio-multi-thread` + `common` features. No `[workspace]` table,
/// so the crate is its own workspace root — the shape that trips the
/// `paths_equal(manifest_dir, workspace_root)` skip.
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
fn write_standalone_bin_only_crate(crate_dir: &Path, rudzio_root: &Path) -> io::Result<()> {
    let src = crate_dir.join("src");
    let tests = crate_dir.join("tests");
    fs::create_dir_all(&src)?;
    fs::create_dir_all(&tests)?;
    fs::write(
        crate_dir.join("Cargo.toml"),
        format!(
            "[package]\n\
             name = \"mybin\"\n\
             version = \"0.1.0\"\n\
             edition = \"2024\"\n\
             publish = false\n\
             \n\
             [[bin]]\n\
             name = \"mybin\"\n\
             path = \"src/main.rs\"\n\
             \n\
             [dev-dependencies]\n\
             rudzio = {{ path = \"{rudzio}\", features = [\"runtime-tokio-multi-thread\", \"common\"] }}\n\
             anyhow = \"={ANYHOW_VERSION}\"\n",
            rudzio = rudzio_root.display(),
        ),
    )?;
    fs::write(src.join("main.rs"), "fn main() {}\n")?;
    fs::write(
        tests.join("x.rs"),
        "// rudzio_test marker\n\
         #![allow(clippy::tests_outside_test_module)]\n\
         \n\
         use rudzio::common::context::{Suite, Test};\n\
         use rudzio::runtime::tokio::Multithread as TokioMultithread;\n\
         \n\
         #[rudzio::suite([(runtime = TokioMultithread::new, suite = Suite, test = Test)])]\n\
         mod tests {\n\
         \x20\x20\x20\x20#[rudzio::test]\n\
         \x20\x20\x20\x20fn bin_only_t(_c: &rudzio::common::context::Test) -> anyhow::Result<()> {\n\
         \x20\x20\x20\x20\x20\x20\x20\x20Ok(())\n\
         \x20\x20\x20\x20}\n\
         }\n\
         \n\
         #[rudzio::main]\n\
         fn main() {}\n",
    )?;
    Ok(())
}

#[rudzio::suite([
    (runtime = Multithread::new, suite = IsolatedCargoSuite, test = IsolatedCargoTest),
])]
mod tests {
    use super::{
        IsolatedCargoTest, cargo_home_with_full_graph, repo_root, run_cargo_rudzio_fresh,
        write_standalone_bin_only_crate,
    };

    /// **Bug #8** — a standalone bin-only crate must aggregate its
    /// `tests/x.rs` integration test into the runner.
    #[rudzio::test]
    async fn standalone_bin_only_crate_aggregates_integration_test(
        ctx: &IsolatedCargoTest,
    ) -> anyhow::Result<()> {
        let crate_dir = ctx.suite_tempdir().join("standalone-mybin");
        write_standalone_bin_only_crate(&crate_dir, repo_root())?;

        let cargo_build_dir = ctx
            .cargo_target_dir()
            .parent()
            .ok_or_else(|| anyhow::anyhow!("cargo target dir has a parent"))?
            .join("cargo-build-dir");

        let manifest = crate_dir.join("Cargo.toml").to_string_lossy().into_owned();
        let output = run_cargo_rudzio_fresh(
            &cargo_home_with_full_graph(),
            ctx.cargo_target_dir(),
            &cargo_build_dir,
            &["--manifest-path", &manifest, "-p", "mybin"],
        )?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::ensure!(
            output.status.success(),
            "standalone bin-only crate must run its integration test (exit 0), but the runner \
             exited {:?}. Bug #8: the bridge rlib is never linked, so TEST_TOKENS is empty and \
             linkme aborts.\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
            output.status.code(),
        );
        anyhow::ensure!(
            stdout.contains("bin_only_t"),
            "runner stdout must name the aggregated test `bin_only_t`.\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
        );
        Ok(())
    }
}
