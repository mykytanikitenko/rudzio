//! Shared ndjson emitter. One finding per line:
//! `{"file":"<repo-relative>","line":<1-based>,"ruleId":"<rule>","message":"<text>"}`.
//! Field names match what `scripts/lint/annotate.fish` consumes.

use std::fmt;
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::fs;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file

/// Flag selecting ndjson output; takes a file path argument.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub const NDJSON_FLAG: &str = "--ndjson";
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file

/// Failure while building or writing findings.
#[derive(Debug)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub enum NdjsonError {
    /// Finding carried line 0 (lines are 1-based).
    ZeroLine { file: String, rule_id: String },
    /// Finding path is not repo-relative.
    AbsolutePath { file: String },
    /// `--ndjson` given without a path value.
    MissingFlagValue,
    /// `--ndjson` given more than once.
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    DuplicateFlag,
    /// Finding could not be serialized.
    Serialize(serde_json::Error),
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    /// Output file or directory could not be written.
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    Io { path: PathBuf, source: io::Error },
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl fmt::Display for NdjsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroLine { file, rule_id } => {
                write!(f, "finding {rule_id} in {file} has line 0 (lines are 1-based)")
            }
            Self::AbsolutePath { file } => {
                write!(f, "finding path {file} is not repo-relative")
            }
            Self::MissingFlagValue => write!(f, "{NDJSON_FLAG} requires a path value"),
            // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
            Self::DuplicateFlag => write!(f, "{NDJSON_FLAG} given more than once"),
            // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
            Self::Serialize(err) => write!(f, "serializing finding: {err}"),
            Self::Io { path, source } => write!(f, "writing {}: {source}", path.display()),
        }
    }
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl std::error::Error for NdjsonError {
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Serialize(err) => Some(err),
            Self::Io { source, .. } => Some(source),
            Self::ZeroLine { .. }
            // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
            | Self::AbsolutePath { .. }
            | Self::MissingFlagValue
            | Self::DuplicateFlag => None,
        }
    }
}

/// One lint finding in annotate.fish's record shape.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
pub struct Finding {
    file: String,
    line: usize,
    // TODO(lint/no-to-string): owned-string conversion via `file.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    #[serde(rename = "ruleId")]
    // TODO(lint/no-to-string): owned-string conversion via `rule_id.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    rule_id: String,
    message: String,
}

// TODO(lint/no-to-string): owned-string conversion via `file.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl Finding {
    /// Build a finding. `file` must be repo-relative; `line` 1-based.
    // TODO(lint/no-to-string): owned-string conversion via `file.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    // TODO(lint/no-to-string): owned-string conversion via `rule_id.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    pub fn new(file: &str, line: usize, rule_id: &str, message: &str) -> Result<Self, NdjsonError> {
        // TODO(lint/no-to-string): owned-string conversion via `message.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        if line == 0 {
            return Err(NdjsonError::ZeroLine {
                // TODO(lint/no-to-string): owned-string conversion via `file.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                file: file.to_owned(),
                // TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
                // TODO(lint/no-to-string): owned-string conversion via `rule_id.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                rule_id: rule_id.to_owned(),
            });
        }
        if Path::new(file).is_absolute() {
            // TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
            // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
            // TODO(lint/no-to-string): owned-string conversion via `file.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            return Err(NdjsonError::AbsolutePath { file: file.to_owned() });
        }
        Ok(Self {
            // TODO(lint/no-to-string): owned-string conversion via `file.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            file: file.to_owned(),
            line,
            // TODO(lint/no-to-string): owned-string conversion via `rule_id.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
            // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            rule_id: rule_id.to_owned(),
            // TODO(lint/no-to-string): owned-string conversion via `message.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            message: message.to_owned(),
        })
    }

    /// Serialize to a single ndjson line (no trailing newline).
    // TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
    pub fn to_line(&self) -> Result<String, NdjsonError> {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        serde_json::to_string(self).map_err(NdjsonError::Serialize)
    }
}

// TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// Render findings as ndjson text, one newline-terminated line each.
// TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn render(findings: &[Finding]) -> Result<String, NdjsonError> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = String::new();
    for finding in findings {
        out.push_str(&finding.to_line()?);
        out.push('\n');
    }
    Ok(out)
}
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

/// Write findings to `path`, creating parent directories. Truncates.
// TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn write_file(path: &Path, findings: &[Finding]) -> Result<(), NdjsonError> {
    let body = render(findings)?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
        fs::create_dir_all(parent).map_err(|source| NdjsonError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    fs::write(path, body).map_err(|source| NdjsonError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Extract the `--ndjson <path>` flag. Returns the path (if present) and the
/// remaining arguments with the flag and its value removed.
// TODO(lint/shared-error-types): error type `NdjsonError` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn extract_flag(args: &[String]) -> Result<(Option<PathBuf>, Vec<String>), NdjsonError> {
    let mut path: Option<PathBuf> = None;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut rest: Vec<String> = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == NDJSON_FLAG {
            let value = iter.next().ok_or(NdjsonError::MissingFlagValue)?;
            if path.is_some() {
                return Err(NdjsonError::DuplicateFlag);
            }
            path = Some(PathBuf::from(value));
        } else {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            rest.push(arg.clone());
        }
    }
    Ok((path, rest))
}

/// 1-based line number of the first line in `text` satisfying `pred`.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn find_line(text: &str, pred: impl Fn(&str) -> bool) -> Option<usize> {
    text.lines().position(pred).map(|idx| idx + 1)
}
