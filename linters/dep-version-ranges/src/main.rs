//! Enforces the dependency-version scheme for the rudzio workspace
//! (operator decision, REL020-DEPRANGES).
//!
//! # The rule
//!
//! A dependency version string may be exactly one of two forms:
//!
//! * `^X.Y.Z` — a caret range with a FULL `MAJOR.MINOR.PATCH` version
//!   (optional `-prerelease` / `+build` suffix). Permitted only for the
//!   REGULAR `[dependencies]` / `[target.*.dependencies]` of a published
//!   library crate.
//! * `=X.Y.Z` — an exact pin, same full-version shape. Required everywhere
//!   else: binaries, dev-dependencies, build-dependencies, fixtures, linters.
//!
//! Any other form — bare `1.2.3`, partial `1` / `1.2`, `>=`, `~`, `<`, `*`,
//! wildcards, ranges — is a violation, regardless of context.
//!
//! Git dependencies must pin a full 40-character `rev` (no branch/tag-only).
//!
//! # Resolution of the "one version string" problem
//!
//! Versions are defined once in `[workspace.dependencies]`; members consume
//! them via `{ workspace = true }`. A single workspace entry can therefore
//! back both a library regular dependency AND a binary/dev dependency (e.g.
//! `anyhow` backs `rudzio`'s regular dep and `cargo-rudzio`'s regular dep).
//! The workspace entry is classified by its MOST-STRICT consumer: if any
//! library crate uses the name as a regular `{ workspace = true }` dep, the
//! entry must be `^X.Y.Z`; the binary/dev consumers then rely on Cargo.lock
//! for reproducibility (the documented carve-out). Only INLINE versions in
//! non-library / dev / build sections are forced to `=X.Y.Z`.
//!
//! # Skip dirs
//!
//! * `target/` — build artefacts.
//! * `.git/`.
//! * `migrate/fixtures/` — golden migration test data (deliberate input).
//! * `fixtures/tests/fixtures/` — trybuild compile-pass inputs.
//!
//! # Output
//!
//! * Detailed report at `linters/dep-version-ranges-report.txt`.
//! * Summary counts to stdout.
//! * Exit code non-zero iff any violation.

use std::collections::BTreeSet;
use std::env;
use std::fmt::Write as _;
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Result, anyhow};
use lint_ndjson::{extract_flag, write_file};
use toml::Value;
use walkdir::WalkDir;

mod locate;

const CONFIG_PATH: &str = "linters/dep-version-ranges/library-crates.toml";
const REPORT_PATH: &str = "linters/dep-version-ranges-report.txt";
const SKIP_DIRS: &[&str] = &[
    "target",
    ".git",
    "migrate/fixtures",
    "fixtures/tests/fixtures",
];

/// Classification of a version string.
#[derive(Debug, Clone, PartialEq, Eq)]
enum VersionClass {
    /// `^X.Y.Z` (full version, optional suffix).
    Caret,
    /// `=X.Y.Z` (full version, optional suffix).
    Exact,
    /// Anything else (bare, partial, range, wildcard, malformed suffix).
    Invalid(String),
}

/// A dependency-table section and its role in the caret/exact split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    /// `[dependencies]` or `[target.*.dependencies]`.
    Regular,
    /// `[dev-dependencies]` or `[target.*.dev-dependencies]`.
    Dev,
    /// `[build-dependencies]` or `[target.*.build-dependencies]`.
    Build,
}

impl Section {
    fn is_regular(self) -> bool {
        matches!(self, Section::Regular)
    }
}

/// One detected version-policy violation.
#[derive(Debug, Clone)]
struct Violation {
    manifest: PathBuf,
    /// Human-readable location (`[workspace.dependencies]` or `<section>`).
    location: String,
    /// Dependency key (or `<manifest>` for a package-level issue).
    key: String,
    detail: String,
}

/// True if `s` is `MAJOR.MINOR.PATCH` with an optional `-prerelease` /
/// `+build` suffix of `[0-9A-Za-z.+-]` characters.
fn is_full_version(s: &str) -> bool {
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let mut it = s.splitn(2, |c| c == '-' || c == '+');
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `core.split('.').collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let core = it.next().unwrap_or_default();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `core.split('.').collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let nums: Vec<&str> = core.split('.').collect();
    if nums.len() != 3 {
        return false;
    }
    for n in &nums {
        if n.is_empty() || !n.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    if let Some(suffix) = it.next() {
        if !suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        {
            return false;
        }
    }
    true
}

/// Classify a version string into [`VersionClass`].
fn classify(raw: &str) -> VersionClass {
    let s = raw.trim();
    if let Some(rest) = s.strip_prefix('^') {
        // TODO(lint/no-to-string): owned-string conversion via `raw.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return if is_full_version(rest) {
            VersionClass::Caret
        } else {
            // TODO(lint/no-to-string): owned-string conversion via `raw.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            VersionClass::Invalid(raw.to_string())
        };
    // TODO(lint/no-to-string): owned-string conversion via `raw.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    }
    if let Some(rest) = s.strip_prefix('=') {
        return if is_full_version(rest) {
            // TODO(lint/no-to-string): owned-string conversion via `raw.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            VersionClass::Exact
        } else {
            // TODO(lint/no-to-string): owned-string conversion via `raw.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            VersionClass::Invalid(raw.to_string())
        };
    }
    // TODO(lint/no-to-string): owned-string conversion via `raw.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    VersionClass::Invalid(raw.to_string())
}

/// The required class for a version in a given context: caret only when the
/// owning crate is a published library AND the section is a regular dep.
fn expected_class(is_library_crate: bool, section: Section) -> VersionClass {
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    if is_library_crate && section.is_regular() {
        VersionClass::Caret
    } else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("invalid version form `{raw}`")`; use a memory-mapped, reused-buffer, or borrowed alternative
        VersionClass::Exact
    }
}
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "caret `{version}` is not allowed here (must be `=X.Y.Z`)"

/// Validate `version` against `expected`. `None` means "no version present"
/// (path-only / workspace-inherited / git-without-version) — always OK here.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "exact pin `{version}` is not allowed for a library regular dep (must be `^X.Y.Z`)"
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn validate_version(version: Option<&str>, expected: &VersionClass) -> Option<String> {
    let version = version?;
    // TODO(lint/panic-macros): `unreachable!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
    match (classify(version), expected) {
        // TODO(lint/panic-macros): `unreachable!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("invalid version form `{raw}`")`; use a memory-mapped, reused-buffer, or borrowed alternative
        (VersionClass::Invalid(raw), _) => Some(format!("invalid version form `{raw}`")),
        (VersionClass::Caret, VersionClass::Caret) => None,
        (VersionClass::Exact, VersionClass::Exact) => None,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "caret `{version}` is not allowed here (must be `=X.Y.Z`)"
        (VersionClass::Caret, VersionClass::Exact) => Some(format!(
            "caret `{version}` is not allowed here (must be `=X.Y.Z`)"
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        )),
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "exact pin `{version}` is not allowed for a library regular dep (must be `^X.Y.Z`)"
        (VersionClass::Exact, VersionClass::Caret) => Some(format!(
            "exact pin `{version}` is not allowed for a library regular dep (must be `^X.Y.Z`)"
        )),
        // TODO(lint/panic-macros): `unreachable!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        (VersionClass::Caret, VersionClass::Invalid(_)) => unreachable!(),
        // TODO(lint/panic-macros): `unreachable!` panics or aborts the program. Return a `Result` and propagate the error with `?` instead.
        (VersionClass::Exact, VersionClass::Invalid(_)) => unreachable!(),
    }
}

/// Extract the version string from a dependency entry value. Returns `None`
/// for path-only (`{ path = ".." }` with no `version`), workspace-inherited
/// (`{ workspace = true }`), or git deps (validated separately).
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn dep_version(value: &Value) -> Option<&str> {
    match value {
        Value::String(s) => Some(s.as_str()),
        Value::Table(t) => t.get("version").and_then(Value::as_str),
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        _ => None,
    }
}

/// True if the entry is `{ workspace = true }` (version inherited).
fn is_workspace_inherited(value: &Value) -> bool {
    matches!(value, Value::Table(t) if t.contains_key("workspace"))
}

// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
/// True if the entry is a path dep with no `version` field (e.g. the
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// `rudzio = { path = "." }` self dev-deps that must not ship a version).
fn is_path_only(value: &Value) -> bool {
    matches!(value, Value::Table(t) if t.contains_key("path") && !t.contains_key("version"))
}

/// Return the `git.rev` of a git dependency entry, if it is one.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn git_rev(value: &Value) -> Option<&str> {
    match value {
        Value::Table(t) if t.contains_key("git") => t.get("rev").and_then(Value::as_str),
        _ => None,
    }
}

/// Collect every dependency table from a parsed manifest document, tagged
/// with its [`Section`] kind (walking `[target.*]` sub-tables too).
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn collect_sections<'a>(doc: &'a Value) -> Vec<(Section, &'a toml::map::Map<String, Value>)> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<(Section, &'a toml::map::Map<String, Value>)> = Vec::new();
    let Some(table) = doc.as_table() else {
        return out;
    };
    for (key, val) in table {
        let section = match key.as_str() {
            "dependencies" => Some(Section::Regular),
            "dev-dependencies" => Some(Section::Dev),
            "build-dependencies" => Some(Section::Build),
            _ => None,
        };
        if let (Some(section), Some(entries)) = (section, val.as_table()) {
            out.push((section, entries));
        }
    }
    if let Some(targets) = table.get("target").and_then(Value::as_table) {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        for tval in targets.values() {
            let Some(tt) = tval.as_table() else { continue };
            for (key, val) in tt {
                let section = match key.as_str() {
                    "dependencies" => Some(Section::Regular),
                    "dev-dependencies" => Some(Section::Dev),
                    "build-dependencies" => Some(Section::Build),
                    _ => None,
                };
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                if let (Some(section), Some(entries)) = (section, val.as_table()) {
                    out.push((section, entries));
                }
            }
        }
    }
    out
}

/// The package name of a manifest, if it declares a `[package]`.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn package_name(doc: &Value) -> Option<String> {
    doc.get("package")
        .and_then(Value::as_table)
        .and_then(|p| p.get("name"))
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        .and_then(Value::as_str)
        .map(str::to_string)
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
}

/// The `[workspace.dependencies]` table of a manifest, if present.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn workspace_deps(doc: &Value) -> Option<&toml::map::Map<String, Value>> {
    doc.get("workspace")
        .and_then(Value::as_table)
        .and_then(|w| w.get("dependencies"))
        .and_then(Value::as_table)
}

/// A parsed manifest file.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
struct Manifest {
    path: PathBuf,
    doc: Value,
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
}

// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn parse_manifest(path: &Path) -> Result<Manifest> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let text =
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        fs::read_to_string(path).map_err(|err| anyhow!("reading {}: {}", path.display(), err))?;
    let doc: Value =
        // TODO(lint/no-to-string): owned-string conversion via `name.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        toml::from_str(&text).map_err(|err| anyhow!("parsing {}: {}", path.display(), err))?;
    Ok(Manifest {
        path: path.to_path_buf(),
        doc,
    })
}

/// Load the explicit library-crate allowlist. Missing file → empty (every
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// crate is treated as binary/dev, so caret is never permitted).
fn load_library_crates(repo_root: &Path) -> Result<BTreeSet<String>> {
    let path = repo_root.join(CONFIG_PATH);
    if !path.exists() {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(BTreeSet::new());
    }
    let text =
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        fs::read_to_string(&path).map_err(|err| anyhow!("reading {}: {}", path.display(), err))?;
    let doc: Value =
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        toml::from_str(&text).map_err(|err| anyhow!("parsing {}: {}", path.display(), err))?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut names = BTreeSet::new();
    if let Some(arr) = doc.get("library_crates").and_then(Value::as_array) {
        for item in arr {
            if let Some(name) = item.as_str() {
                // TODO(lint/no-to-string): owned-string conversion via `name.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                names.insert(name.to_string());
            }
        }
    }
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    Ok(names)
}

/// Discover every `Cargo.toml` under `repo_root`, skipping `SKIP_DIRS`.
fn discover_manifests(repo_root: &Path) -> Vec<PathBuf> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut paths = Vec::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `manifests .iter()
    for entry in WalkDir::new(repo_root).into_iter() {
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_file() {
            continue;
        }
        if entry.file_name() != "Cargo.toml" {
            continue;
        }
        let abs = entry.path();
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        let Ok(relative) = abs.strip_prefix(repo_root) else {
            continue;
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        };
        if SKIP_DIRS.iter().any(|skip| relative.starts_with(skip)) {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            continue;
        }
        paths.push(abs.to_path_buf());
    }
    paths.sort();
    paths
}

/// The parent directory of a manifest path (the crate/workspace directory).
fn manifest_dir(path: &Path) -> PathBuf {
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    path.parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

/// Manifest paths that declare a `[workspace]` table (workspace roots).
fn workspace_roots(manifests: &[Manifest]) -> Vec<&Manifest> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `manifests .iter()
    manifests
        .iter()
        .filter(|m| m.doc.get("workspace").is_some())
        .collect()
}

/// The member directories of a workspace root: the root's own directory (if
/// it also declares a `[package]`) plus each `[workspace.members]` entry
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// resolved against the root's directory.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn member_dirs(root: &Manifest) -> Vec<PathBuf> {
    let root_dir = manifest_dir(&root.path);
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut dirs = Vec::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    if package_name(&root.doc).is_some() {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        dirs.push(root_dir.clone());
    }
    if let Some(members) = root
        .doc
        .get("workspace")
        .and_then(|w| w.get("members"))
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        .and_then(Value::as_array)
    {
        for m in members {
            if let Some(s) = m.as_str() {
                dirs.push(root_dir.join(s));
            }
        }
    }
    dirs
}

/// True if `manifest` is a member of the workspace identified by `dirs`.
fn is_member(manifest: &Manifest, dirs: &[PathBuf]) -> bool {
    let dir = manifest_dir(&manifest.path);
    dirs.iter().any(|d| *d == dir)
}

// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// Run the full validation over the workspace.
fn run_validation(repo_root: &Path) -> Result<Vec<Violation>> {
    let library_crates = load_library_crates(repo_root)?;
    let manifest_paths = discover_manifests(repo_root);
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut manifests = Vec::new();
    for path in &manifest_paths {
        manifests.push(parse_manifest(path)?);
    }

    let roots = workspace_roots(&manifests);
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut violations: Vec<Violation> = Vec::new();
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

    // TODO(lint/no-to-string): owned-string conversion via `"[workspace.dependencies]".to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // Pass A: each workspace's `[workspace.dependencies]`, scoped so a
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // library-crate `{ workspace = true }` reference only widens to caret
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("git dep must pin a full 40-char rev, got `{rev}`")`; use a memory-mapped, reused-buffer, or borrowed alternative
    // within its OWN workspace (the separate linters/ workspace keeps exact
    // pins for the same crate names without colliding).
    for root in &roots {
        let dirs = member_dirs(root);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut library_regular_ws: BTreeSet<String> = BTreeSet::new();
        for m in &manifests {
            if !is_member(m, &dirs) {
                continue;
            }
            let Some(name) = package_name(&m.doc) else {
                continue;
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            };
            // TODO(lint/no-to-string): owned-string conversion via `"[workspace.dependencies]".to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            if !library_crates.contains(&name) {
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                continue;
            }
            for (section, entries) in collect_sections(&m.doc) {
                if !section.is_regular() {
                    continue;
                }
                for (key, val) in entries {
                    if is_workspace_inherited(val) {
                        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                        library_regular_ws.insert(key.clone());
                    }
                }
            }
        }
        let Some(wdeps) = workspace_deps(&root.doc) else {
            continue;
        };
        for (key, val) in wdeps {
            // git dep -> must pin a full 40-char rev.
            if let Some(rev) = git_rev(val) {
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                if rev.len() != 40 || !rev.chars().all(|c| c.is_ascii_hexdigit()) {
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    violations.push(Violation {
                        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("git dep must pin a full 40-char rev, got `{rev}`")`; use a memory-mapped, reused-buffer, or borrowed alternative
                        manifest: root.path.clone(),
                        // TODO(lint/no-to-string): owned-string conversion via `"[workspace.dependencies]".to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                        location: "[workspace.dependencies]".to_string(),
                        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                        key: key.clone(),
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("git dep must pin a full 40-char rev, got `{rev}`")`; use a memory-mapped, reused-buffer, or borrowed alternative
                        detail: format!("git dep must pin a full 40-char rev, got `{rev}`"),
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    });
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                }
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                continue;
            }
            let expected = if library_regular_ws.contains(key) {
                VersionClass::Caret
            } else {
                VersionClass::Exact
            };
            if let Some(detail) = validate_version(dep_version(val), &expected) {
                violations.push(Violation {
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    manifest: root.path.clone(),
                    // TODO(lint/no-to-string): owned-string conversion via `"[workspace.dependencies]".to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    location: "[workspace.dependencies]".to_string(),
                    // TODO(lint/no-to-string): owned-string conversion via `"[dev-dependencies]".to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    // TODO(lint/no-to-string): owned-string conversion via `"[build-dependencies]".to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    key: key.clone(),
                    detail,
                });
            }
        }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{} {} {}: {}",
    }

    // Pass B: inline versions in member manifests.
    for m in &manifests {
        let name = package_name(&m.doc);
        let is_library = name.as_ref().is_some_and(|n| library_crates.contains(n));
        for (section, entries) in collect_sections(&m.doc) {
            let location = section_label(section);
            for (key, val) in entries {
                // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
                if is_workspace_inherited(val) || is_path_only(val) {
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                    continue;
                }
                if let Some(rev) = git_rev(val) {
                    if rev.len() != 40 || !rev.chars().all(|c| c.is_ascii_hexdigit()) {
                        violations.push(Violation {
                            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                            manifest: m.path.clone(),
                            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                            location: location.clone(),
                            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                            key: key.clone(),
                            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("git dep must pin a full 40-char rev, got `{rev}`")`; use a memory-mapped, reused-buffer, or borrowed alternative
                            detail: format!("git dep must pin a full 40-char rev, got `{rev}`"),
                        });
                    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
                    }
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                    continue;
                }
                let expected = expected_class(is_library, section);
                if let Some(detail) = validate_version(dep_version(val), &expected) {
                    violations.push(Violation {
                        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                        manifest: m.path.clone(),
                        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                        location: location.clone(),
                        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                        key: key.clone(),
                        detail,
                    });
                }
            }
        }
    }

    Ok(violations)
}

// TODO(lint/shared-error-types): error type `bool` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
fn section_label(section: Section) -> String {
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    match section {
        // TODO(lint/no-to-string): owned-string conversion via `"[dependencies]".to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Section::Regular => "[dependencies]".to_string(),
        // TODO(lint/no-to-string): owned-string conversion via `"[dev-dependencies]".to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Section::Dev => "[dev-dependencies]".to_string(),
        // TODO(lint/no-to-string): owned-string conversion via `"[build-dependencies]".to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Section::Build => "[build-dependencies]".to_string(),
    }
}

fn format_violation(v: &Violation) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{} {} {}: {}",
    format!(
        "{} {} {}: {}",
        v.manifest.display(),
        v.location,
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        v.key,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `env::args().skip(1).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        v.detail
    )
}

// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn write_report(repo_root: &Path, violations: &[Violation]) -> Result<()> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut body = String::new();
    writeln!(body, "# dep-version-ranges report")?;
    writeln!(body)?;
    writeln!(body, "Violations: {}", violations.len())?;
    writeln!(body)?;
    for v in violations {
        writeln!(body, "  {}", format_violation(v))?;
    }
    let report_path = repo_root.join(REPORT_PATH);
    fs::write(&report_path, body)
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        .map_err(|err| anyhow!("writing {}: {}", report_path.display(), err))?;
    Ok(())
}

// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn emit_ndjson(repo_root: &Path, out: &Path, violations: &[Violation]) -> Result<()> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut findings = Vec::new();
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    for v in violations {
        // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
        let relative = v
            // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            .manifest
            // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            .strip_prefix(repo_root)
            // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .map_err(|err| anyhow!("{} not under {}: {err}", v.manifest.display(), repo_root.display()))?;
        let relative = relative.to_string_lossy();
        // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
        let text = fs::read_to_string(&v.manifest)
            // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            .map_err(|err| anyhow!("reading {}: {}", v.manifest.display(), err))?;
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        findings.push(locate::to_finding(&locate::Site {
            // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            manifest: &relative,
            location: &v.location,
            key: &v.key,
            // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
            detail: &v.detail,
            // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
            manifest_text: &text,
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        })?);
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    }
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    write_file(out, &findings)?;
    Ok(())
}
// TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.

// TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
// TODO(lint/shared-error-types): error type `bool` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
fn run(ndjson_out: Option<&Path>) -> Result<bool> {
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    let repo_root = env::current_dir().map_err(|err| anyhow!("getting cwd: {err}"))?;
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    let violations = run_validation(&repo_root)?;
    write_report(&repo_root, &violations)?;
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    if let Some(out) = ndjson_out {
        emit_ndjson(&repo_root, out, &violations)?;
    }
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    println!(
        // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
        "dep-version-ranges: scanned. violations={}.",
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        violations.len()
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    );
    for v in violations.iter().take(20) {
        println!("  {}", format_violation(v));
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    }
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    if violations.len() > 20 {
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        println!("  … and {} more.", violations.len() - 20);
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    }
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    Ok(violations.is_empty())
// TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
}

// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
// TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
fn main() -> ExitCode {
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `env::args().skip(1).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let args: Vec<String> = env::args().skip(1).collect();
    let (ndjson_out, rest) = match extract_flag(&args) {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        Ok(parsed) => parsed,
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        Err(err) => {
            eprintln!("dep-version-ranges: {err}");
            return ExitCode::from(2);
        // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
        }
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    };
    if let Some(unknown) = rest.first() {
        eprintln!("dep-version-ranges: unknown argument {unknown:?}");
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        return ExitCode::from(2);
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    }
    match run(ndjson_out.as_deref()) {
        Ok(true) => ExitCode::SUCCESS,
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        Ok(false) => ExitCode::FAILURE,
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        Err(err) => {
            eprintln!("dep-version-ranges: fatal: {err:#}");
            ExitCode::FAILURE
        // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
        }
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    }
}

// TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
#[cfg(test)]
mod tests {
    use super::*;
// TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).

    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn caret_full_version_classifies_as_caret() {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(classify("^1.0.104"), VersionClass::Caret);
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(classify("^0.11.0"), VersionClass::Caret);
        // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
        assert_eq!(classify("^1.54.1"), VersionClass::Caret);
    }
// TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).

    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    #[test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn exact_full_version_classifies_as_exact() {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
        assert_eq!(classify("=1.0.104"), VersionClass::Exact);
        // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(classify("=0.23.1"), VersionClass::Exact);
        // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
        assert_eq!(classify("=3.27.0"), VersionClass::Exact);
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    }
// TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).

    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
    fn prerelease_and_build_suffix_are_full_versions() {
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(classify("^1.0.0-alpha.1"), VersionClass::Caret);
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(classify("=1.0.0+build.5"), VersionClass::Exact);
        // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
        assert_eq!(classify("=1.0.0-alpha.1+build.5"), VersionClass::Exact);
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    }
// TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).

    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    #[test]
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    fn bare_version_is_invalid() {
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        // bare `1.2.3` (no caret/equals prefix) is forbidden.
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(matches!(classify("1.2.3"), VersionClass::Invalid(_)));
        // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
        // bare `1.2` (partial) is forbidden.
        // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
        assert!(matches!(classify("1.2"), VersionClass::Invalid(_)));
        // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
        // bare `1` is forbidden.
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(matches!(classify("1"), VersionClass::Invalid(_)));
    }

    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn partial_caret_is_invalid() {
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(matches!(classify("^1.2"), VersionClass::Invalid(_)));
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(matches!(classify("^1"), VersionClass::Invalid(_)));
    }

    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn range_and_wildcard_operators_are_invalid() {
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(matches!(classify(">=1.2.3"), VersionClass::Invalid(_)));
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(matches!(classify("~1.2.3"), VersionClass::Invalid(_)));
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(matches!(classify("<1.2.3"), VersionClass::Invalid(_)));
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(matches!(classify("*"), VersionClass::Invalid(_)));
    }

    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn caret_accepted_for_library_regular_dep() {
        // Library crate + regular section expects caret; a caret passes.
        let expected = expected_class(true, Section::Regular);
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(expected, VersionClass::Caret);
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(validate_version(Some("^1.0.104"), &expected).is_none());
    }

    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn caret_rejected_for_binary_or_dev_dep() {
        // Binary crate regular dep must be exact; caret is rejected.
        let expected = expected_class(false, Section::Regular);
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(expected, VersionClass::Exact);
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(validate_version(Some("^1.0.104"), &expected).is_some());
        // Dev-dep of a library crate must also be exact.
        let expected_dev = expected_class(true, Section::Dev);
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(expected_dev, VersionClass::Exact);
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(validate_version(Some("^1.0.104"), &expected_dev).is_some());
    }

    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn exact_accepted_where_required() {
        // Binary-only workspace entry / dev dep: exact passes.
        let expected = expected_class(false, Section::Regular);
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(validate_version(Some("=0.23.1"), &expected).is_none());
        // Library dev-dep: exact passes.
        let expected_dev = expected_class(true, Section::Dev);
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(validate_version(Some("=3.27.0"), &expected_dev).is_none());
    }

    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn exact_rejected_for_library_regular_dep() {
        let expected = expected_class(true, Section::Regular);
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(validate_version(Some("=1.0.104"), &expected).is_some());
    }

    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn invalid_form_fails_regardless_of_context() {
        for expected in [VersionClass::Caret, VersionClass::Exact] {
            // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            assert!(validate_version(Some("1.2"), &expected).is_some());
            // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            assert!(validate_version(Some(">=1.2.3"), &expected).is_some());
            // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            assert!(validate_version(Some("*"), &expected).is_some());
        }
    }

    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn workspace_and_path_only_entries_have_no_inline_version() {
        // `{ workspace = true }` carries no inline version -> nothing to check.
        // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
        let ws: Value = toml::from_str("x = { workspace = true }").unwrap();
        // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
        let entry = ws.get("x").unwrap();
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(is_workspace_inherited(entry));
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(dep_version(entry).is_none());

        // `{ path = ".." }` (no version) is the self dev-dep cycle.
        // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
        let p: Value = toml::from_str("x = { path = \"..\" }").unwrap();
        // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
        let entry = p.get("x").unwrap();
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(is_path_only(entry));
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(dep_version(entry).is_none());
    }

    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn full_version_shape_validation() {
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(is_full_version("1.0.104"));
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(is_full_version("0.11.0"));
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(!is_full_version("1.2"));
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(!is_full_version("1"));
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(!is_full_version("1.2.3.4"));
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(!is_full_version(""));
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(!is_full_version("a.b.c"));
    }

    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    // TODO(lint/test-returns-anyhow-result): Test functions must return `anyhow::Result<...>` so failures propagate as errors instead of panicking. Add `-> anyhow::Result<()>` to the signature.
    fn git_rev_must_be_40_hex() {
        // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
        let v: Value = toml::from_str("x = { git = \"https://e\", rev = \"abc123\" }").unwrap();
        // TODO(lint/unwrap-methods): `unwrap`/`expect` panics when the value is `None` or `Err`. Use `.get()`, `?`, or return a `Result` instead.
        let rev = git_rev(v.get("x").unwrap());
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(rev, Some("abc123"));
        // TODO(lint/assert-macros): `assert_ne!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_ne!(rev.unwrap().len(), 40);
    }
}
