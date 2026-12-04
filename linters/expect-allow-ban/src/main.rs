//! Detects every `#[expect(...)]` and `#[allow(...)]` attribute in
//! the workspace and fails CI on any not pre-justified in
//! `linters/expect-allow-ban/allowlist.toml`. Both outer (`#[…]`)
//! and inner (`#![…]`) attribute styles are treated identically.
//!
//! # Why
//!
//! Lint-suppression attributes carry an escape-hatch risk: an
//! `#[expect]` or `#[allow]` silently disables review-grade
//! signal. Especially with LLM-assisted code generation, the
//! `reason = "..."` field has been observed to ship with plausible
//! but unvetted justifications. This linter forces an explicit
//! per-site human-vetted disposition: either remove the
//! suppression (fix the underlying code) or pre-justify it in
//! `allowlist.toml` with a fresh reason.
//!
//! # Scope
//!
//! Workspace-wide. Walks every `.rs` file under the repo root via
//! `walkdir`, parses each with `syn::parse_file`, and visits all
//! `Attribute` nodes. Comments and macro-emitted string-literal
//! contents are invisible to the AST parser, so they are naturally
//! excluded.
//!
//! # Skip dirs (built-in)
//!
//! - `target/` — cargo build artefacts.
//! - `migrate/fixtures/` — golden fixtures (deliberate input).
//! - `fixtures/tests/fixtures/` — trybuild compile-pass fixtures
//!   (deliberate Bug #15 macro-shape input).
//! - `linters/expect-allow-ban/tests/fixtures/` — this linter's
//!   own self-test inputs.
//!
//! # Allowlist schema
//!
//! ```toml
//! [[entry]]
//! path = "src/runner.rs"        # repo-relative
//! key = "Terminal::size"        # `::`-joined enclosing-item path
//! kind = "expect"               # "expect" | "allow"
//! lints = ["unsafe_code"]       # exact set, order-insensitive
//! reason = "<vetted explanation, not auto-extracted>"
//! ```
//!
//! The `key` is structural, not positional: it is the `::`-joined
//! path of enclosing items (mods, fns, structs, impl self-types,
//! traits, and their associated items). A file-scope inner attribute
//! (`#![allow(...)]` at crate root) has the empty key. Because the
//! key is independent of line numbers, an allowlist entry survives
//! unrelated edits above the suppressed site without re-pointing.
//!
//! Empty or missing allowlist → every detected attribute is a
//! hazard.
//!
//! # Output
//!
//! - Detailed report at `linters/expect-allow-ban-report.txt`
//!   (per-hit lines).
//! - Summary counts to stdout.
//! - Exit code non-zero iff any unmatched hit OR orphan allowlist
//!   entry exists.
//!
//! # Known limitations (future work)
//!
//! - `#[cfg_attr(<cond>, allow(...))]` and `#[cfg_attr(<cond>,
//!   expect(...))]` are NOT detected — the outer attribute path is
//!   `cfg_attr`, not `allow`/`expect`. Conditional suppression
//!   remains an escape hatch.
//! - No de-duplication when the same source file appears under
//!   multiple workspace roots (symlinks).

use std::collections::{BTreeSet, HashMap};
use std::env;
use std::fmt::Write as _;
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lint_ndjson::{extract_flag, write_file};
use serde::Deserialize;
use syn::visit::{self, Visit};
use syn::{Attribute, ImplItem, Item, TraitItem};
use walkdir::WalkDir;

mod ndjson;

const ALLOWLIST_PATH: &str = "linters/expect-allow-ban/allowlist.toml";
const REPORT_PATH: &str = "linters/expect-allow-ban-report.txt";
const SKIP_DIRS: &[&str] = &[
    "target",
    "migrate/fixtures",
    "fixtures/tests/fixtures",
    "linters/expect-allow-ban/tests/fixtures",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttrKind {
    Allow,
    Expect,
}

// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
impl AttrKind {
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Expect => "expect",
        }
    }

    fn from_attr_path(attr: &Attribute) -> Option<Self> {
        if attr.path().is_ident("expect") {
            Some(Self::Expect)
        } else if attr.path().is_ident("allow") {
            Some(Self::Allow)
        } else {
            None
        }
    }
}

/// One detected attribute occurrence.
#[derive(Debug, Clone)]
struct Hit {
    path: PathBuf,
    /// 1-based line of the attribute.
    line: usize,
    /// Structural identity: the `::`-joined enclosing-item path
    /// (`mod::fn`, `mod::Type::method`, or empty for a file-scope
    /// inner attribute). Line-independent, so allowlist entries do not
    /// drift when surrounding code moves.
    key: String,
    kind: AttrKind,
    lints: Vec<String>,
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AllowlistEntry {
    path: String,
    /// Structural key — same scheme as [`Hit::key`]. Empty string for
    /// a file-scope inner attribute (`#![allow(...)]` at crate root).
    key: String,
    kind: String,
    lints: Vec<String>,
    /// Human-authored justification; rendered into the orphan
    /// report so a reviewer of a failing CI can see what each
    /// allowlisted entry was claiming about itself.
    reason: String,
}

// TODO(lint/default-construction): `Default`-based construction silently creates a zero-value; make the field/state explicit or propagate a typed error instead
#[derive(Debug, Deserialize)]
struct Allowlist {
    // TODO(lint/default-construction): `Default`-based construction silently creates a zero-value; make the field/state explicit or propagate a typed error instead
    #[serde(default)]
    entry: Vec<AllowlistEntry>,
}

impl Allowlist {
    /// Empty allowlist — used as the fall-back when the
    /// `allowlist.toml` file is missing. Replaces the prior
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    /// `Default::default()` per P-1 (no `Default` impls in
    /// workspace-internal types).
    const fn empty() -> Self {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        Self { entry: Vec::new() }
    }
}

struct AttrVisitor<'a> {
    path: &'a Path,
    /// Stack of enclosing-item idents (mods, fns, structs, impl
    /// self-types, trait names, and their associated items). Joined
    /// with `::` to form each hit's structural [`Hit::key`].
    stack: Vec<String>,
    /// Per-`(kind, lints, item-path)` count of already-seen
    /// attributes, used to disambiguate the structural key when one
    /// item carries several identical suppressions (e.g. two
    /// `#[expect(unsafe_code)]` blocks in a single fn). The first
    /// occurrence keeps the bare path; subsequent ones get a `.N`
    /// suffix in source order.
    counts: HashMap<String, usize>,
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    hits: Vec<Hit>,
}

// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
impl<'a> AttrVisitor<'a> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `HashMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    fn new(path: &'a Path) -> Self {
        Self {
            path,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            stack: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `HashMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            counts: HashMap::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            hits: Vec::new(),
        }
    }
}

// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
impl<'ast> Visit<'ast> for AttrVisitor<'_> {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{}|{}|{}", kind.as_str(), sorted_lints.join(","), base_key)`; use a memory-mapped, reused-buffer, or borrowed alternative
        let Some(kind) = AttrKind::from_attr_path(attr) else {
            return;
        };
        let (lints, reason) = parse_nested(attr);
        let base_key = self.stack.join("::");
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{base_key}.{}", *n)`; use a memory-mapped, reused-buffer, or borrowed alternative
        // Disambiguate identical suppressions under the same item.
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let mut sorted_lints = lints.clone();
        sorted_lints.sort();
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{}|{}|{}", kind.as_str(), sorted_lints.join(","), base_key)`; use a memory-mapped, reused-buffer, or borrowed alternative
        let dedup_id = format!("{}|{}|{}", kind.as_str(), sorted_lints.join(","), base_key);
        let n = self.counts.entry(dedup_id).or_insert(0);
        let key = if *n == 0 {
            base_key
        } else {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{base_key}.{}", *n)`; use a memory-mapped, reused-buffer, or borrowed alternative
            format!("{base_key}.{}", *n)
        };
        *n += 1;
        self.hits.push(Hit {
            path: self.path.to_path_buf(),
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            line: attr.pound_token.span.start().line,
            key,
            kind,
            lints,
            reason,
        });
    }

    fn visit_item(&mut self, item: &'ast Item) {
        let pushed = item_ident(item);
        if let Some(ident) = &pushed {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            self.stack.push(ident.clone());
        }
        visit::visit_item(self, item);
        if pushed.is_some() {
            let _popped = self.stack.pop();
        }
    }

    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        let pushed = impl_item_ident(item);
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        if let Some(ident) = &pushed {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            self.stack.push(ident.clone());
        }
        visit::visit_impl_item(self, item);
        if pushed.is_some() {
            let _popped = self.stack.pop();
        }
    }

    fn visit_trait_item(&mut self, item: &'ast TraitItem) {
        let pushed = trait_item_ident(item);
        if let Some(ident) = &pushed {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            self.stack.push(ident.clone());
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        }
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        visit::visit_trait_item(self, item);
        // TODO(lint/no-to-string): owned-string conversion via `i.sig.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        if pushed.is_some() {
            // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            let _popped = self.stack.pop();
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        }
    // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    }
// TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
}
// TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

// TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// Ident of a top-level item, used as one segment of the structural
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// key. `None` for items with no name (`use`, `extern crate`,
/// `foreign_mod`, verbatim) and for `impl` blocks, which are keyed by
/// their self-type instead.
fn item_ident(item: &Item) -> Option<String> {
    match item {
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Item::Const(i) => Some(i.ident.to_string()),
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Item::Enum(i) => Some(i.ident.to_string()),
        // TODO(lint/no-to-string): owned-string conversion via `i.sig.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-to-string): owned-string conversion via `i.sig.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Item::Fn(i) => Some(i.sig.ident.to_string()),
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Item::Mod(i) => Some(i.ident.to_string()),
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Item::Static(i) => Some(i.ident.to_string()),
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Item::Struct(i) => Some(i.ident.to_string()),
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Item::Trait(i) => Some(i.ident.to_string()),
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Item::Type(i) => Some(i.ident.to_string()),
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Item::Union(i) => Some(i.ident.to_string()),
        // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Item::Macro(i) => i.ident.as_ref().map(ToString::to_string),
        Item::Impl(i) => impl_self_type_label(i),
        _ => None,
    }
}

// TODO(lint/no-implicit-alloc): implicit heap allocation via `path.segments .iter()
/// Ident of an inherent/trait impl's associated item (method, const,
/// associated type).
// TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
fn impl_item_ident(item: &ImplItem) -> Option<String> {
    match item {
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        ImplItem::Const(i) => Some(i.ident.to_string()),
        // TODO(lint/no-to-string): owned-string conversion via `i.sig.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        ImplItem::Fn(i) => Some(i.sig.ident.to_string()),
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        ImplItem::Type(i) => Some(i.ident.to_string()),
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        _ => None,
    }
// TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
}

/// Ident of a trait's associated item.
fn trait_item_ident(item: &TraitItem) -> Option<String> {
    match item {
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        TraitItem::Const(i) => Some(i.ident.to_string()),
        // TODO(lint/no-to-string): owned-string conversion via `i.sig.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        TraitItem::Fn(i) => Some(i.sig.ident.to_string()),
        // TODO(lint/no-to-string): owned-string conversion via `i.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        TraitItem::Type(i) => Some(i.ident.to_string()),
        _ => None,
    }
}

/// Render an `impl` block's self type as a single label segment (the
/// right-most path ident), so methods inside `impl Foo { … }` are
/// addressable as `…::Foo::method`.
fn impl_self_type_label(imp: &syn::ItemImpl) -> Option<String> {
    // TODO(lint/shared-error-types): error type `Allowlist` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
    if let syn::Type::Path(p) = imp.self_ty.as_ref() {
        // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return p.path.segments.last().map(|seg| seg.ident.to_string());
    }
    None
}

/// Render a `syn::Path` as `seg1::seg2::seg3` (no generics, no leading `::`).
fn path_to_string(path: &syn::Path) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `path.segments .iter()
    path.segments
        .iter()
        // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/shared-error-types): error type `Vec<Hit>` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        .map(|seg| seg.ident.to_string())
        .collect::<Vec<_>>()
        .join("::")
}
// TODO(lint/log-and-swallow): an `Err` arm logs the error (eprintln!/write_stderr/print!/dbg!/log::/tracing::) but does not propagate it — the error is swallowed; return `Err(..)`, `bail!`, or use `?`

/// Parse an `#[allow(...)]` / `#[expect(...)]` attribute's nested
/// contents into a list of lint names and an optional `reason`
/// string. Tolerates malformed input — anything unrecognised is
/// silently skipped (the goal is to surface the existence of the
/// suppression, not to validate its internals).
fn parse_nested(attr: &Attribute) -> (Vec<String>, Option<String>) {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut lints: Vec<String> = Vec::new();
    let mut reason: Option<String> = None;
    // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    let _ = attr.parse_nested_meta(|nested| {
        if nested.path.is_ident("reason") {
            let value = nested.value()?;
            let lit: syn::LitStr = value.parse()?;
            reason = Some(lit.value());
        } else {
            lints.push(path_to_string(&nested.path));
        }
        // TODO(lint/log-and-swallow): an `Err` arm logs the error (eprintln!/write_stderr/print!/dbg!/log::/tracing::) but does not propagate it — the error is swallowed; return `Err(..)`, `bail!`, or use `?`
        Ok(())
    });
    (lints, reason)
}

/// True if any element of `SKIP_DIRS` is a prefix of `relative`.
fn is_skipped(relative: &Path) -> bool {
    // TODO(lint/log-and-swallow): an `Err` arm logs the error (eprintln!/write_stderr/print!/dbg!/log::/tracing::) but does not propagate it — the error is swallowed; return `Err(..)`, `bail!`, or use `?`
    SKIP_DIRS
        .iter()
        .any(|skip| relative.starts_with(skip))
}

/// Load the allowlist from `ALLOWLIST_PATH`. Missing file → empty
/// allowlist (every attribute becomes a hazard).
// TODO(lint/shared-error-types): error type `Allowlist` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn load_allowlist(repo_root: &Path) -> anyhow::Result<Allowlist> {
    let path = repo_root.join(ALLOWLIST_PATH);
    if !path.exists() {
        return Ok(Allowlist::empty());
    }
    let text = fs::read_to_string(&path)
        .map_err(|err| anyhow::anyhow!("reading {}: {}", path.display(), err))?;
    let parsed: Allowlist = toml::from_str(&text)
        .map_err(|err| anyhow::anyhow!("parsing {}: {}", path.display(), err))?;
    Ok(parsed)
}

/// Walk the workspace from `repo_root`, parse every `.rs` file, and
/// collect every `#[expect]` / `#[allow]` attribute occurrence.
// TODO(lint/shared-error-types): error type `Vec<Hit>` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn collect_hits(repo_root: &Path) -> anyhow::Result<Vec<Hit>> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut hits: Vec<Hit> = Vec::new();
    for entry in WalkDir::new(repo_root).into_iter() {
        let entry = match entry {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `hit.lints.iter().map(String::as_str).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
            Ok(entry) => entry,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `entry.lints.iter().map(String::as_str).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/log-and-swallow): an `Err` arm logs the error (eprintln!/write_stderr/print!/dbg!/log::/tracing::) but does not propagate it — the error is swallowed; return `Err(..)`, `bail!`, or use `?`
            Err(err) => {
                eprintln!("warning: walkdir error: {err}");
                continue;
            }
        };
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let abs_path = entry.path();
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        if !abs_path.is_file() {
            continue;
        }
        if abs_path.extension().and_then(|os| os.to_str()) != Some("rs") {
            continue;
        }
        let Ok(relative) = abs_path.strip_prefix(repo_root) else {
            continue;
        };
        if is_skipped(relative) {
            continue;
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        }
        let text = match fs::read_to_string(abs_path) {
            Ok(text) => text,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `(0..allowlist.entry.len()) .filter(|idx| !matched_entries.contains(idx))
            // TODO(lint/log-and-swallow): an `Err` arm logs the error (eprintln!/write_stderr/print!/dbg!/log::/tracing::) but does not propagate it — the error is swallowed; return `Err(..)`, `bail!`, or use `?`
            Err(err) => {
                eprintln!("warning: reading {}: {}", abs_path.display(), err);
                continue;
            }
        };
        let parsed = match syn::parse_file(&text) {
            Ok(file) => file,
            // TODO(lint/log-and-swallow): an `Err` arm logs the error (eprintln!/write_stderr/print!/dbg!/log::/tracing::) but does not propagate it — the error is swallowed; return `Err(..)`, `bail!`, or use `?`
            Err(err) => {
                eprintln!(
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `text.chars().map(|c| if c == '\n' { ' ' } else { c }).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
                    "warning: syn::parse_file failed for {}: {}",
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("\"{flattened}\"")`; use a memory-mapped, reused-buffer, or borrowed alternative
                    abs_path.display(),
                    err
                // TODO(lint/no-to-string): owned-string conversion via `"<MISSING>".to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
                );
                continue;
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{} key={} kind={} lints=[{lints_joined}] reason={reason_summary}",
            }
        };
        let mut visitor = AttrVisitor::new(relative);
        visitor.visit_file(&parsed);
        hits.extend(visitor.hits);
    }
    Ok(hits)
}

// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
/// True iff `hit` matches `entry`: same path, same structural key,
/// same kind, same set of lints (order-insensitive).
fn matches(hit: &Hit, entry: &AllowlistEntry) -> bool {
    if hit.key != entry.key {
        return false;
    }
    if hit.kind.as_str() != entry.kind {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return false;
    }
    if hit.path != Path::new(&entry.path) {
        return false;
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `hit.lints.iter().map(String::as_str).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let hit_lints: BTreeSet<&str> = hit.lints.iter().map(String::as_str).collect();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `entry.lints.iter().map(String::as_str).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let entry_lints: BTreeSet<&str> = entry.lints.iter().map(String::as_str).collect();
    hit_lints == entry_lints
}

/// Compare hits against allowlist. Returns (unmatched hits, orphan entry indices).
fn diff(hits: &[Hit], allowlist: &Allowlist) -> (Vec<Hit>, Vec<usize>) {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut matched_entries: BTreeSet<usize> = BTreeSet::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut unmatched: Vec<Hit> = Vec::new();
    for hit in hits {
        let mut found = false;
        for (idx, entry) in allowlist.entry.iter().enumerate() {
            if matches(hit, entry) {
                matched_entries.insert(idx);
                found = true;
                break;
            }
        }
        if !found {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            unmatched.push(hit.clone());
        }
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `(0..allowlist.entry.len()) .filter(|idx| !matched_entries.contains(idx))
    let orphans: Vec<usize> = (0..allowlist.entry.len())
        .filter(|idx| !matched_entries.contains(idx))
        .collect();
    (unmatched, orphans)
}

/// Format a hit as one report line.
fn format_hit(hit: &Hit) -> String {
    let lints_joined = hit.lints.join(",");
    let reason_summary = match hit.reason.as_deref() {
        Some(text) => {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `text.chars().map(|c| if c == '\n' { ' ' } else { c }).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
            let flattened: String = text.chars().map(|c| if c == '\n' { ' ' } else { c }).collect();
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("\"{flattened}\"")`; use a memory-mapped, reused-buffer, or borrowed alternative
            format!("\"{flattened}\"")
        }
        // TODO(lint/no-to-string): owned-string conversion via `"<MISSING>".to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
        None => "<MISSING>".to_string(),
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{} key={} kind={} lints=[{lints_joined}] reason={reason_summary}",
    format!(
        "{} key={} kind={} lints=[{lints_joined}] reason={reason_summary}",
        hit.path.display(),
        hit.key,
        hit.kind.as_str(),
    )
}

/// Write the detailed report file.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn write_report(
    repo_root: &Path,
    hits: &[Hit],
    unmatched: &[Hit],
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    orphans: &[usize],
    allowlist: &Allowlist,
) -> anyhow::Result<()> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut body = String::new();
    writeln!(body, "# expect-allow-ban report")?;
    writeln!(body)?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `unmatched.iter().map(|h| h.path.to_string_lossy().into_owned()).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    writeln!(body, "Total real `#[expect]` / `#[allow]` attributes found: {}", hits.len())?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `unmatched .iter()
    writeln!(body, "  - allowlisted (PASS): {}", hits.len().saturating_sub(unmatched.len()))?;
    writeln!(body, "  - unallowlisted (FAIL): {}", unmatched.len())?;
    writeln!(body, "Orphan allowlist entries (no matching attr): {}", orphans.len())?;
    writeln!(body)?;
    writeln!(body, "## All hits")?;
    writeln!(body)?;
    for hit in hits {
        writeln!(body, "  {}", format_hit(hit))?;
    }
    writeln!(body)?;
    writeln!(body, "## Unallowlisted hits (FAIL)")?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `orphans .iter()
    writeln!(body)?;
    for hit in unmatched {
        writeln!(body, "  {}", format_hit(hit))?;
    // TODO(lint/index-panics): Indexing `allowlist.entry[*idx]` panics on out-of-bounds access. Use `.get()` and handle the `Option`, or check bounds before indexing.
    }
    writeln!(body)?;
    writeln!(body, "## Orphan allowlist entries (FAIL)")?;
    writeln!(body)?;
    for &idx in orphans {
        if let Some(entry) = allowlist.entry.get(idx) {
            writeln!(
                body,
                "  {} key={} kind={} lints={:?} reason={:?}",
                // TODO(lint/shared-error-types): error type `bool` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
                entry.path, entry.key, entry.kind, entry.lints, entry.reason
            )?;
        }
    }
    let report_path = repo_root.join(REPORT_PATH);
    if let Some(parent) = report_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| anyhow::anyhow!("creating {}: {}", parent.display(), err))?;
    }
    fs::write(&report_path, body)
        .map_err(|err| anyhow::anyhow!("writing {}: {}", report_path.display(), err))?;
    Ok(())
}

fn print_summary(hits: &[Hit], unmatched: &[Hit], orphans: &[usize]) {
    println!(
        "expect-allow-ban: scanned. total hits={}, unallowlisted={}, orphans={}.",
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        hits.len(),
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `env::args().skip(1).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        unmatched.len(),
        orphans.len(),
    );
    if !unmatched.is_empty() {
        println!(
            "expect-allow-ban: {} unallowlisted attribute(s) — see {} for the full list.",
            unmatched.len(),
            REPORT_PATH,
        );
        for hit in unmatched.iter().take(10) {
            println!("  {}", format_hit(hit));
        }
        if unmatched.len() > 10 {
            println!("  … and {} more.", unmatched.len() - 10);
        }
    }
    if !orphans.is_empty() {
        println!(
            "expect-allow-ban: {} orphan allowlist entry/entries (no matching attr).",
            orphans.len(),
        );
    }
}

// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn emit_ndjson(
    out: &Path,
    allowlist: &Allowlist,
    unmatched: &[Hit],
    orphans: &[usize],
    allowlist_text: &str,
) -> anyhow::Result<()> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `unmatched.iter().map(|h| h.path.to_string_lossy().into_owned()).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let paths: Vec<String> = unmatched.iter().map(|h| h.path.to_string_lossy().into_owned()).collect();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `unmatched .iter()
    let sites: Vec<ndjson::UnmatchedSite<'_>> = unmatched
        .iter()
        .zip(&paths)
        .map(|(hit, path)| ndjson::UnmatchedSite {
            path,
            line: hit.line,
            kind: hit.kind.as_str(),
            key: &hit.key,
            lints: &hit.lints,
        })
        .collect();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `orphans .iter()
    let orphan_sites: Vec<ndjson::OrphanSite<'_>> = orphans
        .iter()
        .map(|idx| {
            // TODO(lint/index-panics): Indexing `allowlist.entry[*idx]` panics on out-of-bounds access. Use `.get()` and handle the `Option`, or check bounds before indexing.
            let entry = &allowlist.entry[*idx];
            ndjson::OrphanSite { path: &entry.path, key: &entry.key, kind: &entry.kind }
        })
        .collect();
    let findings = ndjson::to_findings(&sites, &orphan_sites, allowlist_text)?;
    write_file(out, &findings)?;
    Ok(())
}

// TODO(lint/shared-error-types): error type `bool` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
fn run(ndjson_out: Option<&Path>) -> anyhow::Result<bool> {
    let repo_root = env::current_dir()
        .map_err(|err| anyhow::anyhow!("getting current dir: {err}"))?;
    let allowlist = load_allowlist(&repo_root)?;
    let hits = collect_hits(&repo_root)?;
    let (unmatched, orphans) = diff(&hits, &allowlist);
    write_report(&repo_root, &hits, &unmatched, &orphans, &allowlist)?;
    if let Some(out) = ndjson_out {
        let allowlist_path = repo_root.join(ndjson::ALLOWLIST_PATH);
        let allowlist_text = fs::read_to_string(&allowlist_path)
            .map_err(|err| anyhow::anyhow!("reading {}: {err}", allowlist_path.display()))?;
        emit_ndjson(out, &allowlist, &unmatched, &orphans, &allowlist_text)?;
    }
    print_summary(&hits, &unmatched, &orphans);
    Ok(unmatched.is_empty() && orphans.is_empty())
}

// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn main() -> ExitCode {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `env::args().skip(1).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let args: Vec<String> = env::args().skip(1).collect();
    let (ndjson_out, rest) = match extract_flag(&args) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("expect-allow-ban: {err}");
            return ExitCode::from(2);
        }
    };
    if let Some(unknown) = rest.first() {
        eprintln!("expect-allow-ban: unknown argument {unknown:?}");
        return ExitCode::from(2);
    }
    match run(ndjson_out.as_deref()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("expect-allow-ban: fatal: {err:#}");
            ExitCode::FAILURE
        }
    }
}
