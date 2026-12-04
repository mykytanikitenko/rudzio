//! Unix-only FD management for process-wide stdio capture.
//!
//! At runner startup, [`init`] replaces FDs 1 and 2 with the write ends
//! of anonymous pipes and hands back the read ends plus the saved
//! originals wrapped in a [`Capture`] bundle. The read ends are handed
//! to [`crate::output::reader`]; the saved originals are held by the
//! [`crate::output::CaptureGuard`] and restored on drop via
//! [`SavedFds::restore`].
//!
//! The whole module is Unix-only — the live-output feature falls back
//! to plain mode with no capture on Windows (see
//! [`crate::output::init::init`]). `libc` FFI requires a module-level
//! `#![expect(unsafe_code, …)]`; the pattern mirrors the runtime-local
//! allow in `src/runtime/embassy.rs`.

// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
#![expect(
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    unsafe_code,
    reason = "live-output pipe replumbing requires libc::pipe2/dup2/fcntl/splice \
              for atomic stdout/stderr capture; module-level expect documents \
              the FFI boundary in one place rather than annotating every call site"
)]
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted

// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd, RawFd};
use std::sync::atomic::{AtomicI32, Ordering};

/// Target kernel pipe buffer size. Linux honours this up to
/// `/proc/sys/fs/pipe-max-size` (typically 1 MiB without privileges);
/// on other Unix platforms [`set_pipe_size`] is a no-op and the
/// platform default applies.
const PIPE_SIZE: libc::c_int = 1 << 20;

/// The concrete capture state returned by [`init`]. Owned by
/// [`crate::output::CaptureGuard`], which restores the originals on
/// drop via [`SavedFds::restore`].
#[derive(Debug)]
#[non_exhaustive]
pub struct Capture {
    /// A third dup of the original stdout (taken before the swap),
    /// handed to the drawer so it can write the live region and
    /// history to the real terminal. Owned separately from
    /// [`SavedFds`] so the drawer's File can close independently
    /// when the drawer exits without racing the restore path.
    pub drawer_terminal: OwnedFd,
    /// Saved originals, ready for [`SavedFds::restore`]. Wrapped so
    /// the panic hook can share the same state via `Arc<SavedFds>`
    /// and whichever path restores first takes ownership.
    pub saved: SavedFds,
    /// Read end of the pipe whose write end is now FD 2.
    pub stderr_read: OwnedFd,
    /// Read end of the pipe whose write end is now FD 1.
    pub stdout_read: OwnedFd,
}

impl Capture {
    /// Construct a `Capture` from its components.
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    #[inline]
    #[must_use]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub const fn new(
        drawer_terminal: OwnedFd,
        saved: SavedFds,
        stderr_read: OwnedFd,
        stdout_read: OwnedFd,
    ) -> Self {
        Self {
            drawer_terminal,
            saved,
            stderr_read,
            stdout_read,
        }
    }
}

/// Shared storage for the pre-capture FDs.
///
/// Holding one of these inside an `Arc` lets the
/// [`crate::output::CaptureGuard`] and the custom panic hook both
/// try to restore; the internal atomic swap makes subsequent calls
/// no-op.
#[derive(Debug)]
pub struct SavedFds {
    /// Saved-original FD 2 (stderr); set to `-1` once restored.
    stderr: AtomicI32,
    /// Saved-original FD 1 (stdout); set to `-1` once restored.
    stdout: AtomicI32,
}

impl SavedFds {
    /// Store the saved FDs. Both must be valid, dup'd copies of
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    /// FDs 1 and 2 from before the capture swap.
    #[must_use]
    #[inline]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub const fn new(stdout: RawFd, stderr: RawFd) -> Self {
        Self {
            stdout: AtomicI32::new(stdout),
            stderr: AtomicI32::new(stderr),
        }
    }

    /// Restore FDs 1 and 2 from the saved originals and close the
    /// saved copies. Idempotent — concurrent calls (the normal drop
    /// path racing with the panic hook) each atomically swap the
    /// stored FD to `-1`; only the winner runs the real `dup2` +
    /// `close` pair. The loser sees `-1` and returns immediately.
    #[inline]
    pub fn restore(&self) {
        let stdout = self.stdout.swap(-1_i32, Ordering::AcqRel);
        let stderr = self.stderr.swap(-1_i32, Ordering::AcqRel);
        if stdout != -1_i32 {
            // SAFETY: stdout was obtained from libc::dup at construction time
            // and won the AcqRel swap above, so we hold the only live
            // reference to it. dup2 with STDOUT_FILENO is a defined syscall.
            let _stdout_dup_ret: libc::c_int = unsafe { libc::dup2(stdout, libc::STDOUT_FILENO) };
            // SAFETY: same exclusive ownership as the dup2 above; close on a
            // valid FD is defined.
            let _stdout_close_ret: libc::c_int = unsafe { libc::close(stdout) };
        }
        if stderr != -1_i32 {
            // SAFETY: stderr was obtained from libc::dup at construction time
            // and won the AcqRel swap above, so we hold the only live
            // reference to it. dup2 with STDERR_FILENO is a defined syscall.
            let _stderr_dup_ret: libc::c_int = unsafe { libc::dup2(stderr, libc::STDERR_FILENO) };
            // SAFETY: same exclusive ownership as the dup2 above; close on a
            // valid FD is defined.
            let _stderr_close_ret: libc::c_int = unsafe { libc::close(stderr) };
        }
    }
}

/// Save FDs 1 and 2 and install anonymous pipes in their place.
///
/// Hands back the read ends plus the saved originals. Best-effort
/// enlargement of the pipe buffers to `PIPE_SIZE` — ignored silently
/// if the platform or system policy refuses.
///
/// # Errors
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
///
/// Returns an error when any of the underlying `dup` / `pipe` /
/// `dup2` syscalls fails (e.g. FD-table exhaustion).
#[inline]
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
pub fn init() -> io::Result<Capture> {
    let saved_stdout = dup(libc::STDOUT_FILENO)?;
    let saved_stderr = match dup(libc::STDERR_FILENO) {
        Ok(fd) => fd,
        Err(err) => {
            close(saved_stdout);
            return Err(err);
        }
    };
    // Third dup: the drawer needs an FD to write the live region to
    // the real terminal, independent from SavedFds so neither can
    // close the other's FD.
    let drawer_terminal_fd = match dup(libc::STDOUT_FILENO) {
        Ok(fd) => fd,
        Err(err) => {
            close(saved_stdout);
            close(saved_stderr);
            return Err(err);
        }
    };
    // SAFETY: drawer_terminal_fd was just returned by libc::dup and
    // has no other owner.
    let drawer_terminal = unsafe { OwnedFd::from_raw_fd(drawer_terminal_fd) };

    let (stdout_read, stdout_write) = match pipe() {
        Ok(pair) => pair,
        Err(err) => {
            close(saved_stdout);
            close(saved_stderr);
            return Err(err);
        }
    };
    let (stderr_read, stderr_write) = match pipe() {
        Ok(pair) => pair,
        Err(err) => {
            close(saved_stdout);
            close(saved_stderr);
            drop(stdout_read);
            drop(stdout_write);
            // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
            return Err(err);
            // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        }
    };

    // Expand pipe buffer if supported (Linux); harmless no-op elsewhere.
    // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    let _stdout_pipe_resize: io::Result<()> = set_pipe_size(stdout_write.as_raw_fd(), PIPE_SIZE);
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    let _stderr_pipe_resize: io::Result<()> = set_pipe_size(stderr_write.as_raw_fd(), PIPE_SIZE);

    // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
    // Install the write ends over FDs 1 and 2. `dup2` closes whatever
    // was at the target FD before duplicating — that's what we want.
    // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
    if let Err(err) = dup2(stdout_write.as_raw_fd(), libc::STDOUT_FILENO) {
        close(saved_stdout);
        close(saved_stderr);
        return Err(err);
    }
    // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
    if let Err(err) = dup2(stderr_write.as_raw_fd(), libc::STDERR_FILENO) {
        // Try to roll back FD 1 before reporting.
        let _unused = dup2(saved_stdout, libc::STDOUT_FILENO);
        close(saved_stdout);
        close(saved_stderr);
        return Err(err);
    }

    // The original write-end FDs are redundant now that FDs 1 and 2
    // reference the same pipe write end. Dropping the OwnedFds closes
    // them.
    drop(stdout_write);
    drop(stderr_write);

    Ok(Capture {
        // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        stdout_read,
        stderr_read,
        drawer_terminal,
        saved: SavedFds::new(saved_stdout, saved_stderr),
    })
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
}

/// Duplicate `fd` via `libc::dup`, returning an owned raw FD or the
/// last OS error.
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
fn dup(fd: RawFd) -> io::Result<RawFd> {
    // SAFETY: libc::dup of a valid FD (1 or 2) returns a new FD or
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // -1 on error. The returned FD is owned by the caller.
    let new_fd = unsafe { libc::dup(fd) };
    if new_fd == -1 {
        // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        Err(io::Error::last_os_error())
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    } else {
        Ok(new_fd)
    }
}

/// Duplicate `src` onto `dst` via `libc::dup2`, surfacing OS errors.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
fn dup2(src: RawFd, dst: RawFd) -> io::Result<()> {
    // SAFETY: libc::dup2 with valid src+dst FDs is defined; the kernel
    // atomically closes dst (if open) and duplicates src into it.
    let ret = unsafe { libc::dup2(src, dst) };
    if ret == -1_i32 {
        // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
}

/// Close `fd` via `libc::close`, ignoring any error since drop paths
/// have nowhere to report it.
fn close(fd: RawFd) {
    // SAFETY: closing a valid FD is defined; errors are ignored
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // because Drop paths have nowhere to report them.
    unsafe {
        let _unused = libc::close(fd);
    }
}
// TODO(lint/index-panics): Indexing `fds[0]` panics on out-of-bounds access. Use `.get()` and handle the `Option`, or check bounds before indexing.

/// Create an anonymous pipe and return its read and write ends as
/// owned FDs.
// TODO(lint/index-panics): Indexing `fds[1]` panics on out-of-bounds access. Use `.get()` and handle the `Option`, or check bounds before indexing.
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0_i32; 2];
    // SAFETY: libc::pipe writes two FDs into the provided 2-element
    // array, or returns -1 on error.
    let ret = unsafe { libc::pipe(fds.as_mut_ptr()) };
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    if ret == -1_i32 {
        // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both FDs were just produced by libc::pipe and have no
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // other owners; wrapping them in OwnedFd takes ownership so Drop
    // closes them.
    // TODO(lint/index-panics): Indexing `fds[0]` panics on out-of-bounds access. Use `.get()` and handle the `Option`, or check bounds before indexing.
    let read = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    // SAFETY: same as above — fds[1] was just produced by libc::pipe
    // with no other owners.
    // TODO(lint/index-panics): Indexing `fds[1]` panics on out-of-bounds access. Use `.get()` and handle the `Option`, or check bounds before indexing.
    // TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    let write = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    Ok((read, write))
}

// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
/// Linux-only: enlarge the pipe buffer for `fd` via `F_SETPIPE_SZ`.
#[cfg(target_os = "linux")]
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
fn set_pipe_size(fd: RawFd, size: libc::c_int) -> io::Result<()> {
    // SAFETY: F_SETPIPE_SZ is a Linux fcntl command accepting an int.
    // Returns -1 on error which we convert to io::Error.
    let ret = unsafe { libc::fcntl(fd, libc::F_SETPIPE_SZ, size) };
    if ret == -1_i32 {
        // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
#[expect(
    clippy::unnecessary_wraps,
    reason = "Mirrors the Linux signature so the call site is platform-agnostic."
)]
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
const fn set_pipe_size(_fd: RawFd, _size: libc::c_int) -> io::Result<()> {
    // F_SETPIPE_SZ is Linux-specific. Other Unixes inherit their
    // platform pipe buffer (macOS: 16 KiB by default; bumpable only
    // via kernel tunables). Documented as best-effort.
    Ok(())
}
