//! End-to-end contract for Bug #10: the plain-mode summary line must
//! report the real number of benchmark cases actually measured, not the
//! hardcoded `0 measured` the runner has always printed.
//!
//! The runner prints the literal `0 measured` in `print_plain_summary`
//! (`src/runner.rs`); nothing counts `[BENCH]` outcomes. The `[BENCH]`
//! tag is a render-only marker, but the plain-mode `measured` counter is
//! parsed back by `cargo-rudzio-test-helpers` (`summary.rs`), so a bench
//! run must yield `measured == <number of bench tests>`.
//!
//! # Assertion strategy
//!
//! A single-member fixture declares two `#[rudzio::test(benchmark = …)]`
//! tests. The run is driven with `RUDZIO_RUNNER_ARGS=--bench` (the
//! runner's portable-config inheritance seam — `--bench` cannot be passed
//! through `cargo rudzio test` directly, since the wrapper consumes the
//! bare `--bench` as cargo's `--bench <NAME>` target selector). The test
//! then asserts `measured == 2` and that each successful bench also
//! counts toward `passed` (the macro-generated suite summary counts a
//! clean `Benched` outcome as passed).
//!
//! # RED on the bug
//!
//! Before the fix the summary prints `0 measured`, so `assert_summary`
//! fails the `measured == 2` check even though two benches ran.

use std::env;
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
use std::fs;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::path::Path;
use std::process::{Command, Output};

use cargo_rudzio_test_helpers::ANYHOW_VERSION;
use cargo_rudzio_test_helpers::{
    IsolatedCargoSuite, IsolatedCargoTest, RunSummary, assert_exact_test_names,
    assert_fresh_binary, assert_summary, combined_output,
};
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;

/// Repo root = parent of `cargo-rudzio/` (where this spec lives). Used as
/// the `path` for the fixture's `rudzio` workspace dependency.
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
fn rudzio_source_root() -> Option<&'static Path> {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent()
}

/// Write a single-member (`app`) workspace whose `src/lib.rs` declares two
/// bench-annotated tests under one suite.
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
fn write_fixture(root: &Path, rudzio_root: &Path) -> io::Result<()> {
    fs::write(
        root.join("Cargo.toml"),
        format!(
            r#"[workspace]
members = ["app"]
resolver = "3"

[workspace.dependencies]
rudzio = {{ path = "{rudzio}", features = ["runtime-tokio-multi-thread", "common"] }}
anyhow = "={ANYHOW_VERSION}"
"#,
            rudzio = rudzio_root.display(),
        ),
    )?;

    let app = root.join("app");
    fs::create_dir_all(app.join("src"))?;
    fs::write(
        app.join("Cargo.toml"),
        r#"[package]
name = "app"
version = "0.1.0"
edition = "2024"
publish = false

[lib]
name = "app"
path = "src/lib.rs"

[dev-dependencies]
rudzio = { workspace = true }
anyhow = { workspace = true }
"#,
    )?;

    fs::write(
        app.join("src").join("lib.rs"),
        "// rudzio_test marker\n\
         #[cfg(any(test, rudzio_test))]\n\
         mod tests {\n\
         \x20\x20\x20\x20use rudzio::common::context::{Suite, Test};\n\
         \x20\x20\x20\x20use rudzio::runtime::tokio::Multithread as TokioMultithread;\n\
         \n\
         \x20\x20\x20\x20#[rudzio::suite([(runtime = TokioMultithread::new, suite = Suite, test = Test)])]\n\
         \x20\x20\x20\x20mod inner {\n\
         \n\
         \x20\x20\x20\x20\x20\x20\x20\x20#[rudzio::test(benchmark = ::rudzio::bench::strategy::Sequential::new(3))]\n\
         \x20\x20\x20\x20\x20\x20\x20\x20async fn bench_first(_t: &super::Test) -> anyhow::Result<()> {\n\
         \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20Ok(())\n\
         \x20\x20\x20\x20\x20\x20\x20\x20}\n\
         \n\
         \x20\x20\x20\x20\x20\x20\x20\x20#[rudzio::test(benchmark = ::rudzio::bench::strategy::Sequential::new(3))]\n\
         \x20\x20\x20\x20\x20\x20\x20\x20async fn bench_second(_t: &super::Test) -> anyhow::Result<()> {\n\
         \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20Ok(())\n\
         \x20\x20\x20\x20\x20\x20\x20\x20}\n\
         \x20\x20\x20\x20}\n\
         }\n",
    )?;

    Ok(())
}

/// Drive `cargo rudzio test` against the fixture at `root` with the
/// isolated cargo env, injecting `RUDZIO_RUNNER_ARGS=--bench` so the
/// runner dispatches bench-annotated tests through their strategy.
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
fn run_cargo_rudzio(root: &Path, cargo_home: &Path, cargo_target_dir: &Path) -> io::Result<Output> {
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    Command::new(assert_fresh_binary(env!("CARGO_BIN_EXE_cargo-rudzio")).map_err(io::Error::other)?)
        .arg("test")
        .current_dir(root)
        .env(
            "CARGO",
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            env::var_os("CARGO").unwrap_or_else(|| "cargo".into()),
        )
        .env("CARGO_HOME", cargo_home)
        .env("CARGO_TARGET_DIR", cargo_target_dir)
        .env(
            "CARGO_NET_OFFLINE",
            cargo_rudzio_test_helpers::CARGO_NET_OFFLINE,
        )
        .env("NO_COLOR", "1")
        .env(rudzio::RUNNER_ARGS_ENV, "--bench")
        .output()
}

#[rudzio::suite([(
    runtime = Multithread::new,
    suite = IsolatedCargoSuite,
    test = IsolatedCargoTest,
)])]
mod tests {
    use super::{
        IsolatedCargoTest, Path, RunSummary, assert_exact_test_names, assert_summary,
        combined_output, fs, rudzio_source_root, run_cargo_rudzio, write_fixture,
    };

    /// Repo root of the rudzio workspace under test (parent of `cargo-rudzio/`).
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn rudzio_root() -> anyhow::Result<&'static Path> {
        rudzio_source_root()
            .ok_or_else(|| anyhow::anyhow!("cargo-rudzio/tests must live under the workspace root"))
    }

    #[rudzio::test]
    fn bench_run_reports_measured_count(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let root = ctx.suite_tempdir().join("ws-measured");
        fs::create_dir_all(&root)?;
        write_fixture(&root, rudzio_root()?)?;

        let output = run_cargo_rudzio(&root, ctx.cargo_home(), ctx.cargo_target_dir())?;
        let text = combined_output(&output);
        anyhow::ensure!(
            output.status.success(),
            "expected bench run to exit 0, but cargo rudzio exited {:?}.\n{text}",
            output.status.code(),
        );
        // Two bench cases ran: `passed == 2` (a clean `Benched` outcome is
        // counted as passed by the suite summary) AND `measured == 2` (the
        // bug fix under test). Before the fix `measured` was the hardcoded 0.
        assert_summary(
            &text,
            RunSummary::builder()
                .passed(2)
                .failed(0)
                .panicked(0)
                .timed_out(0)
                .cancelled(0)
                .ignored(0)
                .teardown_failed(0)
                .measured(2)
                .total(2)
                .filtered_out(0)
                .build()?,
        )?;
        assert_exact_test_names(&text, &["bench_first", "bench_second"])?;
        Ok(())
    }
}
