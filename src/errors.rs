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
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::path::PathBuf;

/// A config-parse failure, a checked-arithmetic overflow, or a propagated
/// I/O / terminal failure in rudzio's runner / config / bench / rendering
/// logic.
///
/// The arithmetic variants are unreachable in practice — the operands are
/// argv cursor positions, iteration counters, token counts, and display
/// widths, none of which can approach `usize::MAX` in a real run. They
/// exist so arithmetic is expressed as `checked_*` + `?` (surfacing
/// overflow as a typed error) rather than masked by `saturating_*` /
/// `wrapping_*` or an `unwrap_or` fallback, per the workspace's
/// no-masking policy.
#[derive(Debug)]
#[non_exhaustive]
pub enum TypedError {
    /// An argv cursor increment (`index + 1`) overflowed `usize`.
    ArgumentIndex,
    /// `--color` held a value that was not `auto`, `always`, or `never`.
    InvalidColor,
    /// A `--<phase>-timeout` value was not a non-negative integer number of
    /// seconds.
    InvalidDuration,
    /// `--ensure-time=<warn_ms>,<critical_ms>` could not be parsed.
    InvalidEnsureTime,
    /// `RUST_TEST_TIME_INTEGRATION` held a value that was not a
    /// `<warn_ms>,<critical_ms>` pair.
    InvalidEnsureTimeEnv,
    /// `--format` held a value that was not `pretty` or `terse`.
    InvalidFormat,
    /// `--output` held a value that was not `live` or `plain`.
    InvalidOutput,
    /// `--threads-parallel-hardlimit=<value>` held a value that was not
    /// `<N>`, `threads`, or `none`.
    InvalidParallelHardlimit,
    /// A `--test-threads` / `--concurrency-limit` value was zero or not a
    /// positive integer.
    InvalidPositiveUsize,
    /// `--shuffle-seed=<N>` held a value that was not a `u64`.
    InvalidShuffleSeed,
    /// A resolved worker-thread count was zero.
    InvalidThreadCount,
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    /// An I/O operation in the output / terminal layer failed.
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    Io(io::Error),
    /// A benchmark iteration / panic counter increment overflowed `usize`.
    IterationCount,
    /// The `--logfile` path could not be opened for writing.
    LogfileOpen {
        /// The path that failed to open.
        // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        path: PathBuf,
        /// The underlying I/O error.
        // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        source: io::Error,
    },
    /// A value-taking flag was the last argument and had no value.
    MissingFlagValue,
    /// Stdout is not a terminal (or reported a zero-sized terminal), so the
    /// terminal size required by the live renderer is unavailable.
    ///
    /// TEMPORARY: a later version will replace this error with
    /// cargo-test-style plain line-by-line output (no animation) when
    /// stdout is not a terminal.
    NoTerminal,
    /// A `usize` subtraction used to derive a slice offset or a filtered
    /// token count underflowed.
    Offset,
    /// A `usize` addition used to size a status-line `String` capacity
    /// hint overflowed.
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
    StatusLineCapacityOverflow,
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Display for TypedError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ArgumentIndex => write!(f, "argument index overflow"),
            Self::InvalidColor => {
                write!(
                    f,
                    "invalid `--color` value (must be `auto`, `always`, or `never`)"
                )
            }
            Self::InvalidDuration => write!(
                f,
                "invalid timeout value (expected a non-negative integer number of seconds)"
            ),
            Self::InvalidEnsureTime => {
                write!(
                    f,
                    "invalid `--ensure-time` value (expected `<warn_ms>,<critical_ms>`)"
                )
            }
            Self::InvalidEnsureTimeEnv => {
                write!(
                    f,
                    "invalid `RUST_TEST_TIME_INTEGRATION` value (expected `<warn_ms>,<critical_ms>`)"
                )
            }
            Self::InvalidFormat => {
                write!(f, "invalid `--format` value (must be `pretty` or `terse`)")
            }
            Self::InvalidOutput => {
                write!(f, "invalid `--output` value (must be `live` or `plain`)")
            }
            Self::InvalidParallelHardlimit => write!(
                f,
                "invalid `--threads-parallel-hardlimit` value (expected `<N>`, `threads`, or `none`)"
            ),
            Self::InvalidPositiveUsize => write!(
                f,
                "invalid value for a thread/concurrency count flag (expected a positive integer)"
            ),
            Self::InvalidShuffleSeed => {
                write!(f, "invalid `--shuffle-seed` value (expected a u64)")
            }
            Self::InvalidThreadCount => write!(f, "thread count must be positive"),
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::LogfileOpen { path, source } => {
                write!(
                    f,
                    "--logfile {} could not be opened: {source}",
                    path.display()
                )
            }
            Self::IterationCount => write!(f, "benchmark iteration counter overflow"),
            Self::MissingFlagValue => write!(f, "flag requires a value but none was given"),
            Self::NoTerminal => write!(f, "stdout is not a terminal; terminal size unavailable"),
            Self::Offset => write!(f, "usize offset underflow"),
            Self::StatusLineCapacityOverflow => write!(f, "status line capacity overflow"),
        }
    }
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
}

impl StdError for TypedError {
    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::LogfileOpen {
                source,
                path: _path,
            } => Some(source),
            Self::ArgumentIndex
            | Self::InvalidColor
            | Self::InvalidDuration
            | Self::InvalidEnsureTime
            | Self::InvalidEnsureTimeEnv
            | Self::InvalidFormat
            | Self::InvalidOutput
            | Self::InvalidParallelHardlimit
            | Self::InvalidPositiveUsize
            | Self::InvalidShuffleSeed
            | Self::InvalidThreadCount
            | Self::IterationCount
            | Self::MissingFlagValue
            | Self::NoTerminal
            | Self::Offset
            | Self::StatusLineCapacityOverflow => None,
        }
    }
}
