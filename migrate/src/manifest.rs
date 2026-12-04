//! Cargo.toml edits via `toml_edit`. Preserves comments, key order,
//! and whitespace outside the regions we touch.

use std::collections::BTreeSet;
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result};
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, value};

use crate::backup;
use crate::cli::RuntimeChoice;

/// Per-package collection of edits to apply to a `Cargo.toml`.
#[derive(Debug)]
#[non_exhaustive]
pub struct Edits {
    /// `[[bin]]` target names from `cargo metadata`. Each one gets a
    /// `[[bin]] test = false` entry in the manifest after migration,
    /// so the rudzio-main binaries don't fire libtest on every
    /// `cargo test` pass with zero test functions to report.
    pub bin_names: Vec<String>,
    /// Whether ANY src/**/*.rs file in this package was rewritten —
    /// drives the `autotests = false` decision. A tests-only
    /// migration doesn't need it; the user's lib unit tests aren't
    /// affected.
    pub had_src_conversion: bool,
    /// Whether this package has a `src/lib.rs` that could host the
    /// `#[cfg(test)] #[rudzio::main] fn main() {}` entry point.
    /// When false (bin-only crates, or libs whose root isn't at
    /// the canonical path), `[lib] harness = false` isn't safe to
    /// emit — Cargo would complain about `[lib]` with no actual
    /// lib target — and we skip that edit.
    pub has_lib_rs: bool,
    /// Bool subset for "we need to add this dep / cfg" — split out so
    /// the parent struct doesn't trip `struct_excessive_bools`.
    pub needs: Needs,
    /// Async runtimes referenced by any rewritten test in this
    /// package. Used to compute the `features = [...]` list when
    /// emitting the `rudzio` dev-dependency. Empty means a
    /// tests-only / cfg-broadening run with no runtime promotion;
    /// the dep emit is skipped entirely.
    pub runtimes: BTreeSet<RuntimeChoice>,
    /// Synthesized `[[test]]` entries: one per integration test file
    /// the rewriter touched.
    pub tests_integration: Vec<IntegrationTestEntry>,
    /// Names found in the workspace's `[workspace.dependencies]`.
    /// When `rudzio` / `anyhow` is in here we emit
    /// `{ workspace = true, ... }` instead of hard-coding a version.
    pub workspace_dep_names: BTreeSet<String>,
}

/// One synthesized `[[test]]` entry to ensure exists in the package's
/// `Cargo.toml`.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct IntegrationTestEntry {
    /// `[[test]] name` value.
    pub name: String,
    /// `[[test]] path` value, relative to the package root.
    pub path: String,
}

/// Bool flags gating a Cargo.toml *addition* (a new dep / cfg). Split
/// from [`Edits`] so neither trips `struct_excessive_bools`.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Needs {
    /// True when the rewriter introduced an `anyhow::*` reference and
    /// the manifest needs `anyhow` as a dev-dep.
    pub anyhow: bool,
    /// True when a rewritten file references the `rudzio_test` cfg
    /// symbol (via the `cfg(any(test, rudzio_test))` rewrite or the
    /// synthesized integration-file wrapper module). The package's
    /// Cargo.toml then needs a
    /// `[lints.rust] unexpected_cfgs = { check-cfg = ['cfg(rudzio_test)'] }`
    /// entry so Rust 1.80+'s unknown-cfg warning doesn't fire.
    pub rudzio_test_cfg: bool,
}

impl Edits {
    /// Empty edits — every field cleared. Replaces the prior
    /// `Default::default()` per P-1 (no `Default` impls in
    /// workspace-internal types). Sole consumer:
    /// `migrate::run::process_package`, which uses this in a
    /// struct-update pattern to seed only the fields it knows
    /// at call-time.
    #[inline]
    #[must_use]
    pub const fn empty() -> Self {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        Self {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            bin_names: Vec::new(),
            had_src_conversion: false,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            has_lib_rs: false,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            needs: Needs::empty(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            runtimes: BTreeSet::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            tests_integration: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            workspace_dep_names: BTreeSet::new(),
        }
    }
}

impl Needs {
    /// All-false flags. Replaces the prior `Default::default()` per
    /// P-1 (no `Default` impls in workspace-internal types).
    #[inline]
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            anyhow: false,
            rudzio_test_cfg: false,
        }
    }
}

/// Apply `edits` to `manifest_path`, writing back when the document
/// changed. Returns `true` iff the file was rewritten.
///
// TODO(lint/shared-error-types): error type `bool` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
/// # Errors
///
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Returns the underlying I/O or TOML parse error if reading,
/// parsing, backing up, or writing the manifest fails.
#[inline]
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
// TODO(lint/shared-error-types): error type `bool` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
pub fn apply(manifest_path: &Path, edits: &Edits) -> Result<bool> {
    // TODO(lint/no-to-string): owned-string conversion via `doc.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let source = fs::read_to_string(manifest_path)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("reading {}", manifest_path.display()))?;
    let mut doc: DocumentMut = source
        .parse()
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("parsing {}", manifest_path.display()))?;

    // TODO(lint/no-to-string): owned-string conversion via `doc.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let before = doc.to_string();

    if edits.had_src_conversion {
        set_autotests_false(&mut doc);
        if edits.has_lib_rs {
            // Unit tests live in the lib's own test target; libtest
            // doesn't understand `#[rudzio::test]`, so we have to
            // swap it out for a custom main. The matching
            // `#[cfg(test)] #[rudzio::main] fn main()` in src/lib.rs
            // is handled by `run.rs::ensure_lib_has_rudzio_main`.
            // Bin-only crates have no `[lib]` target, so setting
            // `[lib] harness = false` there would tell Cargo we
            // have a library that doesn't exist.
            set_lib_harness_false(&mut doc);
        }
    }
    if edits.has_lib_rs {
        set_lib_test_false(&mut doc);
    }
    for name in &edits.bin_names {
        set_bin_test_false(&mut doc, name);
    }
    // Only add `rudzio` as a dev-dep when at least one test fn was
    // actually wrapped into a rudzio suite — a crate whose only rewrite
    // was a `cfg_attr(test, ...) → cfg_attr(any(test, rudzio_test), ...)`
    // broadening doesn't need rudzio itself (that rewrite only
    // references the cfg symbol, not the crate).
    if !edits.runtimes.is_empty() {
        set_rudzio_dependency(
            &mut doc,
            &edits.runtimes,
            edits.workspace_dep_names.contains("rudzio"),
        );
    }
    // TODO(lint/no-to-string): owned-string conversion via `doc.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    if edits.needs.anyhow {
        set_anyhow_dependency(&mut doc, edits.workspace_dep_names.contains("anyhow"));
    }
    for entry in &edits.tests_integration {
        ensure_test_entry(&mut doc, entry);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("backing up {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    }
    if edits.needs.rudzio_test_cfg {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        ensure_check_cfg_rudzio_test(&mut doc);
    }

    // TODO(lint/no-to-string): owned-string conversion via `doc.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let after = doc.to_string();
    if before == after {
        return Ok(false);
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    }
    let _backup = backup::copy_before_write(manifest_path)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("backing up {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("backing up {}", manifest_path.display()))?;
    fs::write(manifest_path, &after)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("writing {}", manifest_path.display()))?;
    Ok(true)
}

/// True if either `[dependencies]` or `[dev-dependencies]` already
/// declares the named crate. Used to keep the tool from clobbering
/// a manually-curated entry — features may be tuned, paths may
/// point at a workspace fork, etc.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn dep_already_present(doc: &DocumentMut, name: &str) -> bool {
    for section in ["dependencies", "dev-dependencies"] {
        if let Some(tbl) = doc.as_table().get(section).and_then(Item::as_table)
            && tbl.contains_key(name)
        {
            return true;
        }
    }
    false
}

/// Ensure `[lints.rust] unexpected_cfgs = { level = "warn", check-cfg
/// = ['cfg(rudzio_test)'] }` is present. Merge-safe: if `[lints.rust]`
/// already exists, only the `check-cfg` array is touched (and only
/// to add the `cfg(rudzio_test)` entry if it's missing). `level` is
/// added only when `unexpected_cfgs` didn't already exist — we never
/// override a user-chosen severity.
fn ensure_check_cfg_rudzio_test(doc: &mut DocumentMut) {
    const CFG_ENTRY: &str = "cfg(rudzio_test)";
    let lints_was_absent = !doc.as_table().contains_key("lints");
    let lints = doc
        .as_table_mut()
        .entry("lints")
        .or_insert(Item::Table(Table::new()));
    let Some(lints_tbl) = lints.as_table_mut() else {
        return;
    };
    if lints_was_absent {
        // Avoid emitting a bare `[lints]` header before `[lints.rust]`.
        // toml_edit renders implicit parent tables without their own
        // header, which is what the user would normally write by hand.
        lints_tbl.set_implicit(true);
    }
    let rust = lints_tbl.entry("rust").or_insert(Item::Table(Table::new()));
    let Some(rust_tbl) = rust.as_table_mut() else {
        return;
    };
    let existed = rust_tbl.contains_key("unexpected_cfgs");
    let unexpected =
        rust_tbl
            .entry("unexpected_cfgs")
            .or_insert(Item::Value(toml_edit::Value::InlineTable({
                let mut table = InlineTable::new();
                let _lvl = table.insert("level", "warn".into());
                let mut arr = Array::new();
                arr.push(CFG_ENTRY);
                let _cc = table.insert("check-cfg", arr.into());
                table
            })));
    if !existed {
        return;
    }
    let Item::Value(toml_edit::Value::InlineTable(inline)) = unexpected else {
        return;
    };
    let check_cfg_item = inline
        .entry("check-cfg")
        .or_insert(toml_edit::Value::Array(Array::new()));
    if let toml_edit::Value::Array(arr) = check_cfg_item {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        let already = arr
            .iter()
            .any(|item| item.as_str().is_some_and(|text| text == CFG_ENTRY));
        if !already {
            arr.push(CFG_ENTRY);
        }
    }
}

/// Ensure a `[[test]]` entry covering `entry` exists, with `harness =
/// false` set. Match against `name` (most common — synthesised
/// entries use the file stem) or `path` (for crates that already have
/// a custom `[[test]] path = "..."` layout pointing at the same file
/// with a different `name`); leave other fields untouched. If no
/// match is found, append a minimal `name + path + harness` entry.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn ensure_test_entry(doc: &mut DocumentMut, entry: &IntegrationTestEntry) {
    let tests_item = doc
        .as_table_mut()
        .entry("test")
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
    let Some(arr) = tests_item.as_array_of_tables_mut() else {
        return;
    };
    for existing in arr.iter_mut() {
        let name_match = existing
            .get("name")
            .and_then(Item::as_str)
            .is_some_and(|text| text == entry.name);
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let path_match = existing
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            .get("path")
            .and_then(Item::as_str)
            .is_some_and(|text| text == entry.path);
        if name_match || path_match {
            let harness_is_false = existing
                .get("harness")
                .and_then(Item::as_bool)
                .is_some_and(|flag| !flag);
            if !harness_is_false {
                let _prev = existing.insert("harness", value(false));
            }
            return;
        }
    }
    let mut tbl = Table::new();
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let _prev_name = tbl.insert("name", value(entry.name.clone()));
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let _prev_path = tbl.insert("path", value(entry.path.clone()));
    let _prev_harness = tbl.insert("harness", value(false));
    arr.push(tbl);
}

/// Add `anyhow` to `[dev-dependencies]` if it isn't already declared.
/// Prefers `{ workspace = true }` when the workspace pins anyhow,
/// otherwise hard-codes `"1.0"`.
fn set_anyhow_dependency(doc: &mut DocumentMut, workspace_pins_anyhow: bool) {
    if dep_already_present(doc, "anyhow") {
        return;
    }
    let entry = if workspace_pins_anyhow {
        let mut tbl = InlineTable::new();
        let _w = tbl.insert("workspace", true.into());
        Item::Value(tbl.into())
    } else {
        value("1.0")
    };
    let dev_deps = doc
        .as_table_mut()
        .entry("dev-dependencies")
        .or_insert(Item::Table(Table::new()));
    let Some(dev_tbl) = dev_deps.as_table_mut() else {
        return;
    };
    let _prev = dev_tbl.insert("anyhow", entry);
}

/// Set `[package] autotests = false` to suppress libtest's auto-found
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
/// integration test pass — every `tests/*.rs` file is now wired
/// explicitly through `[[test]]` entries with `harness = false`.
fn set_autotests_false(doc: &mut DocumentMut) {
    let package = doc
        .as_table_mut()
        .entry("package")
        .or_insert(Item::Table(Table::new()));
    let Some(pkg) = package.as_table_mut() else {
        return;
    };
    let _prev = pkg.insert("autotests", value(false));
}

/// Ensure `[[bin]] name = "<name>"` has `test = false`. If an entry
/// already exists for that name, amend it in place; otherwise append
/// a minimal `name + test` entry. Cargo merges these with
/// auto-discovered bins (keyed by name), so we don't need to specify
/// `path`.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn set_bin_test_false(doc: &mut DocumentMut, bin_name: &str) {
    let bins_item = doc
        .as_table_mut()
        .entry("bin")
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
    let Some(arr) = bins_item.as_array_of_tables_mut() else {
        return;
    };
    for existing in arr.iter_mut() {
        let name_match = existing
            .get("name")
            .and_then(Item::as_str)
            .is_some_and(|text| text == bin_name);
        if name_match {
            // TODO(lint/no-to-string): owned-string conversion via `bin_name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            let already_false = existing
                .get("test")
                .and_then(Item::as_value)
                .and_then(toml_edit::Value::as_bool)
                .is_some_and(|flag| !flag);
            if !already_false {
                let _prev = existing.insert("test", value(false));
            }
            // `harness` is a test-target-only key. `test = false`
            // already suppresses the bin's auto-discovered test
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            // target, so a leftover `harness = false` is dead config
            // that invites the E0601 footgun (a reader applies it to
            // the bin's own `fn main`, which `clippy --all-targets`
            // then fails to find). Drop it.
            let _prev_harness = existing.remove("harness");
            return;
        }
    }
    let mut tbl = Table::new();
    // TODO(lint/no-to-string): owned-string conversion via `bin_name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let _prev_name = tbl.insert("name", value(bin_name.to_owned()));
    let _prev_test = tbl.insert("test", value(false));
    arr.push(tbl);
}

/// Set `[lib] harness = false` so the lib's test target runs
/// through the user's own `fn main` (i.e. `#[rudzio::main]`) rather
/// than libtest. If the user already set `harness = true`
/// explicitly we leave it — maybe they want libtest alongside.
/// Otherwise we flip it (or create the `[lib]` table if missing).
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn set_lib_harness_false(doc: &mut DocumentMut) {
    let lib = doc
        .as_table_mut()
        .entry("lib")
        .or_insert(Item::Table(Table::new()));
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    let Some(lib_tbl) = lib.as_table_mut() else {
        return;
    };
    // Preserve an explicit `harness = true` override (user opted
    // into libtest on purpose — e.g. running rudzio out of a
    // separate binary via tests/main.rs aggregation).
    let user_opted_in = lib_tbl
        .get("harness")
        .and_then(Item::as_value)
        .and_then(toml_edit::Value::as_bool)
        .is_some_and(|flag| flag);
    if user_opted_in {
        return;
    }
    let _prev = lib_tbl.insert("harness", value(false));
}

/// `[lib] test = false` suppresses cargo's default libtest "unit
/// tests" pass on the lib. Post-migration the lib has no stock
/// `#[test]` fns — they've been rewritten into `#[rudzio::test]`
/// and run via `#[rudzio::main]` — so the libtest pass is empty
/// noise. Respects an explicit `test = true` override.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn set_lib_test_false(doc: &mut DocumentMut) {
    let lib = doc
        .as_table_mut()
        .entry("lib")
        .or_insert(Item::Table(Table::new()));
    let Some(lib_tbl) = lib.as_table_mut() else {
        return;
    };
    let user_opted_in = lib_tbl
        .get("test")
        .and_then(Item::as_value)
        .and_then(toml_edit::Value::as_bool)
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        .is_some_and(|flag| flag);
    if user_opted_in {
        return;
    }
    let _prev = lib_tbl.insert("test", value(false));
}

/// Add `rudzio` to `[dev-dependencies]` with the right `features = [
/// "common", "<runtime>" ]` list. Skips if the dep is already
/// declared (preserves manually-tuned versions / paths). Falls back
/// to hard-coding `version = "0.1"` when the workspace doesn't pin
/// rudzio itself.
fn set_rudzio_dependency(
    doc: &mut DocumentMut,
    runtimes: &BTreeSet<RuntimeChoice>,
    workspace_pins_rudzio: bool,
) {
    if dep_already_present(doc, "rudzio") {
        return;
    }
    let features = {
        let mut arr = Array::new();
        arr.push("common");
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut feat_set: BTreeSet<&'static str> = BTreeSet::new();
        for runtime in runtimes {
            let _inserted = feat_set.insert(runtime.cargo_feature());
        }
        if feat_set.is_empty() {
            let _inserted = feat_set.insert(RuntimeChoice::TokioMt.cargo_feature());
        }
        for feat in feat_set {
            arr.push(feat);
        }
        arr
    };

    let mut table = InlineTable::new();
    if workspace_pins_rudzio {
        let _w = table.insert("workspace", true.into());
    } else {
        let _v = table.insert("version", "0.1".into());
    }
    let _f = table.insert("features", toml_edit::Value::from(features));

    // Library crates use rudzio at test-time only; the right home
    // is `[dev-dependencies]`. Falls back to `[dependencies]` only
    // for crates that don't have a [dev-dependencies] section
    // already (very rare — most do once any test fixture or
    // tempfile is involved).
    let dev_deps = doc
        .as_table_mut()
        .entry("dev-dependencies")
        .or_insert(Item::Table(Table::new()));
    let Some(dev_tbl) = dev_deps.as_table_mut() else {
        return;
    };
    let _prev = dev_tbl.insert("rudzio", Item::Value(table.into()));
}
