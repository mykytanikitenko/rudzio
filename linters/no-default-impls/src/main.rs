//! Detects every `impl Default for T` and `#[derive(Default)]`
//! attribute in the workspace. Fails CI on any hit per PLAN.md P-1
//! (Default impls removed workspace-wide; future Default impls
//! must be refactored to an explicit `empty()`/`new(...)` shape).
//!
//! # Why
//!
//! `Default` hides choices: a `T::default()` call has no source
//! location identifying which variant / which fields the caller
//! picked. Per PLAN.md P-1, workspace-internal types use explicit
//! `empty()` / `new(...)` / named-variant constructors so the
//! choice is visible at the call site. This linter guards against
//! `Default` creeping back in.
//!
//! # Scope
//!
//! Workspace-wide. Walks every `.rs` file under the repo root via
//! `walkdir`, parses each with `syn::parse_file`, and visits both
//! `ItemImpl` (for `impl Default for T`) and `Attribute` (for
//! `#[derive(Default)]`) nodes.
//!
//! # Skip dirs (built-in)
//!
//! - `target/` — cargo build artefacts.
//! - `migrate/fixtures/` — golden fixtures (deliberate input).
//! - `fixtures/tests/fixtures/` — trybuild compile-pass fixtures.
//! - `linters/expect-allow-ban/tests/fixtures/` — self-test inputs.
//! - `linters/no-default-impls/tests/fixtures/` — self-test inputs.
//!
//! # Output
//!
//! Per-hit lines to stdout. Exit code non-zero iff any hit found.

use std::env;
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lint_ndjson::{extract_flag, write_file};

use syn::visit::Visit;
use syn::{Attribute, ItemImpl, spanned::Spanned as _};
use walkdir::WalkDir;

mod hit;
use hit::{Hit, HitKind, message, to_findings};

const SKIP_DIRS: &[&str] = &[
    "target",
    "migrate/fixtures",
    "fixtures/tests/fixtures",
    "linters/expect-allow-ban/tests/fixtures",
    "linters/no-default-impls/tests/fixtures",
];

struct Visitor<'a> {
    path: &'a Path,
    hits: Vec<Hit>,
}

// TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
impl<'a> Visitor<'a> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    fn new(path: &'a Path) -> Self {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        Self { path, hits: Vec::new() }
    }
}

impl<'ast> Visit<'ast> for Visitor<'_> {
    fn visit_item_impl(&mut self, item: &'ast ItemImpl) {
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        if let Some((_, trait_path, _)) = &item.trait_ {
            // Match the trait's last segment so both `Default` and
            // `core::default::Default` (etc.) get flagged.
            // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            let last_segment = trait_path
                .segments
                .last()
                // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                .map(|seg| seg.ident.to_string())
                .unwrap_or_default();
            if last_segment == "Default" {
                let type_name = render_self_type(&item.self_ty);
                self.hits.push(Hit {
                    path: self.path.to_path_buf(),
                    line: item.impl_token.span.start().line,
                    kind: HitKind::ManualImpl(type_name),
                });
            }
        }
        syn::visit::visit_item_impl(self, item);
    }

    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        if !attr.path().is_ident("derive") {
            // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            syn::visit::visit_attribute(self, attr);
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            return;
        }
        // Iterate the comma-separated list of trait names inside
        // `derive(...)`. Each token's identity is the trait's last
        // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // segment for the same reason `visit_item_impl` does.
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        let _ = attr.parse_nested_meta(|nested| {
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            let last_segment = nested
                .path
                .segments
                .last()
                // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                .map(|seg| seg.ident.to_string())
                .unwrap_or_default();
            if last_segment == "Default" {
                self.hits.push(Hit {
                    path: self.path.to_path_buf(),
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `tp .path
                    line: attr.span().start().line,
                    kind: HitKind::Derive,
                });
            }
            // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            Ok(())
        });
    }
// TODO(lint/no-to-string): owned-string conversion via `"<complex type>".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
}

fn render_self_type(ty: &syn::Type) -> String {
    match ty {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `tp .path
        syn::Type::Path(tp) => tp
            .path
            .segments
            // TODO(lint/shared-error-types): error type `Vec<Hit>` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
            .iter()
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            .map(|seg| seg.ident.to_string())
            .collect::<Vec<_>>()
            // TODO(lint/log-and-swallow): an `Err` arm logs the error (eprintln!/write_stderr/print!/dbg!/log::/tracing::) but does not propagate it — the error is swallowed; return `Err(..)`, `bail!`, or use `?`
            .join("::"),
        // TODO(lint/no-to-string): owned-string conversion via `"<complex type>".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        _ => "<complex type>".to_owned(),
    }
}

fn is_skipped(relative: &Path) -> bool {
    SKIP_DIRS.iter().any(|skip| relative.starts_with(skip))
}

// TODO(lint/shared-error-types): error type `Vec<Hit>` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn collect_hits(repo_root: &Path) -> anyhow::Result<Vec<Hit>> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut hits: Vec<Hit> = Vec::new();
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    for entry in WalkDir::new(repo_root).into_iter() {
        let entry = match entry {
            Ok(entry) => entry,
            // TODO(lint/log-and-swallow): an `Err` arm logs the error (eprintln!/write_stderr/print!/dbg!/log::/tracing::) but does not propagate it — the error is swallowed; return `Err(..)`, `bail!`, or use `?`
            Err(err) => {
                eprintln!("no-default-impls: walkdir error: {err}");
                // TODO(lint/log-and-swallow): an `Err` arm logs the error (eprintln!/write_stderr/print!/dbg!/log::/tracing::) but does not propagate it — the error is swallowed; return `Err(..)`, `bail!`, or use `?`
                continue;
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        // TODO(lint/log-and-swallow): an `Err` arm logs the error (eprintln!/write_stderr/print!/dbg!/log::/tracing::) but does not propagate it — the error is swallowed; return `Err(..)`, `bail!`, or use `?`
        let Some(ext) = path.extension() else {
            continue;
        };
        if ext != "rs" {
            continue;
        }
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let relative = path.strip_prefix(repo_root).unwrap_or(path);
        if is_skipped(relative) {
            continue;
        }
        let source = match fs::read_to_string(path) {
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            Ok(text) => text,
            // TODO(lint/log-and-swallow): an `Err` arm logs the error (eprintln!/write_stderr/print!/dbg!/log::/tracing::) but does not propagate it — the error is swallowed; return `Err(..)`, `bail!`, or use `?`
            Err(err) => {
                eprintln!("no-default-impls: reading {}: {err}", path.display());
                continue;
            }
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        };
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `env::args().skip(1).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        let parsed = match syn::parse_file(&source) {
            Ok(file) => file,
            // TODO(lint/log-and-swallow): an `Err` arm logs the error (eprintln!/write_stderr/print!/dbg!/log::/tracing::) but does not propagate it — the error is swallowed; return `Err(..)`, `bail!`, or use `?`
            Err(err) => {
                eprintln!("no-default-impls: parsing {}: {err}", path.display());
                continue;
            }
        };
        let mut visitor = Visitor::new(relative);
        visitor.visit_file(&parsed);
        hits.extend(visitor.hits);
    }
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    Ok(hits)
}

// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn emit_ndjson(hits: &[Hit], out: &Path) -> anyhow::Result<()> {
    let findings = to_findings(hits)?;
    write_file(out, &findings)?;
    Ok(())
}

// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn main() -> ExitCode {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `env::args().skip(1).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let args: Vec<String> = env::args().skip(1).collect();
    let (ndjson_out, rest) = match extract_flag(&args) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("no-default-impls: {err}");
            return ExitCode::from(2);
        }
    };
    if let Some(unknown) = rest.first() {
        eprintln!("no-default-impls: unknown argument {unknown:?}");
        return ExitCode::from(2);
    }
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let repo_root = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let hits = match collect_hits(&repo_root) {
        Ok(hits) => hits,
        Err(err) => {
            eprintln!("no-default-impls: scan failed: {err}");
            return ExitCode::from(2);
        }
    };
    if let Some(out) = ndjson_out
        && let Err(err) = emit_ndjson(&hits, &out)
    {
        eprintln!("no-default-impls: ndjson emit failed: {err:#}");
        return ExitCode::from(2);
    }
    if hits.is_empty() {
        println!("no-default-impls: scanned. total hits=0.");
        return ExitCode::SUCCESS;
    }
    println!("no-default-impls: {} hit(s) — workspace forbids Default impls per PLAN.md P-1.", hits.len());
    for hit in &hits {
        println!("  {}:{} {}", hit.path.display(), hit.line, message(hit));
    }
    ExitCode::FAILURE
}
