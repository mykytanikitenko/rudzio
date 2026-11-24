//! Shared ndjson emitter. One finding per line:
//! `{"file":"<repo-relative>","line":<1-based>,"ruleId":"<rule>","message":"<text>"}`.
//! Field names match what `scripts/lint/annotate.fish` consumes.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// Flag selecting ndjson output; takes a file path argument.
pub const NDJSON_FLAG: &str = "--ndjson";

/// Failure while building or writing findings.
#[derive(Debug)]
pub enum NdjsonError {
    /// Finding carried line 0 (lines are 1-based).
    ZeroLine { file: String, rule_id: String },
    /// Finding path is not repo-relative.
    AbsolutePath { file: String },
    /// `--ndjson` given without a path value.
    MissingFlagValue,
    /// `--ndjson` given more than once.
    DuplicateFlag,
    /// Finding could not be serialized.
    Serialize(serde_json::Error),
    /// Output file or directory could not be written.
    Io { path: PathBuf, source: io::Error },
}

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
            Self::DuplicateFlag => write!(f, "{NDJSON_FLAG} given more than once"),
            Self::Serialize(err) => write!(f, "serializing finding: {err}"),
            Self::Io { path, source } => write!(f, "writing {}: {source}", path.display()),
        }
    }
}

impl std::error::Error for NdjsonError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Serialize(err) => Some(err),
            Self::Io { source, .. } => Some(source),
            Self::ZeroLine { .. }
            | Self::AbsolutePath { .. }
            | Self::MissingFlagValue
            | Self::DuplicateFlag => None,
        }
    }
}

/// One lint finding in annotate.fish's record shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    file: String,
    line: usize,
    #[serde(rename = "ruleId")]
    rule_id: String,
    message: String,
}

impl Finding {
    /// Build a finding. `file` must be repo-relative; `line` 1-based.
    pub fn new(file: &str, line: usize, rule_id: &str, message: &str) -> Result<Self, NdjsonError> {
        if line == 0 {
            return Err(NdjsonError::ZeroLine {
                file: file.to_owned(),
                rule_id: rule_id.to_owned(),
            });
        }
        if Path::new(file).is_absolute() {
            return Err(NdjsonError::AbsolutePath { file: file.to_owned() });
        }
        Ok(Self {
            file: file.to_owned(),
            line,
            rule_id: rule_id.to_owned(),
            message: message.to_owned(),
        })
    }

    /// Serialize to a single ndjson line (no trailing newline).
    pub fn to_line(&self) -> Result<String, NdjsonError> {
        serde_json::to_string(self).map_err(NdjsonError::Serialize)
    }
}

/// Render findings as ndjson text, one newline-terminated line each.
pub fn render(findings: &[Finding]) -> Result<String, NdjsonError> {
    let mut out = String::new();
    for finding in findings {
        out.push_str(&finding.to_line()?);
        out.push('\n');
    }
    Ok(out)
}

/// Write findings to `path`, creating parent directories. Truncates.
pub fn write_file(path: &Path, findings: &[Finding]) -> Result<(), NdjsonError> {
    let body = render(findings)?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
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
pub fn extract_flag(args: &[String]) -> Result<(Option<PathBuf>, Vec<String>), NdjsonError> {
    let mut path: Option<PathBuf> = None;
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
            rest.push(arg.clone());
        }
    }
    Ok((path, rest))
}

/// 1-based line number of the first line in `text` satisfying `pred`.
pub fn find_line(text: &str, pred: impl Fn(&str) -> bool) -> Option<usize> {
    text.lines().position(pred).map(|idx| idx + 1)
}
