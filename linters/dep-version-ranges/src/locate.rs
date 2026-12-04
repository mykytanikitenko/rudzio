//! Locate a dependency entry's 1-based line inside a Cargo.toml text and
//! convert violations to ndjson findings.

use lint_ndjson::{Finding, NdjsonError};

/// ndjson `ruleId` for this linter.
pub const RULE_ID: &str = "dep-version-ranges";

/// Failure while locating or converting violations.
#[derive(Debug)]
pub enum LocateError {
    /// Dependency key not found under the given table label.
    NotFound { manifest: String, location: String, key: String },
    /// Finding construction/serialization failed.
    Ndjson(NdjsonError),
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl std::fmt::Display for LocateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound { manifest, location, key } => {
                write!(f, "cannot locate `{key}` under {location} in {manifest}")
            }
            Self::Ndjson(err) => write!(f, "{err}"),
        }
    }
}

// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
impl std::error::Error for LocateError {
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotFound { .. } => None,
            Self::Ndjson(err) => Some(err),
        }
    }
}

impl From<NdjsonError> for LocateError {
    fn from(err: NdjsonError) -> Self {
        Self::Ndjson(err)
    }
}
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead

/// Table-name suffix a `location` label such as `[dependencies]` selects.
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
fn table_suffix(location: &str) -> Option<&'static str> {
    match location {
        "[workspace.dependencies]" => Some("workspace.dependencies"),
        "[dependencies]" => Some("dependencies"),
        "[dev-dependencies]" => Some("dev-dependencies"),
        "[build-dependencies]" => Some("build-dependencies"),
        _ => None,
    }
}

/// True if table `name` (header text without brackets) belongs to `suffix`:
/// the bare table, or a `target.<cfg>.<suffix>` table.
fn table_matches(name: &str, suffix: &str) -> bool {
    if name == suffix {
        return true;
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(".{suffix}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    if suffix == "workspace.dependencies" {
        return false;
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!(".{suffix}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    name.starts_with("target.") && name.ends_with(&format!(".{suffix}"))
}

fn key_matches(entry_key: &str, key: &str) -> bool {
    let unquoted = entry_key.trim().trim_matches('"').trim_matches('\'');
    unquoted == key
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
}

/// 1-based line of dependency `key` under table `location` in `text`.
/// Handles `key = ...`, `key.version = ...` and `[<table>.<key>]` forms.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
pub fn locate_dep(text: &str, location: &str, key: &str) -> Option<usize> {
    let suffix = table_suffix(location)?;
    let mut in_table = false;
    for (idx, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if let Some(header) = line.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            let name = header.trim();
            if table_matches(name, suffix) {
                in_table = true;
                continue;
            }
            in_table = false;
            // `[<table>.<key>]` sub-table form.
            if let Some((table, last)) = name.rsplit_once('.')
                && table_matches(table, suffix)
                && key_matches(last, key)
            {
                return Some(idx + 1);
            }
            continue;
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        }
        if !in_table || line.starts_with('#') {
            continue;
        }
        if let Some((lhs, _)) = line.split_once('=') {
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            let head = lhs.trim().split('.').next().unwrap_or("");
            if key_matches(head, key) {
                return Some(idx + 1);
            }
        }
    }
    None
}

/// Violation fields needed for conversion.
pub struct Site<'a> {
    pub manifest: &'a str,
    pub location: &'a str,
    pub key: &'a str,
    pub detail: &'a str,
    pub manifest_text: &'a str,
// TODO(lint/no-to-string): owned-string conversion via `site.manifest.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
}
// TODO(lint/no-to-string): owned-string conversion via `site.location.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

// TODO(lint/no-to-string): owned-string conversion via `site.key.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// Convert one violation to a finding (line located in the manifest text).
pub fn to_finding(site: &Site<'_>) -> Result<Finding, LocateError> {
    let line = locate_dep(site.manifest_text, site.location, site.key).ok_or_else(|| {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{} {}: {}", site.location, site.key, site.detail)`; use a memory-mapped, reused-buffer, or borrowed alternative
        LocateError::NotFound {
            // TODO(lint/no-to-string): owned-string conversion via `site.manifest.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            manifest: site.manifest.to_owned(),
            // TODO(lint/no-to-string): owned-string conversion via `site.location.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            location: site.location.to_owned(),
            // TODO(lint/no-to-string): owned-string conversion via `site.key.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            key: site.key.to_owned(),
        }
    })?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{} {}: {}", site.location, site.key, site.detail)`; use a memory-mapped, reused-buffer, or borrowed alternative
    let message = format!("{} {}: {}", site.location, site.key, site.detail);
    Ok(Finding::new(site.manifest, line, RULE_ID, &message)?)
}
