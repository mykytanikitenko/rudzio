//! Dedicated pipe reader threads.
//!
//! One thread per captured pipe. Each runs a blocking `read()` loop,
//! packaging each chunk as a [`PipeChunk`] and forwarding it to the
//! drawer via a [`crossbeam_channel::Sender`]. On shutdown, the
//! [`crate::output::CaptureGuard`] drops the write-end references
//! (FDs 1 and 2 are restored to the saved originals by
//! [`crate::output::pipe::SavedFds::restore`]); with no more writers the kernel
//! returns 0 from `read`, which is the thread's exit signal.
//!
//! Reads are intentionally into a fresh heap buffer per iteration so
//! the `PipeChunk` can be sent by move without copying. The reader
//! never does any other work — it exists purely to drain the pipe as
//! fast as the kernel produces data, so the pipe buffer rarely fills
//! and test `write`s rarely block.

// TODO(lint/no-std-fs): forbidden `use std::fs::File;`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs::File;`; use `compio::fs` instead
// TODO(lint/no-std-io): forbidden `use std::io::{self, Read as _};`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::fs::File;
// TODO(lint/no-std-io): forbidden `use std::io::{self, Read as _};`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io::{self, Read as _};
use std::os::fd::OwnedFd;
use std::thread::{self, JoinHandle};

use crossbeam_channel::Sender;

use super::events::{PipeChunk, StdStream};

/// Per-iteration heap buffer size for the blocking `read()` loop —
/// sized to amortise syscall overhead against memory waste.
const READ_BUF_SIZE: usize = 16 * 1024;

/// Spawn a reader thread for one pipe. The thread takes ownership of
/// `fd` and exits when `read` returns 0 (writer end closed) or the
/// drawer hangs up the receiver.
///
/// # Errors
///
/// Returns an error when the OS refuses to spawn the named reader
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
/// thread (e.g. resource exhaustion).
#[inline]
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
pub fn spawn(fd: OwnedFd, stream: StdStream, tx: Sender<PipeChunk>) -> io::Result<JoinHandle<()>> {
    let name = match stream {
        // TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        StdStream::Stdout => "rudzio-output-reader-stdout",
        StdStream::Stderr => "rudzio-output-reader-stderr",
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![0_u8; READ_BUF_SIZE]`; use a memory-mapped, reused-buffer, or borrowed alternative
    };
    // TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    thread::Builder::new().name(name.to_owned()).spawn(move || {
        let mut file = File::from(fd);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![0_u8; READ_BUF_SIZE]`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let mut buf = vec![0_u8; READ_BUF_SIZE];
        loop {
            // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = PipeChunk {
                        stream,
                        // TODO(lint/no-std-io): forbidden `io::ErrorKind`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
                        // TODO(lint/no-implicit-alloc): implicit heap allocation via `buf.get(..n).unwrap_or(&buf).to_vec`; use a memory-mapped, reused-buffer, or borrowed alternative
                        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
                        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                        bytes: buf.get(..n).unwrap_or(&buf).to_vec(),
                    };
                    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
                    if tx.send(chunk).is_err() {
                        // Drawer hung up; no point reading any more.
                        break;
                    }
                }
                // TODO(lint/no-std-io): forbidden `io::ErrorKind`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
                Err(_) => break,
            }
        }
    })
}
