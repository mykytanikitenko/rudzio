//! Libtest-compatible `--logfile <PATH>` sink.
//!
//! When the runner is invoked with `--logfile <PATH>`, every test
//! finish emits one line to `<PATH>` in the libtest log format:
//!
//! ```text
//! ok    <qualified_name>
//! failed <qualified_name>
//! ignored <qualified_name>
//! ```
//!
//! Open semantics match libtest: the file is truncated on open so a
//! re-run does not append to a prior run's log. Open failures are
//! surfaced via [`crate::output::write_stderr`] and the writer
//! degrades to a no-op rather than aborting the run, since the user's
//! primary expectation (run the tests, see results on stdout) is
//! independent of whether the side-channel log was writable.

// TODO(lint/no-std-fs): forbidden `use std::fs::{File, OpenOptions};`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs::{File, OpenOptions};`; use `compio::fs` instead
// TODO(lint/no-std-io): forbidden `use std::io::{BufWriter, Write as _};`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::fs::{File, OpenOptions};
// TODO(lint/no-std-io): forbidden `use std::io::{BufWriter, Write as _};`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io::{BufWriter, Write as _};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use crate::errors::TypedError;

/// Append-only sink for libtest-format test result lines.
#[derive(Debug)]
pub struct Writer {
    /// `Some` when an output file was opened successfully; `None` when
    /// the user did not pass `--logfile` or the open failed.
    inner: Option<Mutex<BufWriter<File>>>,
}

impl Writer {
    /// Flush buffered output to the underlying file. Called at run end
    /// from the runner so a buffered tail is not lost when the process
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    /// exits.
    #[inline]
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    pub fn flush(&self) {
        let Some(mutex) = self.inner.as_ref() else {
            return;
        };
        let mut guard = match mutex.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let _ignored = guard.flush();
    }

    /// `true` when an output file was opened and lines will be written.
    #[inline]
    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.inner.is_some()
    }

    /// Open `requested` for write+truncate. When `requested` is `None`, returns
    /// a disabled writer whose [`Self::write_line`] is a no-op.
    ///
    /// On open failure (permission denied, parent missing, …) returns
    /// [`TypedError::LogfileOpen`].
    ///
    /// # Errors
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    ///
    /// [`TypedError::LogfileOpen`] when the file cannot be opened.
    // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
    #[inline]
    // TODO(lint/shared-error-types): error type `TypedError` is returned by 64 functions; give each function its own error type and wrap shared causes as variants
    pub fn open(requested: Option<&Path>) -> Result<Self, TypedError> {
        match requested {
            // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
            None => Ok(Self { inner: None }),
            Some(path) => {
                let file = OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .write(true)
                    .open(path)
                    .map_err(|source| TypedError::LogfileOpen {
                        path: path.to_path_buf(),
                        source,
                    })?;
                Ok(Self {
                    inner: Some(Mutex::new(BufWriter::new(file))),
                })
            }
        }
    }

    /// Append `<status> <qualified_name>\n` to the logfile. No-op when
    /// the writer is disabled.
    ///
    /// I/O errors are silently dropped so a transient write failure
    /// (disk full mid-run, etc.) cannot promote into a test-run
    /// failure. The side-channel guarantees are best-effort by design.
    #[inline]
    pub fn write_line(&self, status: &str, qualified_name: &str) {
        let Some(mutex) = self.inner.as_ref() else {
            return;
        };
        let _ignored = writeln!(
            *mutex.lock().unwrap_or_else(PoisonError::into_inner),
            "{status} {qualified_name}",
        );
    }
}
