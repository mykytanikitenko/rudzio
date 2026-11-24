pub mod bench;
pub mod bin;
pub mod bridge_meta;
pub mod common;
pub mod config;
pub mod context;
pub mod errors;
#[doc(hidden)]
pub mod member_meta;
pub mod output;
pub mod parallelism;
pub mod runner;
pub mod runtime;
pub mod shuffle;
pub mod suite;
pub mod test_case;
pub mod token;

/// Re-exported so the `#[rudzio::suite]`-generated dispatch code can name
/// [`anyhow::Result`] in its `Result`-returning `run_group` / `run_test`
/// signatures without requiring the consuming crate to depend on `anyhow`
/// directly (mirrors the `futures_util` / `tokio_util` re-exports below).
#[doc(hidden)]
pub use anyhow;
/// Re-export of the `async-std` runtime crate. Available whenever the
/// `runtime-async-std` cargo feature is on; lets downstream tests reach
/// `async_std::*` items without listing async-std as a separate dev-dep
/// (mirrors the rationale behind the `tokio` re-export below).
#[doc(hidden)]
#[cfg(feature = "runtime-async-std")]
pub use async_std;
pub use bench::{Report, Strategy};
#[doc(hidden)]
pub use bridge_meta::{__BRIDGE_OBSERVED_MANIFEST_DIR, __BRIDGE_PROC_MACRO_OBSERVED_MANIFEST_DIR};
pub use config::{
    BenchMode, CargoMeta, ColorMode, Config, EnsureTimeViolation, EnsureTimes, Format, OutputMode,
    PrintOnly, RUNNER_ARGS_ENV, RunIgnoredMode,
};
pub use context::{Suite, Test};
pub use errors::TypedError;
pub use futures_util;
#[doc(hidden)]
pub use linkme;
/// Re-export of the `monoio` runtime crate. Available whenever the
/// `runtime-monoio` cargo feature is on AND the target supports monoio
/// (linux or macos). Lets downstream tests reach `monoio::*` items
/// without listing monoio as a separate dev-dep (mirrors the rationale
/// behind the `tokio` re-export below).
#[doc(hidden)]
#[cfg(all(
    feature = "runtime-monoio",
    any(target_os = "linux", target_os = "macos"),
))]
pub use monoio;
pub use rudzio_macro::{__proc_macro_env, __register_test, main, suite, test};
pub use runner::{
    TestSummary, normalize_module_path, qualified_test_name, run, token_passes_filters,
};
pub use runtime::{JoinError, Runtime};
/// Re-export of the `smol` runtime crate. Available whenever the
/// `runtime-smol` cargo feature is on; lets downstream tests reach
/// `smol::*` items without listing smol as a separate dev-dep (mirrors
/// the rationale behind the `tokio` re-export below).
#[doc(hidden)]
#[cfg(feature = "runtime-smol")]
pub use smol;
pub use suite::{
    Id as SuiteId, Reporter as SuiteReporter, RunRequest as SuiteRunRequest, RuntimeGroupKey,
    RuntimeGroupOwner, Summary as SuiteSummary, TestOutcome, TestRunFn, validate_dispatch_table,
};
pub use test_case::{BoxError, IntoRudzioResult, TestCase, TestFn, box_error};
pub use token::{TEST_TOKENS, Token as TestToken};
/// Re-export of the `tokio` runtime crate. Available whenever any of
/// the `runtime-tokio-*` cargo features is on; lets downstream tests
/// reach `tokio::time::sleep` etc. without listing tokio as a separate
/// dev-dep (and crucially, without breaking the `cargo-rudzio`
/// aggregator, which would otherwise see `::tokio` as missing from the
/// generated bridge crate's resolver).
#[doc(hidden)]
#[cfg(any(
    feature = "runtime-tokio-multi-thread",
    feature = "runtime-tokio-current-thread",
    feature = "runtime-tokio-local",
))]
pub use tokio;
#[doc(hidden)]
pub use tokio_util;
