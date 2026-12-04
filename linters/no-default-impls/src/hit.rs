//! Hit model, human message and ndjson conversion.

use std::path::PathBuf;

use lint_ndjson::{Finding, NdjsonError};

/// ndjson `ruleId` for this linter.
pub const RULE_ID: &str = "no-default-impls";

#[derive(Debug)]
pub struct Hit {
    pub path: PathBuf,
    pub line: usize,
    pub kind: HitKind,
}

#[derive(Debug)]
pub enum HitKind {
    /// `impl Default for T { ... }`.
    ManualImpl(String),
    /// `#[derive(Default, ...)]` on a struct/enum.
    Derive,
}

/// Human-readable message (same text as the stdout report line tail).
pub fn message(hit: &Hit) -> String {
    match &hit.kind {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "manual `impl Default for {ty}` — remove and replace with explicit `empty()` / `new(...)` constructor."
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "manual `impl Default for {ty}` — remove and replace with explicit `empty()` / `new(...)` constructor."
        HitKind::ManualImpl(ty) => format!(
            "manual `impl Default for {ty}` — remove and replace with explicit `empty()` / `new(...)` constructor."
        // TODO(lint/no-to-string): owned-string conversion via `"`#[derive(Default)]` — drop the derive and add an explicit `empty()` / `new(...)` constructor; if it's an enum, callers pick a variant explicitly.".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        ),
        // TODO(lint/no-to-string): owned-string conversion via `"`#[derive(Default)]` — drop the derive and add an explicit `empty()` / `new(...)` constructor; if it's an enum, callers pick a variant explicitly.".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        HitKind::Derive => "`#[derive(Default)]` — drop the derive and add an explicit `empty()` / `new(...)` constructor; if it's an enum, callers pick a variant explicitly.".to_owned(),
    }
// TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
}
// TODO(lint/no-implicit-alloc): implicit heap allocation via `hits.iter() .map(|hit| Finding::new(&hit.path.to_string_lossy(), hit.line, RULE_ID, &message(hit)))

/// Convert hits to ndjson findings. Paths must be repo-relative, lines 1-based.
// TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
pub fn to_findings(hits: &[Hit]) -> Result<Vec<Finding>, NdjsonError> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `hits.iter() .map(|hit| Finding::new(&hit.path.to_string_lossy(), hit.line, RULE_ID, &message(hit)))
    hits.iter()
        .map(|hit| Finding::new(&hit.path.to_string_lossy(), hit.line, RULE_ID, &message(hit)))
        .collect()
}
