//! Typed errors for the rewriter / emit / test-context pipeline.
//!
//! The crate's I/O and CLI layers surface failures through
//! [`anyhow::Result`]; this module is the one place where the *logic*
//! layer reports a failure with a concrete type so callers can branch on
//! it (and tests can assert on it) rather than matching on a string.
//!
//! Hand-rolled `Display`/`Error` impls rather than a `thiserror` derive:
//! the workspace forbids `unused_qualifications`, and the derive's
//! expansion emits an `#[allow(unused_qualifications)]` that trips the
//! `forbid`. Matches the existing `cli::ParseError` / `preflight::Failure`
//! convention.

use std::error::Error as StdError;
use std::fmt;

/// A `checked_*` arithmetic operation in the migration logic overflowed
/// `usize`.
///
/// Every variant is unreachable in practice: the operands are `Vec` /
/// `str` lengths and `proc_macro2` byte offsets, none of which can
/// approach `usize::MAX` inside a real source tree. The variants exist so
/// that arithmetic is expressed as `checked_*` + `?` (surfacing overflow
/// as a typed error) rather than masked by `saturating_*` / `wrapping_*`
/// or an `unwrap_or(0)` fallback, per the workspace's no-masking policy.
#[derive(Debug)]
#[non_exhaustive]
pub enum TypedError {
    /// A `usize` addition/subtraction used to compute a byte offset,
    /// slice index, or range length overflowed.
    ByteOffset,
    /// A `usize` addition used to size a `Vec` / `String` capacity hint
    /// overflowed.
    CapacityHint,
    /// The module-nesting depth counter overflowed.
    ModuleDepth,
    /// The `cfg_attr` rewrite counter overflowed.
    RewriteCount,
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Display for TypedError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ByteOffset => write!(f, "byte offset overflow"),
            Self::CapacityHint => write!(f, "capacity hint overflow"),
            Self::ModuleDepth => write!(f, "module depth overflow"),
            Self::RewriteCount => write!(f, "cfg_attr rewrite count overflow"),
        }
    }
}

impl StdError for TypedError {}
