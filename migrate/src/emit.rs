//! Read → parse → mutate → emit pipeline for a single Rust source
//! file.

// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
use std::fs;
use std::panic;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use syn::spanned::Spanned as _;

use crate::backup;
use crate::cli::RuntimeChoice;
use crate::errors::TypedError;
use crate::report::Report;
use crate::rewrite::{self, Outcome};
use crate::test_context::{self, Resolver as TestContextResolver};

/// Prefix of the magic doc-comment sentinel the rewriter emits for each
/// preserved-original block. The full sentinel is
/// `///PREFIX<index>SUFFIX`.
const SENTINEL_INNER_PREFIX: &str = "__RUDZIO_MIGRATE_ORIGINAL_PLACEHOLDER_";

/// Suffix of the magic doc-comment sentinel that identifies a
/// pre-migration placeholder line.
const SENTINEL_INNER_SUFFIX: &str = "__";

/// Bundle of inputs the [`process_file`] pipeline needs alongside the
/// path it's processing.
#[derive(Debug)]
#[non_exhaustive]
pub struct Options<'res> {
    /// Default runtime baked into generated suite blocks.
    pub default_runtime: RuntimeChoice,
    /// When `true`, parse and report but don't write anything to disk.
    pub dry_run: bool,
    /// When `true`, emit a pre-migration block comment above each
    /// converted fn.
    pub preserve_originals: bool,
    /// Resolver for `#[test_context(T)]` migrations.
    pub test_contexts: &'res TestContextResolver,
}

/// An `Item::Impl` that prettyplease can't render (because it carries an
/// `ImplItem::Verbatim`) replaced in-tree by a single-line placeholder
/// const.
///
/// `original_source` holds the exact bytes from the input file; after
/// prettyplease succeeds on the rest of the tree, the placeholder line
/// gets spliced back out and the original source gets stitched in — so
/// the impl survives the round-trip with formatting intact.
#[non_exhaustive]
struct SalvagedImpl {
    /// Index embedded in the placeholder's ident, used to find the
    /// placeholder line in prettyplease's output.
    index: usize,
    /// Exact byte-range text of the original impl from the input
    /// source, including its outer attributes.
    original_source: String,
}

/// Top-level entry: read `path`, run the rewriter, splice in any
/// preserved originals + ctx-bridge code, and write the result back to
/// disk (unless `opts.dry_run`).
///
/// # Errors
///
/// Returns the underlying I/O error if the file can't be read, written,
/// or backed up.
#[inline]
pub fn process_file(
    path: &Path,
    opts: &Options<'_>,
    report: &mut Report,
) -> Result<Option<Outcome>> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let source: Arc<str> =
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        Arc::from(fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?);
    let mut tree: syn::File = match syn::parse_file(&source) {
        Ok(parsed) => parsed,
        Err(err) => {
            report.warn(
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("syn parse failed: {err}; skipping file")`; use a memory-mapped, reused-buffer, or borrowed alternative
                path.to_path_buf(),
                Some(err.span().start().line),
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("syn parse failed: {err}; skipping file")`; use a memory-mapped, reused-buffer, or borrowed alternative
                format!("syn parse failed: {err}; skipping file"),
            );
            return Ok(None);
        } // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    };

    let rewrite = rewrite::apply(
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Arc::clone(&source),
        &mut tree,
        opts.default_runtime,
        opts.preserve_originals,
        opts.test_contexts,
        path,
        report,
    )?;

    // Even if the file itself had no test-fn rewrites, it may still be
    // the impl_file for one or more test-context plans and need bridge
    // impls appended.
    let bridge_suffix = render_bridge_for_file(path, opts.test_contexts);

    if !rewrite.changed && bridge_suffix.is_empty() {
        return Ok(None);
    }

    let mut output = if rewrite.changed {
        // Pre-pass: prettyplease panics on both `ImplItem::Verbatim`
        // AND `Item::Verbatim` (bodyless `fn X(&self);` items from
        // delegation macros like `#[ambassador::delegate_to_remote_methods]`).
        // Replace each offending `Item::Impl` with a single-line
        // placeholder constant whose name encodes the index, capturing
        // the impl's original source text separately. After
        // `prettyplease::unparse` succeeds, the placeholder line gets
        // spliced out and the original impl text is stitched in. The
        // rest of the file (the tests the user actually cares about)
        // unparses normally.
        // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
        let salvaged = salvage_verbatim_impls(&mut tree, &source)?;
        // Last-resort safety net: if prettyplease still panics on some
        // shape we didn't normalise, skip the whole rewrite with a
        // warning rather than aborting the run.
        // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
        let Ok(mut rendered) =
            panic::catch_unwind(panic::AssertUnwindSafe(|| prettyplease::unparse(&tree)))
        else {
            report.warn(
                path.to_path_buf(),
                None,
                "prettyplease::unparse panicked on this file (likely an ImplItem::Verbatim \u{2014} bodyless `fn X(&self);` from a macro such as `ambassador::delegate_to_remote_methods`); skipping the rewrite, original file left untouched",
            );
            return Ok(None);
        };
        // TODO(lint/no-to-string): owned-string conversion via `source.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        if !salvaged.is_empty() {
            rendered = splice_salvaged_verbatim_impls(&rendered, &salvaged)?;
        }
        rendered
    } else {
        // TODO(lint/no-to-string): owned-string conversion via `source.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        source.to_string()
    };
    if opts.preserve_originals && rewrite.changed {
        output = splice_preserved_originals(&output, &rewrite.original_snippets)?;
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("backing up {}", path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    }
    if !bridge_suffix.is_empty() {
        output = splice_bridge_before_first_suite_or_main(&output, &bridge_suffix)?;
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing {}", path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative

    if !opts.dry_run {
        let bak = backup::copy_before_write(path)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("backing up {}", path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("backing up {}", path.display()))?;
        if matches!(bak, backup::Outcome::Created(_)) {
            report.backed_up(bak.path().to_path_buf());
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing {}", path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        fs::write(path, &output).with_context(|| format!("writing {}", path.display()))?;
        report.touched(path.to_path_buf());
        // TODO(lint/shared-error-types): error type `usize` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
    }

    Ok(Some(rewrite))
}

/// Walk backward from `const_pos` skipping blank lines and `#[...]`
/// attribute lines until we hit something else; return the
/// earliest-attribute byte offset (start of the line the first
/// encountered attribute lives on).
// TODO(lint/shared-error-types): error type `usize` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
fn backward_scan_to_attrs(text: &str, const_pos: usize) -> Result<usize> {
    // `const_pos` points at `c` of the placeholder const; the newline
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    // immediately before it (at const_pos-1) terminates the attribute
    // line we want to grab. Start earliest at the beginning of the
    // const line itself, then walk further back over each preceding
    // `#[...]` line.
    let mut earliest = const_pos;
    loop {
        // Exclude the newline right before `earliest`, otherwise
        // `rfind('\n')` returns the same newline forever.
        // saturating_sub floors at 0 (the start-of-file sentinel); this
        // is intentional, not a masked failure.
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        let search_end = earliest.saturating_sub(1);
        // Real error path: `search_end` is derived from byte offsets into
        // `text`; an out-of-range slice means the offsets were corrupted.
        let prefix = text
            .get(..search_end)
            .context("backward_scan_to_attrs: search_end past end of text")?;
        let Some(prev_newline) = prefix.rfind('\n') else {
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // Reached start of file — nothing left to consume.
            if search_end == 0 {
                break;
            }
            let line = prefix.trim_start();
            if line.starts_with("#[") {
                earliest = 0;
            }
            break;
        };
        // +1 to step past the newline; bounded by search_end below.
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        let line_start = prev_newline.saturating_add(1);
        let line = text
            .get(line_start..search_end)
            .context("backward_scan_to_attrs: line_start..search_end out of range")?;
        let trimmed = line.trim_start();
        if trimmed.starts_with("#[") {
            earliest = line_start;
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        } else {
            break;
        }
    }
    Ok(earliest)
}

/// Compute the byte range of an item from the source by walking its
/// span. Uses `proc_macro2`'s `span-locations` feature; the range
/// covers the outermost attribute through the closing brace.
fn capture_item_source(item: &syn::Item, source: &str) -> Result<Option<String>> {
    let start = if let syn::Item::Impl(impl_block) = item {
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        impl_block
            .attrs
            .iter()
            .map(|attr| attr.span().byte_range().start)
            .min()
            .unwrap_or_else(|| impl_block.impl_token.span.byte_range().start)
    // TODO(lint/no-to-string): owned-string conversion via `captured.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    } else {
        item.span().byte_range().start
    };
    let end = item.span().byte_range().end;
    // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
    if start >= end {
        // Degenerate / empty span — nothing to capture (normal outcome).
        return Ok(None);
    }
    // Real error path: a span whose end exceeds the source length means
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    // the byte offsets are corrupted, not merely "absent".
    let captured = source
        .get(start..end)
        .context("capture_item_source: item span exceeds source length")?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `line .chars()
    // TODO(lint/no-to-string): owned-string conversion via `captured.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    Ok(Some(captured.to_owned()))
}

/// Leading-spaces character count for `text`.
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn indent_at(text: &str, pos: usize) -> Result<String> {
    // Real error path: `pos` is a byte offset into `text`; out-of-range
    // means a corrupted offset.
    let prefix = text.get(..pos).context("indent_at: pos past end of text")?;
    // +1 steps past the newline; map_or(0, ...) handles "no newline".
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let line_start = prefix.rfind('\n').map_or(0, |idx| idx.saturating_add(1));
    let line = text
        .get(line_start..pos)
        .context("indent_at: line_start..pos out of range")?;
    // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `line .chars()
    Ok(line
        .chars()
        // TODO(lint/no-to-string): owned-string conversion via `snippet.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .take_while(|ch| *ch == ' ' || *ch == '\t')
        .collect())
}

// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
/// Count of leading ASCII space bytes in `text`.
// NOTE(rs-cleanup): kept `-> usize` (not Result) — used inside
// iterator-chain closures (`.map(|line| leading_space_count(line))`),
// where a Result would force `.collect::<Result<_>>()?` gymnastics for
// no real failure mode. Linter-visible per the M-2 visibility policy.
fn leading_space_count(text: &str) -> usize {
    text.bytes().take_while(|byte| *byte == b' ').count()
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(snippet.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
}

/// Strip the common leading whitespace shared across non-empty lines so
/// the original's relative indentation is preserved while we place it
/// under the target indent.
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn normalize_snippet_indent(snippet: &str) -> Result<String> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `snippet.lines().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let lines: Vec<&str> = snippet.lines().collect();
    if lines.len() <= 1 {
        // TODO(lint/no-to-string): owned-string conversion via `snippet.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return Ok(snippet.to_owned());
    }
    // The first line starts at the attribute byte, so it has no leading
    // indent; ignore it when computing common indent.
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let min_indent: usize = lines
        .iter()
        .skip(1)
        .filter(|line| !line.trim().is_empty())
        .map(|line| leading_space_count(line))
        .min()
        .unwrap_or_default();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(snippet.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = String::with_capacity(snippet.len());
    for (idx, line) in lines.iter().enumerate() {
        if idx == 0 {
            out.push_str(line);
        } else if line.trim().is_empty() {
            // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
            // Blank line: leave it as a bare newline so we preserve
            // separation without trying to dedent into nothing.
        } else {
            let skip = leading_space_count(line).min(min_indent);
            // Real error path: `skip` ≤ count of leading ASCII spaces, so
            // it always lands on a char boundary; an out-of-range slice
            // would mean the index math is broken.
            let dedented = line
                .get(skip..)
                .context("normalize_snippet_indent: dedent offset out of range")?;
            out.push_str(dedented);
        }
        // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
        out.push('\n');
    }
    Ok(out)
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
}

/// Match a pretty-printed line against the placeholder sentinel form
// TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
/// emitted by the rewriter; return `(indent, idx)` if it matches.
///
/// `Ok(None)` means "this line is not a sentinel" — a normal
// TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
/// control-flow outcome, not an error. The arithmetic that computes the
/// leading-whitespace length is `checked_sub` + `?`, so the theoretical
/// (in-practice unreachable) underflow surfaces as
// TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
/// [`TypedError::ByteOffset`] rather than being masked.
// TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
fn parse_sentinel_line(line: &str) -> Result<Option<(&str, usize)>, TypedError> {
    let trimmed = line.trim_end_matches(['\n', '\r']);
    let leading_len = trimmed
        .len()
        .checked_sub(trimmed.trim_start().len())
        .ok_or(TypedError::ByteOffset)?;
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    let (indent, body) = trimmed
        .split_at_checked(leading_len)
        .ok_or(TypedError::ByteOffset)?;
    // Accept both `/// <sentinel>` and `///<sentinel>` forms; the
    // former is what prettyplease emits when the doc string starts with
    // a leading space, the latter without.
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(after_triple_raw) = body.strip_prefix("///") else {
        return Ok(None);
    };
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let after_triple = after_triple_raw
        .strip_prefix(' ')
        .map_or(after_triple_raw, |value| value);
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(after_prefix) = after_triple.strip_prefix(SENTINEL_INNER_PREFIX) else {
        return Ok(None);
    };
    // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(digits) = after_prefix.strip_suffix(SENTINEL_INNER_SUFFIX) else {
        return Ok(None);
    };
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Ok(idx) = digits.parse::<usize>() else {
        return Ok(None);
    };
    // TODO(lint/no-to-string): owned-string conversion via `original.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    Ok(Some((indent, idx)))
}

/// Append a `/* pre-migration (rudzio-migrate): … */` block comment
/// covering `snippet`, preserving the leading `indent` on every line.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn push_block_comment(out: &mut String, indent: &str, snippet: &str) -> Result<()> {
    out.push_str(indent);
    out.push_str("/* pre-migration (rudzio-migrate):\n");
    let normalized = normalize_snippet_indent(snippet)?;
    for original_line in normalized.lines() {
        if !original_line.is_empty() {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(capacity)`; use a memory-mapped, reused-buffer, or borrowed alternative
            out.push_str(indent);
            out.push_str(original_line);
        }
        out.push('\n');
    }
    out.push_str(indent);
    out.push_str("*/\n");
    Ok(())
}

/// Re-indent `original` so each line carries `indent` as a prefix. When
/// `indent` is empty, returns the original verbatim (typical case).
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn reindent_block(original: &str, indent: &str) -> Result<String> {
    // The impl's source already carries its own leading indent relative
    // to its position in the input file; the placeholder's `indent`
    // from the post-prettyplease output is typically "". When `indent`
    // is empty, just return the original as-is so we don't mangle
    // interior whitespace. Otherwise prepend `indent` on each line —
    // rare case, mostly defensive.
    if indent.is_empty() {
        // TODO(lint/no-to-string): owned-string conversion via `original.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return Ok(original.to_owned());
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    }
    // Real error path: capacity overflow on a pathologically long indent
    // surfaces as an error instead of a silently-saturated allocation.
    let extra = indent
        .len()
        .checked_mul(8)
        .context("reindent_block: indent capacity overflow")?;
    let capacity = original
        .len()
        .checked_add(extra)
        .context("reindent_block: capacity overflow")?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(capacity)`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = String::with_capacity(capacity);
    for (idx, line) in original.lines().enumerate() {
        if idx > 0 {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            out.push('\n');
        }
        out.push_str(indent);
        out.push_str(line);
    }
    if original.ends_with('\n') {
        out.push('\n');
        // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    }
    Ok(out)
}

/// Append every `test_context` bridge impl that targets `path` into a
/// single string. Empty when no plan owns this file.
//
// NOTE(rs-cleanup): kept `-> String` (not Result). Pure iteration +
// string concatenation over already-resolved plans — there is no
// fallible operation here, so a Result return would be an empty wrapper
// that `clippy::unnecessary_wraps` correctly rejects. Adding a fake
// error path would violate the no-fake-solutions rule. The fn carries
// no non-result-fns hazard, so it is not even flagged.
fn render_bridge_for_file(path: &Path, resolver: &TestContextResolver) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let mut out = String::new();
    // TODO(lint/no-to-string): owned-string conversion via `quote::ToTokens::to_token_stream(item).to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    for plan in resolver.plans.values() {
        if plan.impl_file == path {
            out.push_str(&test_context::render_bridge_impls(plan));
        }
    }
    out
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("__RUDZIO_MIGRATE_VERBATIM_IMPL_PLACEHOLDER_{index}")`; use a memory-mapped, reused-buffer, or borrowed alternative
}

/// Walk `file.items` and nested module bodies. For every `Item::Impl`
/// that contains any `ImplItem::Verbatim`, capture the impl's original
/// source text via span byte-range and replace the item with a
/// placeholder const that prettyplease can render. Returns one
/// `SalvagedImpl` per replacement.
fn salvage_verbatim_impls(file: &mut syn::File, source: &str) -> Result<Vec<SalvagedImpl>> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = Vec::new();
    salvage_verbatim_impls_in_items(&mut file.items, source, &mut out)?;
    Ok(out)
}

/// Recursive helper for [`salvage_verbatim_impls`] that handles a
/// single items list (top-level or nested module body).
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn salvage_verbatim_impls_in_items(
    items: &mut [syn::Item],
    source: &str,
    out: &mut Vec<SalvagedImpl>,
) -> Result<()> {
    for item in items.iter_mut() {
        let impl_has_verbatim = if let syn::Item::Impl(impl_block) = item {
            impl_block
                .items
                .iter()
                // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
                .any(|impl_item| matches!(impl_item, syn::ImplItem::Verbatim(_)))
        } else {
            false
        };
        if impl_has_verbatim {
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            let original_source = capture_item_source(item, source)?
                // TODO(lint/no-to-string): owned-string conversion via `quote::ToTokens::to_token_stream(item).to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                .unwrap_or_else(|| quote::ToTokens::to_token_stream(item).to_string());
            let index = out.len();
            out.push(SalvagedImpl {
                index,
                original_source,
            });
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("__RUDZIO_MIGRATE_VERBATIM_IMPL_PLACEHOLDER_{index}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            let ident_str = format!("__RUDZIO_MIGRATE_VERBATIM_IMPL_PLACEHOLDER_{index}");
            let ident = syn::Ident::new(&ident_str, proc_macro2::Span::call_site());
            let placeholder: syn::Item = syn::parse_quote! {
                #[allow(dead_code, non_camel_case_types)]
                const #ident: () = ();
            // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
            };
            // TODO(lint/no-to-string): owned-string conversion via `output.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            *item = placeholder;
            continue;
        }
        if let syn::Item::Mod(module) = item
            && let Some((_, inner)) = &mut module.content
        {
            salvage_verbatim_impls_in_items(inner, source, out)?;
        }
    }
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(output.len().saturating_add(bridge.len()).saturating_add(1))`; use a memory-mapped, reused-buffer, or borrowed alternative
    Ok(())
}

/// Place the generated bridge / suite types right before the first
/// `#[::rudzio::suite(`, `#[rudzio::suite(`, `#[::rudzio::main]`, or
/// `#[rudzio::main]` line in the file — whichever comes first.
///
/// Falls back to appending at the end if none of those are present
/// (unlikely for a file we touched, but a safe default). Putting the
/// types BEFORE the suite block + fn main keeps the generated diff
/// readable: the user reads the new declarations first, then sees them
/// referenced.
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn splice_bridge_before_first_suite_or_main(output: &str, bridge: &str) -> Result<String> {
    const ANCHORS: &[&str] = &[
        "#[::rudzio::suite(",
        "#[rudzio::suite(",
        "#[::rudzio::main]",
        "#[rudzio::main]",
    ];
    let mut earliest_anchor: Option<usize> = None;
    let mut offset: usize = 0;
    // TODO(lint/no-to-string): owned-string conversion via `output.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    for line in output.lines() {
        let here = offset;
        let trimmed = line.trim_start();
        if ANCHORS.iter().any(|anchor| trimmed.starts_with(anchor)) {
            earliest_anchor = Some(here);
            break;
        }
        offset = offset
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(capacity)`; use a memory-mapped, reused-buffer, or borrowed alternative
            .checked_add(line.len())
            .and_then(|next| next.checked_add(1))
            .context("splice_bridge_before_first_suite_or_main: byte offset overflow")?;
    }
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(idx) = earliest_anchor else {
        // TODO(lint/no-to-string): owned-string conversion via `output.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let mut out = output.to_owned();
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(bridge);
        return Ok(out);
    };
    // saturating capacity hint is intentional (over-reserve is harmless).
    let mut out =
        // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(output.len().saturating_add(bridge.len()).saturating_add(1))`; use a memory-mapped, reused-buffer, or borrowed alternative
        String::with_capacity(output.len().saturating_add(bridge.len()).saturating_add(1));
    // TODO(lint/no-to-string): owned-string conversion via `output.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // Real error path: `idx` is an anchor byte offset from the line scan;
    // an out-of-range split means the offset bookkeeping is corrupted.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "const __RUDZIO_MIGRATE_VERBATIM_IMPL_PLACEHOLDER_{}: () = ();",
    let prefix = output
        .get(..idx)
        .context("splice_bridge: anchor offset past end of output")?;
    let suffix = output
        .get(idx..)
        .context("splice_bridge: anchor offset past end of output")?;
    out.push_str(prefix);
    out.push_str(bridge);
    if !bridge.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(suffix);
    Ok(out)
}

/// Replace every sentinel doc-comment line with a `/* pre-migration */`
/// block carrying the user's original test fn body.
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn splice_preserved_originals(output: &str, originals: &[String]) -> Result<String> {
    if originals.is_empty() {
        // TODO(lint/no-to-string): owned-string conversion via `output.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return Ok(output.to_owned());
    }
    let total_originals: usize = originals.iter().map(String::len).sum();
    let capacity = output
        .len()
        .checked_add(total_originals)
        .and_then(|value| value.checked_add(256))
        .context("splice_preserved_originals: capacity overflow")?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(capacity)`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = String::with_capacity(capacity);
    for line in output.split_inclusive('\n') {
        if let Some((indent, idx)) = parse_sentinel_line(line)?
            && let Some(snippet) = originals.get(idx)
        {
            push_block_comment(&mut out, indent, snippet)?;
            continue;
        }
        out.push_str(line);
    }
    Ok(out)
}

/// After `prettyplease::unparse` renders the tree, each salvaged impl
/// is visible as a line like `const
/// __RUDZIO_MIGRATE_VERBATIM_IMPL_PLACEHOLDER_N: () = ();` (with its
/// `#[allow(...)]` on the line above). This finds the placeholder
/// block and swaps it back for the original impl source text captured
/// earlier.
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn splice_salvaged_verbatim_impls(output: &str, salvaged: &[SalvagedImpl]) -> Result<String> {
    // TODO(lint/no-to-string): owned-string conversion via `output.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let mut result = output.to_owned();
    for entry in salvaged {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "const __RUDZIO_MIGRATE_VERBATIM_IMPL_PLACEHOLDER_{}: () = ();",
        let const_line = format!(
            "const __RUDZIO_MIGRATE_VERBATIM_IMPL_PLACEHOLDER_{}: () = ();",
            entry.index
        );
        let Some(const_pos) = result.find(&const_line) else {
            continue;
        };
        // Walk backward to grab the leading `#[allow(...)]` attr line
        // that prettyplease emits with the placeholder.
        let block_start = backward_scan_to_attrs(&result, const_pos)?;
        let block_end = const_pos
            .checked_add(const_line.len())
            .context("splice_salvaged_verbatim_impls: const end offset overflow")?;
        // Indentation of the first replaced byte — carry into each
        // line of the spliced-in original so nesting stays intact.
        let indent = indent_at(&result, block_start)?;
        let indented = reindent_block(&entry.original_source, &indent)?;
        result.replace_range(block_start..block_end, &indented);
    }
    Ok(result)
}
