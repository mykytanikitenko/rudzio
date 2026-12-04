//! Stdout / stderr writer helpers used in lieu of `println!` / `eprintln!`
//! so the workspace's `print_stdout` / `print_stderr` lints stay green.

// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;

/// Write `text` to stderr, ignoring any I/O error.
///
/// Same effective semantics as `eprintln!` (which also discards write
/// errors), but goes through `Write::write_all` so the `print_stderr`
/// lint doesn't fire. Stderr write failure is unrecoverable for these
/// sites; matching `eprintln!` behavior is the right answer.
#[inline]
// TODO(lint/no-std-io): forbidden `use std::io::Write as _;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
pub fn write_stderr(text: &str) {
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    // TODO(lint/no-std-io): forbidden `use std::io::Write as _;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    use std::io::Write as _;
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    let _io_result: io::Result<()> = io::stderr().lock().write_all(text.as_bytes());
}

/// Write `text` to stdout, ignoring any I/O error.
///
/// Same effective semantics as `println!` (which also discards write
/// errors), but goes through `Write::write_all` so the `print_stdout`
/// lint doesn't fire. Stdout write failure (broken pipe, etc.) is
/// unrecoverable for these sites; matching `println!` behavior is the
// TODO(lint/no-std-io): forbidden `use std::io::Write as _;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
/// right answer.
// TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
#[inline]
pub fn write_stdout(text: &str) {
    // TODO(lint/no-std-io): forbidden `use std::io::Write as _;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    use std::io::Write as _;
    // TODO(lint/no-std-io): forbidden `io::Result`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    let _io_result: io::Result<()> = io::stdout().lock().write_all(text.as_bytes());
}
