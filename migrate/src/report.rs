//! Summary report: what got migrated, what got warned, what got
//! skipped.
//!
//! Printed at the end of a run to stdout. Progress lines during the run
//! go through [`progress`].

// TODO(lint/no-std-io): forbidden `use std::io::{self, Write};`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-std-io): forbidden `use std::io::{self, Write};`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;

/// Aggregate counters and warning list collected during a run.
#[derive(Debug)]
#[non_exhaustive]
pub struct Report {
    /// Cargo manifests modified (for example to add `linkme` deps).
    pub backups_created: Vec<PathBuf>,
    /// Per-Cargo.toml edits issued.
    pub cargo_toml_edits: Vec<PathBuf>,
    /// Source files where the rewriter actually wrote a change.
    pub files_touched: Vec<PathBuf>,
    /// Number of test functions translated.
    pub tests_converted: usize,
    /// Manual-follow-up warnings the user needs to act on.
    pub warnings: Vec<Warning>,
}

/// One warning entry shown in the final summary.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Warning {
    /// File the warning applies to.
    pub file: PathBuf,
    /// Line number, when known. `None` for location-less warnings
    /// (e.g. Cargo.toml edit failures that don't point at a row).
    pub line: Option<usize>,
    /// Human-readable warning text.
    pub message: String,
    /// Pre-rewrite file bytes, captured at warning time so the summary
    /// renders what the user actually wrote — not the post-rewrite
    /// output whose line numbers no longer line up.
    pub source: Option<Arc<str>>,
    /// Pre-rewrite byte span (offset, length) of the attribute / fn
    /// that produced this warning. Together with `source` this lets
    /// the summary underline the exact snippet. `None` means the
    /// warning is location-less.
    pub span: Option<(usize, usize)>,
}

impl Report {
    /// Bump the converted-test counter by `count`. Saturating so that
    /// the report can't overflow if a run tries hard enough.
    #[inline]
    pub const fn add_converted(&mut self, count: usize) {
        if let Some(value) = self.tests_converted.checked_add(count) {
            self.tests_converted = value;
        } else {
            self.tests_converted = usize::MAX;
        }
    }

    /// Record that `path` was backed up (i.e. a sibling
    /// `.backup_before_migration_to_rudzio` was created for it).
    #[inline]
    pub fn backed_up(&mut self, path: PathBuf) {
        self.backups_created.push(path);
    }

    /// Record that `path` (a `Cargo.toml`) had edits applied.
    #[inline]
    pub fn cargo_edit(&mut self, path: PathBuf) {
        self.cargo_toml_edits.push(path);
    }

    /// Construct an empty report. Named `empty` (not `new`) to
    /// dodge clippy's `new_without_default` lint without resorting
    /// to an `#[expect]` escape hatch — P-1 forbids `Default`
    /// impls workspace-wide; the rename communicates that intent
    /// at the API surface.
    #[inline]
    #[must_use]
    pub const fn empty() -> Self {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        Self {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            backups_created: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            cargo_toml_edits: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            files_touched: Vec::new(),
            tests_converted: 0,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            warnings: Vec::new(),
        }
    }

    /// Render the final summary into `out`.
    ///
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    /// # Errors
    ///
    /// Returns the underlying [`io::Error`] if any of the writes or the
    /// final flush fails.
    #[inline]
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    pub fn print_summary<W>(&self, mut out: W) -> io::Result<()>
    where
        W: Write,
    {
        writeln!(out)?;
        writeln!(out, "== rudzio-migrate summary ==")?;
        writeln!(out, "Files touched:       {}", self.files_touched.len())?;
        writeln!(out, "Tests converted:     {}", self.tests_converted)?;
        writeln!(
            out,
            "Cargo.toml edits:    {} files",
            self.cargo_toml_edits.len()
        )?;
        writeln!(
            out,
            "Backups created:     {}  (*.backup_before_migration_to_rudzio)",
            self.backups_created.len()
        )?;
        writeln!(out, "Warnings:            {}", self.warnings.len())?;
        if !self.warnings.is_empty() {
            writeln!(out)?;
            writeln!(out, "Warnings (need manual follow-up):")?;
            for warning in &self.warnings {
                render_warning(&mut out, warning)?;
            }
        }
        writeln!(out)?;
        writeln!(out, "Next steps:")?;
        writeln!(
            out,
            "  1. git diff   \u{2014} review every change. This tool is not magic."
        )?;
        writeln!(
            out,
            "  2. cargo check --tests   \u{2014} if anything does not compile, the diff"
        )?;
        writeln!(
            out,
            "     is your friend; the conversion is mechanical and localized."
        )?;
        writeln!(out, "  3. Address the warnings (file:line list above).")?;
        writeln!(out, "  4. Once satisfied, delete the backups:")?;
        writeln!(
            out,
            "       find . -name '*.backup_before_migration_to_rudzio' -delete"
        )?;
        writeln!(
            out,
            "     Or add the glob to .gitignore and keep them around during review."
        )?;
        out.flush()?;
        Ok(())
    }

    /// Record that `path` was touched by the rewriter.
    #[inline]
    pub fn touched(&mut self, path: PathBuf) {
        self.files_touched.push(path);
    }

    /// Push a location-bearing warning without a source snippet.
    #[inline]
    pub fn warn<S>(&mut self, file: PathBuf, line: Option<usize>, message: S)
    where
        S: Into<String>,
    {
        self.warnings.push(Warning {
            file,
            line,
            message: message.into(),
            source: None,
            span: None,
        });
    }

    /// Push a warning with a source snippet so the summary can
    /// underline the offending span.
    #[inline]
    pub fn warn_with_span<S>(
        &mut self,
        file: PathBuf,
        line: usize,
        byte_offset: usize,
        byte_len: usize,
        source: Arc<str>,
        message: S,
    ) where
        S: Into<String>,
    {
        self.warnings.push(Warning {
            file,
            line: Some(line),
            message: message.into(),
            source: Some(source),
            span: Some((byte_offset, byte_len)),
        });
    }
}
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted

/// Print `msg` as a one-line progress notice on `out`.
///
/// # Errors
///
/// Returns the underlying [`io::Error`] from the write or flush.
#[inline]
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
pub fn progress<W>(mut out: W, msg: &str) -> io::Result<()>
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
where
    W: Write,
{
    writeln!(out, "{msg}")?;
    out.flush()
}

/// Render a single warning entry: header line plus an optional
/// snippet-with-caret block when a source span was captured.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
fn render_warning<W>(mut out: W, warning: &Warning) -> io::Result<()>
where
    W: Write,
{
    // Header line: `path:line: message` (or `path: message` when location-less).
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    match warning.line {
        Some(line) => writeln!(
            out,
            "  {}:{}: {}",
            warning.file.display(),
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            line,
            warning.message,
        )?,
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        None => writeln!(out, "  {}: {}", warning.file.display(), warning.message)?,
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    }
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    // Without a captured span + source, we're done.
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    let (Some((offset, raw_len)), Some(source)) = (warning.span, &warning.source) else {
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        return Ok(());
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    };
    let span_len = raw_len.max(1);
    let scan_end = offset.min(source.len());
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let line_start = source
        .get(..scan_end)
        .and_then(|prefix| prefix.rfind('\n'))
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        .map_or(0, |idx| idx.saturating_add(1));
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let tail = source.get(line_start..).unwrap_or("");
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let line_end = tail
        .find('\n')
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        .map_or(source.len(), |idx| line_start.saturating_add(idx));
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let snippet = source.get(line_start..line_end).unwrap_or("");
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    let col = offset.saturating_sub(line_start);
    writeln!(out, "    | {snippet}")?;
    let pad = " ".repeat(col);
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    let caret_count = span_len.min(line_end.saturating_sub(offset).max(1));
    let underline = "^".repeat(caret_count);
    writeln!(out, "    | {pad}{underline}")?;
    Ok(())
}
