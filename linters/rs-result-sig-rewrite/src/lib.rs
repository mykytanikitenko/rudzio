//! Deterministic, syn-based, hybrid AST+text Rust source transformer
//! used to retype non-`Result`-returning fns to `anyhow::Result<T>`.
//!
//! # Approach
//!
//! Pure `quote!` regeneration drops comments and formatting. Instead
//! we parse with `syn::parse_file`, walk the AST collecting byte-range
//! `Edit`s against the original source, then apply them in descending
//! offset order so earlier edits do not shift later positions. The
//! result preserves every untouched byte verbatim.
//!
//! # Scope of changes per fn
//!
//! 1. Return type: `-> T` becomes `-> anyhow::Result<T>`; `()` (no
//!    `->`) gets `-> anyhow::Result<()>` inserted; `-> impl Trait`
//!    becomes `-> anyhow::Result<impl Trait>` and the wrap-site gets
//!    a `FIXME(rs-cleanup): verify Ok-wrap compiles` comment because
//!    syn cannot statically know whether the tail expression
//!    produces an `impl Trait` instance.
//!
//! 2. Body tail expression: wrapped in `Ok(...)` for value-returning
//!    fns; `()`-returning fns get `Ok(())` appended before the
//!    closing brace.
//!
//! 3. `return X;` statements: rewritten to `return Ok(X);`;
//!    `return;` becomes `return Ok(());`.
//!
//! 4. Hazard sites (per the `non-result-fns` taxonomy) get a
//!    `TODO(rs-cleanup)` comment inserted above the line, one per
//!    line per fn.
//!
//! 5. Intra-file call sites of fns this run converted get a
//!    `FIXME(rs-cleanup): callee returns Result, add ?` comment
//!    inserted above the call expression. The `?` insertion itself
//!    is left for human review — a Result-returning callee inside a
//!    non-Result context is exactly the kind of thing a human must
//!    decide how to propagate.
//!
//! # Edge cases (matching M-1 spec)
//!
//! - Trait impls: skipped wholesale when the trait's right-most path
//!   segment is in [`TRAIT_SKIP_LIST`]. Each skipped fn produces a
//!   `skipping <Trait>::<method>` log line.
//! - `const fn`: skipped — `anyhow::Result<T>` cannot be constructed
//!   in const context. Sets the run's exit code to 3.
//! - `fn name() -> !`: skipped — wrapping a never-returning fn in
//!   Result is meaningless.
//! - `async fn`: transformed identically to sync fns.
//! - `macro_rules!` and proc-macro item fns: skipped.
//! - Macros inside fn bodies: untouched. A single-macro body (e.g.
//!   `unimplemented!()`) for a `()`-returning fn gets `Ok(())`
//!   appended after the macro call.

use std::collections::BTreeSet;

use anyhow::{Result, anyhow};
use proc_macro2::Span;
use syn::spanned::Spanned as _;
use syn::visit::Visit;
use syn::{
    BinOp, Block, Expr, ExprCall, ExprPath, ExprReturn, ImplItem, Item, ItemFn, ItemImpl,
    ReturnType, Signature, Stmt, Type, Visibility,
};

/// True iff `vis` is a bare `pub` (fully public). `clippy::unnecessary_wraps`
/// only exempts exported (bare-`pub`, reachable) functions — `pub(crate)`
/// and private fns trip the lint when their body always returns `Ok`/`Some`.
/// In `--pub-only` mode the transformer restricts itself to these so the
/// converted signatures don't violate the workspace lint without a real
/// error path. See `.opencode/issues.md` 2026-05-29 finding.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn is_bare_pub(vis: &Visibility) -> bool {
    matches!(vis, Visibility::Public(_))
}

/// Traits whose impl-block fns are exempt from rewriting. Membership
/// criterion mirrors `linters/non-result-fns`: the trait signature is
/// locked by an external API (std, futures, etc.) so the impl cannot
/// return `Result<...>` even if the implementor would like to.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// Matched by trait path right-most ident.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub const TRAIT_SKIP_LIST: &[&str] = &[
    "Display",
    "Debug",
    "Binary",
    "Octal",
    "LowerHex",
    "UpperHex",
    "Pointer",
    "LowerExp",
    "UpperExp",
    "PartialEq",
    "Eq",
    "PartialOrd",
    "Ord",
    "Hash",
    "Hasher",
    "Drop",
    "Deref",
    "DerefMut",
    "Index",
    "IndexMut",
    "Add",
    "Sub",
    "Mul",
    "Div",
    "Rem",
    "Neg",
    "Not",
    "BitAnd",
    "BitOr",
    "BitXor",
    "Shl",
    "Shr",
    "AddAssign",
    "SubAssign",
    "MulAssign",
    "DivAssign",
    "RemAssign",
    "BitAndAssign",
    "BitOrAssign",
    "BitXorAssign",
    "ShlAssign",
    "ShrAssign",
    "Fn",
    "FnMut",
    "FnOnce",
    "Send",
    "Sync",
    "Unpin",
    "Sized",
    "Copy",
    "Clone",
    "Default",
    "AsRef",
    "AsMut",
    "From",
    "Into",
    "TryFrom",
    "TryInto",
    "Borrow",
    "BorrowMut",
    "ToOwned",
    "ToString",
    "Iterator",
    "IntoIterator",
    "FromIterator",
    "DoubleEndedIterator",
    "ExactSizeIterator",
    "FusedIterator",
    "Extend",
    "Sum",
    "Product",
    "Read",
    "Write",
    "Seek",
    "BufRead",
    "Future",
    "Stream",
    "AsyncRead",
    "AsyncWrite",
    "AsyncSeek",
    "AsyncBufRead",
];

/// One byte-range substitution recorded against the original source.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// `start == end` denotes a pure insertion at offset `start`.
#[derive(Debug, Clone)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
struct Edit {
    /// Inclusive byte offset where the replacement begins.
    start: usize,
    /// Exclusive byte offset where the replacement ends. Equal to
    /// `start` for pure insertions.
    end: usize,
    /// Text spliced in at `start..end`.
    replacement: String,
    /// Monotonic insertion sequence number. Used as a tiebreaker
    /// when two edits share the same `start` so the apply order is
    /// deterministic regardless of upstream collection order.
    seq: usize,
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// Outcome of a single-file transformation. The caller decides how
/// to surface the new source (diff, write back, etc.).
#[derive(Debug)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub struct TransformOutcome {
    /// Full rewritten source. Identical to the input if nothing was
    /// transformed.
    pub new_source: String,
    /// Number of fns whose signature + body were rewritten.
    pub transformed: usize,
    /// Number of fns deliberately skipped (trait impls in skip list,
    /// const fns, never-return fns, already-Result fns, macros).
    pub skipped: usize,
    /// Number of `TODO(rs-cleanup)` comments inserted at hazard sites.
    pub hazard_todos: usize,
    /// Number of `FIXME(rs-cleanup)` comments inserted above
    /// intra-file call sites of converted fns.
    pub fixme_callsites: usize,
    /// Process exit code suggestion. `0` = clean, `3` = unsupported
    /// case encountered (e.g. const fn) that the human should review.
    pub exit_code: u8,
    /// Human-readable progress lines (skip / transform). Caller emits
    /// these to stderr.
    pub logs: Vec<String>,
}
// TODO(lint/shared-error-types): error type `TransformOutcome` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file

/// Parse `source`, plan every edit, and return the rewritten text.
/// `source` must be a complete Rust file syn can parse; a parse
/// failure is bubbled up so the CLI can return exit code 2.
// TODO(lint/shared-error-types): error type `TransformOutcome` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn transform(source: &str) -> Result<TransformOutcome> {
    transform_with_options(source, false)
}

/// As [`transform`], but when `pub_only` is set only bare-`pub`
/// functions are rewritten (see [`is_bare_pub`]). Private and
/// `pub(crate)` functions are left untouched so the converted
// TODO(lint/shared-error-types): error type `TransformOutcome` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// signatures cannot trip `clippy::unnecessary_wraps`.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
///
/// # Errors
///
/// Returns `Err` if the source fails to parse or an internal edit
/// range is out of bounds.
// TODO(lint/shared-error-types): error type `TransformOutcome` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn transform_with_options(source: &str, pub_only: bool) -> Result<TransformOutcome> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    let parsed = syn::parse_file(source).map_err(|e| anyhow!("parse error: {e}"))?;

    let mut planner = Planner::new(source, pub_only);
    planner.walk_items(&parsed.items);

    if !planner.converted_names.is_empty() {
        let mut visitor = CallSiteVisitor {
            converted: &planner.converted_names,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            sites: Vec::new(),
        // TODO(lint/no-to-string): owned-string conversion via `source.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        };
        visitor.visit_file(&parsed);
        for span in visitor.sites {
            planner.push_fixme_callsite(span);
        }
    }

    let mut edits = planner.edits;
    edits.sort_by(|a, b| b.start.cmp(&a.start).then_with(|| b.seq.cmp(&a.seq)));

    // TODO(lint/no-to-string): owned-string conversion via `source.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let mut out = source.to_owned();
    for edit in edits {
        if edit.start > out.len() || edit.end > out.len() || edit.start > edit.end {
            return Err(anyhow!(
                "internal edit range out of bounds: {start}..{end} (len {len})",
                start = edit.start,
                end = edit.end,
                len = out.len(),
            ));
        }
        out.replace_range(edit.start..edit.end, &edit.replacement);
    }

    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    Ok(TransformOutcome {
        new_source: out,
        transformed: planner.transformed,
        skipped: planner.skipped,
        hazard_todos: planner.hazard_todos,
        fixme_callsites: planner.fixme_callsites,
        exit_code: planner.exit_code,
        logs: planner.logs,
    })
}

/// Per-file mutable state threaded through the walker.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
struct Planner<'src> {
    source: &'src str,
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    /// When set, only bare-`pub` fns are rewritten.
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub_only: bool,
    edits: Vec<Edit>,
    logs: Vec<String>,
    converted_names: BTreeSet<String>,
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    transformed: usize,
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    skipped: usize,
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    hazard_todos: usize,
    fixme_callsites: usize,
    exit_code: u8,
    next_seq: usize,
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl<'src> Planner<'src> {
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    fn new(source: &'src str, pub_only: bool) -> Self {
        Self {
            source,
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            pub_only,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            edits: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            logs: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            converted_names: BTreeSet::new(),
            transformed: 0,
            skipped: 0,
            hazard_todos: 0,
            fixme_callsites: 0,
            exit_code: 0,
            next_seq: 0,
        }
    }

    fn push_edit(&mut self, start: usize, end: usize, replacement: String) {
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        let seq = self.next_seq;
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        self.next_seq = self.next_seq.saturating_add(1);
        self.edits.push(Edit {
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            start,
            end,
            replacement,
            seq,
        });
    }

    /// Walk a slice of items, descending into modules, trait blocks,
    /// and inherent / trait impls. Trait-impl skip logic lives in
    /// [`Self::walk_impl`]; this function only dispatches.
    fn walk_items(&mut self, items: &[Item]) {
        for item in items {
            match item {
                Item::Fn(f) => {
                    if has_proc_macro_attr(&f.attrs) {
                        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                        self.skipped = self.skipped.saturating_add(1);
                        continue;
                    }
                    if self.pub_only && !is_bare_pub(&f.vis) {
                        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                        self.skipped = self.skipped.saturating_add(1);
                        continue;
                    }
                    self.process_fn(&f.sig, &f.block);
                }
                Item::Impl(imp) => {
                    self.walk_impl(imp);
                }
                Item::Trait(tr) => {
                    // Under --pub-only, trait default methods are skipped:
                    // their effective visibility follows the trait's, which
                    // we don't track here, and a private trait would trip
                    // clippy::unnecessary_wraps on the rewritten default.
                    if self.pub_only {
                        continue;
                    }
                    for trait_item in &tr.items {
                        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                        if let syn::TraitItem::Fn(f) = trait_item
                            && let Some(block) = f.default.as_ref()
                        {
                            // Trait default methods: rewrite as if
                            // they were free fns. Implementors can
                            // override, so the default carries the
                            // hazard surface.
                            self.process_fn(&f.sig, block);
                        }
                    }
                // TODO(lint/no-to-string): owned-string conversion via `s.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                }
                Item::Mod(m) => {
                    if let Some((_, sub_items)) = &m.content {
                        self.walk_items(sub_items);
                    }
                }
                // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
                Item::Macro(_) => {
                    // `macro_rules!` and other item-level macro
                    // invocations are opaque to syn beyond their
                    // surface tokens. Leaving them untouched is the
                    // only safe option.
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    self.skipped = self.skipped.saturating_add(1);
                }
                _ => {}
            }
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        }
    }

    fn walk_impl(&mut self, imp: &ItemImpl) {
        let (skipped_trait, trait_label) = match &imp.trait_ {
            Some((_, path, _)) => {
                // TODO(lint/no-to-string): owned-string conversion via `s.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                let last = path.segments.last().map(|s| s.ident.to_string());
                let in_skip = last
                    .as_deref()
                    .is_some_and(|name| TRAIT_SKIP_LIST.contains(&name));
                (in_skip, last)
            }
            // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
            None => (false, None),
        };
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        for impl_item in &imp.items {
            // TODO(lint/no-to-string): owned-string conversion via `sig.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            if let ImplItem::Fn(f) = impl_item {
                if has_proc_macro_attr(&f.attrs) {
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("skipping {trait_name}::{method} at line {line}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                    self.skipped = self.skipped.saturating_add(1);
                    continue;
                }
                if skipped_trait {
                    self.log_skip_trait(trait_label.as_deref(), &f.sig);
                    // TODO(lint/no-to-string): owned-string conversion via `sig.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    self.skipped = self.skipped.saturating_add(1);
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "skipping const fn {name} at line {line}: anyhow::Result<T> cannot be constructed in const context"
                    continue;
                }
                // Under --pub-only, only convert bare-`pub` inherent methods.
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                // Trait-impl methods (skipped_trait == false but imp.trait_
                // is Some for non-skip-list traits) are conservatively
                // skipped too: their signature is locked by the trait.
                if self.pub_only && (imp.trait_.is_some() || !is_bare_pub(&f.vis)) {
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    self.skipped = self.skipped.saturating_add(1);
                    continue;
                }
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                self.process_fn(&f.sig, &f.block);
            }
        // TODO(lint/no-to-string): owned-string conversion via `sig.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        }
    }

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("skipping never-return fn {name} at line {line}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    fn log_skip_trait(&mut self, trait_label: Option<&str>, sig: &Signature) {
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let trait_name = trait_label.unwrap_or("<trait>");
        // TODO(lint/no-to-string): owned-string conversion via `sig.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let method = sig.ident.to_string();
        let line = sig.fn_token.span.start().line;
        self.logs
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("skipping {trait_name}::{method} at line {line}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            .push(format!("skipping {trait_name}::{method} at line {line}"));
    }

    fn process_fn(&mut self, sig: &Signature, block: &Block) {
        // TODO(lint/no-to-string): owned-string conversion via `sig.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        if sig.constness.is_some() {
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // TODO(lint/no-to-string): owned-string conversion via `sig.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "transformed fn {name} at line {line}",
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            let name = sig.ident.to_string();
            let line = sig.fn_token.span.start().line;
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "skipping const fn {name} at line {line}: anyhow::Result<T> cannot be constructed in const context"
            self.logs.push(format!(
                "skipping const fn {name} at line {line}: anyhow::Result<T> cannot be constructed in const context"
            ));
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            self.skipped = self.skipped.saturating_add(1);
            self.exit_code = 3;
            return;
        // TODO(lint/no-to-string): owned-string conversion via `" -> anyhow::Result<()>".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        }

        let return_mode = classify_return(&sig.output);
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let mode = match return_mode {
            ReturnClass::AlreadyResult | ReturnClass::Never => {
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                self.skipped = self.skipped.saturating_add(1);
                if matches!(return_mode, ReturnClass::Never) {
                    // TODO(lint/no-to-string): owned-string conversion via `sig.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("-> anyhow::Result<{ty_text}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
                    let name = sig.ident.to_string();
                    let line = sig.fn_token.span.start().line;
                    self.logs
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("skipping never-return fn {name} at line {line}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                        .push(format!("skipping never-return fn {name} at line {line}"));
                }
                return;
            }
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            ReturnClass::Unit => TransformMode::Unit,
            ReturnClass::Value => TransformMode::Value,
            ReturnClass::ImplTrait => TransformMode::ImplTrait,
        };

        self.rewrite_signature(sig, mode);
        self.rewrite_body(block, mode);
        self.collect_hazards(block);

        // TODO(lint/no-to-string): owned-string conversion via `sig.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        self.converted_names.insert(sig.ident.to_string());
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        self.transformed = self.transformed.saturating_add(1);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "transformed fn {name} at line {line}",
        self.logs.push(format!(
            "transformed fn {name} at line {line}",
            name = sig.ident,
            line = sig.fn_token.span.start().line,
        ));
    }

    fn rewrite_signature(&mut self, sig: &Signature, mode: TransformMode) {
        match &sig.output {
            ReturnType::Default => {
                let paren_close = sig.paren_token.span.close().byte_range();
                // TODO(lint/no-to-string): owned-string conversion via `";".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                // TODO(lint/no-to-string): owned-string conversion via `" -> anyhow::Result<()>".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                self.push_edit(paren_close.end, paren_close.end, " -> anyhow::Result<()>".to_owned());
            }
            // TODO(lint/no-to-string): owned-string conversion via `" Ok(())\n".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            ReturnType::Type(arrow, ty) => {
                // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
                let _ = mode;
                let start = arrow.span().byte_range().start;
                let end = ty.span().byte_range().end;
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                let ty_text = self
                    // TODO(lint/no-to-string): owned-string conversion via `" Ok(())\n".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    .source
                    .get(ty.span().byte_range())
                    .unwrap_or("()");
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("-> anyhow::Result<{ty_text}>")`; use a memory-mapped, reused-buffer, or borrowed alternative
                self.push_edit(start, end, format!("-> anyhow::Result<{ty_text}>"));
            }
        }
    }

    fn rewrite_body(&mut self, block: &Block, mode: TransformMode) {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{indent}// FIXME(rs-cleanup): tail expr returns impl Trait; verify Ok-wrap compiles\n"
        // Rewrite every `return X;` / `return;` reachable in this
        // fn's scope (excluding closures and nested item fns).
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut return_visitor = ReturnVisitor { returns: Vec::new() };
        return_visitor.visit_block(block);
        // TODO(lint/no-to-string): owned-string conversion via `"Ok(".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        for ret in return_visitor.returns {
            // TODO(lint/no-to-string): owned-string conversion via `")".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            self.rewrite_return(ret);
        }

        // Classify the tail. `Stmt::Expr(_, None)` is a wrappable
        // expression tail. `Stmt::Macro` without a trailing semi is
        // the `unimplemented!()`-as-tail shape: it needs `;` plus
        // `Ok(())` appended in the Unit case, and is wrappable in
        // the value case (the macro's `!` type coerces into anything).
        let close_brace = block.brace_token.span.close().byte_range();
        let tail = block.stmts.last();
        // TODO(lint/no-to-string): owned-string conversion via `" // FIXME(rs-cleanup): non-Unit fn has no tail expression; add `Ok(...)` manually\n".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let tail_kind = match tail {
            Some(Stmt::Expr(Expr::Return(_), None)) => TailKind::Return,
            Some(Stmt::Expr(expr, None)) => TailKind::Expr(expr.span()),
            Some(Stmt::Macro(m)) if m.semi_token.is_none() => TailKind::Expr(m.mac.span()),
            _ => TailKind::None,
        };

        match (mode, tail_kind) {
            (_, TailKind::Return) => {
                // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
                // Already handled by the return pass.
            // TODO(lint/no-to-string): owned-string conversion via `" Ok(())".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            }
            (TransformMode::Unit, TailKind::Expr(span)) => {
                let end = span.byte_range().end;
                // TODO(lint/no-to-string): owned-string conversion via `";".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                self.push_edit(end, end, ";".to_owned());
                self.push_edit(
                    close_brace.start,
                    close_brace.start,
                    // TODO(lint/no-to-string): owned-string conversion via `" Ok(())\n".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    "    Ok(())\n".to_owned(),
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                );
            }
            (TransformMode::Unit, TailKind::None) => {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                self.push_edit(
                    close_brace.start,
                    close_brace.start,
                    // TODO(lint/no-to-string): owned-string conversion via `" Ok(())\n".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    "    Ok(())\n".to_owned(),
                );
            }
            (TransformMode::Value | TransformMode::ImplTrait, TailKind::Expr(span)) => {
                let range = span.byte_range();
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{indent}// TODO(rs-cleanup): {kind} at line {ln} — review and replace with Result-propagating equivalent\n",
                if matches!(mode, TransformMode::ImplTrait) {
                    let (line_start, indent) = line_start_with_indent(self.source, range.start);
                    self.push_edit(
                        line_start,
                        line_start,
                        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{indent}// FIXME(rs-cleanup): tail expr returns impl Trait; verify Ok-wrap compiles\n"
                        format!(
                            "{indent}// FIXME(rs-cleanup): tail expr returns impl Trait; verify Ok-wrap compiles\n"
                        ),
                    );
                }
                // TODO(lint/no-to-string): owned-string conversion via `"Ok(".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                self.push_edit(range.start, range.start, "Ok(".to_owned());
                // TODO(lint/no-to-string): owned-string conversion via `")".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{indent}// FIXME(rs-cleanup): callee returns Result, add ?\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                self.push_edit(range.end, range.end, ")".to_owned());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            }
            (TransformMode::Value | TransformMode::ImplTrait, TailKind::None) => {
                // A value-returning fn whose last statement is
                // semi-terminated or `let`/nested-item cannot
                // compile without an explicit `return` somewhere
                // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
                // upstream. Flag for human review.
                self.push_edit(
                    close_brace.start,
                    close_brace.start,
                    // TODO(lint/no-to-string): owned-string conversion via `" // FIXME(rs-cleanup): non-Unit fn has no tail expression; add `Ok(...)` manually\n".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    "    // FIXME(rs-cleanup): non-Unit fn has no tail expression; add `Ok(...)` manually\n".to_owned(),
                );
            }
        // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
        }
    }

    fn rewrite_return(&mut self, ret: &ExprReturn) {
        let return_kw = ret.return_token.span.byte_range();
        match &ret.expr {
            // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
            None => {
                // TODO(lint/no-to-string): owned-string conversion via `" Ok(())".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
                self.push_edit(return_kw.end, return_kw.end, " Ok(())".to_owned());
            }
            Some(expr) => {
                let r = expr.span().byte_range();
                // TODO(lint/no-to-string): owned-string conversion via `"Ok(".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                self.push_edit(r.start, r.start, "Ok(".to_owned());
                // TODO(lint/no-to-string): owned-string conversion via `")".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                self.push_edit(r.end, r.end, ")".to_owned());
            }
        }
    }

    fn collect_hazards(&mut self, block: &Block) {
        // TODO(lint/no-to-string): owned-string conversion via `s.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let mut hz = HazardVisitor {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            sites: Vec::new(),
        };
        hz.visit_block(block);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut seen_lines: BTreeSet<usize> = BTreeSet::new();
        for site in hz.sites {
            if !seen_lines.insert(site.line) {
                continue;
            }
            let (line_start, indent) = line_start_with_indent(self.source, site.byte_offset);
            let kind = site.kind.label();
            // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
            self.push_edit(
                line_start,
                // TODO(lint/no-to-string): owned-string conversion via `s.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                line_start,
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{indent}// TODO(rs-cleanup): {kind} at line {ln} — review and replace with Result-propagating equivalent\n",
                format!(
                    "{indent}// TODO(rs-cleanup): {kind} at line {ln} — review and replace with Result-propagating equivalent\n",
                    ln = site.line,
                ),
            );
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            self.hazard_todos = self.hazard_todos.saturating_add(1);
        }
    }
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file

    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    fn push_fixme_callsite(&mut self, span: Span) {
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let r = span.byte_range();
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let (line_start, indent) = line_start_with_indent(self.source, r.start);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `prefix .chars()
        self.push_edit(
            line_start,
            line_start,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{indent}// FIXME(rs-cleanup): callee returns Result, add ?\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
            format!("{indent}// FIXME(rs-cleanup): callee returns Result, add ?\n"),
        );
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        self.fixme_callsites = self.fixme_callsites.saturating_add(1);
    }
}
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file

#[derive(Debug, Clone, Copy)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
enum TransformMode {
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    Unit,
    Value,
    ImplTrait,
}

/// Tail-statement classification. `Span` carries the span of the
/// wrappable expression (or macro) so the rewrite_body match arms
/// can directly compute byte ranges without re-inspecting the stmt.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
enum TailKind {
    /// Tail is a `return ...` — handled by the return-rewrite pass.
    Return,
    /// Tail is a wrappable expression (or macro without semi).
    Expr(Span),
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    /// No tail expression — the block ends with a semi-terminated
    /// statement, a `let`, or a nested item.
    None,
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
enum ReturnClass {
    AlreadyResult,
    Never,
    Unit,
    Value,
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    ImplTrait,
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn classify_return(rt: &ReturnType) -> ReturnClass {
    match rt {
        ReturnType::Default => ReturnClass::Unit,
        ReturnType::Type(_, ty) => match ty.as_ref() {
            Type::Never(_) => ReturnClass::Never,
            Type::ImplTrait(_) => ReturnClass::ImplTrait,
            Type::Path(p) => {
                // TODO(lint/no-to-string): owned-string conversion via `s.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                let last = p.path.segments.last().map(|s| s.ident.to_string());
                if last.as_deref() == Some("Result") {
                    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
                    ReturnClass::AlreadyResult
                } else {
                    ReturnClass::Value
                }
            }
            Type::Tuple(t) if t.elems.is_empty() => ReturnClass::Unit,
            _ => ReturnClass::Value,
        },
    }
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn has_proc_macro_attr(attrs: &[syn::Attribute]) -> bool {
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    attrs.iter().any(|a| {
        // TODO(lint/no-to-string): owned-string conversion via `s.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let last = a.path().segments.last().map(|s| s.ident.to_string());
        matches!(
            last.as_deref(),
            Some("proc_macro" | "proc_macro_attribute" | "proc_macro_derive")
        )
    })
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// Return the byte offset of the start of the line containing
/// `pos`, plus the leading whitespace of that line as a String for
// TODO(lint/no-to-string): owned-string conversion via `node.method.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// indent-preserving comment insertion.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn line_start_with_indent(source: &str, pos: usize) -> (usize, String) {
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let head = source.get(..pos).unwrap_or("");
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let line_start = head.rfind('\n').map(|i| i.saturating_add(1)).unwrap_or(0);
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let prefix = source.get(line_start..pos).unwrap_or("");
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `prefix .chars()
    let indent: String = prefix
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    (line_start, indent)
}

/// Visitor that collects `return` expressions inside a fn body
/// without descending into closures or nested item fns (those have
/// their own return scopes).
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
struct ReturnVisitor<'ast> {
    returns: Vec<&'ast ExprReturn>,
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl<'ast> Visit<'ast> for ReturnVisitor<'ast> {
    fn visit_expr_return(&mut self, node: &'ast ExprReturn) {
        self.returns.push(node);
        syn::visit::visit_expr_return(self, node);
    }
    fn visit_expr_closure(&mut self, _node: &'ast syn::ExprClosure) {
        // Returns inside a closure exit the closure, not the fn.
    }
    fn visit_item_fn(&mut self, _node: &'ast ItemFn) {
        // Nested fn items have independent return scope.
    }
}

#[derive(Debug, Clone, Copy)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
enum HazardKind {
    Unwrap,
    Expect,
    Silencing,
    Arithmetic,
    // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    Indexing,
    PanicMacro,
    NumericCast,
    MaskingArith,
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl HazardKind {
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    const fn label(self) -> &'static str {
        match self {
            Self::Unwrap => "unwrap",
            Self::Expect => "expect",
            Self::Silencing => "silencing",
            Self::Arithmetic => "arithmetic",
            Self::Indexing => "indexing",
            Self::PanicMacro => "panic_macros",
            Self::NumericCast => "numeric_cast",
            Self::MaskingArith => "masking_arith",
        }
    }
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
struct HazardSite {
    kind: HazardKind,
    line: usize,
    byte_offset: usize,
}

/// Mirrors `linters/non-result-fns::HazardVisitor` but records site
/// positions so the rewriter can attach TODO comments at the right
/// line.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
struct HazardVisitor {
    sites: Vec<HazardSite>,
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl HazardVisitor {
    fn record(&mut self, kind: HazardKind, span: Span) {
        let r = span.byte_range();
        self.sites.push(HazardSite {
            kind,
            line: span.start().line,
            byte_offset: r.start,
        });
    }
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl<'ast> Visit<'ast> for HazardVisitor {
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        // TODO(lint/no-to-string): owned-string conversion via `node.method.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let name = node.method.to_string();
        let span = node.method.span();
        // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
        match name.as_str() {
            "unwrap" => self.record(HazardKind::Unwrap, span),
            "expect" => self.record(HazardKind::Expect, span),
            "unwrap_or" | "unwrap_or_default" | "unwrap_or_else" | "ok" | "err" | "ok_or"
            // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            | "ok_or_else" => {
                self.record(HazardKind::Silencing, span);
            }
            other if other.starts_with("saturating_") || other.starts_with("wrapping_") => {
                self.record(HazardKind::MaskingArith, span);
            }
            _ => {}
        }
        syn::visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_binary(&mut self, node: &'ast syn::ExprBinary) {
        if matches!(
            node.op,
            // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            BinOp::Add(_)
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `old.lines().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
                | BinOp::Sub(_)
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `new.lines().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
                | BinOp::Mul(_)
                | BinOp::Div(_)
                | BinOp::Rem(_)
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![vec![0usize; n.saturating_add(1)]; m.saturating_add(1)]`; use a memory-mapped, reused-buffer, or borrowed alternative
                | BinOp::Shl(_)
                | BinOp::Shr(_)
                | BinOp::AddAssign(_)
                | BinOp::SubAssign(_)
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                | BinOp::MulAssign(_)
                | BinOp::DivAssign(_)
                | BinOp::RemAssign(_)
                | BinOp::ShlAssign(_)
                | BinOp::ShrAssign(_)
        ) {
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            self.record(HazardKind::Arithmetic, node.span());
        }
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        syn::visit::visit_expr_binary(self, node);
    }

    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    fn visit_expr_index(&mut self, node: &'ast syn::ExprIndex) {
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        self.record(HazardKind::Indexing, node.span());
        syn::visit::visit_expr_index(self, node);
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if let Some(seg) = node.path.segments.last() {
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            let name = seg.ident.to_string();
            if matches!(
                name.as_str(),
                "panic"
                    | "unreachable"
                    | "todo"
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                    | "unimplemented"
                    | "assert"
                    | "debug_assert"
                    | "assert_eq"
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                    | "assert_ne"
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                    | "debug_assert_eq"
                    | "debug_assert_ne"
            ) {
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                self.record(HazardKind::PanicMacro, seg.ident.span());
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            }
        }
        syn::visit::visit_macro(self, node);
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    }
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)

    fn visit_expr_cast(&mut self, node: &'ast syn::ExprCast) {
        if let Type::Path(p) = node.ty.as_ref()
            && let Some(seg) = p.path.segments.last()
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        {
            // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            let name = seg.ident.to_string();
            if matches!(
                name.as_str(),
                "u8" | "u16"
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    | "u32"
                    | "u64"
                    | "u128"
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    | "usize"
                    | "i8"
                    | "i16"
                    | "i32"
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                    | "i64"
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    | "i128"
                    | "isize"
                    | "f32"
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                    | "f64"
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            ) {
                self.record(HazardKind::NumericCast, node.span());
            }
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::from("--- before\n+++ after\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
        syn::visit::visit_expr_cast(self, node);
    }
}

/// Visitor that finds call expressions whose path's right-most
/// segment matches a fn this run converted. Only handles
/// `Expr::Call` (path call) — method-call dispatch is too dynamic
/// to resolve textually.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
struct CallSiteVisitor<'a> {
    converted: &'a BTreeSet<String>,
    sites: Vec<Span>,
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl<'a, 'ast> Visit<'ast> for CallSiteVisitor<'a> {
    fn visit_expr_call(&mut self, node: &'ast ExprCall) {
        if let Expr::Path(ExprPath { path, .. }) = node.func.as_ref()
            && let Some(seg) = path.segments.last()
            // TODO(lint/no-to-string): owned-string conversion via `seg.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            && self.converted.contains(&seg.ident.to_string())
        {
            self.sites.push(node.span());
        }
        syn::visit::visit_expr_call(self, node);
    }
}

/// Produce a readable per-line diff: ` ` for unchanged, `-` for
/// removed, `+` for added. Built on a standard LCS DP table — the
/// O(n*m) cost is acceptable for the few-hundred-line files this
/// tool runs on. Lines that are identical at the same index are
/// emitted as context with a leading space; differing runs emit
/// `-` and `+` lines side-by-side.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
pub fn render_diff(old: &str, new: &str) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `old.lines().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let a: Vec<&str> = old.lines().collect();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `new.lines().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let b: Vec<&str> = new.lines().collect();
    let m = a.len();
    let n = b.len();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![vec![0usize; n.saturating_add(1)]; m.saturating_add(1)]`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut dp = vec![vec![0usize; n.saturating_add(1)]; m.saturating_add(1)];
    for i in 0..m {
        for j in 0..n {
            let cell = if a.get(i) == b.get(j) {
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                dp.get(i)
                    .and_then(|row| row.get(j))
                    .copied()
                    .unwrap_or(0)
                    .saturating_add(1)
            } else {
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                let up = dp
                    .get(i)
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    .and_then(|row| row.get(j.saturating_add(1)))
                    .copied()
                    .unwrap_or(0);
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                let left = dp
                    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                    .get(i.saturating_add(1))
                    .and_then(|row| row.get(j))
                    .copied()
                    .unwrap_or(0);
                up.max(left)
            };
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            if let Some(row) = dp.get_mut(i.saturating_add(1))
                // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
                && let Some(slot) = row.get_mut(j.saturating_add(1))
            {
                *slot = cell;
            }
        }
    }

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut ops: Vec<(char, &str)> = Vec::new();
    let mut i = m;
    let mut j = n;
    while i > 0 && j > 0 {
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let ai = a.get(i.saturating_sub(1)).copied().unwrap_or("");
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let bj = b.get(j.saturating_sub(1)).copied().unwrap_or("");
        if ai == bj {
            ops.push((' ', ai));
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            i = i.saturating_sub(1);
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            j = j.saturating_sub(1);
            continue;
        }
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let up = dp
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            .get(i.saturating_sub(1))
            .and_then(|row| row.get(j))
            .copied()
            .unwrap_or(0);
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let left = dp
            .get(i)
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            .and_then(|row| row.get(j.saturating_sub(1)))
            .copied()
            .unwrap_or(0);
        if up >= left {
            ops.push(('-', ai));
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            i = i.saturating_sub(1);
        } else {
            ops.push(('+', bj));
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            j = j.saturating_sub(1);
        }
    }
    while i > 0 {
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        ops.push(('-', a.get(i.saturating_sub(1)).copied().unwrap_or("")));
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        i = i.saturating_sub(1);
    }
    while j > 0 {
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        ops.push(('+', b.get(j.saturating_sub(1)).copied().unwrap_or("")));
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        j = j.saturating_sub(1);
    }
    ops.reverse();

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::from("--- before\n+++ after\n")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = String::from("--- before\n+++ after\n");
    for (op, line) in ops {
        out.push(op);
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    out
}

