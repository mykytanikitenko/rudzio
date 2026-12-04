//! Capture/render initialisation entry points.

#[cfg(unix)]
// TODO(lint/no-std-fs): forbidden `use std::fs::File;`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs::File;`; use `compio::fs` instead
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::fs::File;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
#[cfg(unix)]
use std::sync::Arc;

#[cfg(unix)]
use crossbeam_channel::{bounded, unbounded};

use crate::config::{Config, OutputMode};
use crate::output::capture_guard::CaptureGuard;
#[cfg(unix)]
use crate::output::color;
#[cfg(unix)]
use crate::output::events::{LifecycleEvent, PipeChunk, StdStream};
#[cfg(unix)]
use crate::output::lifecycle::LIFECYCLE_SENDER;
use crate::output::panic_hook;
#[cfg(unix)]
use crate::output::pipe;
#[cfg(unix)]
use crate::output::reader;
#[cfg(unix)]
use crate::output::render;

/// Initialise capture + render subsystems.
///
/// Returns a no-op guard when [`crate::config::OutputMode::Plain`] is
/// selected (the runner's reporter prints cargo-test-style lines
/// itself — the drawer is unnecessary overhead) or when the target
/// isn't Unix.
///
/// # Errors
///
/// Returns an error when the FD-swapping `pipe()` setup fails, when
/// spawning a reader/drawer thread fails, or when any underlying
// TODO(lint/shared-error-types): error type `CaptureGuard` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
/// `dup2`/`pipe2` syscall returns an OS error.
#[inline]
// TODO(lint/shared-error-types): error type `CaptureGuard` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
pub fn init(config: &Config) -> io::Result<CaptureGuard> {
    if matches!(config.output_mode, OutputMode::Plain) {
        // Install the panic hook even in plain mode — without it, a
        // panic on a background thread spawned by user setup wouldn't
        // bump the unattributed-panic counter and the runner's
        // end-of-run safety net would silently miss it. Plain mode
        // doesn't capture stdio, so pass `None` for the FD restore.
        panic_hook::install(None);
        return Ok(CaptureGuard::plain());
    }
    #[cfg(unix)]
    {
        init_unix(config)
    }
    #[cfg(not(unix))]
    {
        let _unused = config;
        Ok(CaptureGuard::plain())
    }
}
// TODO(lint/shared-error-types): error type `CaptureGuard` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted

// TODO(lint/no-std-io): forbidden `use std::io::IsTerminal as _;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
/// Unix-only init path: swap FDs 1/2 onto pipes and spawn the
/// drawer/readers wired to the captured streams.
#[cfg(unix)]
// TODO(lint/shared-error-types): error type `CaptureGuard` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
fn init_unix(config: &Config) -> io::Result<CaptureGuard> {
    // TODO(lint/no-std-io): forbidden `use std::io::IsTerminal as _;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    use std::io::IsTerminal as _;

    // Snapshot TTY status of the original stdout BEFORE capture swaps
    // FDs — afterwards `is_terminal()` on FD 1 reports the pipe, not
    // the terminal.
    let stdout_is_tty = io::stdout().is_terminal();
    let color = color::Policy::resolve(config.color, stdout_is_tty, &config.env);

    let capture = pipe::init()?;
    let (lifecycle_tx, lifecycle_rx) = unbounded::<LifecycleEvent>();
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let (pipe_tx, pipe_rx) = unbounded::<PipeChunk>();
    let (shutdown_tx, shutdown_rx) = bounded::<()>(1);

    // Publish lifecycle sender BEFORE spawning reader/drawer threads
    // so TestStarted events from FirstPoll are never dropped.
    let _unused = LIFECYCLE_SENDER.set(lifecycle_tx);

    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let reader_stdout = reader::spawn(capture.stdout_read, StdStream::Stdout, pipe_tx.clone())?;
    let reader_stderr = reader::spawn(capture.stderr_read, StdStream::Stderr, pipe_tx)?;

    // Wrap the drawer terminal OwnedFd in a std::fs::File. File's Drop
    // closes the FD when the drawer thread exits — independent of the
    // SavedFds restore path.
    let terminal = File::from(capture.drawer_terminal);

    let drawer = render::Drawer::new(
        lifecycle_rx,
        pipe_rx,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Arc::new(capture.saved)`; use a memory-mapped, reused-buffer, or borrowed alternative
        shutdown_rx,
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        terminal,
        config.output_mode,
        config.format,
        color,
    );
    let drawer_handle = render::spawn_drawer(drawer)?;

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Arc::new(capture.saved)`; use a memory-mapped, reused-buffer, or borrowed alternative
    let saved = Arc::new(capture.saved);
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    panic_hook::install(Some(Arc::clone(&saved)));

    Ok(CaptureGuard::new(
        saved,
        reader_stdout,
        reader_stderr,
        drawer_handle,
        shutdown_tx,
    ))
}
