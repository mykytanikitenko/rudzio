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

impl std::error::Error for LocateError {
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

/// Table-name suffix a `location` label such as `[dependencies]` selects.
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
    if suffix == "workspace.dependencies" {
        return false;
    }
    name.starts_with("target.") && name.ends_with(&format!(".{suffix}"))
}

fn key_matches(entry_key: &str, key: &str) -> bool {
    let unquoted = entry_key.trim().trim_matches('"').trim_matches('\'');
    unquoted == key
}

/// 1-based line of dependency `key` under table `location` in `text`.
/// Handles `key = ...`, `key.version = ...` and `[<table>.<key>]` forms.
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
        }
        if !in_table || line.starts_with('#') {
            continue;
        }
        if let Some((lhs, _)) = line.split_once('=') {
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
}

/// Convert one violation to a finding (line located in the manifest text).
pub fn to_finding(site: &Site<'_>) -> Result<Finding, LocateError> {
    let line = locate_dep(site.manifest_text, site.location, site.key).ok_or_else(|| {
        LocateError::NotFound {
            manifest: site.manifest.to_owned(),
            location: site.location.to_owned(),
            key: site.key.to_owned(),
        }
    })?;
    let message = format!("{} {}: {}", site.location, site.key, site.detail);
    Ok(Finding::new(site.manifest, line, RULE_ID, &message)?)
}
