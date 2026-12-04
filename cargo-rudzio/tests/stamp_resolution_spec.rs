//! Precedence spec for the build-time identity stamp.
//!
//! `cargo-rudzio/build.rs` is compiled standalone and executed with a
//! controlled environment, so the code under test is the shipped build
//! script rather than a copy of its logic. The stamp precedence is: a
//! non-empty `CARGO_RUDZIO_BUILD_GIT_HEAD` override, then `git` scoped to
//! the manifest dir, then `unknown`. The version always comes from the
//! `CARGO_PKG_VERSION` the script sees at runtime, which is how a bridge
//! hands it the real member's version.

use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use cargo_rudzio_test_helpers::{
    IsolatedCargoSuite, IsolatedCargoTest, current_git_head, repo_root,
};
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread as TokioMultithread;

/// `rustc-env` name for the resolved git HEAD.
const HEAD_KEY: &str = "CARGO_RUDZIO_BUILD_GIT_HEAD";
/// `rustc-env` name for the resolved working-tree dirty state.
const DIRTY_KEY: &str = "CARGO_RUDZIO_BUILD_GIT_DIRTY";
/// `rustc-env` name for the resolved crate version.
const VERSION_KEY: &str = "CARGO_RUDZIO_BUILD_VERSION";

/// Compile the real `build.rs` into `dir` and return the executable path.
fn compile_build_script(dir: &Path) -> anyhow::Result<PathBuf> {
    let source = repo_root()?.join("cargo-rudzio").join("build.rs");
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let exe = dir.join("stamp_build_script");
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(rustc)
        .args(["--edition", "2021", "--crate-name", "stamp_build_script"])
        .arg(&source)
        .arg("-o")
        .arg(&exe)
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "compiling {} failed: {}",
        source.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(exe)
}

/// Run the compiled build script with a controlled environment and return
/// its identity `rustc-env` entries (head, dirty, version) keyed by name.
fn run_script(
    exe: &Path,
    manifest_dir: &Path,
    version: &str,
    overrides: &[(&str, &str)],
) -> anyhow::Result<BTreeMap<String, String>> {
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let mut command = Command::new(exe);
    let _env_clear: &mut Command = command.env_clear();
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let _path: &mut Command = command.env("PATH", env::var_os("PATH").unwrap_or_default());
    let _manifest_dir: &mut Command = command.env("CARGO_MANIFEST_DIR", manifest_dir);
    let _pkg_version: &mut Command = command.env("CARGO_PKG_VERSION", version);
    let _profile: &mut Command = command.env("PROFILE", "debug");
    for (key, value) in overrides {
        let _env: &mut Command = command.env(key, value);
    }
    let output = command.output()?;
    anyhow::ensure!(
        output.status.success(),
        "build script exited {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout)?;
    let mut entries = BTreeMap::new();
    for line in stdout.lines() {
        let Some(pair) = line.strip_prefix("cargo::rustc-env=") else {
            continue;
        };
        let Some((key, value)) = pair.split_once('=') else {
            // TODO(lint/no-to-string): owned-string conversion via `value.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-to-string): owned-string conversion via `key.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            continue;
        };
        if [HEAD_KEY, DIRTY_KEY, VERSION_KEY].contains(&key) {
            // TODO(lint/no-to-string): owned-string conversion via `value.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-to-string): owned-string conversion via `key.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            drop(entries.insert(key.to_owned(), value.to_owned()));
        }
    }
    // TODO(lint/no-to-string): owned-string conversion via `head.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-to-string): owned-string conversion via `HEAD_KEY.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    Ok(entries)
// TODO(lint/no-to-string): owned-string conversion via `dirty.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-to-string): owned-string conversion via `DIRTY_KEY.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
}
// TODO(lint/no-to-string): owned-string conversion via `version.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-to-string): owned-string conversion via `VERSION_KEY.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

/// The expected identity map for `(head, dirty, version)`.
fn expected(head: &str, dirty: &str, version: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        // TODO(lint/no-to-string): owned-string conversion via `head.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-to-string): owned-string conversion via `HEAD_KEY.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        (HEAD_KEY.to_owned(), head.to_owned()),
        // TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
        // TODO(lint/no-to-string): owned-string conversion via `dirty.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-to-string): owned-string conversion via `DIRTY_KEY.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        (DIRTY_KEY.to_owned(), dirty.to_owned()),
        // TODO(lint/no-to-string): owned-string conversion via `version.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-to-string): owned-string conversion via `VERSION_KEY.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        (VERSION_KEY.to_owned(), version.to_owned()),
    ])
}

#[rudzio::suite([
    (runtime = TokioMultithread::new, suite = IsolatedCargoSuite, test = IsolatedCargoTest),
])]
mod tests {
    // TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
    use std::fs;

    use super::{
        IsolatedCargoTest, compile_build_script, current_git_head, expected, repo_root, run_script,
    };

    /// A sentinel SHA that is definitely not the checkout's real HEAD.
    const OVERRIDE_SHA: &str = "feedfacefeedfacefeedfacefeedfacefeedface";

    #[rudzio::test]
    fn env_override_wins_over_git(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let exe = compile_build_script(ctx.suite_tempdir())?;
        let got = run_script(
            &exe,
            &repo_root()?.join("cargo-rudzio"),
            "7.8.9",
            &[
                ("CARGO_RUDZIO_BUILD_GIT_HEAD", OVERRIDE_SHA),
                ("CARGO_RUDZIO_BUILD_GIT_DIRTY", "clean"),
            ],
        )?;
        anyhow::ensure!(
            got == expected(OVERRIDE_SHA, "clean", "7.8.9"),
            "unexpected stamp: {got:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn git_is_used_without_override(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let head = current_git_head()?;
        let exe = compile_build_script(ctx.suite_tempdir())?;
        let got = run_script(
            &exe,
            &repo_root()?.join("cargo-rudzio"),
            "0.2.0",
            &[("CARGO_RUDZIO_BUILD_GIT_DIRTY", "clean")],
        )?;
        anyhow::ensure!(
            got == expected(&head, "clean", "0.2.0"),
            "unexpected stamp: {got:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn empty_override_falls_through_to_git(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let head = current_git_head()?;
        let exe = compile_build_script(ctx.suite_tempdir())?;
        let got = run_script(
            &exe,
            &repo_root()?.join("cargo-rudzio"),
            "0.2.0",
            &[
                ("CARGO_RUDZIO_BUILD_GIT_HEAD", "  "),
                ("CARGO_RUDZIO_BUILD_GIT_DIRTY", "clean"),
            ],
        )?;
        anyhow::ensure!(
            got == expected(&head, "clean", "0.2.0"),
            "unexpected stamp: {got:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn unknown_without_override_or_git(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let exe = compile_build_script(ctx.suite_tempdir())?;
        let no_git = ctx.suite_tempdir().join("no-git-source");
        fs::create_dir_all(&no_git)?;
        let got = run_script(&exe, &no_git, "0.2.0", &[])?;
        anyhow::ensure!(
            got == expected("unknown", "unknown", "0.2.0"),
            "unexpected stamp: {got:?}"
        );
        Ok(())
    }
}
