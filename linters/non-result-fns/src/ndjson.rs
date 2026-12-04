//! ndjson conversion for non-Result fns that carry hazard operations.

use lint_ndjson::{Finding, NdjsonError};

/// ndjson `ruleId` for this linter.
pub const RULE_ID: &str = "non-result-fns";

/// Per-kind hazard counts of one fn.
pub struct Breakdown {
    pub unwrap: usize,
    pub expect: usize,
    pub silencing: usize,
    pub arithmetic: usize,
    pub indexing: usize,
    pub panic_macros: usize,
    pub numeric_cast: usize,
    pub masking_arith: usize,
}

impl Breakdown {
    /// Sum of all hazard kinds.
    pub const fn total(&self) -> usize {
        self.unwrap
            + self.expect
            + self.silencing
            + self.arithmetic
            + self.indexing
            + self.panic_macros
            + self.numeric_cast
            + self.masking_arith
    }
}

/// One non-allowlisted non-Result fn with at least one hazard op.
pub struct Site<'a> {
    /// Repo-relative path.
    pub path: &'a str,
    /// 1-based line of the `fn` token.
    pub line: usize,
    pub qualified_path: &'a str,
    pub return_type: &'a str,
    pub hazards: &'a Breakdown,
}

/// Convert one site to a finding.
// TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
pub fn to_finding(site: &Site<'_>) -> Result<Finding, NdjsonError> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "non-Result fn `{}` -> {} has {} hazard op(s) (unwrap={} expect={} silencing={} arith={} index={} panic={} cast={} masking-arith={}) — return Result and propagate, or justify in allowlist.toml",
    let h = site.hazards;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "non-Result fn `{}` -> {} has {} hazard op(s) (unwrap={} expect={} silencing={} arith={} index={} panic={} cast={} masking-arith={}) — return Result and propagate, or justify in allowlist.toml",
    let message = format!(
        "non-Result fn `{}` -> {} has {} hazard op(s) (unwrap={} expect={} silencing={} arith={} index={} panic={} cast={} masking-arith={}) — return Result and propagate, or justify in allowlist.toml",
        site.qualified_path,
        site.return_type,
        h.total(),
        h.unwrap,
        h.expect,
        h.silencing,
        h.arithmetic,
        h.indexing,
        h.panic_macros,
        h.numeric_cast,
        h.masking_arith,
    );
    Finding::new(site.path, site.line, RULE_ID, &message)
}
