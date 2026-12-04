//! ndjson conversion for unmatched suppressions and orphan allowlist entries.

use lint_ndjson::{Finding, NdjsonError};

/// ndjson `ruleId` for an attribute missing from the allowlist.
pub const RULE_UNMATCHED: &str = "expect-allow-ban";
/// ndjson `ruleId` for an allowlist entry whose site no longer exists.
pub const RULE_ORPHAN: &str = "expect-allow-ban-orphan";
/// Repo-relative path of the allowlist file.
pub const ALLOWLIST_PATH: &str = "linters/expect-allow-ban/allowlist.toml";

/// Failure while turning scan results into findings.
#[derive(Debug)]
pub enum ConvertError {
    /// Orphan allowlist entry could not be located in the allowlist text.
    OrphanNotLocated { path: String, key: String },
    /// Finding construction/serialization failed.
    Ndjson(NdjsonError),
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl std::fmt::Display for ConvertError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OrphanNotLocated { path, key } => {
                write!(f, "orphan allowlist entry path={path} key={key} not found in {ALLOWLIST_PATH}")
            }
            Self::Ndjson(err) => write!(f, "{err}"),
        }
    }
}

// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
impl std::error::Error for ConvertError {
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::OrphanNotLocated { .. } => None,
            Self::Ndjson(err) => Some(err),
        }
    }
}

impl From<NdjsonError> for ConvertError {
    fn from(err: NdjsonError) -> Self {
        Self::Ndjson(err)
    }
}

/// Attribute occurrence that has no allowlist entry.
pub struct UnmatchedSite<'a> {
    pub path: &'a str,
    pub line: usize,
    pub kind: &'a str,
    pub key: &'a str,
    pub lints: &'a [String],
}

/// Allowlist entry with no matching attribute in the source.
pub struct OrphanSite<'a> {
    pub path: &'a str,
    pub key: &'a str,
    pub kind: &'a str,
}

/// 1-based line of the `[[entry]]` block's `path = ...` line for the entry
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("path = \"{path}\"")`; use a memory-mapped, reused-buffer, or borrowed alternative
/// whose `path` and `key` both match.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("key = \"{key}\"")`; use a memory-mapped, reused-buffer, or borrowed alternative
pub fn locate_orphan(allowlist_text: &str, path: &str, key: &str) -> Option<usize> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("path = \"{path}\"")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let path_line = format!("path = \"{path}\"");
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("key = \"{key}\"")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let key_line = format!("key = \"{key}\"");
    let mut start: Option<usize> = None;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/default-construction): `Default`-based construction silently creates a zero-value; make the field/state explicit or propagate a typed error instead
    let mut block: Vec<(usize, &str)> = Vec::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut blocks: Vec<Vec<(usize, &str)>> = Vec::new();
    for (idx, line) in allowlist_text.lines().enumerate() {
        if line.trim() == "[[entry]]" {
            if start.is_some() {
                // TODO(lint/default-construction): `Default`-based construction silently creates a zero-value; make the field/state explicit or propagate a typed error instead
                blocks.push(std::mem::take(&mut block));
            }
            start = Some(idx + 1);
        }
        if start.is_some() {
            block.push((idx + 1, line.trim()));
        }
    }
    if start.is_some() {
        blocks.push(block);
    }
    blocks.into_iter().find_map(|entries| {
        let has_path = entries.iter().find(|(_, l)| *l == path_line);
        let has_key = entries.iter().any(|(_, l)| *l == key_line);
        match (has_path, has_key) {
            (Some((line, _)), true) => Some(*line),
            _ => None,
        }
    })
}
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative

/// Convert scan results to findings.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{}({}) at key `{}` is not in linters/expect-allow-ban/allowlist.toml — remove the suppression or fix the code",
pub fn to_findings(
    unmatched: &[UnmatchedSite<'_>],
    orphans: &[OrphanSite<'_>],
    allowlist_text: &str,
) -> Result<Vec<Finding>, ConvertError> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<Finding> = Vec::new();
    for site in unmatched {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{}({}) at key `{}` is not in linters/expect-allow-ban/allowlist.toml — remove the suppression or fix the code",
        let message = format!(
            "{}({}) at key `{}` is not in linters/expect-allow-ban/allowlist.toml — remove the suppression or fix the code",
            // TODO(lint/no-to-string): owned-string conversion via `orphan.path.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            site.kind,
            // TODO(lint/no-to-string): owned-string conversion via `orphan.key.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            site.lints.join(", "),
            site.key,
        );
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "allowlist entry for {} {} at key `{}` has no matching attribute — delete the entry",
        out.push(Finding::new(site.path, site.line, RULE_UNMATCHED, &message)?);
    }
    for orphan in orphans {
        let line = locate_orphan(allowlist_text, orphan.path, orphan.key).ok_or_else(|| {
            ConvertError::OrphanNotLocated {
                // TODO(lint/no-to-string): owned-string conversion via `orphan.path.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                path: orphan.path.to_owned(),
                // TODO(lint/no-to-string): owned-string conversion via `orphan.key.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                key: orphan.key.to_owned(),
            }
        })?;
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "allowlist entry for {} {} at key `{}` has no matching attribute — delete the entry",
        let message = format!(
            "allowlist entry for {} {} at key `{}` has no matching attribute — delete the entry",
            orphan.kind, orphan.path, orphan.key,
        );
        out.push(Finding::new(ALLOWLIST_PATH, line, RULE_ORPHAN, &message)?);
    }
    Ok(out)
}
