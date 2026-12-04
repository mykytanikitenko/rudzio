//! Bug #5 through the full `cargo rudzio test` pipeline: a workspace member
//! whose `#[rudzio::test]` surface is produced by `macro_rules!` must be
//! aggregated and run end-to-end — the member lib is compiled through the
//! bridge under `--cfg rudzio_test`, the macro-generated test registers via
//! the `#[rudzio::test]` attribute, and the runner reports it.

use std::env;
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::fs;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::path::Path;
use std::process::{Command, Output};

use cargo_rudzio_test_helpers::ANYHOW_VERSION;
use cargo_rudzio_test_helpers::{
    IsolatedCargoSuite, IsolatedCargoTest, RunSummary, assert_exact_test_names, assert_summary,
    // TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
    combined_output,
};
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread as TokioMultithread;
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
use tempfile::TempDir;

/// Repo root = parent of `cargo-rudzio/`.
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
fn rudzio_source_root() -> Option<&'static Path> {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent()
}

// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
/// A workspace whose `app` member has two `macro_rules!`-generated tests and
/// one direct fn in the same `#[rudzio::suite]`, all in the member's lib
/// (the bridge compiles lib source, so only lib-compile-unit registrations
/// reach the aggregator).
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
        "// rudzio_test marker
#[cfg(any(test, rudzio_test))]
mod tests {
    use rudzio::common::context::{Suite, Test};
    use rudzio::runtime::tokio::Multithread as TokioMultithread;

    macro_rules! make_test {
        ($name:ident) => {
            #[rudzio::test]
            fn $name(_ctx: &Test) -> anyhow::Result<()> {
                Ok(())
            }
        };
    }

    #[rudzio::suite([(runtime = TokioMultithread::new, suite = Suite, test = Test)])]
    mod inner {
        use super::Test;

        make_test!(macro_generated_a);
        make_test!(macro_generated_b);

        #[rudzio::test]
        fn direct_fn(_ctx: &Test) -> anyhow::Result<()> {
            Ok(())
        }
    }
}
",
    )?;

    Ok(())
}

#[rudzio::suite([(
    runtime = TokioMultithread::new,
    suite = IsolatedCargoSuite,
    test = IsolatedCargoTest,
)])]
mod tests {
    use super::{
        Command, IsolatedCargoTest, Output, Path, RunSummary, TempDir, assert_exact_test_names,
        assert_summary, combined_output, env, io, rudzio_source_root, write_fixture,
    };

    /// Spawn `cargo rudzio test` against the fixture at `root` with the
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    /// isolated cargo env.
    fn run_cargo_rudzio(
        cargo_home: &Path,
        // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        cargo_target_dir: &Path,
        root: &Path,
        // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    ) -> io::Result<Output> {
        Command::new(
            cargo_rudzio_test_helpers::assert_fresh_binary(env!("CARGO_BIN_EXE_cargo-rudzio"))
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
                .map_err(io::Error::other)?,
        )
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
        .output()
    }

    #[rudzio::test]
    fn macro_generated_tests_run_through_cargo_rudzio(
        ctx: &IsolatedCargoTest,
    ) -> anyhow::Result<()> {
        let workspace = TempDir::new_in(ctx.suite_tempdir())?;
        let root: &Path = workspace.path();
        let rudzio_root = rudzio_source_root().ok_or_else(|| {
            anyhow::anyhow!("cargo-rudzio/tests must live under the workspace root")
        })?;
        write_fixture(root, rudzio_root)?;

        let output = run_cargo_rudzio(ctx.cargo_home(), ctx.cargo_target_dir(), root)?;
        let text = combined_output(&output);
        anyhow::ensure!(output.status.success(), "expected exit 0, output:\n{text}");
        assert_summary(
            &text,
            RunSummary::builder()
                .passed(3)
                .failed(0)
                .panicked(0)
                .timed_out(0)
                .cancelled(0)
                .ignored(0)
                .teardown_failed(0)
                .measured(0)
                .total(3)
                .filtered_out(0)
                .build()?,
        )?;
        assert_exact_test_names(
            &text,
            &["macro_generated_a", "macro_generated_b", "direct_fn"],
        )?;
        Ok(())
    }
}
