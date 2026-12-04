//! End-to-end edge-case coverage for Bug #7: a lib-bearing member whose
//! own crate root declares an item named after the crate (a "self-named"
//! binding) cannot take the bridge's `extern crate self as <name>;`
//! prelude entry — it collides (E0260).
//!
//! # Fix shape
//!
//! `crate_root_declares_ident` detects the self-named binding, and the
//! bridge replaces the self-alias with a `__rudzio_self_alias` module
//! holding `pub(crate) use crate as <name>;`. Every proxied test module
//! glob-imports it, so `<name>::` resolves by name lookup, including
//! inside macro bodies and macro invocation arguments. The cases below
//! probe the breadth of that detection (every `syn::Item` variant that
//! binds a name, hyphenated crate names), the alias-preserving control,
//! macro-token paths, a leading-`::` `use`, and a test module whose own
//! local `mod <name>` must shadow the alias.
//!
//! # Assertion strategy
//!
//! Each case runs `cargo rudzio test` and asserts the exit status plus the
//! exact set of passed test names (summary `N passed;` == expected count
//! AND every expected name present in stdout).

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

/// Repo root = parent of `cargo-rudzio/`; the fixture's `rudzio` path dependency.
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
fn rudzio_source_root() -> Option<&'static Path> {
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    Path::new(env!("CARGO_MANIFEST_DIR")).parent()
}
// TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted

/// Write the workspace root manifest listing `members`.
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
fn write_workspace_manifest(root: &Path, members: &[&str]) -> io::Result<()> {
    let rudzio_root = rudzio_source_root()
        // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        .ok_or_else(|| io::Error::other("cargo-rudzio/tests must live under the workspace root"))?;
    let member_list = members
        .iter()
        .map(|member| format!("\"{member}\""))
        .collect::<Vec<_>>()
        .join(", ");
    fs::write(
        root.join("Cargo.toml"),
        format!(
            "[workspace]\n\
             members = [{member_list}]\n\
             resolver = \"3\"\n\
             \n\
             [workspace.dependencies]\n\
             rudzio = {{ path = \"{rudzio}\", features = [\"runtime-tokio-multi-thread\", \"common\"] }}\n\
             anyhow = \"={ANYHOW_VERSION}\"\n",
            rudzio = rudzio_root.display(),
        ),
    )
}

// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
/// Write a lib-bearing member's `Cargo.toml`. `crate_name` is the package
/// name (may contain `-`); `lib_name` is the `[lib] name` (the Rust ident).
fn write_lib_member_manifest(
    member_dir: &Path,
    crate_name: &str,
    lib_name: &str,
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
) -> io::Result<()> {
    fs::write(
        member_dir.join("Cargo.toml"),
        format!(
            "[package]\n\
             name = \"{crate_name}\"\n\
             version = \"0.1.0\"\n\
             edition = \"2024\"\n\
             publish = false\n\
             autotests = false\n\
             \n\
             [lib]\n\
             name = \"{lib_name}\"\n\
             path = \"src/lib.rs\"\n\
             \n\
             [[test]]\n\
             name = \"integration\"\n\
             path = \"tests/integration/mod.rs\"\n\
             harness = false\n\
             \n\
             [dev-dependencies]\n\
             rudzio = {{ workspace = true }}\n\
             anyhow = {{ workspace = true }}\n"
        ),
    )
}

/// A rudzio integration-test source with a single `#[rudzio::test]` named
/// `test_name`. `import_line` is the `use` emitted inside `mod tests`
/// (typically `use <crate>::<crate>::answer;`). The body asserts
/// `answer() == 42`.
fn self_named_test_source(test_name: &str, import_line: &str) -> String {
    format!(
        "// rudzio_test marker\n\
         #![allow(clippy::tests_outside_test_module)]\n\
         \n\
         use rudzio::common::context::{{Suite, Test}};\n\
         use rudzio::runtime::tokio::Multithread as TokioMultithread;\n\
         \n\
         #[rudzio::suite([(runtime = TokioMultithread::new, suite = Suite, test = Test)])]\n\
         mod tests {{\n\
         \x20\x20\x20\x20{import_line}\n\
         \n\
         \x20\x20\x20\x20#[rudzio::test]\n\
         \x20\x20\x20\x20fn {test_name}() -> anyhow::Result<()> {{\n\
         \x20\x20\x20\x20\x20\x20\x20\x20anyhow::ensure!(answer() == 42, \"expected answer() == 42\");\n\
         \x20\x20\x20\x20\x20\x20\x20\x20Ok(())\n\
         \x20\x20\x20\x20}}\n\
         }}\n\
         \n\
         #[rudzio::main]\n\
         fn main() {{}}\n",
    )
}
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted

/// Spawn `cargo rudzio test` against `root` with the isolated cargo env.
fn run_cargo_rudzio(
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    root: &Path,
    cargo_home: &Path,
    cargo_target_dir: &Path,
    args: &[&str],
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
) -> io::Result<Output> {
    Command::new(
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        cargo_rudzio_test_helpers::assert_fresh_binary(env!("CARGO_BIN_EXE_cargo-rudzio"))
            // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
            .map_err(io::Error::other)?,
    )
    .arg("test")
    .args(args)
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
    .output()
}

#[rudzio::suite([(runtime = TokioMultithread::new, suite = IsolatedCargoSuite, test = IsolatedCargoTest)])]
mod tests {
    use super::{
        IsolatedCargoTest, Path, RunSummary, TempDir, assert_exact_test_names, assert_summary,
        combined_output, fs, run_cargo_rudzio, self_named_test_source, write_lib_member_manifest,
        write_workspace_manifest,
    };

    #[rudzio::test]
    fn self_named_module_skips_alias_and_rewrites(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let workspace = TempDir::new_in(ctx.suite_tempdir())?;
        let root: &Path = workspace.path();
        write_workspace_manifest(root, &["project"])?;

        let project = root.join("project");
        fs::create_dir_all(project.join("src"))?;
        fs::create_dir_all(project.join("tests").join("integration"))?;
        write_lib_member_manifest(&project, "project", "project")?;
        fs::write(project.join("src").join("lib.rs"), "pub mod project;\n")?;
        fs::write(
            project.join("src").join("project.rs"),
            "pub fn answer() -> u32 {\n    42\n}\n",
        )?;
        fs::write(
            project.join("tests").join("integration").join("mod.rs"),
            self_named_test_source("self_named_module_answer", "use project::project::answer;"),
        )?;

        let output = run_cargo_rudzio(root, ctx.cargo_home(), ctx.cargo_target_dir(), &[])?;
        let text = combined_output(&output);
        anyhow::ensure!(
            output.status.success(),
            "cargo rudzio test must exit 0; exit = {:?}\n--- output ---\n{text}",
            output.status.code(),
        );
        assert_summary(
            &text,
            RunSummary::builder()
                .passed(1)
                .failed(0)
                .panicked(0)
                .timed_out(0)
                .cancelled(0)
                .ignored(0)
                .teardown_failed(0)
                .measured(0)
                .total(1)
                .filtered_out(0)
                .build()?,
        )?;
        assert_exact_test_names(&text, &["project::integration::self_named_module_answer"])
    }

    #[rudzio::test]
    fn self_named_struct_skips_alias_and_rewrites(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let workspace = TempDir::new_in(ctx.suite_tempdir())?;
        let root: &Path = workspace.path();
        write_workspace_manifest(root, &["project"])?;

        let project = root.join("project");
        fs::create_dir_all(project.join("src"))?;
        fs::create_dir_all(project.join("tests").join("integration"))?;
        write_lib_member_manifest(&project, "project", "project")?;
        fs::write(
            project.join("src").join("lib.rs"),
            "pub struct project {\n    pub answer: u32,\n}\n",
        )?;
        fs::write(
            project.join("tests").join("integration").join("mod.rs"),
            "// rudzio_test marker\n\
             #![allow(clippy::tests_outside_test_module)]\n\
             \n\
             use rudzio::common::context::{Suite, Test};\n\
             use rudzio::runtime::tokio::Multithread as TokioMultithread;\n\
             \n\
             #[rudzio::suite([(runtime = TokioMultithread::new, suite = Suite, test = Test)])]\n\
             mod tests {\n\
             \x20\x20\x20\x20use project::project;\n\
             \n\
             \x20\x20\x20\x20#[rudzio::test]\n\
             \x20\x20\x20\x20fn struct_self_named_resolves() -> anyhow::Result<()> {\n\
             \x20\x20\x20\x20\x20\x20\x20\x20let p = project { answer: 42 };\n\
             \x20\x20\x20\x20\x20\x20\x20\x20anyhow::ensure!(p.answer == 42);\n\
             \x20\x20\x20\x20\x20\x20\x20\x20Ok(())\n\
             \x20\x20\x20\x20}\n\
             }\n\
             \n\
             #[rudzio::main]\n\
             fn main() {}\n",
        )?;

        let output = run_cargo_rudzio(root, ctx.cargo_home(), ctx.cargo_target_dir(), &[])?;
        let text = combined_output(&output);
        anyhow::ensure!(
            output.status.success(),
            "cargo rudzio test must exit 0; exit = {:?}\n--- output ---\n{text}",
            output.status.code(),
        );
        assert_summary(
            &text,
            RunSummary::builder()
                .passed(1)
                .failed(0)
                .panicked(0)
                .timed_out(0)
                .cancelled(0)
                .ignored(0)
                .teardown_failed(0)
                .measured(0)
                .total(1)
                .filtered_out(0)
                .build()?,
        )?;
        assert_exact_test_names(&text, &["project::integration::struct_self_named_resolves"])
    }

    #[rudzio::test]
    fn self_named_use_binding_skips_alias_and_rewrites(
        ctx: &IsolatedCargoTest,
    ) -> anyhow::Result<()> {
        let workspace = TempDir::new_in(ctx.suite_tempdir())?;
        let root: &Path = workspace.path();
        write_workspace_manifest(root, &["project"])?;

        let project = root.join("project");
        fs::create_dir_all(project.join("src"))?;
        fs::create_dir_all(project.join("tests").join("integration"))?;
        write_lib_member_manifest(&project, "project", "project")?;
        // The crate root binds `project` via `pub use other::project;`
        // (a `UseTree::Path`, not a bare name). The self-alias would
        // collide with this binding.
        fs::write(
            project.join("src").join("lib.rs"),
            "pub fn answer() -> u32 {\n    42\n}\n\n\
             mod other {\n\
             \x20\x20\x20\x20pub struct project;\n\
             }\n\
             pub use other::project;\n",
        )?;
        fs::write(
            project.join("tests").join("integration").join("mod.rs"),
            self_named_test_source("use_binding_self_named_answer", "use project::answer;"),
        )?;

        let output = run_cargo_rudzio(root, ctx.cargo_home(), ctx.cargo_target_dir(), &[])?;
        let text = combined_output(&output);
        anyhow::ensure!(
            output.status.success(),
            "cargo rudzio test must exit 0; exit = {:?}\n--- output ---\n{text}",
            output.status.code(),
        );
        assert_summary(
            &text,
            RunSummary::builder()
                .passed(1)
                .failed(0)
                .panicked(0)
                .timed_out(0)
                .cancelled(0)
                .ignored(0)
                .teardown_failed(0)
                .measured(0)
                .total(1)
                .filtered_out(0)
                .build()?,
        )?;
        assert_exact_test_names(
            &text,
            &["project::integration::use_binding_self_named_answer"],
        )
    }

    #[rudzio::test]
    fn self_named_macro_import_rewrites(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let workspace = TempDir::new_in(ctx.suite_tempdir())?;
        let root: &Path = workspace.path();
        write_workspace_manifest(root, &["project"])?;

        let project = root.join("project");
        fs::create_dir_all(project.join("src"))?;
        fs::create_dir_all(project.join("tests").join("integration"))?;
        write_lib_member_manifest(&project, "project", "project")?;
        fs::write(project.join("src").join("lib.rs"), "pub mod project;\n")?;
        fs::write(
            project.join("src").join("project.rs"),
            "pub fn answer() -> u32 {\n    42\n}\n",
        )?;
        // The `use project::project::answer;` lives inside a `macro_rules!`
        // body, so it resolves at the expansion site by name lookup.
        fs::write(
            project.join("tests").join("integration").join("mod.rs"),
            "// rudzio_test marker\n\
             #![allow(clippy::tests_outside_test_module)]\n\
             \n\
             use rudzio::common::context::{Suite, Test};\n\
             use rudzio::runtime::tokio::Multithread as TokioMultithread;\n\
             \n\
             #[rudzio::suite([(runtime = TokioMultithread::new, suite = Suite, test = Test)])]\n\
             mod tests {\n\
             \x20\x20\x20\x20macro_rules! import_answer {\n\
             \x20\x20\x20\x20\x20\x20\x20\x20() => { use project::project::answer; };\n\
             \x20\x20\x20\x20}\n\
             \x20\x20\x20\x20import_answer!();\n\
             \n\
             \x20\x20\x20\x20#[rudzio::test]\n\
             \x20\x20\x20\x20fn macro_import_answer_resolves() -> anyhow::Result<()> {\n\
             \x20\x20\x20\x20\x20\x20\x20\x20anyhow::ensure!(answer() == 42, \"expected answer() == 42\");\n\
             \x20\x20\x20\x20\x20\x20\x20\x20Ok(())\n\
             \x20\x20\x20\x20}\n\
             }\n\
             \n\
             #[rudzio::main]\n\
             fn main() {}\n",
        )?;

        let output = run_cargo_rudzio(root, ctx.cargo_home(), ctx.cargo_target_dir(), &[])?;
        let text = combined_output(&output);
        anyhow::ensure!(
            output.status.success(),
            "cargo rudzio test must exit 0; exit = {:?}\n--- output ---\n{text}",
            output.status.code(),
        );
        assert_summary(
            &text,
            RunSummary::builder()
                .passed(1)
                .failed(0)
                .panicked(0)
                .timed_out(0)
                .cancelled(0)
                .ignored(0)
                .teardown_failed(0)
                .measured(0)
                .total(1)
                .filtered_out(0)
                .build()?,
        )?;
        assert_exact_test_names(
            &text,
            &["project::integration::macro_import_answer_resolves"],
        )
    }

    #[rudzio::test]
    fn hyphenated_crate_self_named_module_rewrites(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let workspace = TempDir::new_in(ctx.suite_tempdir())?;
        let root: &Path = workspace.path();
        write_workspace_manifest(root, &["my-project"])?;

        let project = root.join("my-project");
        fs::create_dir_all(project.join("src"))?;
        fs::create_dir_all(project.join("tests").join("integration"))?;
        write_lib_member_manifest(&project, "my-project", "my_project")?;
        fs::write(project.join("src").join("lib.rs"), "pub mod my_project;\n")?;
        fs::write(
            project.join("src").join("my_project.rs"),
            "pub fn answer() -> u32 {\n    42\n}\n",
        )?;
        fs::write(
            project.join("tests").join("integration").join("mod.rs"),
            self_named_test_source(
                "hyphenated_self_named_answer",
                "use my_project::my_project::answer;",
            ),
        )?;

        let output = run_cargo_rudzio(root, ctx.cargo_home(), ctx.cargo_target_dir(), &[])?;
        let text = combined_output(&output);
        anyhow::ensure!(
            output.status.success(),
            "cargo rudzio test must exit 0; exit = {:?}\n--- output ---\n{text}",
            output.status.code(),
        );
        assert_summary(
            &text,
            RunSummary::builder()
                .passed(1)
                .failed(0)
                .panicked(0)
                .timed_out(0)
                .cancelled(0)
                .ignored(0)
                .teardown_failed(0)
                .measured(0)
                .total(1)
                .filtered_out(0)
                .build()?,
        )?;
        assert_exact_test_names(
            &text,
            &["my_project::integration::hyphenated_self_named_answer"],
        )
    }

    #[rudzio::test]
    fn non_self_named_control_still_uses_alias(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let workspace = TempDir::new_in(ctx.suite_tempdir())?;
        let root: &Path = workspace.path();
        write_workspace_manifest(root, &["project"])?;

        let project = root.join("project");
        fs::create_dir_all(project.join("src"))?;
        fs::create_dir_all(project.join("tests").join("integration"))?;
        write_lib_member_manifest(&project, "project", "project")?;
        // No root-level item named `project` — the bridge keeps its
        // `extern crate self as project;` alias, and the test resolves the
        // crate by name through it.
        fs::write(
            project.join("src").join("lib.rs"),
            "pub fn answer() -> u32 {\n    42\n}\n",
        )?;
        fs::write(
            project.join("tests").join("integration").join("mod.rs"),
            self_named_test_source("control_alias_answer", "use project::answer;"),
        )?;

        let output = run_cargo_rudzio(root, ctx.cargo_home(), ctx.cargo_target_dir(), &[])?;
        let text = combined_output(&output);
        anyhow::ensure!(
            output.status.success(),
            "cargo rudzio test must exit 0; exit = {:?}\n--- output ---\n{text}",
            output.status.code(),
        );
        assert_summary(
            &text,
            RunSummary::builder()
                .passed(1)
                .failed(0)
                .panicked(0)
                .timed_out(0)
                .cancelled(0)
                .ignored(0)
                .teardown_failed(0)
                .measured(0)
                .total(1)
                .filtered_out(0)
                .build()?,
        )?;
        assert_exact_test_names(&text, &["project::integration::control_alias_answer"])
    }

    #[rudzio::test]
    fn leading_colon_use_rewrites(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let workspace = TempDir::new_in(ctx.suite_tempdir())?;
        let root: &Path = workspace.path();
        write_workspace_manifest(root, &["project"])?;

        let project = root.join("project");
        fs::create_dir_all(project.join("src"))?;
        fs::create_dir_all(project.join("tests").join("integration"))?;
        write_lib_member_manifest(&project, "project", "project")?;
        fs::write(project.join("src").join("lib.rs"), "pub mod project;\n")?;
        fs::write(
            project.join("src").join("project.rs"),
            "pub fn answer() -> u32 {\n    42\n}\n",
        )?;
        fs::write(
            project.join("tests").join("integration").join("mod.rs"),
            self_named_test_source("leading_colon_answer", "use ::project::project::answer;"),
        )?;

        let output = run_cargo_rudzio(root, ctx.cargo_home(), ctx.cargo_target_dir(), &[])?;
        let text = combined_output(&output);
        anyhow::ensure!(
            output.status.success(),
            "cargo rudzio test must exit 0; exit = {:?}\n--- output ---\n{text}",
            output.status.code(),
        );
        assert_summary(
            &text,
            RunSummary::builder()
                .passed(1)
                .failed(0)
                .panicked(0)
                .timed_out(0)
                .cancelled(0)
                .ignored(0)
                .teardown_failed(0)
                .measured(0)
                .total(1)
                .filtered_out(0)
                .build()?,
        )?;
        assert_exact_test_names(&text, &["project::integration::leading_colon_answer"])
    }

    #[rudzio::test]
    fn self_named_macro_argument_resolves(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let workspace = TempDir::new_in(ctx.suite_tempdir())?;
        let root: &Path = workspace.path();
        write_workspace_manifest(root, &["project"])?;

        let project = root.join("project");
        fs::create_dir_all(project.join("src"))?;
        fs::create_dir_all(project.join("tests").join("integration"))?;
        write_lib_member_manifest(&project, "project", "project")?;
        fs::write(project.join("src").join("lib.rs"), "pub mod project;\n")?;
        fs::write(
            project.join("src").join("project.rs"),
            "pub fn answer() -> u32 {\n    42\n}\n",
        )?;
        fs::write(
            project.join("tests").join("integration").join("mod.rs"),
            "// rudzio_test marker\n\
             #![allow(clippy::tests_outside_test_module)]\n\
             \n\
             use rudzio::common::context::{Suite, Test};\n\
             use rudzio::runtime::tokio::Multithread as TokioMultithread;\n\
             \n\
             #[rudzio::suite([(runtime = TokioMultithread::new, suite = Suite, test = Test)])]\n\
             mod tests {\n\
             \x20\x20\x20\x20#[rudzio::test]\n\
             \x20\x20\x20\x20fn macro_argument_answer_resolves() -> anyhow::Result<()> {\n\
             \x20\x20\x20\x20\x20\x20\x20\x20assert_eq!(project::project::answer(), 42);\n\
             \x20\x20\x20\x20\x20\x20\x20\x20Ok(())\n\
             \x20\x20\x20\x20}\n\
             }\n\
             \n\
             #[rudzio::main]\n\
             fn main() {}\n",
        )?;

        let output = run_cargo_rudzio(root, ctx.cargo_home(), ctx.cargo_target_dir(), &[])?;
        let text = combined_output(&output);
        anyhow::ensure!(
            output.status.success(),
            "cargo rudzio test must exit 0; exit = {:?}\n--- output ---\n{text}",
            output.status.code(),
        );
        assert_summary(
            &text,
            RunSummary::builder()
                .passed(1)
                .failed(0)
                .panicked(0)
                .timed_out(0)
                .cancelled(0)
                .ignored(0)
                .teardown_failed(0)
                .measured(0)
                .total(1)
                .filtered_out(0)
                .build()?,
        )?;
        assert_exact_test_names(
            &text,
            &["project::integration::macro_argument_answer_resolves"],
        )
    }

    #[rudzio::test]
    fn self_named_helper_macro_resolves(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let workspace = TempDir::new_in(ctx.suite_tempdir())?;
        let root: &Path = workspace.path();
        write_workspace_manifest(root, &["project"])?;

        let project = root.join("project");
        let integration = project.join("tests").join("integration");
        fs::create_dir_all(project.join("src"))?;
        fs::create_dir_all(integration.join("x"))?;
        write_lib_member_manifest(&project, "project", "project")?;
        fs::write(project.join("src").join("lib.rs"), "pub mod project;\n")?;
        fs::write(
            project.join("src").join("project.rs"),
            "pub fn answer() -> u32 {\n    42\n}\n",
        )?;
        // The macro is defined in a helper file and expands inside the
        // test module, so `project::` in its body resolves there.
        fs::write(integration.join("x").join("mod.rs"), "pub mod helper;\n")?;
        fs::write(
            integration.join("x").join("helper.rs"),
            "#[macro_export]\n\
             macro_rules! helper_answer {\n\
             \x20\x20\x20\x20() => { project::project::answer() };\n\
             }\n",
        )?;
        fs::write(
            integration.join("mod.rs"),
            "// rudzio_test marker\n\
             #![allow(clippy::tests_outside_test_module)]\n\
             \n\
             mod x;\n\
             \n\
             use rudzio::common::context::{Suite, Test};\n\
             use rudzio::runtime::tokio::Multithread as TokioMultithread;\n\
             \n\
             #[rudzio::suite([(runtime = TokioMultithread::new, suite = Suite, test = Test)])]\n\
             mod tests {\n\
             \x20\x20\x20\x20#[rudzio::test]\n\
             \x20\x20\x20\x20fn helper_macro_answer_resolves() -> anyhow::Result<()> {\n\
             \x20\x20\x20\x20\x20\x20\x20\x20anyhow::ensure!(crate::helper_answer!() == 42, \"expected 42\");\n\
             \x20\x20\x20\x20\x20\x20\x20\x20Ok(())\n\
             \x20\x20\x20\x20}\n\
             }\n\
             \n\
             #[rudzio::main]\n\
             fn main() {}\n",
        )?;

        let output = run_cargo_rudzio(root, ctx.cargo_home(), ctx.cargo_target_dir(), &[])?;
        let text = combined_output(&output);
        anyhow::ensure!(
            output.status.success(),
            "cargo rudzio test must exit 0; exit = {:?}\n--- output ---\n{text}",
            output.status.code(),
        );
        assert_summary(
            &text,
            RunSummary::builder()
                .passed(1)
                .failed(0)
                .panicked(0)
                .timed_out(0)
                .cancelled(0)
                .ignored(0)
                .teardown_failed(0)
                .measured(0)
                .total(1)
                .filtered_out(0)
                .build()?,
        )?;
        assert_exact_test_names(
            &text,
            &["project::integration::helper_macro_answer_resolves"],
        )
    }

    #[rudzio::test]
    fn self_named_local_module_shadows_alias(ctx: &IsolatedCargoTest) -> anyhow::Result<()> {
        let workspace = TempDir::new_in(ctx.suite_tempdir())?;
        let root: &Path = workspace.path();
        write_workspace_manifest(root, &["project"])?;

        let project = root.join("project");
        fs::create_dir_all(project.join("src"))?;
        fs::create_dir_all(project.join("tests").join("integration"))?;
        write_lib_member_manifest(&project, "project", "project")?;
        fs::write(project.join("src").join("lib.rs"), "pub mod project;\n")?;
        fs::write(
            project.join("src").join("project.rs"),
            "pub fn answer() -> u32 {\n    42\n}\n",
        )?;
        fs::write(
            project.join("tests").join("integration").join("mod.rs"),
            "// rudzio_test marker\n\
             #![allow(clippy::tests_outside_test_module)]\n\
             \n\
             use rudzio::common::context::{Suite, Test};\n\
             use rudzio::runtime::tokio::Multithread as TokioMultithread;\n\
             \n\
             #[rudzio::suite([(runtime = TokioMultithread::new, suite = Suite, test = Test)])]\n\
             mod tests {\n\
             \x20\x20\x20\x20mod project {\n\
             \x20\x20\x20\x20\x20\x20\x20\x20pub fn answer() -> u32 {\n\
             \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x207\n\
             \x20\x20\x20\x20\x20\x20\x20\x20}\n\
             \x20\x20\x20\x20}\n\
             \n\
             \x20\x20\x20\x20#[rudzio::test]\n\
             \x20\x20\x20\x20fn local_module_shadows_alias() -> anyhow::Result<()> {\n\
             \x20\x20\x20\x20\x20\x20\x20\x20anyhow::ensure!(self::project::answer() == 7, \"expected local 7\");\n\
             \x20\x20\x20\x20\x20\x20\x20\x20anyhow::ensure!(project::answer() == 7, \"expected local 7\");\n\
             \x20\x20\x20\x20\x20\x20\x20\x20Ok(())\n\
             \x20\x20\x20\x20}\n\
             }\n\
             \n\
             #[rudzio::main]\n\
             fn main() {}\n",
        )?;

        let output = run_cargo_rudzio(root, ctx.cargo_home(), ctx.cargo_target_dir(), &[])?;
        let text = combined_output(&output);
        anyhow::ensure!(
            output.status.success(),
            "cargo rudzio test must exit 0; exit = {:?}\n--- output ---\n{text}",
            output.status.code(),
        );
        assert_summary(
            &text,
            RunSummary::builder()
                .passed(1)
                .failed(0)
                .panicked(0)
                .timed_out(0)
                .cancelled(0)
                .ignored(0)
                .teardown_failed(0)
                .measured(0)
                .total(1)
                .filtered_out(0)
                .build()?,
        )?;
        assert_exact_test_names(&text, &["project::integration::local_module_shadows_alias"])
    }
}
