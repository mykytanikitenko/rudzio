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
        HitKind::ManualImpl(ty) => format!(
            "manual `impl Default for {ty}` — remove and replace with explicit `empty()` / `new(...)` constructor."
        ),
        HitKind::Derive => "`#[derive(Default)]` — drop the derive and add an explicit `empty()` / `new(...)` constructor; if it's an enum, callers pick a variant explicitly.".to_owned(),
    }
}

/// Convert hits to ndjson findings. Paths must be repo-relative, lines 1-based.
pub fn to_findings(hits: &[Hit]) -> Result<Vec<Finding>, NdjsonError> {
    hits.iter()
        .map(|hit| Finding::new(&hit.path.to_string_lossy(), hit.line, RULE_ID, &message(hit)))
        .collect()
}
