//! Hand-rolled argv parser. Kept small on purpose: no clap dependency
//! for a binary whose surface is five flags.

use std::env;
use std::error::Error as StdError;
use std::fmt;
use std::path::PathBuf;

/// Help text printed for `--help` / `-h`.
pub const USAGE: &str = "\
rudzio-migrate \u{2014} best-effort converter of Rust tests into rudzio tests.

USAGE:
    rudzio-migrate [OPTIONS]

OPTIONS:
    --path <DIR>            Repo root (default: current working directory;
                            must be inside a git repo).
    --runtime <NAME>        Default runtime for generated suites. One of:
                            tokio-mt (default), tokio-ct, compio,
                            futures-mt, futures-ct. Explicit per-test
                            flavors in #[tokio::test(...)] override this.
    --dry-run               Parse and report planned changes; do not
                            write any files, do not create backups.
    --no-shared-runner      Skip the Cargo.toml + tests/main.rs
                            scaffolding prompt.
    --no-preserve-originals Do not emit a pre-migration block comment
                            above each converted fn.
    --only-package <NAME>   Restrict the run to a single workspace member
                            (matched against the `cargo metadata` package
                            name). Other packages are left alone.
    --tests-only            Skip src/**/*.rs during conversion \u{2014} only
                            tests/ files are migrated. Use when src/
                            is dense with macros (`ambassador`,
                            delegation) that syn parses but
                            prettyplease can't round-trip.
    --help, -h              Print this message.

NOTE: The tool refuses to run on a dirty git tree and requires the user
to type an acknowledgement phrase. Both gates are load-bearing safety
features \u{2014} there is no bypass flag.
";

/// Parsed command-line arguments.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Cli {
    /// Bool flags governing what gets generated. Split from
    /// [`RunFlags`] so neither substruct trips
    /// `struct_excessive_bools`.
    pub generation: GenerationFlags,
    /// When `Some`, restrict migration to the named workspace member
    /// (matched against `cargo_metadata`'s `Package::name`). Useful
    /// for incremental rollouts across large workspaces.
    pub only_package: Option<String>,
    /// Repo root the run targets.
    pub path: PathBuf,
    /// Bool flags governing run behaviour (mode + scope).
    pub run: RunFlags,
    /// Default runtime baked into generated suites when no
    /// per-attribute flavor is explicit.
    pub runtime: RuntimeChoice,
}

/// Bool flags that govern what the generator emits.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct GenerationFlags {
    /// Don't emit a pre-migration block comment above each converted
    /// fn.
    pub no_preserve_originals: bool,
    /// Skip the Cargo.toml + `tests/main.rs` scaffolding prompt.
    pub no_shared_runner: bool,
}

impl GenerationFlags {
    /// All-false generation flags. Replaces the prior
    /// `Default::default()` per P-1 (no `Default` impls in
    /// workspace-internal types).
    #[inline]
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            no_preserve_originals: false,
            no_shared_runner: false,
        }
    }
}

/// Reasons argv parsing may fail.
#[derive(Debug)]
#[non_exhaustive]
pub enum ParseError {
    /// `--help` or `-h` was passed.
    HelpRequested,
    /// A flag that takes a value was passed without one.
    MissingValue(String),
    /// An argument that doesn't match any known flag was passed.
    UnknownFlag(String),
    /// `--runtime <NAME>` got a name we don't recognise.
    UnknownRuntime(String),
}

/// Bool flags that govern the run's mode and input scope.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct RunFlags {
    /// Parse and report planned changes; don't write files or create
    /// backups.
    pub dry_run: bool,
    /// Skip `src/**/*.rs` during the conversion pass — only files
    /// under `tests/` are migrated. Useful for crates whose `src/`
    /// is dense with macro invocations (e.g. `ambassador`,
    /// delegation crates, procedural wrappers) that syn parses but
    /// prettyplease can't round-trip. The lib keeps its existing
    /// `#[cfg(test)] mod tests { ... }` harness unchanged.
    pub tests_only: bool,
}

impl RunFlags {
    /// All-false run flags. Replaces the prior `Default::default()`
    /// per P-1 (no `Default` impls in workspace-internal types).
    #[inline]
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            dry_run: false,
            tests_only: false,
        }
    }
}

/// Choice of runtime baked into the generated suite blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum RuntimeChoice {
    /// `compio`.
    Compio,
    /// `futures` current-thread.
    FuturesCt,
    /// `futures` multi-thread.
    FuturesMt,
    /// Tokio current-thread (`flavor = "current_thread"`).
    TokioCt,
    /// Tokio multi-thread (the default).
    TokioMt,
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
impl fmt::Display for ParseError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HelpRequested => write!(f, "help"),
            Self::MissingValue(flag) => write!(f, "missing value for {flag}"),
            Self::UnknownFlag(flag) => write!(f, "unknown flag: {flag}"),
            Self::UnknownRuntime(name) => write!(
                f,
                "unknown runtime `{name}` — pick one of: tokio-mt, tokio-ct, compio, futures-mt, futures-ct",
            ),
        }
    }
}

impl StdError for ParseError {}

impl RuntimeChoice {
    /// Cargo feature gate this runtime corresponds to.
    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    #[must_use]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    pub const fn cargo_feature(self) -> &'static str {
        match self {
            Self::Compio => "runtime-compio",
            Self::FuturesCt | Self::FuturesMt => "runtime-futures",
            Self::TokioCt => "runtime-tokio-current-thread",
            Self::TokioMt => "runtime-tokio-multi-thread",
        }
    }

    /// Fully-qualified path to the runtime's `new` constructor, ready
    /// to drop into a generated `runtime = ...` field.
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    #[inline]
    #[must_use]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    pub const fn suite_path(self) -> &'static str {
        match self {
            Self::Compio => "::rudzio::runtime::compio::Compio::new",
            Self::FuturesCt => "::rudzio::runtime::futures::CurrentThread::new",
            Self::FuturesMt => "::rudzio::runtime::futures::Multithread::new",
            Self::TokioCt => "::rudzio::runtime::tokio::CurrentThread::new",
            Self::TokioMt => "::rudzio::runtime::tokio::Multithread::new",
        }
    }
}

/// Parse argv into a [`Cli`].
///
/// # Errors
///
/// Returns [`ParseError::HelpRequested`] for `--help`/`-h`,
/// [`ParseError::UnknownFlag`] for unrecognised arguments,
/// [`ParseError::MissingValue`] when a flag that needs a value got
// TODO(lint/shared-error-types): error type `ParseError` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
/// none, and [`ParseError::UnknownRuntime`] when `--runtime <NAME>`
/// gets an unknown name.
#[inline]
// TODO(lint/shared-error-types): error type `ParseError` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
pub fn parse<I>(args: I) -> Result<Cli, ParseError>
where
    I: IntoIterator<Item = String>,
{
    let mut path: Option<PathBuf> = None;
    let mut runtime = RuntimeChoice::TokioMt;
    let mut run = RunFlags::empty();
    let mut generation = GenerationFlags::empty();
    let mut only_package: Option<String> = None;

    let mut iter = args.into_iter();
    let _program = iter.next();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--help" | "-h" => return Err(ParseError::HelpRequested),
            "--dry-run" => run.dry_run = true,
            "--no-shared-runner" => generation.no_shared_runner = true,
            "--no-preserve-originals" => generation.no_preserve_originals = true,
            // TODO(lint/no-to-string): owned-string conversion via `"--path".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            "--tests-only" => run.tests_only = true,
            "--path" => {
                let value = iter
                    .next()
                    // TODO(lint/no-to-string): owned-string conversion via `"--path".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    .ok_or_else(|| ParseError::MissingValue("--path".to_owned()))?;
                path = Some(PathBuf::from(value));
            }
            "--runtime" => {
                let value = iter
                    .next()
                    // TODO(lint/no-to-string): owned-string conversion via `"--only-package".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    // TODO(lint/no-to-string): owned-string conversion via `"--runtime".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    .ok_or_else(|| ParseError::MissingValue("--runtime".to_owned()))?;
                runtime = parse_runtime(&value)?;
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            }
            "--only-package" => {
                let value = iter
                    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                    .next()
                    // TODO(lint/no-to-string): owned-string conversion via `"--only-package".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                    .ok_or_else(|| ParseError::MissingValue("--only-package".to_owned()))?;
                only_package = Some(value);
                // TODO(lint/no-to-string): owned-string conversion via `other.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            }
            flag if flag.starts_with("--path=") => {
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                path = Some(PathBuf::from(flag.get("--path=".len()..).unwrap_or("")));
            }
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            flag if flag.starts_with("--runtime=") => {
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                runtime = parse_runtime(flag.get("--runtime=".len()..).unwrap_or(""))?;
            }
            flag if flag.starts_with("--only-package=") => {
                // TODO(lint/no-to-string): owned-string conversion via `flag.get("--only-package=".len()..).unwrap_or("").to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                only_package = Some(flag.get("--only-package=".len()..).unwrap_or("").to_owned());
            }
            // TODO(lint/no-to-string): owned-string conversion via `other.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/shared-error-types): error type `ParseError` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
            other => return Err(ParseError::UnknownFlag(other.to_owned())),
        }
    }

    let resolved_path =
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        path.unwrap_or_else(|| env::current_dir().unwrap_or_else(|_err| PathBuf::from(".")));
    // TODO(lint/no-to-string): owned-string conversion via `other.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

    Ok(Cli {
        generation,
        only_package,
        path: resolved_path,
        run,
        runtime,
    })
}

/// Map a `--runtime` value to a [`RuntimeChoice`].
// TODO(lint/shared-error-types): error type `ParseError` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn parse_runtime(name: &str) -> Result<RuntimeChoice, ParseError> {
    match name {
        "tokio-mt" => Ok(RuntimeChoice::TokioMt),
        "tokio-ct" => Ok(RuntimeChoice::TokioCt),
        "compio" => Ok(RuntimeChoice::Compio),
        "futures-mt" => Ok(RuntimeChoice::FuturesMt),
        "futures-ct" => Ok(RuntimeChoice::FuturesCt),
        // TODO(lint/no-to-string): owned-string conversion via `other.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        other => Err(ParseError::UnknownRuntime(other.to_owned())),
    }
}
