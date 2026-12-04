//! Resolve a `[[bin]]` target's executable path at test call sites.
//!
//! The primary entry point is the [`crate::bin!`] macro; this module
//! also holds the runtime backing that the macro falls back to when
//! cargo hasn't populated `CARGO_BIN_EXE_<name>`.
//!
//! # Why this exists
//!
//! Cargo only sets `CARGO_BIN_EXE_<name>` automatically for integration
//! tests (`tests/*.rs`) of the crate that declares the `[[bin]]`. Two
//! common rudzio layouts fall outside that case:
//!
//! - **Shared runner / aggregator** — a separate crate pulls in tests
//!   from a bin-owning crate to run them under a single
//!   `#[rudzio::main]`.
//! - **`cargo test --lib`** — `#[cfg(test)] #[rudzio::main]` lives in
//!   `src/lib.rs` and is run via `cargo test --lib`. That test binary
//!   is a `--lib` test target, not an integration test, so cargo does
//!   not populate `CARGO_BIN_EXE_<name>` for it.
//!
//! The [`crate::bin!`] macro papers over all three layouts:
//!
//! 1. `option_env!(concat!("CARGO_BIN_EXE_", <name>))` at compile time
//!    — hits for `tests/*.rs` integration tests, where cargo populates
//!    the env var automatically.
//! 2. Runtime walk from `std::env::current_exe()` up past `deps/` to
//!    `target/<profile>/<bin>` — hits for shared-runner and
//!    `cargo test --lib` layouts with the bin already built by
//!    `cargo build --bins`.
//! 3. If neither resolves, panic with a message that tells the user
//!    exactly which fix applies (`cargo build --bins` before the tests).

use std::env;
use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

/// Resolve a `[[bin]]` target's executable path at a test call site,
/// returning a [`PathBuf`](std::path::PathBuf).
///
/// Drop-in replacement for `PathBuf::from(env!("CARGO_BIN_EXE_<name>"))`
/// that also works in the two layouts cargo doesn't populate
/// `CARGO_BIN_EXE_*` for on its own:
///
/// - **Shared runner** — an aggregator crate hosting tests that spawn
///   another crate's bins; pre-build with `cargo build --bins`.
/// - **`cargo test --lib`** — `#[cfg(test)] #[rudzio::main]` in
///   `src/lib.rs`. Pre-build with `cargo build --bins`.
///
/// Resolution chain:
///
/// 1. `option_env!(concat!("CARGO_BIN_EXE_", <name>))` at compile time.
/// 2. Runtime walk from `std::env::current_exe()` to
///    `target/<profile>/<name>` if step 1 missed.
/// 3. Panic with an actionable message (which fix to apply) if both
///    miss.
///
/// ```rust,ignore
/// let mut child = std::process::Command::new(rudzio::bin!("my-server"))
///     .arg("--port=0")
///     .spawn()?;
/// ```
///
/// The argument must be a string literal (the bin's Cargo target name).
#[macro_export]
macro_rules! bin {
    ($name:literal) => {{
        match ::core::option_env!(::core::concat!("CARGO_BIN_EXE_", $name)) {
            ::core::option::Option::Some(path) => ::std::path::PathBuf::from(path),
            ::core::option::Option::None => match $crate::bin::__resolve_at_runtime($name) {
                ::core::result::Result::Ok(path) => path,
                ::core::result::Result::Err(err) => ::core::panic!("{err}"),
            },
        }
    }};
}

/// Error reported by the runtime fallback behind the [`crate::bin!`]
/// macro. Exposed so the macro can render its `Display` form in a
/// `panic!` — users do not construct this directly.
#[derive(Debug)]
#[doc(hidden)]
pub struct NotFound {
    message: String,
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Display for NotFound {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for NotFound {}

/// Runtime backing for the [`crate::bin!`] macro. Only called when
/// `option_env!("CARGO_BIN_EXE_<name>")` was `None` at compile time.
///
/// Cargo places a test binary at `<target>/<profile>/deps/<name>-<hash>`,
/// so two `.parent()` hops land in `<target>/<profile>/`, where any
/// `cargo build --bins` output also lives. This covers the
/// `cargo test --lib` case where no build script has set
/// `CARGO_BIN_EXE_<name>` but the bin has been built manually.
///
/// # Errors
///
/// Returns [`NotFound`] if `current_exe()` fails, the expected
/// ancestor directories are missing, or the bin file isn't on disk.
#[doc(hidden)]
#[inline]
pub fn __resolve_at_runtime(bin_name: &str) -> Result<PathBuf, NotFound> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rudzio::bin!(\"{bin_name}\"): failed to read \
    let current = env::current_exe().map_err(|err| NotFound {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rudzio::bin!(\"{bin_name}\"): failed to read \
        message: format!(
            "rudzio::bin!(\"{bin_name}\"): failed to read \
             `std::env::current_exe()`: {err}. Cargo's test runner normally \
             makes this reliable, so something unusual is going on with the \
             process environment."
        ),
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rudzio::bin!(\"{bin_name}\"): the current exe `{}` has no \
    })?;
    let deps_dir = current.parent().ok_or_else(|| NotFound {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rudzio::bin!(\"{bin_name}\"): the current exe `{}` has no \
        message: format!(
            "rudzio::bin!(\"{bin_name}\"): the current exe `{}` has no \
             parent directory, so the runtime fallback can't locate a \
             `target/<profile>/` to search.",
            current.display() // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rudzio::bin!(\"{bin_name}\"): the deps directory `{}` has no \
        ),
    })?;
    let profile_dir = deps_dir.parent().ok_or_else(|| NotFound {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rudzio::bin!(\"{bin_name}\"): the deps directory `{}` has no \
        message: format!(
            "rudzio::bin!(\"{bin_name}\"): the deps directory `{}` has no \
             parent, so the runtime fallback can't walk up to a \
             `target/<profile>/` to search.",
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{bin_name}.exe")`; use a memory-mapped, reused-buffer, or borrowed alternative
            deps_dir.display()
        ),
    })?;
    let file_name: OsString = if cfg!(windows) {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{bin_name}.exe")`; use a memory-mapped, reused-buffer, or borrowed alternative
        OsString::from(format!("{bin_name}.exe"))
    } else {
        OsString::from(bin_name)
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rudzio::bin!(\"{bin_name}\"): no binary at `{}`. \
    let candidate = profile_dir.join(&file_name);
    if candidate.exists() {
        return Ok(candidate);
    }
    Err(NotFound {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rudzio::bin!(\"{bin_name}\"): no binary at `{}`. \
        message: format!(
            "rudzio::bin!(\"{bin_name}\"): no binary at `{}`. \
             `CARGO_BIN_EXE_{bin_name}` wasn't set at compile time and the \
             bin isn't built in the expected target subdirectory. Run \
             `cargo build --bins` before the tests so the bin is produced \
             in the `target/<profile>/` directory the runtime fallback \
             searches.",
            candidate.display()
        ),
    })
}
