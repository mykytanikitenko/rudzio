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

impl<'a> Visitor<'a> {
    fn new(path: &'a Path) -> Self {
        Self { path, hits: Vec::new() }
    }
}

impl<'ast> Visit<'ast> for Visitor<'_> {
    fn visit_item_impl(&mut self, item: &'ast ItemImpl) {
        if let Some((_, trait_path, _)) = &item.trait_ {
            // Match the trait's last segment so both `Default` and
            // `core::default::Default` (etc.) get flagged.
            let last_segment = trait_path
                .segments
                .last()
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
            syn::visit::visit_attribute(self, attr);
            return;
        }
        // Iterate the comma-separated list of trait names inside
        // `derive(...)`. Each token's identity is the trait's last
        // segment for the same reason `visit_item_impl` does.
        let _ = attr.parse_nested_meta(|nested| {
            let last_segment = nested
                .path
                .segments
                .last()
                .map(|seg| seg.ident.to_string())
                .unwrap_or_default();
            if last_segment == "Default" {
                self.hits.push(Hit {
                    path: self.path.to_path_buf(),
                    line: attr.span().start().line,
                    kind: HitKind::Derive,
                });
            }
            Ok(())
        });
    }
}

fn render_self_type(ty: &syn::Type) -> String {
    match ty {
        syn::Type::Path(tp) => tp
            .path
            .segments
            .iter()
            .map(|seg| seg.ident.to_string())
            .collect::<Vec<_>>()
            .join("::"),
        _ => "<complex type>".to_owned(),
    }
}

fn is_skipped(relative: &Path) -> bool {
    SKIP_DIRS.iter().any(|skip| relative.starts_with(skip))
}

fn collect_hits(repo_root: &Path) -> anyhow::Result<Vec<Hit>> {
    let mut hits: Vec<Hit> = Vec::new();
    for entry in WalkDir::new(repo_root).into_iter() {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                eprintln!("no-default-impls: walkdir error: {err}");
                continue;
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let Some(ext) = path.extension() else {
            continue;
        };
        if ext != "rs" {
            continue;
        }
        let relative = path.strip_prefix(repo_root).unwrap_or(path);
        if is_skipped(relative) {
            continue;
        }
        let source = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) => {
                eprintln!("no-default-impls: reading {}: {err}", path.display());
                continue;
            }
        };
        let parsed = match syn::parse_file(&source) {
            Ok(file) => file,
            Err(err) => {
                eprintln!("no-default-impls: parsing {}: {err}", path.display());
                continue;
            }
        };
        let mut visitor = Visitor::new(relative);
        visitor.visit_file(&parsed);
        hits.extend(visitor.hits);
    }
    Ok(hits)
}

fn emit_ndjson(hits: &[Hit], out: &Path) -> anyhow::Result<()> {
    let findings = to_findings(hits)?;
    write_file(out, &findings)?;
    Ok(())
}

fn main() -> ExitCode {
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
    let repo_root = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let hits = match collect_hits(&repo_root) {
        Ok(hits) => hits,
        Err(err) => {
            eprintln!("no-default-impls: scan failed: {err}");
            return ExitCode::from(2);
        }
    };
    if let Some(out) = ndjson_out {
        if let Err(err) = emit_ndjson(&hits, &out) {
            eprintln!("no-default-impls: ndjson emit failed: {err:#}");
            return ExitCode::from(2);
        }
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
