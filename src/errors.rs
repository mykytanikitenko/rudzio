//! Typed errors for rudzio's config parsing and checked-arithmetic sites.
//!
//! The crate's I/O and output layers surface failures through
//! [`anyhow::Result`]; this module is the one place where *logic-layer*
//! failures (a malformed `--ensure-time` value, a resolved thread count of
//! zero, an overflowing counter) are reported with a concrete type so
//! callers can branch on them and tests can assert on them rather than
//! matching on a string.
//!
//! Hand-rolled `Display`/`Error` impls rather than a `thiserror` derive:
//! the workspace forbids `unused_qualifications`, and the derive's
//! expansion emits an `#[allow(unused_qualifications)]` that trips the
//! `forbid`. Matches the `migrate::errors::TypedError` convention.

use std::error::Error as StdError;
use std::fmt;

/// A config-parse failure or a `checked_*` arithmetic overflow in rudzio's
/// runner / config / bench / rendering logic.
///
/// The arithmetic variants are unreachable in practice — the operands are
/// argv cursor positions, iteration counters, token counts, and display
/// widths, none of which can approach `usize::MAX` in a real run. They
/// exist so arithmetic is expressed as `checked_*` + `?` (surfacing
/// overflow as a typed error) rather than masked by `saturating_*` /
/// `wrapping_*` or an `unwrap_or` fallback, per the workspace's
/// no-masking policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TypedError {
    /// An argv cursor increment (`index + 1`) overflowed `usize`.
    ArgumentIndex,
    /// `--ensure-time=<warn_ms>,<critical_ms>` could not be parsed.
    InvalidEnsureTime,
    /// A resolved worker-thread count was zero.
    InvalidThreadCount,
    /// A benchmark iteration / panic counter increment overflowed `usize`.
    IterationCount,
    /// A `usize` subtraction used to derive a slice offset or a filtered
    /// token count underflowed.
    Offset,
    /// A `usize` addition used to size a status-line `String` capacity
    /// hint overflowed.
    StatusLineCapacityOverflow,
}

impl fmt::Display for TypedError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ArgumentIndex => write!(f, "argument index overflow"),
            Self::InvalidEnsureTime => {
                write!(
                    f,
                    "invalid `--ensure-time` value (expected `<warn_ms>,<critical_ms>`)"
                )
            }
            Self::InvalidThreadCount => write!(f, "thread count must be positive"),
            Self::IterationCount => write!(f, "benchmark iteration counter overflow"),
            Self::Offset => write!(f, "usize offset underflow"),
            Self::StatusLineCapacityOverflow => write!(f, "status line capacity overflow"),
        }
    }
}

impl StdError for TypedError {}
