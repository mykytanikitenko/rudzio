//! Rudzio Suite/Test scaffolding for cargo-rudzio integration tests
//! that spawn `cargo` and `cargo-rudzio` subprocesses.
//!
//! [`IsolatedCargoSuite`] is the actual contract: at `setup()` it
//! provisions every shared resource (the suite tempdir + a pre-
//! warmed cargo home that lives inside it). For each test,
//! `context()` then mints **per-test** private cargo state by
//! hardlinking the pre-warmed registry into a fresh per-test
//! cargo home and creating an empty per-test cargo target dir. At
//! `teardown()` the suite drops every resource it allocated — both
//! the suite-level pre-warm and all per-test trees disappear.
//!
//! # Why this exists
//!
//! cargo-rudzio's integration suite spawns `cargo` and
//! `cargo-rudzio` subprocesses from inside test bodies. Two
//! pressure points exist when many fixtures run concurrently:
//!
//! 1. **Cargo's `.package-cache` flock.** Cargo serialises all
//!    operations that touch a `CARGO_HOME`'s registry behind a
//!    single `fs2::FileExt::lock_exclusive` on
//!    `<CARGO_HOME>/registry/.package-cache`. Sharing one
//!    `CARGO_HOME` across the 8-9-runtime × ~dozen-test matrix means
//!    ~99 concurrent `cargo build` invocations all waiting on one
//!    lock — the dominant failure mode at scale.
//! 2. **Aggregator-dir accumulation in the host's
//!    `CARGO_TARGET_DIR`.** cargo-rudzio writes its generated
//!    aggregator workspace to
//!    `<CARGO_TARGET_DIR>/rudzio-auto-runner-<consumer-workspace-hash>/`.
//!    Each fixture has a unique consumer-workspace path → unique
//!    hash → unique aggregator dir → never reused. 99 fixtures = 99
//!    orphaned dirs, ~63 GB.
//!
//! Solution: every test gets its own cargo state, both isolated
//! and ephemeral. [`IsolatedCargoSuite::setup`] pre-warms ONE shared
//! registry (via `cargo check` against a minimal manifest, see
//! [`prepopulate_cargo_home`]); [`IsolatedCargoSuite::context`] then
//! hardlinks that registry's `index/`, `cache/` and `src/` subtrees
//! into a per-test `CARGO_HOME` and creates a fresh per-test
//! `CARGO_TARGET_DIR`, both inside a per-test `TempDir`. Hardlinks
//! share the file inode (no byte-level duplication of the ~hundreds
//! of MB of extracted sources) while keeping the directory entries
//! independent — so each test owns its own `.package-cache` flock
//! and its own aggregator subtree.
//!
//! # Usage from a spec file
//!
//! ```rust,ignore
//! use cargo_rudzio_test_helpers::{IsolatedCargoSuite, IsolatedCargoTest};
//!
//! #[rudzio::suite([
//!     (runtime = Multithread::new,
//!      suite = IsolatedCargoSuite,
//!      test = IsolatedCargoTest),
//!     // ...other runtimes...
//! ])]
//! mod tests {
//!     use super::IsolatedCargoTest;
//!
//!     #[rudzio::test]
//!     async fn spawn_under_per_test_cargo_state(
//!         ctx: &IsolatedCargoTest<'_, _>,
//!     ) -> anyhow::Result<()> {
//!         let fixture_workspace = ctx.suite_tempdir().join("ws-xyz");
//!         std::fs::create_dir_all(&fixture_workspace)?;
//!         // ...write Cargo.toml under fixture_workspace...
//!         let output = std::process::Command::new(env!("CARGO_BIN_EXE_cargo-rudzio"))
//!             .arg("test")
//!             .current_dir(&fixture_workspace)
//!             .env("CARGO_HOME", ctx.cargo_home())             // per-test, hardlinked
//!             .env("CARGO_TARGET_DIR", ctx.cargo_target_dir()) // per-test, fresh
//!             .env("CARGO_NET_OFFLINE", CARGO_NET_OFFLINE)     // "false": file:// git fixtures need fetch
//!             .output()?;
//!         // ...assertions...
//!         Ok(())
//!     }
//! }
//! ```
//!
//! # Custom args
//!
//! `--tmp-dir-base=<path>` (passed through `cargo rudzio test --
//! --tmp-dir-base=/var/mnt/data-cache/tmp ...`) anchors the suite
//! tempdir under `<path>` instead of `std::env::temp_dir()`. The flag
//! is consumed from `Config::unparsed`, leaving rudzio's own parsing
//! untouched.

mod summary;

// Canonical content-fingerprint implementation, shared verbatim with
// `cargo-rudzio/build.rs` via `include!` so the compile-time stamp and the
// runtime freshness check can never drift apart.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../cargo-rudzio/build/source_fingerprint.rs"
));

use std::convert::Infallible;
use std::env;
use std::error::Error;
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
use std::fmt;
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::fs;
use std::future::ready;
// TODO(lint/no-std-io): forbidden `use std::io;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::string::FromUtf8Error;

use anyhow::{Context as _, Result};
use rudzio::Config;
use rudzio::context;
use rudzio::runtime::Runtime;
use rudzio::tokio_util::sync::CancellationToken;
use rudzio::tokio_util::task::TaskTracker;
use tempfile::TempDir;

pub use summary::{
    RunSummary, RunSummaryBuilder, assert_exact_test_names, assert_summary, combined_output,
    parse_summary,
};

/// Value of `CARGO_NET_OFFLINE` for every spawned/in-process cargo.
///
/// Used by the e2e specs. Always `"false"`: fixtures declare
/// `rudzio = { git = "file://<repo_root>", rev = <current HEAD> }`, and
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// offline cargo cannot fetch an unseen git rev (`can't checkout from
/// 'file://...': you are in the offline mode`). Use this const instead
/// of hardcoding the literal.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub const CARGO_NET_OFFLINE: &str = "false";

/// The exact `anyhow` version every generated fixture manifest hard-pins.
///
/// Fixtures emit `anyhow = "={ANYHOW_VERSION}"` so their consumer workspaces
/// resolve against the same `anyhow` as the rudzio workspace. This const is
/// the single source of truth: an `anyhow` bump MUST update it in lockstep
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// with `[workspace.dependencies].anyhow` and `[dev-dependencies].anyhow` in
/// the root `Cargo.toml`, or the `workspace_pin_drift_spec` integration test
/// fails loudly instead of ~50 specs silently cancelling on a resolver
/// conflict.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub const ANYHOW_VERSION: &str = "1.0.105";

/// Env pairs for passing to a cargo subprocess explicitly.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
///
/// For example
/// `plan_from_manifest(&manifest, CARGO_NET_OFFLINE_ENV)` or
/// `Command::envs(CARGO_NET_OFFLINE_ENV.iter().copied())`). The process
/// environment is never mutated.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub const CARGO_NET_OFFLINE_ENV: &[(&str, &str)] = &[("CARGO_NET_OFFLINE", CARGO_NET_OFFLINE)];

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// Files inside `<CARGO_HOME>/registry/` that must NOT be hardlinked
/// across per-test cargo homes. `.package-cache` is cargo's
/// `fs2::FileExt`-backed flock target; sharing the inode across tests
/// would re-introduce the very serialisation the per-test home exists
/// to eliminate. Cargo creates a fresh one in each test's home on
/// first invocation.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
const REGISTRY_LOCK_FILES: &[&str] = &[".package-cache", ".package-cache.lock"];

/// Subdir name under `<suite_tempdir>` that holds the immutable
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// consumer-workspace template materialised once during
/// [`IsolatedCargoSuite::setup`]. Per-test copies are produced by
/// full-recursive [`copy_dir_recursive`] under
/// [`IsolatedCargoSuite::context`]. The template is read-only after
/// setup completes — no test mutates it, no cleanup step touches it
/// (suite teardown drops the parent tempdir which removes the
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// template along with everything else).
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
const TEMPLATE_WORKSPACE_DIRNAME: &str = "consumer-workspace-template";

/// Subdir name under `<test_tempdir>` that holds the per-test
/// consumer workspace materialised by full-recursive copy of the
/// suite's template. Exposed to tests via
/// [`IsolatedCargoTest::consumer_workspace`].
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
const PER_TEST_WORKSPACE_DIRNAME: &str = "consumer-workspace";

/// Rudzio Suite owning a per-suite tempdir and pre-warmed cargo home.
///
/// Allocated once in `setup()`. For each test, `context()`
/// mints a per-test cargo home (hardlinked from the suite's pre-
/// warm) and a per-test cargo target dir, both inside a per-test
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// tempdir nested under the suite tempdir.
///
/// Resources are owned by the suite (RAII via `TempDir`) so dropping
/// the suite at teardown removes the entire tree atomically,
/// including every per-test subtree the suite minted via
/// `context()`. Tests do not allocate or clean up cargo state
/// themselves — they read paths via [`IsolatedCargoTest::cargo_home`]
/// and [`IsolatedCargoTest::cargo_target_dir`] and let the suite
/// handle the lifecycle.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub struct IsolatedCargoSuite<'suite_context, R>
where
    R: Runtime<'suite_context> + Sync,
{
    /// Owned tempdir handle: kept inside the suite so its `Drop`
    /// fires at teardown and the whole directory tree is removed
    /// atomically (including every per-test tempdir nested under
    /// it). Underscore-prefixed because nothing reads it directly —
    /// it exists purely for its `Drop` side-effect.
    _suite_tempdir: TempDir,
    /// Per-suite cancellation token: child of the runner's root token
    /// so `cargo rudzio test --run-timeout` / SIGINT / SIGTERM
    /// propagate to anything the tests spawned.
    cancel: CancellationToken,
    /// Suite-shared pre-warmed cargo home (lives under
    /// `_suite_tempdir`). Per-test cargo homes are hardlinked from
    /// here; this path itself is never used directly as a
    /// `CARGO_HOME` for the tests' spawned cargo subprocesses.
    cargo_home: PathBuf,
    /// Borrow of the async runtime driving this suite.
    rt: &'suite_context R,
    /// Per-suite temp directory. Per-test tempdirs (with their own
    /// cargo home + cargo target dir) are created under here; tests
    /// can also place per-fixture workspaces here directly via
    /// [`IsolatedCargoTest::suite_tempdir`].
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    suite_tempdir_path: PathBuf,
    /// Path to the immutable consumer-workspace template
    /// materialised once during [`Self::setup`]. Lives at
    /// `<suite_tempdir>/consumer-workspace-template/`. Source for
    /// per-test full-recursive copies inside [`Self::context`].
    template_workspace: PathBuf,
    /// Suite-shared task tracker (for the `&Test::tracker` contract).
    tracker: TaskTracker,
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "creating per-test tempdir under {}",
impl<'suite_context, R> IsolatedCargoSuite<'suite_context, R>
where
    R: for<'any> Runtime<'any> + Sync,
{
    /// Mint the per-test cargo state for one test.
    fn mint_test_context<'test_context>(
        &'test_context self,
        cancel: CancellationToken,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "hardlinking shared cargo home {} into per-test cargo home {}",
        config: &'test_context Config,
    ) -> Result<IsolatedCargoTest<'test_context, R>> {
        let test_tempdir = TempDir::new_in(&self.suite_tempdir_path).with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "creating per-test tempdir under {}",
            format!(
                "creating per-test tempdir under {}",
                self.suite_tempdir_path.display()
            )
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "creating per-test cargo target dir at {}",
        })?;
        let test_root = test_tempdir.path().to_path_buf();
        let cargo_home = test_root.join("cargo-home");
        hardlink_cargo_home(&self.cargo_home, &cargo_home).with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "hardlinking shared cargo home {} into per-test cargo home {}",
            format!(
                "hardlinking shared cargo home {} into per-test cargo home {}",
                self.cargo_home.display(),
                cargo_home.display()
            )
        })?;
        let cargo_target_dir = test_root.join("cargo-target");
        fs::create_dir_all(&cargo_target_dir).with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "creating per-test cargo target dir at {}",
            format!(
                "creating per-test cargo target dir at {}",
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "copying consumer workspace template {} -> {}",
                cargo_target_dir.display()
            )
        })?;
        // Phase B per-test copy: every test starts from an
        // independent copy of the suite-warmed consumer workspace
        // template. Tests mutate the copy freely; the per-test
        // tempdir's `Drop` removes it at test teardown.
        // `copy_dir_recursive` is a plain byte-level copy (no
        // hardlinks, no reflink) — slowest but maximally isolated;
        // matches the user's choice for the snapshot/clone
        // mechanism. The template itself is read-only after suite
        // setup, so the copy direction is well-defined.
        let consumer_workspace = test_root.join(PER_TEST_WORKSPACE_DIRNAME);
        copy_dir_recursive(&self.template_workspace, &consumer_workspace).with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "copying consumer workspace template {} -> {}",
            format!(
                "copying consumer workspace template {} -> {}",
                self.template_workspace.display(),
                consumer_workspace.display()
            )
        })?;
        Ok(IsolatedCargoTest::new(
            IsolatedCargoTestRuntimeCtx {
                cancel,
                // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
                config,
                rt: self.rt,
                tracker: self.tracker.clone(),
            },
            IsolatedCargoTestPaths {
                cargo_home,
                cargo_target_dir,
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "creating tmp base dir for IsolatedCargoSuite at {}",
                consumer_workspace,
                suite_tempdir: &self.suite_tempdir_path,
                test_tempdir,
            },
        ))
    }
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating per-suite tempdir under {}", tmp_base.display())`; use a memory-mapped, reused-buffer, or borrowed alternative

    /// Provision every suite-level resource.
    // TODO(lint/shared-error-types): error type `Self` is returned by 17 functions; give each function its own error type and wrap shared causes as variants
    fn provision(
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating shared cargo home at {}", cargo_home.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        rt: &'suite_context R,
        cancel: &CancellationToken,
        config: &'suite_context Config,
    ) -> Result<Self> {
        let tmp_base = resolve_tmp_base(&config.unparsed);
        fs::create_dir_all(&tmp_base).with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "creating tmp base dir for IsolatedCargoSuite at {}",
            format!(
                "creating tmp base dir for IsolatedCargoSuite at {}",
                tmp_base.display()
            )
        })?;
        let suite_tempdir = TempDir::new_in(&tmp_base)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating per-suite tempdir under {}", tmp_base.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("creating per-suite tempdir under {}", tmp_base.display()))?;
        let suite_tempdir_path = suite_tempdir.path().to_path_buf();
        let cargo_home = suite_tempdir_path.join("cargo-home");
        fs::create_dir_all(&cargo_home)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating shared cargo home at {}", cargo_home.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("creating shared cargo home at {}", cargo_home.display()))?;
        // Per-suite prepop (one cold `cargo check` per
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "materialising consumer-workspace template at {}",
        // `(runtime, suite_type)` tuple): the resulting wall-clock cost
        // is the primary throttling mechanism that staggers when each
        // suite's tests actually start. A global single prepop is
        // faster but releases every suite simultaneously, producing a
        // synchronized compile burst on the synthetic fixtures that
        // pushes wall-clock past the SAFETY_BOUND contract under
        // matrix-scale parallelism. The natural per-suite staggering
        // keeps host CPU saturation gradual.
        prepopulate_cargo_home(&cargo_home, &suite_tempdir_path)
            .context("pre-populating shared cargo home for IsolatedCargoSuite")?;
        // Phase B warmup: materialise the consumer-workspace
        // template once per suite instance. Per-test copies happen
        // inside `context()`. The template's content is invariant
        // across suites (a workspace with one `consumer` member
        // carrying a trivial `#[rudzio::test]`) so every fixture
        // that today hand-rolls this boilerplate can opt in by
        // reading `ctx.consumer_workspace()` instead.
        // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
        // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
        let template_workspace = suite_tempdir_path.join(TEMPLATE_WORKSPACE_DIRNAME);
        materialize_consumer_workspace_template(&template_workspace).with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "materialising consumer-workspace template at {}",
            format!(
                "materialising consumer-workspace template at {}",
                template_workspace.display()
            )
        })?;
        Ok(Self {
            cancel: cancel.child_token(),
            cargo_home,
            rt,
            suite_tempdir_path,
            template_workspace,
            // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
            tracker: TaskTracker::new(),
            _suite_tempdir: suite_tempdir,
        })
    }
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl<'suite_context, R> fmt::Debug for IsolatedCargoSuite<'suite_context, R>
where
    R: Runtime<'suite_context> + Sync,
{
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IsolatedCargoSuite")
            .field("suite_tempdir_path", &self.suite_tempdir_path)
            .field("cargo_home", &self.cargo_home)
            .field("template_workspace", &self.template_workspace)
            .finish_non_exhaustive()
    }
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl<'suite_context, R> context::Suite<'suite_context, R> for IsolatedCargoSuite<'suite_context, R>
where
    R: for<'any> Runtime<'any> + Sync,
{
    type ContextError = anyhow::Error;
    type SetupError = anyhow::Error;
    type TeardownError = Infallible;
    type Test<'test_context>
        = IsolatedCargoTest<'test_context, R>
    where
        Self: 'test_context;

    #[inline]
    fn cancel_token(&self) -> &CancellationToken {
        &self.cancel
    }

    #[inline]
    fn context<'test_context>(
        &'test_context self,
        cancel: CancellationToken,
        config: &'test_context Config,
    ) -> impl Future<Output = Result<Self::Test<'test_context>, Self::ContextError>> + Send + 'test_context
    {
        ready(self.mint_test_context(cancel, config))
    }

    #[inline]
    fn rt(&self) -> &'suite_context R {
        self.rt
    }

    #[inline]
    fn setup(
        rt: &'suite_context R,
        cancel: CancellationToken,
        config: &'suite_context Config,
    ) -> impl Future<Output = Result<Self, Self::SetupError>> + Send + 'suite_context {
        ready(Self::provision(rt, &cancel, config))
    }

    #[inline]
    async fn teardown(self, _cancel: CancellationToken) -> Result<(), Self::TeardownError> {
        self.cancel.cancel();
        let _closed: bool = self.tracker.close();
        self.tracker.wait().await;
        // `_suite_tempdir` drops here, removing the entire per-suite
        // tree (suite_tempdir + cargo_home + any per-fixture
        // workspaces the tests placed under it). The teardown is
        // atomic from the suite's perspective: by the time this
        // function returns, the disk footprint is gone.
        Ok(())
    }

    #[inline]
    fn tracker(&self) -> &TaskTracker {
        &self.tracker
    }
}

/// Per-test view of [`IsolatedCargoSuite`]'s pre-warmed resources,
/// extended with per-test private cargo state.
///
/// Each test gets:
///
/// * `cargo_home()` — a **per-test** `CARGO_HOME` whose `registry/`
///   subtree is hardlinked from the suite-shared pre-warmed one (so
///   the .crate archives, extracted sources and registry index are
///   physically shared via inode) but whose `.package-cache` flock
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
///   file is absent at creation time. Cargo creates a fresh
///   `.package-cache` in each test's home on first invocation, so
///   sibling tests acquire **independent** flocks instead of
///   serialising on one shared lock — the root cause of the previous
///   matrix-scale wedge.
/// * `cargo_target_dir()` — a **per-test** empty `CARGO_TARGET_DIR`.
///   Set this on spawned cargo subprocesses so cargo-rudzio's
///   generated aggregator workspace lands inside the per-test
///   tempdir, not in the host's shared target tree (where 99 fixture
///   runs previously accumulated ~63 GB of orphaned
///   `rudzio-auto-runner-<hash>/` dirs). When the test drops, the
///   tempdir's `Drop` removes everything atomically.
/// * `consumer_workspace()` — a **per-test** full-recursive copy of
///   the suite's consumer-workspace template. Tests mutate the copy
///   freely without affecting siblings or the template; the per-test
///   tempdir's `Drop` removes the copy at teardown. Migration target
///   for every spec that hand-rolls a `write_fixture(root, ...)` —
///   the template already provides the workspace + consumer member
///   + a trivial `#[rudzio::test]` gating the aggregator build.
/// * `suite_tempdir()` — the per-suite tempdir, exposed for any
///   fixture that wants a workspace location outside its own per-
///   test tempdir (kept for back-compat with existing specs).
#[non_exhaustive]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub struct IsolatedCargoTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    /// Owned per-test tempdir handle: `Drop` removes the entire
    /// `cargo_home` + `cargo_target_dir` + `consumer_workspace`
    /// tree when the test drops. Underscore-prefixed because
    /// nothing reads it directly — it exists purely for its `Drop`
    /// side-effect.
    _test_tempdir: TempDir,
    /// Per-test cancellation token (child of the suite's).
    cancel: CancellationToken,
    /// Per-test `CARGO_HOME` (owned; lives inside `_test_tempdir`).
    /// Its `registry/` is hardlinked from the suite-shared pre-warmed
    /// cargo home; its `.package-cache` flock is created fresh by
    /// cargo on first invocation, isolating this test from siblings.
    cargo_home: PathBuf,
    /// Per-test empty `CARGO_TARGET_DIR` (owned; lives inside
    /// `_test_tempdir`). Aggregator workspaces and compiled
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    /// artefacts land here and vanish when the test tempdir drops.
    cargo_target_dir: PathBuf,
    /// Resolved CLI/env configuration.
    config: &'test_context Config,
    /// Per-test consumer workspace (owned; lives inside
    /// `_test_tempdir`). Full-recursive copy of the suite's
    /// consumer-workspace template, materialised by
    /// [`IsolatedCargoSuite::context`] before this struct is
    /// constructed. Tests mutate freely; teardown removes via the
    /// tempdir's `Drop`.
    consumer_workspace: PathBuf,
    /// Borrow of the async runtime driving this test.
    rt: &'test_context R,
    /// Per-suite tempdir (borrowed from suite); tests can create
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    /// per-fixture workspaces under here too if they don't want them
    /// inside the per-test tempdir.
    suite_tempdir: &'test_context Path,
    /// Suite-shared task tracker.
    tracker: TaskTracker,
}

/// Runtime + reporter bundle passed into [`IsolatedCargoTest::new`].
/// Lets the constructor keep its argument count tractable.
#[non_exhaustive]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub struct IsolatedCargoTestRuntimeCtx<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
{
    /// Per-test cancellation token (child of the suite's).
    pub cancel: CancellationToken,
    /// Resolved CLI/env configuration borrowed from the suite.
    pub config: &'test_context Config,
    /// Borrow of the async runtime driving this test.
    pub rt: &'test_context R,
    /// Suite-shared task tracker.
    pub tracker: TaskTracker,
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl<'test_context, R> fmt::Debug for IsolatedCargoTestRuntimeCtx<'test_context, R>
where
    // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    R: Runtime<'test_context> + Sync,
{
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IsolatedCargoTestRuntimeCtx")
            .finish_non_exhaustive()
    }
}

/// Filesystem-paths bundle passed into [`IsolatedCargoTest::new`].
/// Lets the constructor keep its argument count tractable.
#[non_exhaustive]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub struct IsolatedCargoTestPaths<'test_context> {
    /// Per-test `CARGO_HOME`, hardlinked from the suite-shared pre-warm.
    pub cargo_home: PathBuf,
    /// Per-test empty `CARGO_TARGET_DIR`.
    pub cargo_target_dir: PathBuf,
    /// Per-test consumer workspace, full-recursive copied from the
    /// suite's template.
    pub consumer_workspace: PathBuf,
    /// Per-suite tempdir, borrowed for the test's lifetime.
    pub suite_tempdir: &'test_context Path,
    /// Owned per-test tempdir handle whose `Drop` removes the entire
    /// per-test cargo state at test teardown.
    pub test_tempdir: TempDir,
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl fmt::Debug for IsolatedCargoTestPaths<'_> {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IsolatedCargoTestPaths")
            .field("cargo_home", &self.cargo_home)
            .field("cargo_target_dir", &self.cargo_target_dir)
            .field("consumer_workspace", &self.consumer_workspace)
            .field("suite_tempdir", &self.suite_tempdir)
            .finish_non_exhaustive()
    }
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl<'test_context, R> IsolatedCargoTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    /// Path to the **per-test** `CARGO_HOME`. Pass as
    /// `.env("CARGO_HOME", ctx.cargo_home())` on every cargo
    /// subprocess the test spawns. Sibling tests have independent
    /// `.package-cache` flocks here — no inter-test serialisation.
    #[inline]
    #[must_use]
    pub fn cargo_home(&self) -> &Path {
        &self.cargo_home
    }

    /// Path to the **per-test** empty `CARGO_TARGET_DIR`. Pass as
    /// `.env("CARGO_TARGET_DIR", ctx.cargo_target_dir())` on every
    /// cargo subprocess the test spawns. cargo-rudzio's aggregator
    /// workspace (and the inner cargo's per-aggregator target tree)
    /// lands inside the test tempdir; teardown removes it atomically.
    #[inline]
    #[must_use]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub fn cargo_target_dir(&self) -> &Path {
        &self.cargo_target_dir
    }

    /// Path to the **per-test** consumer workspace materialised by
    /// full-recursive copy of the suite's template at
    /// [`IsolatedCargoSuite::context`]. Workspace layout:
    ///
    /// ```text
    /// <consumer_workspace>/
    /// ├── Cargo.toml          (workspace + workspace.dependencies)
    /// └── consumer/
    ///     ├── Cargo.toml      ([lib] only)
    ///     └── src/
    ///         └── lib.rs      (1 #[rudzio::test])
    /// ```
    ///
    /// Tests may mutate any file under this path (write additional
    /// members, append `[[bin]]` entries, replace `lib.rs`, etc.) —
    /// the per-test copy is independent of siblings and of the
    /// suite template. The per-test tempdir's `Drop` removes the
    /// entire copy at teardown.
    #[inline]
    #[must_use]
    pub fn consumer_workspace(&self) -> &Path {
        &self.consumer_workspace
    }

    /// Constructor: only the suite's `context()` builds these.
    #[inline]
    #[must_use]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub fn new(
        rt_ctx: IsolatedCargoTestRuntimeCtx<'test_context, R>,
        paths: IsolatedCargoTestPaths<'test_context>,
    ) -> Self {
        let IsolatedCargoTestRuntimeCtx {
            cancel,
            config,
            rt,
            tracker,
        // TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
        // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
        } = rt_ctx;
        let IsolatedCargoTestPaths {
            suite_tempdir,
            cargo_home,
            cargo_target_dir,
            consumer_workspace,
            test_tempdir,
        } = paths;
        Self {
            cancel,
            cargo_home,
            cargo_target_dir,
            config,
            consumer_workspace,
            rt,
            // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
            suite_tempdir,
            tracker,
            _test_tempdir: test_tempdir,
        }
    }

    /// Path to the per-suite temp directory. Kept for back-compat:
    /// existing specs place per-fixture workspaces under here. New
    /// specs are free to place them under the per-test tempdir
    /// instead (e.g. as a child of `cargo_target_dir()`'s parent).
    #[inline]
    #[must_use]
    pub const fn suite_tempdir(&self) -> &Path {
        self.suite_tempdir
    }
}

// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl<'test_context, R> fmt::Debug for IsolatedCargoTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
{
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IsolatedCargoTest")
            .field("suite_tempdir", &self.suite_tempdir)
            .field("cargo_home", &self.cargo_home)
            .field("cargo_target_dir", &self.cargo_target_dir)
            .field("consumer_workspace", &self.consumer_workspace)
            .finish_non_exhaustive()
    }
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl<'test_context, R> context::Test<'test_context, R> for IsolatedCargoTest<'test_context, R>
where
    R: Runtime<'test_context> + Sync,
{
    type TeardownError = Infallible;

    #[inline]
    fn cancel_token(&self) -> &CancellationToken {
        // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
        &self.cancel
    }

    #[inline]
    fn config(&self) -> &Config {
        self.config
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    }

    #[inline]
    fn rt(&self) -> &'test_context R {
        self.rt
    }
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file

    #[inline]
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    fn teardown(
        self,
        _cancel: CancellationToken,
    ) -> impl Future<Output = Result<(), Self::TeardownError>> + Send + 'test_context {
        // The per-test view owns nothing the suite doesn't already
        // clean up at its own teardown. Tests are responsible for
        // their own per-fixture artefacts (workspaces under
        // `suite_tempdir`) — but those land inside the suite-owned
        // tempdir, so suite teardown handles them.
        ready(Ok(()))
    }

    #[inline]
    fn tracker(&self) -> &TaskTracker {
        &self.tracker
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    }
}
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead

/// Failure of a helper in this crate that cannot proceed.
#[derive(Debug)]
#[non_exhaustive]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub enum HelperError {
    /// `git rev-parse HEAD` exited non-zero.
    GitFailed(ExitStatus),
    /// `git rev-parse HEAD` printed non-UTF-8 bytes.
    GitOutputNotUtf8(FromUtf8Error),
    /// `git rev-parse HEAD` could not be spawned.
    // TODO(lint/no-std-io): forbidden `io::Error`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    GitSpawn(io::Error),
    /// This crate's manifest dir has no parent, so the workspace root
    /// cannot be derived.
    NoWorkspaceRoot,
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
// TODO(lint/no-manual-fmt): hand-written fmt trait impl; use a derive (std derive / derive_more) instead of implementing Display/Debug/… by hand
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl fmt::Display for HelperError {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GitFailed(status) => write!(f, "`git rev-parse HEAD` exited {status}"),
            Self::GitOutputNotUtf8(err) => {
                write!(f, "`git rev-parse HEAD` output is not UTF-8: {err}")
            }
            Self::GitSpawn(err) => write!(f, "spawning `git rev-parse HEAD` failed: {err}"),
            Self::NoWorkspaceRoot => write!(
                f,
                "cargo-rudzio-test-helpers manifest dir has no parent; expected to live as a \
                 workspace member at <workspace>/cargo-rudzio-test-helpers/"
            ),
        }
    }
}

// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
impl Error for HelperError {
    #[inline]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::GitOutputNotUtf8(err) => Some(err),
            Self::GitSpawn(err) => Some(err),
            Self::GitFailed(_) | Self::NoWorkspaceRoot => None,
        }
    }
}

/// Resolve the parent directory under which the per-suite tempdir
/// will live.
///
/// Reads `--tmp-dir-base=<path>` from rudzio's unparsed-arg
/// passthrough (`cargo rudzio test -- --tmp-dir-base=<path> ...`);
/// falls back to `std::env::temp_dir()` when no override is supplied.
/// The flag is consumed silently from the unparsed list — rudzio's
/// runner already warns about unrecognised flags, so the spec layer
/// doesn't need to re-flag them.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn resolve_tmp_base(unparsed: &[String]) -> PathBuf {
    for arg in unparsed {
        // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
        if let Some(value) = arg.strip_prefix("--tmp-dir-base=")
            && !value.is_empty()
        {
            return PathBuf::from(value);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating prepop workspace at {}", prepop_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        }
    }
    env::temp_dir()
}

/// Pre-populate `cargo_home` with the registry crates every
/// cargo-rudzio integration fixture pulls in — extracted, indexed,
/// and ready for offline use.
///
/// Strategy: write a minimal `Cargo.toml` listing the registry deps
/// every fixture transitively needs (`anyhow`, `tokio` with
/// `features = ["full"]`), then run `cargo check --offline=false`
/// against it with `CARGO_HOME=<cargo_home>` and a throwaway
/// `CARGO_TARGET_DIR` inside `<work_root>`. The `cargo check` run is
/// what makes pre-warming actually do its job:
///
/// * `cargo fetch` alone would only download `.crate` archives into
///   `<cargo_home>/registry/cache/`. The first fixture to compile
///   would still have to **extract** those archives into
///   `<cargo_home>/registry/src/` while holding cargo's
///   `.package-cache` flock — exactly the serialisation point this
///   pre-warm exists to eliminate.
/// * `cargo check` runs the resolver, downloads (if needed),
///   **extracts** sources into `registry/src/`, then compiles the
///   minimal prepop crate against them. Sibling fixtures that later
///   point `CARGO_HOME` here read from an already-populated registry
///   and need to hold the flock for no longer than a metadata
///   refresh.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( r#"[package]
///
/// The prepop workspace lives at `<work_root>/prepop/` — a sibling of
/// `cargo_home` inside the same per-suite tempdir, so the throwaway
/// `target/` and `Cargo.lock` get removed when the suite tempdir
/// drops.
///
/// # Errors
///
/// Returns an error when the prepop manifest or `src/lib.rs` cannot
/// be written, or when `cargo check` exits non-zero (with stdout /
/// stderr included for triage).
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn prepopulate_cargo_home(cargo_home: &Path, work_root: &Path) -> Result<()> {
    let prepop_dir = work_root.join("prepop");
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing prepop Cargo.toml under {}", prepop_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let src_dir = prepop_dir.join("src");
    fs::create_dir_all(&src_dir)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing prepop src/lib.rs under {}", src_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating prepop workspace at {}", prepop_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("creating prepop workspace at {}", prepop_dir.display()))?;
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    // Locate the rudzio workspace root: this helper crate's manifest
    // lives at `<workspace>/cargo-rudzio-test-helpers/Cargo.toml`, so
    // its parent dir is the rudzio workspace root. `env!` resolves at
    // compile-time of THIS crate, which is always built from inside
    // the rudzio workspace (the only consumer is cargo-rudzio's own
    // integration tests).
    //
    // We depend on rudzio as a path-dep so the prepop's `cargo check`
    // resolves rudzio's full transitive dep graph (crossbeam-channel,
    // signal-hook, linkme, etc.) — not just the two registry deps
    // that the synthetic fixture's own manifest names directly.
    // `runtime-tokio-multi-thread`, `runtime-tokio-current-thread`,
    // `runtime-futures`, and `runtime-compio` are enabled to cover the
    // union of features any spec's synthetic fixture may activate (see
    // `bug_14_monolith_sigkill_spec::workspace_rudzio_features` and the
    // `migration_bug_08_modera_exact_e2e_spec` git-dep shape).
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "spawning `cargo check` to pre-populate cargo home at {}",
    let rudzio_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| {
            anyhow::anyhow!(
                "cargo-rudzio-test-helpers has no parent dir; expected to live as a workspace \
                 member at <workspace>/cargo-rudzio-test-helpers/"
            )
        })?
        .to_path_buf();
    fs::write(
        prepop_dir.join("Cargo.toml"),
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( r#"[package]
        format!(
            r#"[package]
name = "rudzio-test-prepop"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
anyhow = "={ANYHOW_VERSION}"
tokio = {{ version = "=1.54.1", features = ["full"] }}
rudzio = {{ path = "{rudzio_root}", features = ["common", "runtime-tokio-multi-thread", "runtime-tokio-current-thread", "runtime-futures", "runtime-compio"] }}
"#,
            rudzio_root = rudzio_root.display(),
        ),
    )
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing prepop Cargo.toml under {}", prepop_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    .with_context(|| format!("writing prepop Cargo.toml under {}", prepop_dir.display()))?;
    fs::write(src_dir.join("lib.rs"), "")
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing prepop src/lib.rs under {}", src_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("writing prepop src/lib.rs under {}", src_dir.display()))?;
    let prepop_target = work_root.join("prepop-target");
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let cargo_bin = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    // Pin `CARGO_NET_OFFLINE=false` for the prepop's own subprocess. It
    // is passed to the child explicitly (never via the parent process
    // env), so the cold compile stays reachable regardless of any
    // ambient `CARGO_NET_OFFLINE` the operator's shell may export.
    let output = Command::new(&cargo_bin)
        .arg("check")
        .arg("--manifest-path")
        .arg(prepop_dir.join("Cargo.toml"))
        .env("CARGO_HOME", cargo_home)
        .env("CARGO_TARGET_DIR", &prepop_target)
        .env("CARGO_NET_OFFLINE", CARGO_NET_OFFLINE)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "spawning `cargo check` to pre-populate cargo home at {}",
            format!(
                "spawning `cargo check` to pre-populate cargo home at {}",
                // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
                // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
                cargo_home.display()
            )
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating template workspace dir at {}", dest.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        })?;
    anyhow::ensure!(
        output.status.success(),
        "cargo check pre-populating cargo home at {} exited {:?}\n--- stdout ---\n{}\n--- stderr ---\n{}",
        cargo_home.display(),
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    Ok(())
}

// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "[workspace]\n\
/// Materialise the consumer-workspace template at `dest`. Called
/// exactly once per [`IsolatedCargoSuite`] instance, from
/// [`IsolatedCargoSuite::setup`].
///
/// Layout written:
///
/// ```text
/// <dest>/
/// ├── Cargo.toml          (workspace + workspace.dependencies)
/// └── consumer/
///     ├── Cargo.toml      ([lib] only, rudzio + anyhow dev-deps)
///     └── src/
///         └── lib.rs      (1 #[rudzio::test])
/// ```
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing template workspace Cargo.toml under {}", dest.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
///
/// The single rudzio surface ensures the workspace produces an
/// aggregator when cargo-rudzio runs against it — without at least
/// one `#[rudzio::test]`, cargo-rudzio emits no aggregator subdir
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating consumer src dir at {}", consumer_src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// and downstream tests have nothing to assert against. The
/// `rudzio` workspace.dependency points at the rudzio repo this
/// helper crate lives inside (`env!("CARGO_MANIFEST_DIR")` of this
/// crate, parent dir = rudzio root), so the template exercises the
/// rudzio code under test rather than a published version.
///
/// `features` enabled on the workspace `rudzio` entry are the
/// union of what existing fixtures' hand-rolled workspaces enable
/// (`common` + the two tokio runtimes). Tests that need additional
/// rudzio features rewrite this `Cargo.toml` after the per-test
/// copy lands — the template is the baseline, not a hard ceiling.
///
/// # Errors
///
/// Returns an error when any `fs::write` or `fs::create_dir_all`
/// call fails, or when the helper crate has no parent dir (the
/// `CARGO_MANIFEST_DIR` ancestry-walk should never fail in a
/// correctly-checked-out workspace; the explicit error surfaces if
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "writing consumer Cargo.toml at {}",
/// it does).
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn materialize_consumer_workspace_template(dest: &Path) -> Result<()> {
    fs::create_dir_all(dest)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating template workspace dir at {}", dest.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("creating template workspace dir at {}", dest.display()))?;
    let rudzio_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| {
            anyhow::anyhow!(
                "cargo-rudzio-test-helpers has no parent dir; expected to live as a workspace \
                 member at <workspace>/cargo-rudzio-test-helpers/"
            )
        })?
        .to_path_buf();
    fs::write(
        dest.join("Cargo.toml"),
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "[workspace]\n\
        format!(
            "[workspace]\n\
             members = [\"consumer\"]\n\
             resolver = \"3\"\n\
             // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "writing consumer lib.rs at {}",
             \n\
             [workspace.package]\n\
             edition = \"2024\"\n\
             \n\
             [workspace.dependencies]\n\
             rudzio = {{ path = \"{rudzio}\", features = [\"common\", \"runtime-tokio-multi-thread\", \"runtime-tokio-current-thread\"] }}\n\
             anyhow = \"={ANYHOW_VERSION}\"\n",
            rudzio = rudzio_root.display(),
        ),
    )
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing template workspace Cargo.toml under {}", dest.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    .with_context(|| format!("writing template workspace Cargo.toml under {}", dest.display()))?;
    let consumer_dir = dest.join("consumer");
    let consumer_src = consumer_dir.join("src");
    fs::create_dir_all(&consumer_src)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating consumer src dir at {}", consumer_src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("creating consumer src dir at {}", consumer_src.display()))?;
    fs::write(
        consumer_dir.join("Cargo.toml"),
        "[package]\n\
         name = \"consumer\"\n\
         version = \"0.0.0\"\n\
         edition = { workspace = true }\n\
         publish = false\n\
         \n\
         [lib]\n\
         name = \"consumer\"\n\
         path = \"src/lib.rs\"\n\
         \n\
         [dev-dependencies]\n\
         rudzio = { workspace = true }\n\
         // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
         // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
         anyhow = { workspace = true }\n",
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating {}", dst.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    )
    .with_context(|| {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading source dir {}", src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "writing consumer Cargo.toml at {}",
        format!(
            "writing consumer Cargo.toml at {}",
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("iterating dir entry under {}", src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            consumer_dir.join("Cargo.toml").display()
        )
    })?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("stat'ing dir entry {}", entry.path().display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    fs::write(
        consumer_src.join("lib.rs"),
        "// rudzio_test marker\n\
         #[cfg(any(test, rudzio_test))]\n\
         mod tests {\n\
         \x20\x20\x20\x20use rudzio::common::context::{Suite, Test};\n\
         \x20\x20\x20\x20use rudzio::runtime::tokio::Multithread as TokioMultithread;\n\
         \n\
         \x20\x20\x20\x20#[rudzio::suite([(runtime = TokioMultithread::new, suite = Suite, test = Test)])]\n\
         \x20\x20\x20\x20mod inner {\n\
         \x20\x20\x20\x20\x20\x20\x20\x20#[rudzio::test]\n\
         \x20\x20\x20\x20\x20\x20\x20\x20fn trivial_test(_t: &super::Test) -> anyhow::Result<()> {\n\
         \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20Ok(())\n\
         // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("copying {} -> {}", src_path.display(), dst_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
         \x20\x20\x20\x20\x20\x20\x20\x20}\n\
         \x20\x20\x20\x20}\n\
         }\n",
    )
    .with_context(|| {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "writing consumer lib.rs at {}",
        format!(
            "writing consumer lib.rs at {}",
            consumer_src.join("lib.rs").display()
        )
    })?;
    Ok(())
}

/// Full-recursive byte-level copy of `src` to `dst`. Used by
/// [`IsolatedCargoSuite::context`] to materialise a per-test copy
/// of the consumer-workspace template.
///
/// Trade-off chosen: plain `fs::copy` (which on Linux uses
/// `copy_file_range` and the kernel may opt into reflink/CoW
/// transparently when source and destination share a CoW-capable
/// filesystem like btrfs/xfs/zfs/apfs — purely a kernel-level
/// optimisation that does not change the userspace semantics). The
/// userspace contract is independent per-test copies; any concrete
/// space-sharing the FS layer provides is a bonus.
///
/// Symlinks inside `src` are bailed on (the template never produces
/// any; if a future template adds symlinks, this fn needs the
/// `symlink_metadata` + `symlink` branch).
///
/// # Errors
///
/// Returns the first I/O error encountered when reading `src`,
/// creating `dst` subdirectories, or copying a file. Symlinks
/// inside `src` produce an explicit "unsupported" error rather
/// than silent skip so a future template change doesn't silently
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// lose files.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating per-test cargo home dir at {}", dst.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating {}", dst.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    fs::create_dir_all(dst).with_context(|| format!("creating {}", dst.display()))?;
    for dir_entry in
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading source dir {}", src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        fs::read_dir(src)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading source dir {}", src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("reading source dir {}", src.display()))?
    {
        let entry =
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("iterating dir entry under {}", src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            dir_entry.with_context(|| format!("iterating dir entry under {}", src.display()))?;
        let file_type = entry
            .file_type()
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("stat'ing dir entry {}", entry.path().display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("stat'ing dir entry {}", entry.path().display()))?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else if file_type.is_symlink() {
            anyhow::bail!(
                "copy_dir_recursive: unsupported symlink at {} (only regular files and \
                 directories are handled; a symlink would be silently followed)",
                src_path.display(),
            );
        } else {
            let _copied_bytes: u64 = fs::copy(&src_path, &dst_path).with_context(|| {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("copying {} -> {}", src_path.display(), dst_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
                format!("copying {} -> {}", src_path.display(), dst_path.display())
            })?;
        }
    }
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
    Ok(())
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating {}", dst.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
}

// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading source dir {}", src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Materialise a per-test `CARGO_HOME` at `dst` by hardlinking the
/// pre-populated `registry/` subtree from `src` (index, cache,
/// extracted sources) without copying the bytes.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("iterating dir entry under {}", src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
///
/// **Why hardlinks, not copies or symlinks**:
///
/// * `fs::copy` would multiply disk usage by N (one copy per test ×
///   ~hundreds of MB of extracted registry sources).
/// * `symlink_dir` would route every test's `<cargo_home>/registry`
///   access back to the suite-shared directory inode — including the
///   `.package-cache` flock that lives **inside** `registry/`,
///   re-serialising sibling tests on one lock.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("stat'ing dir entry {}", entry.path().display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// * `hard_link` shares the file inode for static registry payloads
///   (extracted source files never change post-install) while
///   leaving the directory entries independent, so each per-test
///   `registry/` can carry its own `.package-cache` created freshly
///   by cargo on first invocation.
///
/// Files in [`REGISTRY_LOCK_FILES`] are deliberately NOT hardlinked
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "hardlinking {} → {} (same-filesystem required)",
/// from the source registry — they're cargo's flock targets. Each
/// per-test home must own its own.
///
/// # Errors
///
/// Returns an error when the destination cannot be created or when
/// any individual `hard_link` call fails (e.g. cross-filesystem —
/// the suite tempdir and the source cargo home must live on the
/// same filesystem). Loud failure on first error: a partially-
/// hardlinked cargo home would silently mis-share inodes.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn hardlink_cargo_home(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating per-test cargo home dir at {}", dst.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("creating per-test cargo home dir at {}", dst.display()))?;
    let src_registry = src.join("registry");
    if !src_registry.is_dir() {
        anyhow::bail!(
            // TODO(lint/shared-error-types): error type `HelperError` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
            // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
            "expected pre-populated `registry/` subdir at {} (suite pre-warm should have created it); \
             refusing to mint a per-test cargo home from an unpopulated source",
            src_registry.display(),
        );
    }
    let dst_registry = dst.join("registry");
    hardlink_dir_recursive(&src_registry, &dst_registry).with_context(|| {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "hardlinking registry subtree {} → {}",
        format!(
            "hardlinking registry subtree {} → {}",
            src_registry.display(),
            // TODO(lint/no-to-string): owned-string conversion via `stdout.trim().to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            dst_registry.display()
        )
    })?;
    Ok(())
}

/// Recursive hardlink: mirror `src`'s directory shape at `dst`,
/// `fs::hard_link` for every regular file. Skips files whose name
/// appears in [`REGISTRY_LOCK_FILES`] (cargo flock targets — those
/// must be per-test, not shared).
///
/// Every non-directory entry is hardlinked (`fs::hard_link` fails
// TODO(lint/shared-error-types): error type `HelperError` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// loudly on anything it cannot link); nothing is skipped silently.
///
/// # Errors
///
/// Returns the first I/O error encountered when reading `src`,
/// creating `dst` subdirectories, or hardlinking a file. Aborts the
/// walk on first error (no partial-tree completion).
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn hardlink_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating {}", dst.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    fs::create_dir_all(dst).with_context(|| format!("creating {}", dst.display()))?;
    for dir_entry in
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading source dir {}", src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        fs::read_dir(src)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading source dir {}", src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("reading source dir {}", src.display()))?
    {
        let entry =
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("iterating dir entry under {}", src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            dir_entry.with_context(|| format!("iterating dir entry under {}", src.display()))?;
        let file_name = entry.file_name();
        if let Some(name_str) = file_name.to_str()
            && REGISTRY_LOCK_FILES.contains(&name_str)
        {
            continue;
        }
        let file_type = entry
            .file_type()
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("stat'ing dir entry {}", entry.path().display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("stat'ing dir entry {}", entry.path().display()))?;
        let src_path = entry.path();
        let dst_path = dst.join(&file_name);
        if file_type.is_dir() {
            hardlink_dir_recursive(&src_path, &dst_path)?;
        } else {
            fs::hard_link(&src_path, &dst_path).with_context(|| {
                // TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "hardlinking {} → {} (same-filesystem required)",
                format!(
                    "hardlinking {} → {} (same-filesystem required)",
                    src_path.display(),
                    dst_path.display()
                )
            })?;
        }
    }
    Ok(())
}

/// Resolve the current checkout's git HEAD (full SHA) via
/// `git rev-parse HEAD` scoped to [`repo_root`].
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("running `{} --build-id`", binary.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
///
/// # Errors
///
/// Returns [`HelperError`] when the workspace root cannot be derived,
/// `git` cannot be spawned, exits non-zero, or prints non-UTF-8.
#[inline]
// TODO(lint/shared-error-types): error type `HelperError` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn current_git_head() -> Result<String, HelperError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root()?)
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(HelperError::GitSpawn)?;
    if !output.status.success() {
        return Err(HelperError::GitFailed(output.status));
    }
    let stdout = String::from_utf8(output.stdout).map_err(HelperError::GitOutputNotUtf8)?;
    // TODO(lint/no-to-string): owned-string conversion via `stdout.trim().to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    Ok(stdout.trim().to_owned())
}

/// Workspace root, derived from this crate's manifest location
/// (`<workspace>/cargo-rudzio-test-helpers` -> `<workspace>`). Used to
/// scope `git` invocations for the freshness guard.
///
/// # Errors
///
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
/// Returns [`HelperError::NoWorkspaceRoot`] when the manifest dir has
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{key}=")`; use a memory-mapped, reused-buffer, or borrowed alternative
/// no parent.
#[inline]
// TODO(lint/shared-error-types): error type `HelperError` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn repo_root() -> Result<PathBuf, HelperError> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .ok_or(HelperError::NoWorkspaceRoot)
}

/// Proves `binary` was built from the current `cargo-rudzio` sources and
/// returns its path on success.
///
/// # Why
///
/// `env!("CARGO_BIN_EXE_cargo-rudzio")` is baked into the test binary at
/// compile time and resolved against the ambient `CARGO_TARGET_DIR`. A
/// shared target dir can hand the suite a binary built from a different
/// source tree than the test source, so fixes report green against a binary
/// that never carried them. This guard fails loudly instead of letting the
/// suite exercise the wrong binary.
///
/// # Check
///
/// The binary reports a `--build-id` identity whose `source-hash` (a content
/// fingerprint of `cargo-rudzio`'s own `src/`, `build.rs`, and `Cargo.toml`,
/// stamped at compile time) matches the fingerprint of the live sources. The
/// comparison is against source content, not git HEAD: a HEAD move that does
/// not touch the sources leaves the binary legitimately fresh, while a binary
/// built from different source bytes is still rejected. Dependency sources
/// are out of scope because cargo's own fingerprint rebuilds on any
/// dependency change.
///
/// # Errors
///
/// Any failed check returns an `Err` with an actionable message; callers
/// propagate it via `?` so a stale/foreign binary aborts the test rather
/// than silently running.
#[inline]
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
pub fn assert_fresh_binary<P>(binary_path: P) -> Result<PathBuf>
where
    P: AsRef<Path>,
{
    let binary = binary_path.as_ref().to_path_buf();
    anyhow::ensure!(
        binary.is_file(),
        "cargo-rudzio binary does not exist at {}",
        binary.display()
    );

    let output = Command::new(&binary)
        .arg("--build-id")
        .output()
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("running `{} --build-id`", binary.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("running `{} --build-id`", binary.display()))?;
    anyhow::ensure!(
        output.status.success(),
        "`{} --build-id` exited {} (stderr: {}) -- the binary is stale (predates --build-id) \
         or foreign",
        binary.display(),
        output.status,
        String::from_utf8_lossy(&output.stderr).trim(),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    // `unknown` is the build script's "no content readable" sentinel, not a
    // fingerprint.
    let reported_hash =
        build_id_field(&stdout, "source-hash").filter(|hash| hash != source_fingerprint::UNKNOWN);
    let current_hash = source_fingerprint::of(&repo_root()?.join("cargo-rudzio"));

    anyhow::ensure!(
        reported_hash.as_deref() == Some(current_hash.as_str()),
        "stale/foreign cargo-rudzio binary: `{}` reports source-hash {:?} but this checkout's \
         cargo-rudzio sources fingerprint to {}. Rebuild the cargo-rudzio binary from the \
         current sources.",
        binary.display(),
        reported_hash,
        current_hash,
    );

    Ok(binary)
}

/// Extract a `key=` token from a `--build-id` line.
// TODO(lint/module-only): lib.rs and mod.rs hold module wiring only; move implementation into a dedicated module file
fn build_id_field(line: &str, key: &str) -> Option<String> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{key}=")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let prefix = format!("{key}=");
    line.split_whitespace()
        .find_map(|token| token.strip_prefix(&prefix).map(str::to_owned))
}
