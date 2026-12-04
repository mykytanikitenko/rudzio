// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
#![allow(
// TODO(lint/no-suppressions): Lint suppression via `#[allow(..)]`/`#[expect(..)]` (direct or wrapped in `cfg_attr`) is forbidden. Fix the underlying issue instead of suppressing the lint.
    unused_results,
    clippy::needless_pass_by_value,
    reason = "toml_edit's insert/push API routinely returns the previous value; CLI glue does not care about the dropped option"
)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
use std::fmt::{Result as FmtResult, Write as _};
// TODO(lint/no-std-io): forbidden `use std::io::Result as IoResult;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
use std::fs;
// TODO(lint/no-std-io): forbidden `use std::io::Result as IoResult;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
use std::io::Result as IoResult;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};

use cargo_metadata::camino::Utf8PathBuf;
use cargo_metadata::{Metadata, MetadataCommand, Package, TargetKind};
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
#[cfg(any(test, rudzio_test))]
use rudzio::common::context::{Suite, Test};
#[cfg(any(test, rudzio_test))]
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::Multithread;
use syn::meta::ParseNestedMeta;
use syn::spanned::Spanned as _;
use syn::visit_mut::{self, VisitMut};
use toml_edit::{
    Array, ArrayOfTables, DocumentMut, Formatted, InlineTable, Item, Table, Value, value,
};

/// Crate name of the aggregator package this module emits.
const AGGREGATOR_NAME: &str = "rudzio-auto-runner";
/// Verbatim helper code embedded into generated `build.rs` files for bin-bearing members.
///
/// Top-level member entries that must NOT be symlinked into the bridge dir.
///
/// They either collide with bridge-synthesised files (`Cargo.toml`,
/// `build.rs`), are noise cargo regenerates anyway (`Cargo.lock`), or
/// would be actively harmful (`target/` creates parallel-build recursion,
/// `.git/` confuses tooling that walks up).
/// `src` is excluded because the bridge populates `<bridge>/src/` as a
/// real directory containing a generated `lib.rs` (the member's lib
/// content textually concatenated with cfg(rudzio_test)-gated test +
/// helper mod declarations) plus per-entry symlinks for every other
/// child of `<member>/src/`. A blanket symlink of `<bridge>/src` →
/// `<member>/src` would make `<bridge>/src/lib.rs` read-only and
/// prevent the appended test inclusion.
const BRIDGE_SKIPLIST: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "build.rs",
    "src",
    "target",
    ".git",
];
/// Build-time stamp captured by `cargo-rudzio/build.rs` and embedded
/// into the compiled binary via `env!`. Format:
/// `<CARGO_PKG_VERSION>-<unix_epoch_seconds>`.
///
/// Hashed into [`Plan::aggregator_subdir_name`] so a freshly built
/// `cargo-rudzio` always produces a distinct aggregator directory.
/// See Bug #18 and `cargo-rudzio/build.rs` for the rationale.
const BUILD_STAMP: &str = env!("CARGO_RUDZIO_BUILD_STAMP");
/// Crate name used for the `rudzio` dependency lookup in member manifests.
const RUDZIO_DEP: &str = "rudzio";
/// Bridge-root module that a self-named member's bridge (Bug #7) emits
/// to carry `pub(crate) use crate as <member>;`.
const SELF_ALIAS_MOD: &str = "__rudzio_self_alias";

/// Source of a git-based cargo dependency reference.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum GitRef {
    /// Branch name.
    Branch(String),
    /// Specific commit revision (sha or short-sha).
    Rev(String),
    /// Tag name.
    Tag(String),
}

/// Resolved location for the `rudzio` dependency that the aggregator should emit.
///
/// Mirrors the three mutually exclusive ways cargo lets a crate reference
/// another: a local path, a git URL, or a registry version requirement.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum RudzioLocation {
    /// Git URL plus an optional branch/rev/tag pin.
    Git {
        /// Optional rev/branch/tag pin (`None` means "default branch").
        reference: Option<GitRef>,
        /// Repository URL.
        url: String,
    },
    /// Filesystem path to the crate root.
    Path(PathBuf),
    /// Registry version requirement plus an optional alternative
    /// registry name. `registry = None` means the default registry
    /// (crates.io); `registry = Some("name")` is a named alternative
    /// declared in `[registries.<name>]` in `.cargo/config.toml`.
    Version {
        /// Optional named alternative registry. The aggregator emits
        /// `registry = "<name>"` verbatim so cargo resolves the dep
        /// against the same registry the consumer declared.
        registry: Option<String>,
        /// Cargo-format version requirement string (e.g. `"=0.1.0"`,
        /// `">=1.2, <2"`).
        req: String,
    },
}

/// Manifest section a `DevDepSpec` was parsed from.
///
/// Distinguishes regular `[dependencies]` from test-only
/// `[dev-dependencies]`. Used by `build_bridge_dependencies` to elide
/// cross-bridge cycles introduced by sibling-bridge redirection: a
/// member's test-only dep on a sibling that itself bridges back is
/// safe to drop from the bridge (the aggregator already links every
/// bridged sibling, so test-time uses still resolve), whereas a
/// regular dep must remain visible to the bridge's own lib compile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Section {
    /// `[build-dependencies]` only. Collected and rendered separately
    /// from the dev/normal sections so a build script links the REAL
    /// sibling crate (not the test-only bridge) and registry/workspace
    /// entries keep their exact resolution rules.
    Build,
    /// `[dev-dependencies]` only — safe to elide as a sibling-bridge
    /// dep on the bridge crate's own `[dependencies]` table.
    DevOnly,
    /// Appears in `[dependencies]` (and possibly also
    /// `[dev-dependencies]`); must remain visible to the bridge's lib
    /// compile because the member's src tree may reference it
    /// outside test/`#[cfg(rudzio_test)]` gates.
    Regular,
}

impl Section {
    /// True when the dep ONLY came from `[dev-dependencies]`.
    #[inline]
    #[must_use]
    pub const fn is_dev_only(self) -> bool {
        matches!(self, Self::DevOnly)
    }

    /// Merge two section markers: any `Regular` occurrence wins so the
    /// final entry can never be silently dropped from the bridge.
    #[inline]
    #[must_use]
    pub const fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::DevOnly, Self::DevOnly) => Self::DevOnly,
            (Self::Build, Self::Build) => Self::Build,
            // Any cross-section or Regular-containing merge degrades to the
            // conservative marker rather than silently dropping a dep.
            _ => Self::Regular,
        }
    }
}

/// Cargo target kinds the v2 bridge does NOT link into the aggregator.
///
/// Any rudzio surface (`#[rudzio::test]` / `rudzio::suite` /
/// `rudzio_test` cfg) inside these targets is invisible to the
/// dispatcher and surfaces as a hard error from
/// `validate_no_unmounted_markers`.
///
/// `[[bin]]` is tracked under Bug #16 for structural bridge support;
/// `[[example]]` and `[[bench]]` have no active design. Until any of
/// these flips to "supported", the integrity check hard-errors
/// rather than letting the silent-fallthrough Bug #16 shape persist.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum UnmountedTargetKind {
    /// `[[bench]]` target — its compile unit is a separate
    /// executable, not linked into the aggregator.
    Bench,
    /// `[[bin]]` target — its compile unit is a separate
    /// executable, not linked into the aggregator.
    Bin,
    /// `[[example]]` target — same shape as the others above.
    Example,
}

// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
impl UnmountedTargetKind {
    /// Render as the cargo manifest section name for error messages.
    #[inline]
    #[must_use]
    // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bench => "[[bench]]",
            Self::Bin => "[[bin]]",
            Self::Example => "[[example]]",
        }
    }
}

/// Description of a single `[dev-dependencies]` (or `[dependencies]`) entry
/// pulled from a workspace member's manifest.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct DevDepSpec {
    /// Features explicitly requested by the member.
    pub features: Vec<String>,
    /// Git URL when this dep references a git repo.
    pub git: Option<String>,
    /// Optional rev/branch/tag pin associated with `git`.
    pub git_ref: Option<GitRef>,
    /// Crate name (post-rename if `package = ...` was used).
    pub name: String,
    /// `optional = true` in the member's `[dependencies]` entry.
    ///
    /// Mirrored into the bridge so `dep:X` references in the bridge's
    /// `[features]` table resolve (cargo requires the dep to be
    /// optional for `dep:` syntax to be valid).
    pub optional: bool,
    /// Filesystem path when this dep references a local crate.
    pub path: Option<PathBuf>,
    /// Optional named alternative registry (`registry = "<name>"`).
    ///
    /// `None` means the default registry (crates.io). `Some("fthm")`
    /// means the entry declared `registry = "fthm"` in the source
    /// manifest; the aggregator and bridge crates re-emit this key
    /// verbatim so cargo resolves the dep against the same registry
    /// the consumer originally pointed at. Lost-registry symptom: the
    /// generated `target/rudzio-auto-runner/Cargo.toml` strips the
    /// `registry` key, cargo defaults to crates.io, and the build
    /// breaks asymmetrically (plain `cargo test` keeps working).
    pub registry: Option<String>,
    /// The local entry name under which this dep appears, when `package = ...` renames it.
    pub rename: Option<String>,
    /// Which manifest section this dep originated from
    /// (`[dependencies]` vs `[dev-dependencies]`).
    ///
    /// Used by the bridge generator to elide cross-bridge cycles: when
    /// a member declares a sibling-bridge crate as a test-only dep,
    /// re-emitting it inside the bridge's `[dependencies]` would form
    /// a cycle with the sibling's own regular deps once
    /// sibling-bridge redirection is in effect. Dev-only sibling
    /// entries are dropped from the bridge — the aggregator's own
    /// `[dependencies]` already pulls every bridged sibling in, so the
    /// test-time path stays sound. When the same name appears in BOTH
    /// sections, the regular declaration wins (the merge collapses to
    /// `Section::Regular`).
    pub section: Section,
    /// Whether the member opted to keep cargo's `default-features = true`.
    pub uses_default_features: bool,
    /// Cargo-format version requirement string (`""` when the entry has no `version` key).
    pub version_req: String,
    /// Raw spec from the member's Cargo.toml.
    ///
    /// Used when it says `workspace = true` and we need to defer to the
    /// workspace entry.
    pub workspace_inherited: bool,
}

/// Bug #16 integrity-check marker location.
///
/// Surfaced only inside `validate_no_unmounted_markers`'s error
/// message — not a load-bearing public type beyond that path.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct MarkerLocation {
    /// Absolute path to the `.rs` file containing the marker.
    pub path: PathBuf,
    /// The cargo target kind whose compile unit owns the file.
    pub target_kind: UnmountedTargetKind,
}

/// A single `[[bin]]` target declared by a workspace member.
///
/// Captures both the bin's name (for `cargo:rustc-env=CARGO_BIN_EXE_<n>=...`
/// emissions) and the absolute path to its source file (so v2 bridges
/// can declare `[[bin]] path = "<abs>"` entries that compile the bin
/// inside the bridge crate instead of shelling out to a nested cargo).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct MemberBin {
    /// Cargo `[[bin]] name` for this target.
    pub name: String,
    /// Absolute path to the bin's source file.
    ///
    /// Typically `<manifest_dir>/src/bin/<name>.rs` or
    /// `<manifest_dir>/src/main.rs` for the default bin. Resolved from
    /// `cargo metadata`'s `target.src_path` so explicit
    /// `[[bin]] path = "..."` declarations are honoured.
    pub src_path: PathBuf,
}
// TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point

impl MemberBin {
    /// Construct a `MemberBin` with the given name and absolute source path.
    #[inline]
    #[must_use]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub const fn new(name: String, src_path: PathBuf) -> Self {
        Self { name, src_path }
    }
}

/// Generator-side description of one workspace member.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct MemberPlan {
    /// Member's `[package].authors` joined with `:` per cargo's `CARGO_PKG_AUTHORS` convention.
    ///
    /// Empty string when the member declares no authors. Cargo treats
    /// absent values as empty strings (per the
    /// `environment-variables.html#environment-variables-cargo-sets-for-crates`
    /// docs), so the bridge's `cargo:rustc-env=` mirror does the same.
    pub authors: String,
    /// `[[bin]]` targets declared by the member.
    ///
    /// Populated from `cargo metadata` (`target.kind == Bin`). Each entry
    /// carries the bin name and absolute source path so the v2 bridge
    /// can declare `[[bin]]` entries that compile the bin in-tree
    /// (replacing the legacy `expose_member_bins` shim that shelled out
    /// to a nested `cargo build --bins`).
    pub bin_targets: Vec<MemberBin>,
    /// Build-dep entries the aggregator must re-emit into the bridge's
    /// `[build-dependencies]` table so the member's forwarded build.rs
    /// (see `build_rs`) can link the crates it `use`s at build time.
    ///
    /// Collected from `[build-dependencies]` and
    /// `[target.'cfg(...)'.build-dependencies]`, kept separate from
    /// `dev_deps` because the resolution rules differ: a build-dep on a
    /// bridged sibling resolves to the REAL sibling lib (absolute path),
    /// not the test-only bridge.
    pub build_deps: Vec<DevDepSpec>,
    /// Absolute path to the member's build script, when it has one.
    ///
    /// Populated from cargo metadata's `custom-build` target
    /// (`kind == ["custom-build"]`, its `src_path`), which covers both
    /// an explicit `package.build = "..."` and cargo's default
    /// `build.rs` auto-detection; falls back to
    /// `<manifest_dir>/build.rs` when `package.build` is absent but
    /// that file exists. `None` means the member genuinely has no
    /// build script (the control case — nothing is forwarded).
    pub build_rs: Option<PathBuf>,
    /// Member's `[package].description` (empty if absent).
    pub description: String,
    /// Dev-dep entries the aggregator must re-emit so the pulled-in test sources compile.
    pub dev_deps: Vec<DevDepSpec>,
    /// Rust edition declared in the member's `[package] edition`.
    ///
    /// The bridge crate uses this so its generated manifest matches the
    /// compilation semantics of the real source tree it re-points at.
    pub edition: String,
    /// The member's own `[features]` table, mirrored verbatim into the bridge's `[features]`.
    ///
    /// So `cfg(feature = "...")` gates in member source resolve against
    /// the same universe of feature names they would under the member's
    /// own `cargo test`.
    pub features: BTreeMap<String, Vec<String>>,
    /// Opt-in from `[package.metadata.rudzio] force_bridge = true`.
    ///
    /// Forces bridge generation for a member whose own `src/**` carries
    /// no rudzio surface (`#[rudzio::test]` / `#[cfg(any(test,
    /// rudzio_test))]`). Used to bridge passthrough consumers of bridged
    /// siblings: without bridging, the consumer's path-dep on a bridged
    /// crate would link the original member alongside the bridge,
    /// producing two distinct rlibs of the same crate and trait-
    /// mismatch errors throughout the aggregator. Also bypasses the
    /// "must depend on rudzio" filter in `build_plan`, so the consumer
    /// no longer has to add a synthetic `rudzio = { ... }` dev-dep.
    pub force_bridge: bool,
    /// `true` iff the member has at least one `src/**` file with a rudzio suite or `rudzio_test` gate.
    ///
    /// Drives bridge-crate generation: the bridge exists specifically to
    /// make `[dev-dependencies]` visible to the member's src tree under
    /// `--cfg rudzio_test`, so members whose src has no rudzio surface
    /// don't need one.
    pub has_src_rudzio_suite: bool,
    /// Member's `[package].homepage` URL (empty if absent).
    pub homepage: String,
    /// `true` iff the member declares a proc-macro library (`[lib].proc-macro = true`).
    ///
    /// Per Decisions Log [E7], proc-macro members are NOT bridged in
    /// v2: cargo restricts proc-macro crates to depending only on
    /// other proc-macro / build-dep crates, so the bridge's sibling-
    /// bridge dep rule would conflict. Out of scope for v2.
    pub is_proc_macro: bool,
    /// Member's real lib crate name: the `[lib] name` override when
    /// present, otherwise cargo's normalised default lib name. Read off
    /// cargo metadata's lib target `name` (cargo already hyphen→underscore
    /// normalises the default), so a hyphenated package whose `[lib] name`
    /// differs from its package name is identified correctly.
    ///
    /// Everywhere the member's OWN crate name/ident is referenced (the
    /// bridge `[lib] name`, the `extern crate self as <ident>` /
    /// `__rudzio_self_alias` emission, `CratePathRewriter`'s
    /// `member_lib_ident`, and the aggregator's `extern crate` + dep-key)
    /// must derive from this, not `package_name`: deriving the ident from
    /// the package name leaves `use <lib_name>::…` unresolved (E0433).
    /// Bin-only members have no lib target, so this falls back to the
    /// package name.
    pub lib_name: String,
    /// Member's `[package].license` (empty if absent).
    pub license: String,
    /// Member's `[package].license-file` path (empty if absent).
    ///
    /// Forwarded verbatim from cargo metadata — relative to the member's
    /// manifest dir per cargo's convention.
    pub license_file: String,
    /// Member's `[package].links` native lib name (empty if absent).
    ///
    /// Emitted as `CARGO_MANIFEST_LINKS` for env! parity with cargo's
    /// behavior in build-script consumers.
    pub links: String,
    /// Absolute path to the member's manifest directory.
    pub manifest_dir: PathBuf,
    /// Cargo package name.
    pub package_name: String,
    /// Member's `[package].readme` path (empty if absent).
    pub readme: String,
    /// Member's `[package].repository` URL (empty if absent).
    pub repository: String,
    /// Features listed in `[package.metadata.rudzio] features = [...]`.
    ///
    /// The member's explicit opt-in for features that should be active
    /// under `cargo rudzio test` but aren't in `default`. These get
    /// unioned with the member's `default` to form the bridge's own
    /// `default` feature list.
    pub rudzio_activated_features: Vec<String>,
    /// Member's `[package].rust-version` MSRV (empty if absent).
    pub rust_version: String,
    /// Absolute path to the member's `src/lib.rs` (when `has_lib`).
    ///
    /// The bridge crate's `[lib] path` points here so cargo compiles the
    /// real source tree instead of the bridge dir.
    pub src_lib_path: Option<PathBuf>,
    /// Absolute paths to the member's integration-test source files.
    ///
    /// Every explicit `[[test]]` entry src path, INCLUDING the
    /// `tests/main.rs` shim excluded from `test_files`. The shim is the
    /// crate root that declares the `mod X;` decls its sibling test
    /// files rely on (`crate::harness`), so it must stay reachable for
    /// helper discovery even though it carries no test surface itself
    /// (Bug #10).
    pub test_entry_files: Vec<PathBuf>,
    /// Excludes its `tests/main.rs` shim.
    pub test_files: Vec<PathBuf>,
    /// Member's `[package].version` as a full semver string (e.g. `1.2.3-alpha.1+build`).
    pub version: String,
    /// Major version component of `version` as a u64 stringified for `CARGO_PKG_VERSION_MAJOR`.
    pub version_major: String,
    /// Minor version component of `version` as a u64 stringified for `CARGO_PKG_VERSION_MINOR`.
    pub version_minor: String,
    /// Patch version component of `version` as a u64 stringified for `CARGO_PKG_VERSION_PATCH`.
    pub version_patch: String,
    /// Pre-release suffix of `version` for `CARGO_PKG_VERSION_PRE` (empty when there is none).
    pub version_pre: String,
}

/// Everything the generator needs to emit the aggregator.
///
/// Extracted from `cargo metadata` plus the workspace root's Cargo.toml.
#[derive(Debug)]
#[non_exhaustive]
pub struct Plan {
    /// Members of the workspace that actually depend on rudzio AND
    /// contribute at least one integration-test source file.
    pub members: Vec<MemberPlan>,
    /// Verbatim `[profile]` table copied from the workspace root's
    /// manifest, or `None` when the root declares no profile section.
    ///
    /// Cargo honors `[profile.*]` only at the workspace root, and the
    /// aggregator is its own workspace (generated under
    /// `<target>/rudzio-auto-runner-<hash>/`). Re-emitting the user's
    /// profile table verbatim is what lets settings like
    /// `[profile.dev] panic = "abort"` reach the compiled aggregator
    /// binary — otherwise a panicking test unwinds to the runner's
    /// catch layer and reports a clean "test FAILED" exit instead of
    /// aborting (Bug #4). Bridge crates are workspace members of the
    /// aggregator, so they inherit these profiles automatically.
    pub profile: Option<Table>,
    /// Resolved `rudzio` dependency to emit in the aggregator's `[dependencies]` table.
    ///
    /// Derived from how the workspace's own members declare rudzio
    /// (path / git / version), with features unioned across every
    /// member's declaration plus `common` + `build`.
    pub rudzio_spec: RudzioSpec,
    /// Cargo's resolved `target_directory` (host's build cache root).
    pub target_directory: Utf8PathBuf,
    /// Path → version overrides keyed by dep name.
    ///
    /// Pulled from the workspace root's `[workspace.dependencies]`
    /// table. Used when a member's dev-dep entry says `workspace = true`.
    pub workspace_deps: BTreeMap<String, WorkspaceDepSpec>,
    /// Absolute path to the workspace root.
    pub workspace_root: Utf8PathBuf,
}

/// Resolved spec for the `rudzio` dependency the aggregator emits.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct RudzioSpec {
    /// Where the dep is hosted (path / git / registry version).
    pub features: Vec<String>,
    /// Resolved location.
    pub location: RudzioLocation,
    /// Whether to keep cargo's `default-features = true`.
    pub uses_default_features: bool,
}

/// Per-member resolved view of the rudzio dep used internally by [`collect_rudzio_spec`].
struct ResolvedRudzio {
    /// Cargo features unioned across all of the member's `rudzio` declarations.
    features: Vec<String>,
    /// Git URL when the resolved dep is git-hosted.
    git: Option<String>,
    /// Optional rev/branch/tag pin associated with `git`.
    git_ref: Option<GitRef>,
    /// Source member's package name (used in error messages).
    member: String,
    /// Filesystem path when the resolved dep is local.
    path: Option<PathBuf>,
    /// Optional named alternative registry observed on the rudzio
    /// declaration (or inherited from `[workspace.dependencies.rudzio]`
    /// when the member said `workspace = true`).
    registry: Option<String>,
    /// Whether the member kept cargo's `default-features = true`.
    uses_default_features: bool,
    /// Cargo version requirement when the resolved dep is registry-hosted.
    version_req: Option<String>,
}

/// `[workspace.dependencies]` entry pulled from the workspace root's manifest.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct WorkspaceDepSpec {
    /// Cargo features explicitly enabled at the workspace level.
    pub features: Vec<String>,
    /// Git URL when the workspace dep is git-hosted.
    pub git: Option<String>,
    /// Optional rev/branch/tag pin associated with `git`.
    pub git_ref: Option<GitRef>,
    /// Real package name when the workspace dep is renamed via
    /// `package = "..."`. `None` means the entry name is the package name.
    pub package: Option<String>,
    /// Filesystem path when the workspace dep is local.
    pub path: Option<PathBuf>,
    /// Optional named alternative registry (`registry = "<name>"`).
    ///
    /// `None` means the default registry; `Some("fthm")` propagates to
    /// every member declaring this dep via `workspace = true`, so the
    /// aggregator's regenerated dep table keeps the same registry
    /// attribution the consumer's workspace originally declared.
    pub registry: Option<String>,
    /// Whether to keep cargo's `default-features = true`.
    pub uses_default_features: bool,
    /// Registry version requirement (when present).
    pub version_req: Option<String>,
}

/// `syn::visit_mut::VisitMut` walker for [`rewrite_crate_paths`].
///
/// Performs two rewrites:
///
/// 1. **`crate::<helper>::*` → `crate::<synth>::*`** — helpers get
///    synthetic crate-root names so multiple test binaries can
///    declare `mod common;` against distinct files without
///    collision.
/// 2. **`super::<member>::*` → `<member>::*`** — pre-v2 test source
///    referenced the member crate via `super::<member>::...` because
///    cargo integration-test binaries add `extern crate <member>;`
///    as an explicit crate-root item, so the qualified path
///    resolves. Under v2 the bridge instead has
///    `extern crate self as <member>;` which is a PRELUDE entry, not
///    an item; `super::<member>::X` then fails because `<member>` is
///    not an explicit item one level up from `mod tests`. Stripping
///    the redundant `super::` leaves `<member>::X` which resolves
///    via the bridge's prelude entry. Equivalent for stock cargo
///    too: at the integration-test binary's crate root,
///    `<member>::X` works directly via cargo's implicit extern
///    crate, so dropping `super::` is semantically neutral.
/// 3. **`::<member>::*` → `crate::*`** (only when `self_named_member`
///    is set) — a member whose own `src/lib.rs` already declares a
///    root-level item named `<member>` cannot take the bridge's
///    `extern crate self as <member>;` prelude entry (it collides,
///    E0260). Bare `<member>::*` paths resolve through the
///    `use crate::__rudzio_self_alias::*;` glob that
///    [`inject_self_alias_glob`] adds to every proxied module, which
///    also covers paths inside macro bodies and invocations. A path
///    spelled `::<member>::*` names the extern prelude explicitly and
///    bypasses that glob, so it is rewritten to `crate::*`: the
///    bridge's crate root IS the member's lib root.
struct CratePathRewriter<'helpers> {
    /// `helper_name -> synth_name` substitution table.
    helpers: &'helpers BTreeMap<String, String>,
    /// The member's lib identifier (= `member.lib_ident()`).
    ///
    /// Used to detect the `super::<member>::*` pattern and strip the
    /// `super::` prefix so the path resolves via the bridge's
    /// `extern crate self as <member>` prelude entry.
    member_lib_ident: &'helpers str,
    /// When `true`, rewrite a leading `::<member>::*` path/use to
    /// `crate::*`. Set when the member's own `src/lib.rs` already
    /// declares a root-level item named `<member>` (Bug #7), so the
    /// bridge carries no extern-prelude entry for `<member>`.
    self_named_member: bool,
}

impl VisitMut for CratePathRewriter<'_> {
    fn visit_item_use_mut(&mut self, i: &mut syn::ItemUse) {
        // `use ::<member>::..` → `use crate::..` (`::crate` is not
        // valid Rust, so the leading `::` goes too).
        if self.self_named_member
            && i.leading_colon.is_some()
            && let syn::UseTree::Path(path) = &mut i.tree
            && path.ident == self.member_lib_ident
        {
            path.ident = syn::Ident::new("crate", path.ident.span());
            i.leading_colon = None;
        }
        visit_mut::visit_item_use_mut(self, i);
    }

    fn visit_path_mut(&mut self, i: &mut syn::Path) {
        use syn::punctuated::Punctuated;
        // `::<member>::..` in expression/type position: same rewrite,
        // dropping the leading `::`.
        if self.self_named_member
            && i.leading_colon.is_some()
            && i.segments.len() > 1
            && let Some(head) = i.segments.first_mut()
            && head.ident == self.member_lib_ident
        {
            let span = head.ident.span();
            head.ident = syn::Ident::new("crate", span);
            i.leading_colon = None;
        }
        if i.leading_colon.is_none() {
            // Member-prelude rewrite: `super::<member>::*` → `<member>::*`.
            // Detection requires at least 2 segments (`super`, `<member>`);
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `i.segments.iter().skip(1).cloned().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
            // any tail (`::shared::SharedTest`) is preserved verbatim.
            if let (Some(head), Some(second)) = (i.segments.first(), i.segments.get(1))
                && head.ident == "super"
                && second.ident == self.member_lib_ident
            {
                let tail: Punctuated<syn::PathSegment, syn::Token![::]> =
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `i.segments.iter().skip(1).cloned().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
                    i.segments.iter().skip(1).cloned().collect();
                i.segments = tail;
                // TODO(lint/no-to-string): owned-string conversion via `second.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            }
            // Helper-name rewrite: `crate::<helper>::*` → `crate::<synth>::*`.
            // Match the first two segments via `get(...)` so the indexing
            // is clippy-clean even without `.len()` guards.
            if let (Some(head), Some(second)) = (i.segments.first(), i.segments.get(1))
                && head.ident == "crate"
            {
                // TODO(lint/no-to-string): owned-string conversion via `second.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                let second_ident = second.ident.to_string();
                if let Some(synth) = self.helpers.get(&second_ident) {
                    let span = second.ident.span();
                    if let Some(second_mut) = i.segments.get_mut(1) {
                        second_mut.ident = syn::Ident::new(synth, span);
                    }
                }
            }
        }
        visit_mut::visit_path_mut(self, i);
    }

    fn visit_use_tree_mut(&mut self, i: &mut syn::UseTree) {
        if let syn::UseTree::Path(use_path) = i
            && use_path.ident == "crate"
        {
            // The `use crate::*` head — rewrite the first ident of
            // the sub-tree (which is the helper name we care about)
            // when it appears in our substitution table. Glob (`*`)
            // and bare group (`{...}`) variants are handled by
            // recursing into nested entries via the default walker.
            rewrite_first_use_tree_ident(&mut use_path.tree, self.helpers);
        }
        visit_mut::visit_use_tree_mut(self, i);
    }
}

/// Container for the standard `CARGO_PKG_*` / `CARGO_MANIFEST_LINKS` strings
/// read off a `cargo_metadata::Package`. Lets [`build_member_plan`] hand
/// the package's metadata facets to its sub-helpers without exploding
/// argument counts (`build_member_plan` would otherwise pass nine
/// separate strings to every sub-helper).
struct PackageMetadataFields {
    /// `CARGO_PKG_AUTHORS` value (`pkg.authors` joined with `:`).
    authors: String,
    /// `CARGO_PKG_DESCRIPTION` value (empty when absent).
    description: String,
    /// `CARGO_PKG_HOMEPAGE` value (empty when absent).
    homepage: String,
    /// `CARGO_PKG_LICENSE` value (empty when absent).
    license: String,
    /// `CARGO_PKG_LICENSE_FILE` value (empty when absent).
    license_file: String,
    /// `CARGO_MANIFEST_LINKS` value (empty when absent).
    links: String,
    /// `CARGO_PKG_README` value (empty when absent).
    readme: String,
    /// `CARGO_PKG_REPOSITORY` value (empty when absent).
    repository: String,
    /// `CARGO_PKG_RUST_VERSION` value (empty when absent).
    rust_version: String,
}

/// Container for the `CARGO_PKG_VERSION*` family read off a
/// `cargo_metadata::Package`. Bundled the same way as
/// [`PackageMetadataFields`] so the bridge build.rs emitter receives a
/// single struct instead of five sibling strings.
struct PackageVersionFields {
    /// `CARGO_PKG_VERSION` value (full semver string).
    version: String,
    /// `CARGO_PKG_VERSION_MAJOR` value.
    version_major: String,
    /// `CARGO_PKG_VERSION_MINOR` value.
    version_minor: String,
    /// `CARGO_PKG_VERSION_PATCH` value.
    version_patch: String,
    /// `CARGO_PKG_VERSION_PRE` value (empty when there is no pre-release).
    version_pre: String,
}

/// Per-test-binary state for the source-rewrite pass. One per
/// `[[test]]` entry across the workspace.
#[derive(Clone, Debug)]
struct TestBinaryProxy {
    /// Stable id derived from `<member_pkg> + <test_root_dir_name>`,
    /// used both as the proxy directory name under
    /// `<out>/src/proxies/<id>/` and as the prefix segment in every
    /// synthesised helper-mod name. Sanitised to a Rust identifier.
    binary_id: String,
    /// Per-helper proxy entries the bridge's `src/lib.rs` mounts as
    /// `#[path = "<proxy_path>"] mod <synth_name>;` under
    /// `cfg(rudzio_test)`. Each tuple is
    /// `(synth_name, absolute_proxy_path_under_bridge_src)`.
    helper_mods: Vec<(String, PathBuf)>,
    /// `(helper_name, synth_name)` lookup the syn rewriter uses to
    /// detect-and-redirect `crate::<helper>` paths inside source
    /// files belonging to this binary.
    helper_synth_lookup: BTreeMap<String, String>,
    /// `true` when the member's own `src/lib.rs` already declares a
    /// root-level item named `member_lib_ident` (e.g. a crate named
    /// `project` whose lib.rs says `mod project;`). Such a member
    /// cannot take the bridge's
    /// `#[cfg(rudzio_test)] extern crate self as <name>;` prelude
    /// entry because it collides with that item (E0260). When set,
    /// the bridge skips the self-alias and `rewrite_crate_paths`
    /// rewrites `<member_lib_ident>::` → `crate::` in this binary's
    /// proxy sources.
    member_has_self_named_root: bool,
    /// Member's lib identifier (= `member.lib_ident()`).
    ///
    /// Used by the syn rewriter to strip `super::<member>::` prefixes
    /// off paths in the original test source. See
    /// `CratePathRewriter`'s docs for the rationale.
    member_lib_ident: String,
    /// Absolute path the proxy of the test root mod.rs ends up at
    /// (`<bridge>/src/proxies/<binary_id>/<test_file>`). The bridge
    /// `src/lib.rs` mounts it as
    /// `#[path = "<proxy_test_root>"] mod __rudzio_test_<binary_id>;`
    /// under `cfg(rudzio_test)`.
    proxy_test_root: PathBuf,
    /// Original test-root entry point (`tests/<name>/mod.rs`).
    test_root: PathBuf,
    /// Test-root's parent directory — used as the strip-prefix when
    /// computing relative paths for proxy emission.
    test_root_dir: PathBuf,
}

/// State of a `#[cfg(...)]` attribute that mentions `test` positively.
///
/// Returned by [`find_test_cfg_attr_state`] when a mod's attribute
/// list contains a `cfg` gate involving `test` outside any `not(...)`.
/// The two-state distinction (`is_broadened` true/false) drives the
/// cfg-test migration warning emitted by
/// [`scan_items_for_unbroadened_cfg_test_mods`].
struct TestCfgState<'attr> {
    /// The originating attribute, so callers can cite its source span.
    attr: &'attr syn::Attribute,
    /// `true` when the cfg ALSO mentions `rudzio_test` positively
    /// (i.e. the gate is broadened to include rudzio's build).
    is_broadened: bool,
}
// TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point

impl DevDepSpec {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    /// Construct a default `DevDepSpec` keyed only by name.
    ///
    /// All other fields are zero-valued (`uses_default_features = true`)
    /// matching cargo's own dev-dep defaults. Use direct field
    /// assignment to populate the rest.
    #[inline]
    #[must_use]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub const fn new(name: String) -> Self {
        Self {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            features: Vec::new(),
            git: None,
            git_ref: None,
            name,
            optional: false,
            path: None,
            registry: None,
            rename: None,
            section: Section::Regular,
            uses_default_features: true,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            version_req: String::new(),
            workspace_inherited: false,
        }
    }
}

impl MemberPlan {
    /// `true` iff the member declares a `[lib]` (or implicit `src/lib.rs`)
    /// target.
    ///
    /// Derived from `src_lib_path`: a populated `src_lib_path` is the
    /// single source of truth for "lib present" in `MemberPlan`.
    /// Eliminating the legacy `has_lib` bool kept `MemberPlan` under
    /// clippy's `struct_excessive_bools` threshold without losing any
    /// per-member information.
    #[inline]
    #[must_use]
    pub const fn has_lib(&self) -> bool {
        self.src_lib_path.is_some()
    }

    /// The member's lib crate identifier: `lib_name` sanitised to a Rust
    /// identifier (`-` → `_`). This is the name the member's own lib is
    /// referred to by in source, honouring a `[lib] name` override.
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    #[inline]
    #[must_use]
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    pub fn lib_ident(&self) -> String {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        crate_name_to_ident(&self.lib_name)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    }

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    /// Construct a `MemberPlan` with empty / default fields except for the package name and manifest dir.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    ///
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    /// The remaining fields are populated via direct assignment by the
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    /// generator (and by tests) after construction.
    #[inline]
    #[must_use]
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub fn new(package_name: String, manifest_dir: PathBuf) -> Self {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        Self {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            authors: String::new(),
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            bin_targets: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            build_deps: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            build_rs: None,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            description: String::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            dev_deps: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            edition: String::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            features: BTreeMap::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            force_bridge: false,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            has_src_rudzio_suite: false,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            homepage: String::new(),
            is_proc_macro: false,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            license: String::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            license_file: String::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            links: String::new(),
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            lib_name: package_name.clone(),
            manifest_dir,
            package_name,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            readme: String::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            repository: String::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            rudzio_activated_features: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            rust_version: String::new(),
            src_lib_path: None,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            test_files: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            test_entry_files: Vec::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            version: String::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            version_major: String::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            version_minor: String::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            version_patch: String::new(),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            version_pre: String::new(),
        }
    }
}

impl Plan {
    /// Per-consumer-workspace aggregator subdirectory name.
    ///
    /// Returns `<AGGREGATOR_NAME>-<hash>` where `<hash>` is a stable
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    /// 64-bit FNV-1a digest of the workspace root path. Two
    /// invocations against the SAME consumer workspace get the same
    /// suffix (so cache reuse works); invocations against DIFFERENT
    /// consumer workspaces get different suffixes.
    ///
    /// This is the cornerstone of parallel-invocation safety: when N
    /// concurrent `cargo rudzio test` invocations share one
    /// `CARGO_TARGET_DIR` (e.g. CI matrix, monorepo dev shell with
    /// `CARGO_TARGET_DIR=$HOME/.cache/cargo`), each invocation writes
    /// to its own per-workspace subdir, so they never clobber each
    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    /// other's `Cargo.toml` / `build.rs` / `members/` state.
    ///
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{AGGREGATOR_NAME}-{workspace_hash:016x}-{stamp_hash:016x}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    /// FNV-1a is chosen over `std::collections::hash_map::DefaultHasher`
    /// for stability across rustc releases: cargo's incremental
    /// caching relies on the subdir name being identical from one
    /// invocation to the next, even after the toolchain updates.
    /// FNV-1a is a fixed, specified algorithm; `DefaultHasher` is
    /// explicitly documented as unstable across releases.
    #[inline]
    #[must_use]
    pub fn aggregator_subdir_name(&self) -> String {
        // FNV-1a 64-bit. Inlined twice (once per input) rather than
        // factored into a helper because the workspace's item-ordering
        // lints would force a free-function helper into the file's
        // tail alongside hundreds of unrelated fns, hurting locality.
        //
        // The hash is intentionally stable across rustc releases
        // (`std::collections::hash_map::DefaultHasher` is not): cargo's
        // incremental caching relies on the subdir name being identical
        // from one invocation to the next, even after the toolchain
        // updates.
        const FNV_OFFSET_64: u64 = 0xcbf2_9ce4_8422_2325;
        const FNV_PRIME_64: u64 = 0x0000_0100_0000_01b3;
        let mut workspace_hash: u64 = FNV_OFFSET_64;
        for byte in self.workspace_root.as_str().as_bytes() {
            workspace_hash ^= u64::from(*byte);
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![crate_name_to_ident(AGGREGATOR_NAME)]`; use a memory-mapped, reused-buffer, or borrowed alternative
            workspace_hash = workspace_hash.overflowing_mul(FNV_PRIME_64).0;
        }
        // Bug #18: hashing `BUILD_STAMP` into the subdir name ensures
        // a fresh `cargo-rudzio` binary produces a fresh aggregator
        // directory, so cargo's fingerprinter cannot skip the relink
        // on byte-identical generated source. See `build.rs` for the
        // stamp shape.
        let mut stamp_hash: u64 = FNV_OFFSET_64;
        for byte in BUILD_STAMP.as_bytes() {
            stamp_hash ^= u64::from(*byte);
            // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
            stamp_hash = stamp_hash.overflowing_mul(FNV_PRIME_64).0;
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{AGGREGATOR_NAME}-{workspace_hash:016x}-{stamp_hash:016x}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        format!("{AGGREGATOR_NAME}-{workspace_hash:016x}-{stamp_hash:016x}")
    }

    /// Default output directory for the generated aggregator crate.
    ///
    /// Joins the resolved `target_directory` (the host's effective
    /// `CARGO_TARGET_DIR`) with [`Self::aggregator_subdir_name`]. The
    /// resulting per-consumer-workspace path keeps parallel
    /// invocations against distinct workspaces isolated even when the
    /// user has a single shared `CARGO_TARGET_DIR` set.
    /// Crate names (rustc `--crate-name` values) the aggregator build
    /// produces that `cargo llvm-cov show-env` cannot know about.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("lib{}", crate_name_to_ident(&member.package_name))`; use a memory-mapped, reused-buffer, or borrowed alternative
    ///
    /// `show-env` computes `__CARGO_LLVM_COV_RUSTC_WRAPPER_CRATE_NAMES`
    /// from the *user* workspace's members and their targets. The
    /// aggregator's runner binary (`rudzio-auto-runner`) and every
    /// per-bin bridge lib (`<bin>_rudzio_bridge_lib`) do not exist in
    /// that workspace, so the coverage rustc wrapper never instruments
    /// them. Without the runner being instrumented no `-lprofiler-rt` is
    /// linked into the final binary and no `.profraw` is ever emitted.
    /// Callers append these names to the wrapper crate list before
    /// spawning the inner aggregator cargo build.
    #[inline]
    #[must_use]
    pub fn coverage_crate_names(&self) -> Vec<String> {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![crate_name_to_ident(AGGREGATOR_NAME)]`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut names = vec![crate_name_to_ident(AGGREGATOR_NAME)];
        for member in &self.members {
            for bin in collect_bridged_bin_targets(member) {
                names.push(bin_bridge_lib_ident(member, bin));
            }
        }
        names.sort();
        names.dedup();
        names
    }

    /// File stem (crate-name form) under which the aggregator runner binary
    /// should be exposed so `cargo llvm-cov report` collects it as an object.
    ///
    /// The report's object collector matches stems against workspace member
    /// names (`^(lib)?<member>(-[0-9a-f]+)?$`); the runner
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    /// (`rudzio_auto_runner`) is not one, so it copies itself next to itself
    /// under the first member's underscored package name. The `lib` prefix
    /// keeps the exposed copy distinct from a same-named member `[[bin]]`
    /// (which a bare `<member>` stem would clobber) while still matching the
    /// collector. `None` only when the plan has no members (nothing to cover).
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    #[inline]
    #[must_use]
    pub fn coverage_object_name(&self) -> Option<String> {
        self.members
            .first()
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("lib{}", crate_name_to_ident(&member.package_name))`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            .map(|member| format!("lib{}", crate_name_to_ident(&member.package_name)))
    }

    /// `(from, to)` pairs for `--remap-path-prefix` flags mapping each
    /// generated bridge directory back to its member's real manifest
    /// directory.
    ///
    /// A bridge compiles the member's source under the bridge's own
    /// directory (`<out>/members/<member>/src/lib.rs` is a copy, sibling
    /// modules are symlinked), so the coverage data records the
    /// bridge-local paths. Remapping them to the member's real directory
    /// is what makes `cargo llvm-cov report` attribute line coverage to
    /// the member's actual `src/` files instead of the transient
    /// aggregator copies (which the default ignore-filename-regex hides
    /// because they live under the target dir).
    ///
    /// The `from` side is RELATIVE to the aggregator workspace root
    /// (`members/<bridge_dir>`, not `<out>/members/<bridge_dir>`): cargo
    /// invokes rustc from the workspace root and hands it the bridge
    /// source as a workspace-root-relative path, so the source-based
    /// coverage mapping records `members/<bridge_dir>/src/lib.rs` (not an
    /// absolute path). An absolute `--remap-path-prefix` therefore never
    /// matches the coverage mapping — it only remaps the (irrelevant)
    /// debug-info path — and `cargo llvm-cov report` is left attributing
    /// coverage to the transient bridge copy. The relative prefix is what
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    /// actually rewrites the coverage mapping back onto the member's real
    /// `src/` files.
    #[inline]
    #[must_use]
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `excluded.iter().map(String::as_str).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    pub fn coverage_remap_prefixes(&self) -> Vec<(PathBuf, PathBuf)> {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut pairs = Vec::new();
        for member in &self.members {
            if bridge_applies_to(member) {
                pairs.push((
                    PathBuf::from("members").join(bridge_dir_name(member)),
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    member.manifest_dir.clone(),
                ));
            }
            for bin in collect_bridged_bin_targets(member) {
                pairs.push((
                    PathBuf::from("members").join(bin_bridge_dir_name(member, bin)),
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    member.manifest_dir.clone(),
                    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
                ));
            }
        }
        pairs
    }

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    #[inline]
    #[must_use]
    pub fn default_output_dir(&self) -> PathBuf {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        PathBuf::from(self.target_directory.as_std_path()).join(self.aggregator_subdir_name())
    }

    /// Drop every member whose `package_name` matches one of `excluded`.
    ///
    /// Mirrors cargo's `--exclude`: exact name match against the Cargo
    /// package name. Excludes that don't match any current member are
    /// silently ignored (cargo behaves the same way).
    ///
    /// # Errors
    ///
    /// Returns an error when the exclusion would empty the plan — this
    /// usually means the user paired `--exclude` with a too-narrow
    /// `-p` set; surfacing it is friendlier than a silent "0 tests" run.
    #[inline]
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    pub fn exclude_packages(&mut self, excluded: &[String]) -> Result<()> {
        if excluded.is_empty() {
            return Ok(());
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `excluded.iter().map(String::as_str).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        let unwanted: BTreeSet<&str> = excluded.iter().map(String::as_str).collect();
        self.members
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            .retain(|member| !unwanted.contains(member.package_name.as_str()));
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `packages.iter().map(String::as_str).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        if self.members.is_empty() {
            let shown = excluded.join(", ");
            bail!(
                "excluded every rudzio crate from the plan via --exclude {shown} \
                 (check the names, or pair with -p to keep something)"
            );
        }
        Ok(())
    }

    /// Construct an empty `Plan` keyed by workspace root, target directory, and rudzio spec.
    #[inline]
    #[must_use]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub const fn new(
        workspace_root: Utf8PathBuf,
        target_directory: Utf8PathBuf,
        // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
        rudzio_spec: RudzioSpec,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `roots .iter()
    ) -> Self {
        Self {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            members: Vec::new(),
            rudzio_spec,
            target_directory,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            workspace_deps: BTreeMap::new(),
            profile: None,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `roots .iter()
            workspace_root,
        }
        // TODO(lint/no-to-string): owned-string conversion via `root.display().to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    }

    /// Restrict the plan to members at or under any path in `roots`.
    ///
    /// Drop every member whose manifest dir is not at-or-under any of
    /// `roots` (recursive: a member at `roots[i]/sub/sub` still matches).
    /// Returns `Err` if no member survives — saves the user from a silent
    /// "0 tests" run when their path typo'd.
    ///
    /// Drop every member whose `package_name` doesn't match one of
    /// `packages`. Match is exact string equality against the Cargo
    /// package name (the hyphenated form, as `cargo -p` accepts).
    ///
    /// # Errors
    ///
    /// Returns an error when no remaining member's package name appears
    /// in `packages` — typically because the user typo'd a name or the
    /// requested package isn't in the rudzio dep graph.
    #[inline]
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    pub fn restrict_to_packages(&mut self, packages: &[String]) -> Result<()> {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `packages.iter().map(String::as_str).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        let wanted: BTreeSet<&str> = packages.iter().map(String::as_str).collect();
        self.members
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            .retain(|member| wanted.contains(member.package_name.as_str()));
        if self.members.is_empty() {
            let shown = packages.join(", ");
            bail!(
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `wanted.iter().map(String::as_str).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
                "no rudzio crates match package(s): {shown} (check the name, or run \
                 `cargo rudzio test --list` against the workspace to see what's available)"
            );
        }
        Ok(())
    }

    /// # Errors
    ///
    /// Returns an error when no remaining member matches any of `roots`.
    #[inline]
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    pub fn restrict_to_paths(&mut self, roots: &[PathBuf]) -> Result<()> {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `roots .iter()
        let abs_roots: Vec<PathBuf> = roots
            .iter()
            .map(|root| canonicalize_or_keep(root))
            .collect();
        self.members.retain(|member| {
            let abs = canonicalize_or_keep(&member.manifest_dir);
            member_under_any_root(&abs, &abs_roots)
        });
        if self.members.is_empty() {
            // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `roots .iter()
            let shown = roots
                .iter()
                // TODO(lint/no-to-string): owned-string conversion via `root.display().to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                .map(|root| root.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            bail!("no rudzio crates found at-or-under: {shown}");
        }
        Ok(())
    }

    /// Restrict every member's `test_files` to those whose `[[test]]`
    /// binary name appears in `wanted`. Members left with zero
    /// surviving `test_files` are dropped from the plan.
    ///
    /// Matches a `test_file` against `wanted` by computing the
    /// `[[test]] name` cargo would assign: the immediate parent
    /// directory's name for `mod.rs` / `main.rs` / `lib.rs`
    /// entries, otherwise the file stem. Same convention as
    /// `inner_module_ident_for` uses for module-ident derivation.
    ///
    /// # Errors
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    ///
    /// Returns an error when `wanted` is non-empty but no test
    /// binary survives — typically a typo in the `--test <name>`
    /// argument.
    #[inline]
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    pub fn restrict_to_test_binaries(&mut self, wanted: &[String]) -> Result<()> {
        if wanted.is_empty() {
            return Ok(());
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `wanted.iter().map(String::as_str).collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        let wanted_set: BTreeSet<&str> = wanted.iter().map(String::as_str).collect();
        for member in &mut self.members {
            member.test_files.retain(|file| {
                let name = test_binary_name_for(file);
                wanted_set.contains(name.as_str())
            });
        }
        self.members.retain(|member| !member.test_files.is_empty());
        if self.members.is_empty() {
            let shown = wanted.join(", ");
            bail!(
                "no rudzio `[[test]]` binaries match `--test {shown}` (check the name, or run \
                 without `--test` to see what's available)"
            );
        }
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        Ok(())
    }
}

impl RudzioSpec {
    /// Construct a `RudzioSpec` from its three required fields.
    #[inline]
    // TODO(lint/shared-error-types): error type `Plan` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
    #[must_use]
    // TODO(lint/no-new): construct through `TryFrom` (fallible) or `From` (infallible) so construction one conventional entry point
    pub const fn new(
        location: RudzioLocation,
        features: Vec<String>,
        uses_default_features: bool,
    ) -> Self {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        Self {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            features,
            location,
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `metadata.workspace_members.iter().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
            uses_default_features,
        }
    }
}

impl WorkspaceDepSpec {
    /// Construct an empty `WorkspaceDepSpec`.
    ///
    /// All fields default to empty; `uses_default_features` matches
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `pkg .dependencies
    /// cargo's own true default. Renamed from `new` to `empty` per
    /// P-1 so the workspace doesn't trip clippy's `new_without_default`
    /// lint (P-1 forbids `Default` impls workspace-wide).
    #[inline]
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "loading `[package.metadata.rudzio].force_bridge` from {}",
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            features: Vec::new(),
            git: None,
            git_ref: None,
            path: None,
            package: None,
            registry: None,
            uses_default_features: true,
            version_req: None,
        }
    }
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
}

/// Pure helper: is `member_dir` at-or-under any path in `roots`?
///
/// Both sides are expected to be already-canonicalized absolute paths so
/// comparison is component-wise. Lifted out of
/// [`Plan::restrict_to_paths`] so it's testable without touching the
/// filesystem.
#[inline]
#[must_use]
pub fn member_under_any_root(member_dir: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| member_dir.starts_with(root))
}

/// Canonicalize `path`, falling back to the input when the OS call fails.
fn canonicalize_or_keep(path: &Path) -> PathBuf {
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    path.to_path_buf()
}

/// Reconcile the workspace's `cargo metadata` output into a `Plan` for the generator.
// TODO(lint/shared-error-types): error type `Plan` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
fn build_plan(metadata: &Metadata) -> Result<Plan> {
    let workspace_root_std = metadata.workspace_root.as_std_path();
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let workspace_deps =
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        read_workspace_deps(workspace_root_std).context("reading workspace root Cargo.toml")?;
    let profile =
        read_workspace_profiles(workspace_root_std).context("reading workspace root Cargo.toml")?;

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut members: Vec<MemberPlan> = Vec::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut runtime_features: BTreeSet<String> = BTreeSet::new();

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `metadata.workspace_members.iter().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    let member_ids: BTreeSet<_> = metadata.workspace_members.iter().collect();
    for pkg in &metadata.packages {
        if !member_ids.contains(&pkg.id) {
            continue;
        }
        // Must depend on rudzio somewhere (normal or dev). The opt-in
        // `[package.metadata.rudzio] force_bridge = true` bypasses this
        // gate so passthrough consumers of bridged siblings don't have
        // to add a synthetic rudzio dev-dep just to be eligible.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `pkg .dependencies
        let rudzio_deps: Vec<_> = pkg
            .dependencies
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            .iter()
            .filter(|dep| dep.name == RUDZIO_DEP)
            .collect();
        let force_bridge =
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `members .iter()
            load_rudzio_force_bridge(pkg.manifest_path.as_std_path()).with_context(|| {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "loading `[package.metadata.rudzio].force_bridge` from {}",
                format!(
                    "loading `[package.metadata.rudzio].force_bridge` from {}",
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `members .iter()
                    pkg.manifest_path.as_std_path().display()
                )
            })?;
        if rudzio_deps.is_empty() && !force_bridge {
            continue;
        }
        for rdep in &rudzio_deps {
            for feat in &rdep.features {
                if feat.starts_with("runtime-") {
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    let _newly_inserted: bool = runtime_features.insert(feat.clone());
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                }
            }
        }

        if let Some(plan) = build_member_plan(pkg)? {
            members.push(plan);
        }
    }

    // Bug #5: enumerate rudzio-using path-dep members reachable from
    // workspace members, so `cargo rudzio test -p <name>` matches the
    // FULL set of crates the aggregator actually pulls in — not just
    // the direct `[workspace] members = [...]` entries. Transitive
    // path-deps that live in a sibling workspace (e.g. an outer ws
    // dev-depending on an inner ws's crate via `path = "../../inner/x"`)
    // appear in the aggregator's runtime test set but were invisible
    // to `-p` filtering before this pass.
    extend_with_transitive_path_dep_members(&mut members, &mut runtime_features)?;

    members.sort_by(|left, right| left.package_name.cmp(&right.package_name));

    let initial_spec = collect_rudzio_spec(&members, &workspace_deps, workspace_root_std)
        .context("deriving rudzio dependency spec for the aggregator")?;
    let rudzio_spec = inject_required_features(initial_spec, &runtime_features);

    Ok(Plan {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        workspace_root: metadata.workspace_root.clone(),
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        target_directory: metadata.target_directory.clone(),
        members,
        rudzio_spec,
        workspace_deps,
        profile,
    })
}

/// Walk every member's `dev_deps` for path entries. For each
/// path-dep whose manifest declares a rudzio dependency (or
/// `force_bridge`), build a `MemberPlan` and append it to `members`.
/// Recursive: a transitive path-dep's own path-deps get walked too.
/// Cycle-safe via the canonical-path visited set seeded with the
/// existing members' manifest dirs.
///
/// # Errors
///
/// Returns an error when running `cargo metadata --no-deps` on a
// TODO(lint/no-implicit-alloc): implicit heap allocation via `pkg .dependencies
/// transitive path-dep's manifest fails (malformed manifest,
/// missing file). Read failures on the manifest path itself are
/// non-fatal: a path-dep pointing at a missing dir is skipped so
/// the outer plan still builds.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn extend_with_transitive_path_dep_members(
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "loading `[package.metadata.rudzio].force_bridge` from {}",
    members: &mut Vec<MemberPlan>,
    runtime_features: &mut BTreeSet<String>,
) -> Result<()> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `members .iter()
    let mut visited: BTreeSet<PathBuf> = members
        .iter()
        .map(|member| canonicalize_or_keep(member.manifest_dir.as_path()))
        .collect();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `members .iter()
    let mut frontier: VecDeque<PathBuf> = members
        .iter()
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .flat_map(|member| member.dev_deps.iter())
        .filter_map(|dep| {
            dep.path
                .as_ref()
                .map(|raw_path| canonicalize_or_keep(raw_path))
        })
        .filter(|path| !visited.contains(path))
        .collect();
    while let Some(path_dep_dir) = frontier.pop_front() {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        if !visited.insert(path_dep_dir.clone()) {
            continue;
        }
        let manifest = path_dep_dir.join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let Ok(sub_metadata) = MetadataCommand::new()
            .manifest_path(&manifest)
            .no_deps()
            .exec()
        else {
            continue;
        };
        for pkg in &sub_metadata.packages {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `pkg.targets .iter()
            let pkg_manifest = pkg.manifest_path.as_std_path().to_path_buf();
            let Some(pkg_parent) = pkg_manifest.parent() else {
                continue;
            };
            let canon_pkg_dir = canonicalize_or_keep(pkg_parent);
            // Only process the specific package whose manifest_dir
            // matches the path-dep target. The sub-metadata may
            // include sibling members of an inner workspace; we
            // don't want to silently inherit ALL of them — only
            // the one the outer workspace explicitly path-deps.
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            if canon_pkg_dir != path_dep_dir {
                continue;
            }
            // The `rudzio` framework itself is never a *rudzio-using*
            // member, so it must not be bridged when it is reached as a
            // transitive path-dep (an outer consumer path-depending on
            // the rudzio repo). Its in-crate dogfood self-dev-dep
            // (`rudzio = { path = "." }` in the root manifest) would
            // otherwise satisfy the `dep.name == RUDZIO_DEP` filter
            // below and cause a bridge to be generated for the rudzio
            // crate — whose `anyhow = { workspace = true }` then cannot
            // resolve against the outer consumer's root manifest, and
            // the whole `cargo rudzio test` run dies before any test
            // runs. When rudzio is a *workspace member* (the rudzio
            // repo dogfooding itself) it is already added by
            // `build_plan`'s workspace-member loop, and
            // `aggregator_rudzio_inline_table` routes its dep through
            // the bridge — this guard only suppresses the transitive
            // path-dep case.
            if pkg.name == RUDZIO_DEP {
                continue;
            }
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `pkg .dependencies
            let rudzio_deps: Vec<_> = pkg
                .dependencies
                .iter()
                .filter(|dep| dep.name == RUDZIO_DEP)
                .collect();
            let force_bridge = load_rudzio_force_bridge(&pkg_manifest).with_context(|| {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "loading `[package.metadata.rudzio].force_bridge` from {}",
                format!(
                    "loading `[package.metadata.rudzio].force_bridge` from {}",
                    pkg_manifest.display()
                )
            })?;
            if rudzio_deps.is_empty() && !force_bridge {
                continue;
            }
            for rdep in &rudzio_deps {
                for feat in &rdep.features {
                    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                    if feat.starts_with("runtime-") {
                        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                        let _newly_inserted: bool = runtime_features.insert(feat.clone());
                    }
                }
            }
            if let Some(plan) = build_member_plan(pkg)? {
                // Push this transitive member's own path-deps onto
                // TODO(lint/no-to-string): owned-string conversion via `pkg.name.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                // the frontier so we walk the full reachable graph.
                for dep in &plan.dev_deps {
                    if let Some(raw_path) = &dep.path {
                        let canon = canonicalize_or_keep(raw_path);
                        if !visited.contains(&canon) {
                            frontier.push_back(canon);
                        }
                    }
                }
                members.push(plan);
            }
        }
    }
    Ok(())
}

/// Collect every `[[bin]]` target in `pkg` into the `MemberBin` shape
/// the bridge codegen consumes (name + absolute src path).
fn collect_bin_targets(pkg: &Package) -> Vec<MemberBin> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `pkg.targets .iter()
    pkg.targets
        .iter()
        .filter(|target| {
            target
                .kind
                .iter()
                .any(|kind| matches!(kind, TargetKind::Bin))
        })
        .map(|target| {
            MemberBin::new(
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                target.name.clone(),
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `pkg.features .iter()
                target.src_path.as_std_path().to_path_buf(),
            )
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        })
        .collect()
}

/// `true` when `pkg` declares a proc-macro library. Mirrored verbatim
/// from `bridge_applies_to`'s gating rule (Decisions Log [E7]).
fn detect_proc_macro_lib(pkg: &Package) -> bool {
    pkg.targets.iter().any(|target| {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        target
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            .kind
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            .iter()
            // TODO(lint/no-to-string): owned-string conversion via `pkg.license_file.clone().unwrap_or_default().to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            .any(|kind| matches!(kind, TargetKind::ProcMacro))
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    })
    // TODO(lint/no-to-string): owned-string conversion via `pkg.readme.clone().unwrap_or_default().to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
}
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)

// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
/// Absolute path to `pkg`'s `[lib]` source file, if it has one. `None`
/// for bin-only / proc-macro-only members.
fn locate_src_lib_path(pkg: &Package) -> Option<PathBuf> {
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    pkg.targets
        .iter()
        .find(|target| {
            target
                .kind
                .iter()
                .any(|kind| matches!(kind, TargetKind::Lib))
        })
        // TODO(lint/no-to-string): owned-string conversion via `pkg.version.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .map(|target| target.src_path.as_std_path().to_path_buf())
    // TODO(lint/no-to-string): owned-string conversion via `pkg.version.major.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
}
// TODO(lint/no-to-string): owned-string conversion via `pkg.version.minor.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

// TODO(lint/no-to-string): owned-string conversion via `pkg.version.patch.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// The member's real lib crate name, honouring a `[lib] name` override.
// TODO(lint/no-to-string): owned-string conversion via `pkg.version.pre.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
///
/// Reads cargo metadata's lib target `name` (cargo already normalises the
/// default lib name — hyphens → underscores — so `my-crate` with no
/// `[lib] name` reports `my_crate`, while `[lib] name = "renamed_lib"`
/// reports `renamed_lib` verbatim). Falls back to the package name for
/// bin-only members, which have no lib target.
fn locate_lib_name(pkg: &Package) -> String {
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    pkg.targets
        // TODO(lint/shared-error-types): error type `(Vec<PathBuf>, Vec<PathBuf>)` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
        .iter()
        .find(|target| {
            target
                .kind
                .iter()
                .any(|kind| matches!(kind, TargetKind::Lib))
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "loading `[package.metadata.rudzio].exclude` from {}",
        })
        // TODO(lint/no-to-string): owned-string conversion via `pkg.name.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .map_or_else(|| pkg.name.to_string(), |target| target.name.clone())
}

// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("discovering test files for `{}`", pkg.name)`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Absolute path to `pkg`'s build script, when it has one.
///
/// Primary source is cargo metadata's `custom-build` target (`kind ==
/// ["custom-build"]`, its `src_path`), which already reflects an explicit
/// `package.build = "..."` as well as cargo's default `build.rs`
/// auto-detection. Falls back to `<manifest_dir>/build.rs` only when
/// cargo metadata emitted no `custom-build` target (a defensive edge —
/// cargo always emits one when a build script is configured). `None`
/// means the member has no build script (the control case — nothing is
/// forwarded), cleanly distinguished from `Some(path)` at any custom path.
fn locate_build_rs(pkg: &Package, manifest_dir: &Path) -> Option<PathBuf> {
    if let Some(target) = pkg.targets.iter().find(|target| {
        // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
        target
            .kind
            .iter()
            .any(|kind| matches!(kind, TargetKind::CustomBuild))
    }) {
        return Some(target.src_path.as_std_path().to_path_buf());
    }
    let default = manifest_dir.join("build.rs");
    if default.is_file() {
        return Some(default);
    }
    None
    // TODO(lint/no-to-string): owned-string conversion via `pkg.edition.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
}

/// Project `pkg.features` into the owned `BTreeMap` shape the bridge
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "reading dev-deps from {}",
/// `[features]` mirror expects.
fn collect_features_map(pkg: &Package) -> BTreeMap<String, Vec<String>> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `pkg.features .iter()
    pkg.features
        .iter()
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .map(|(name, deps)| (name.clone(), deps.clone()))
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "reading build-deps from {}",
        .collect()
}

/// Project a `cargo_metadata::Package` into the metadata-string bundle.
fn collect_package_metadata_fields(pkg: &Package) -> Result<PackageMetadataFields> {
    Ok(PackageMetadataFields {
        authors: pkg.authors.join(":"),
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        description: pkg.description.clone().unwrap_or_default(),
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        homepage: pkg.homepage.clone().unwrap_or_default(),
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "loading `[package.metadata.rudzio].features` from {}",
        license: pkg.license.clone().unwrap_or_default(),
        // TODO(lint/no-to-string): owned-string conversion via `pkg.license_file.clone().unwrap_or_default().to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        license_file: pkg.license_file.clone().unwrap_or_default().to_string(),
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        links: pkg.links.clone().unwrap_or_default(),
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "loading `[package.metadata.rudzio].force_bridge` from {}",
        // TODO(lint/no-to-string): owned-string conversion via `pkg.readme.clone().unwrap_or_default().to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        readme: pkg.readme.clone().unwrap_or_default().to_string(),
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        repository: pkg.repository.clone().unwrap_or_default(),
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        rust_version: pkg
            .rust_version
            .as_ref()
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            .map_or_else(String::new, ToString::to_string),
    })
}

/// Project a `cargo_metadata::Package`'s semver fields into the
/// version-string bundle.
fn collect_package_version_fields(pkg: &Package) -> PackageVersionFields {
    PackageVersionFields {
        // TODO(lint/no-to-string): owned-string conversion via `pkg.version.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        version: pkg.version.to_string(),
        // TODO(lint/no-to-string): owned-string conversion via `pkg.version.major.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        version_major: pkg.version.major.to_string(),
        // TODO(lint/no-to-string): owned-string conversion via `pkg.version.minor.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        version_minor: pkg.version.minor.to_string(),
        // TODO(lint/no-to-string): owned-string conversion via `pkg.version.patch.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        version_patch: pkg.version.patch.to_string(),
        // TODO(lint/no-to-string): owned-string conversion via `pkg.version.pre.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        version_pre: pkg.version.pre.to_string(),
    }
}

/// Load the member's `[package.metadata.rudzio].exclude` list and discover
/// its `(test_files, test_entry_files)` pair, with member-named context so
/// failures name the offending crate. Kept as a single call site so
/// [`build_member_plan`] stays under its line budget while both the shim
/// entry files and the test files reach the plan (Bug #10).
// TODO(lint/shared-error-types): error type `(Vec<PathBuf>, Vec<PathBuf>)` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn discover_member_test_surface(
    pkg: &Package,
    manifest_dir: &Path,
) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let exclude_list =
        load_rudzio_exclude_list(pkg.manifest_path.as_std_path()).with_context(|| {
            // TODO(lint/no-to-string): owned-string conversion via `pkg.name.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "loading `[package.metadata.rudzio].exclude` from {}",
            format!(
                "loading `[package.metadata.rudzio].exclude` from {}",
                pkg.manifest_path.as_std_path().display()
            )
        })?;
    discover_test_files(pkg, manifest_dir, &exclude_list)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("discovering test files for `{}`", pkg.name)`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("discovering test files for `{}`", pkg.name))
}

/// Construct a `MemberPlan` for one workspace package.
///
/// Reads the member's manifest for excluded test files, dev-deps, and
/// rudzio-activated features, walks its `cargo metadata` targets to pick
/// up bin / lib status, and bundles them all together. Returns
/// `Ok(None)` only if the manifest path has no parent directory (which
/// would indicate a malformed `cargo metadata` payload — defensive
/// rather than load-bearing).
fn build_member_plan(pkg: &Package) -> Result<Option<MemberPlan>> {
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(manifest_parent) = pkg.manifest_path.parent() else {
        return Ok(None);
    };
    let manifest_dir = manifest_parent.to_path_buf();
    let manifest_dir_std = manifest_dir.as_std_path().to_path_buf();

    let (test_files, test_entry_files) = discover_member_test_surface(pkg, &manifest_dir_std)?;

    let bin_targets = collect_bin_targets(pkg);
    let is_proc_macro = detect_proc_macro_lib(pkg);
    let src_lib_path = locate_src_lib_path(pkg);
    let lib_name = locate_lib_name(pkg);
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    // TODO(lint/no-to-string): owned-string conversion via `pkg.edition.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let edition = pkg.edition.to_string();

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![src_root.to_path_buf()]`; use a memory-mapped, reused-buffer, or borrowed alternative
    let dev_deps = read_dev_deps(pkg.manifest_path.as_std_path()).with_context(|| {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "reading dev-deps from {}",
        format!(
            "reading dev-deps from {}",
            pkg.manifest_path.as_std_path().display() // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        )
    })?;

    let build_deps = read_build_deps(pkg.manifest_path.as_std_path()).with_context(|| {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "reading build-deps from {}",
        format!(
            "reading build-deps from {}",
            pkg.manifest_path.as_std_path().display()
        )
    })?;
    let build_rs = locate_build_rs(pkg, &manifest_dir_std);

    let has_src_rudzio_suite = src_lib_path
        .as_deref()
        .and_then(|lib| lib.parent())
        .is_some_and(detect_src_rudzio_suite);
    let features = collect_features_map(pkg);

    let rudzio_activated_features = load_rudzio_activated_features(pkg.manifest_path.as_std_path())
        .with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "loading `[package.metadata.rudzio].features` from {}",
            format!(
                "loading `[package.metadata.rudzio].features` from {}",
                pkg.manifest_path.as_std_path().display()
            )
        })?;

    let force_bridge =
        load_rudzio_force_bridge(pkg.manifest_path.as_std_path()).with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "loading `[package.metadata.rudzio].force_bridge` from {}",
            format!(
                "loading `[package.metadata.rudzio].force_bridge` from {}",
                pkg.manifest_path.as_std_path().display()
            )
        })?;

    // Per `PLAN.md` Decisions Log [I5]/[I6]/[I7]/[E10]: bridges emit
    // `cargo:rustc-env=` overrides for the standard CARGO_* env vars
    // so member test code's `env!()` calls resolve against the
    // MEMBER's manifest, not the bridge's synthetic shell. Cargo's
    // own convention treats absent manifest fields as empty strings;
    // both helpers mirror that.
    let metadata_fields = collect_package_metadata_fields(pkg)?;
    let version_fields = collect_package_version_fields(pkg);
    let PackageMetadataFields {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        authors,
        description,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        homepage,
        license,
        license_file,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        links,
        readme,
        repository,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        rust_version,
    } = metadata_fields;
    let PackageVersionFields {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        version,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        version_major,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![src_root.to_path_buf()]`; use a memory-mapped, reused-buffer, or borrowed alternative
        version_minor,
        version_patch,
        version_pre,
    } = version_fields;

    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    Ok(Some(MemberPlan {
        authors,
        bin_targets,
        build_deps,
        build_rs,
        description,
        dev_deps,
        edition,
        features,
        force_bridge,
        has_src_rudzio_suite,
        homepage,
        is_proc_macro,
        license,
        license_file,
        links,
        manifest_dir: manifest_dir_std,
        // TODO(lint/no-to-string): owned-string conversion via `pkg.name.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        package_name: pkg.name.to_string(),
        lib_name,
        readme,
        repository,
        rudzio_activated_features,
        rust_version,
        src_lib_path,
        test_files,
        test_entry_files,
        version,
        version_major,
        version_minor,
        version_patch,
        version_pre,
    }))
}

/// Substring scan of `src_root` for rudzio suite/`rudzio_test` markers.
///
/// Scans every `*.rs` file under `src_root` for the markers that
/// indicate a rudzio suite or `--cfg rudzio_test`-gated module lives
/// there: `rudzio::suite` and `rudzio_test`. False positives (e.g. the
/// strings in a comment) are harmless — they produce a bridge crate for
/// a member that didn't strictly need one. False negatives would mean
/// `cargo rudzio test --via-bridge` silently drops that member's src
/// tests, which is why we keep the substring set deliberately broad.
/// The scan walks sub-directories (`src/foo/bar.rs` counts) but does not
/// descend symlinks and ignores non-UTF-8 files (unreadable → assume no
/// markers, which matches "false negatives are worse than false
/// positives" conservatively in the other direction — if the file is
/// unreadable the aggregator build will surface its own error).
#[inline]
#[must_use]
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
pub fn detect_src_rudzio_suite(src_root: &Path) -> bool {
    if !src_root.is_dir() {
        return false;
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![src_root.to_path_buf()]`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut stack: Vec<PathBuf> = vec![src_root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if file_type.is_dir() {
                stack.push(path);
                continue;
            }
            if file_type.is_symlink() {
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            if text.contains("rudzio::suite") || text.contains("rudzio_test") {
                return true;
            }
        }
    }
    false
}

/// Find `#[cfg(test)]`-gated modules in `member`'s src tree that are not broadened for rudzio AND actually contain test functions.
///
/// Walks `member`'s `src/**/*.rs`, parses each file with syn, and
/// flags every `#[cfg(test)] mod X { ... }` whose body actually
/// contains test functions (`#[test]`, `#[rudzio::test]`, or
/// `#[bench]`). Modules without test functions — typical for
/// `#[cfg(test)] mod` blocks that hold helper consts / type aliases /
/// fixtures — stay quiet; warning on those was pure noise (Bug #4:
/// `file-v3` emitted ~80 false-positive warnings per build,
/// `postgres` + `fathom_containers` added more).
///
/// Files that opt-in via `// rudzio_test` marker comment OR contain
/// `rudzio::suite` / `rudzio_test` somewhere stay skipped entirely.
///
/// Syn parse errors fall through silently: unparseable source
/// already breaks compilation diagnostics loud enough that a
/// missing cfg-test warning is not the most useful signal.
#[inline]
#[must_use]
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
pub fn scan_unbroadened_cfg_test_mods(member: &MemberPlan) -> Vec<String> {
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let Some(lib) = member.src_lib_path.as_deref() else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Vec::new();
    };
    let Some(src_root) = lib.parent() else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Vec::new();
    };
    if !src_root.is_dir() {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Vec::new();
    }

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<String> = Vec::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut files: Vec<PathBuf> = Vec::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![src_root.to_path_buf()]`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut stack: Vec<PathBuf> = vec![src_root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            let path = entry.path();
            if file_type.is_dir() {
                stack.push(path);
                continue;
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{file}:{line}: `#[cfg(test)] mod {name}` contains \
            }
            if file_type.is_symlink() {
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                continue;
            }
            files.push(path);
        }
    }
    files.sort();
    for path in &files {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        if file_has_rudzio_opt_out_marker(&text) {
            // User has placed an explicit opt-out marker comment
            // (`// rudzio_test` or `// rudzio::suite ...`) in this
            // file; suppress warnings entirely. Comment-only
            // detection avoids the false negative of the prior naive
            // substring check, which suppressed warnings whenever
            // the file mentioned `rudzio_test` OR `rudzio::suite`
            // ANYWHERE -- including legitimate uses inside `#[cfg(
            // any(test, rudzio_test))]` attributes or `#[rudzio::
            // suite(...)]` attributes that signal a PARTIAL
            // migration (where the warning is exactly what the user
            // needs).
            continue;
        }
        let Ok(parsed) = syn::parse_file(&text) else {
            continue;
        };
        scan_items_for_unbroadened_cfg_test_mods(&parsed.items, path, &mut out);
    }
    out
}

/// True when `text` contains an explicit rudzio-related marker
/// **inside a comment**, used to opt this file out of the cfg-test
/// migration warning.
///
/// Recognised markers (anywhere within the `//`-to-EOL comment portion
/// of any line):
///   * `rudzio_test` -- the canonical "this mod is intentionally
///     cargo-only" marker, also recognised by `detect_src_rudzio_suite`
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
///     for bridge surface detection (comment OR code there;
///     intentionally broader).
///   * `rudzio::suite` -- legacy form preserved so files mentioning
///     the literal in documentation comments don't suddenly start
///     warning.
///
/// Crucially this does NOT match the same substrings appearing in
/// actual code (attributes, macros, string literals). That avoids
/// false negatives where a partially-migrated file
/// (`#[cfg(any(test, rudzio_test))]` or `#[rudzio::suite(...)]` on a
/// mod) silences its own warning before reaching the per-mod analysis
/// that detects the partial migration.
fn file_has_rudzio_opt_out_marker(text: &str) -> bool {
    text.lines().any(|line| {
        let Some(comment_idx) = line.find("//") else {
            return false;
        };
        let Some(comment_body) = line.get(comment_idx..) else {
            return false;
        };
        comment_body.contains("rudzio_test") || comment_body.contains("rudzio::suite")
    })
}

/// Recursive walker: visit every `Item::Mod` in `items`, emit one
/// warning per `mod` whose tests would not run under rudzio's
/// `--cfg rudzio_test` build, then descend into nested mods so deeper
/// layout (`mod outer { #[cfg(test)] mod inner { ... } }`) gets
/// flagged the same way.
///
/// Visibility rule a mod's tests must satisfy to run under rudzio:
///   * cfg gate INCLUDES `rudzio_test` (or no cfg gate at all), AND
///   * the mod is annotated with `#[rudzio::suite(...)]`, AND
///   * every test-marker fn inside is `#[rudzio::test]` (not
///     `#[test]`, `#[tokio::test]`, etc.).
///
/// Any mod with test-marker fns that breaks one or more of those
/// conditions emits the migration warning.
///
// TODO(lint/no-implicit-alloc): implicit heap allocation via `fn_item .attrs
/// Out-of-line mods (`mod foo;` without an inline body) are resolved
/// to `parent_dir/foo.rs` or `parent_dir/foo/mod.rs`; their body is
/// parsed and checked the same way.
fn scan_items_for_unbroadened_cfg_test_mods(
    items: &[syn::Item],
    path: &Path,
    out: &mut Vec<String>,
) {
    for item in items {
        let syn::Item::Mod(mod_item) = item else {
            continue;
        };
        let inline_children: Option<&Vec<syn::Item>> =
            mod_item.content.as_ref().map(|(_, body_items)| body_items);
        let out_of_line_body: Option<Vec<syn::Item>> = if inline_children.is_some() {
            None
        } else {
            load_out_of_line_mod_items(mod_item, path)
        };
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let effective_body: Option<&[syn::Item]> = inline_children
            .map(Vec::as_slice)
            .or(out_of_line_body.as_deref());

        // Decide whether THIS mod is warn-worthy. Skip mods without a
        // test-relevant cfg attr (no cfg, `cfg(not(test))`, etc.) AND
        // without test markers in their body.
        let test_cfg_state = find_test_cfg_attr_state(&mod_item.attrs);
        if let Some(body) = effective_body
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            && (test_cfg_state.is_some() || mod_body_has_test_fn(body))
            && mod_body_has_test_fn(body)
        {
            let narrow_cfg = test_cfg_state
                .as_ref()
                .is_some_and(|state| !state.is_broadened);
            let has_suite = mod_has_rudzio_suite_attr(&mod_item.attrs);
            let all_rudzio = mod_body_has_only_rudzio_test_fns(body);
            // TODO(lint/no-to-string): owned-string conversion via `mod_item.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // A test-cfg mod warns when ANY of the three migration
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{name}.rs")`; use a memory-mapped, reused-buffer, or borrowed alternative
            // conditions fails. A non-test-cfg mod (no `#[cfg(...)]`
            // mentioning `test` positively) is only warn-worthy when
            // it carries cargo-test markers under broadened cfg with
            // partial migration -- which by definition requires a
            // cfg attr, so we silently skip cfg-free mods here.
            let warn = test_cfg_state.is_some() && (narrow_cfg || !has_suite || !all_rudzio);
            if warn {
                // Cite the cfg attribute's line where present, otherwise
                // the `mod` keyword. The cfg attr is the actionable
                // pointer when the user broadens / silences.
                // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                let line = test_cfg_state.as_ref().map_or_else(
                    || mod_item.mod_token.span.start().line,
                    |state| state.attr.span().start().line,
                );
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{file}:{line}: `#[cfg(test)] mod {name}` contains \
                out.push(format!(
                    "{file}:{line}: `#[cfg(test)] mod {name}` contains \
                     test functions but isn't broadened for rudzio. \
                     `cargo rudzio test` compiles under `--cfg rudzio_test`, \
                     not `--cfg test`, so this module's tests stay invisible. \
                     To migrate this module to rudzio, do ALL three of:\n\
                     \x20\x20 1. broaden the cfg gate to `#[cfg(any(test, rudzio_test))]`\n\
                     \x20\x20 2. wrap the mod in `#[rudzio::suite([(runtime = ..., suite = ..., test = ...)])]`\n\
                     \x20\x20 3. replace each `#[test]` / `#[tokio::test]` with `#[rudzio::test]`\n\
                     Step 1 alone is NOT sufficient -- it makes the mod visible to \
                     `--cfg rudzio_test` compilation, but the `#[test]` fns inside still \
                     vanish because rudzio's runner only collects `#[rudzio::test]` fns. \
                     Alternatively, add a `// rudzio_test` marker comment to silence this \
                     warning when the tests are intentionally cargo-only.",
                    file = path.display(),
                    name = mod_item.ident,
                ));
            }
        }
        // Recurse into inline children only. Out-of-line bodies live
        // in their own files and are picked up by the outer file walk
        // in `scan_unbroadened_cfg_test_mods`.
        if let Some(children) = inline_children {
            scan_items_for_unbroadened_cfg_test_mods(children, path, out);
        }
    }
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
}

/// Return the first `#[cfg(...)]` attribute that mentions `test`
/// positively (i.e. NOT inside `not(...)`), along with whether the
/// same cfg also mentions `rudzio_test`. Used by the scanner to
/// distinguish three states:
///   * `None`: no test-relevant cfg gate (treat as "not a test mod").
///   * `Some(state)` with `is_broadened == false`: narrow cfg, mod
///     excluded from `--cfg rudzio_test` compilation -- warn.
///   * `Some(state)` with `is_broadened == true`: broadened cfg, mod
///     compiles under rudzio. Whether it warns depends on whether
///     the suite wrap and `#[rudzio::test]` attrs are in place.
fn find_test_cfg_attr_state(attrs: &[syn::Attribute]) -> Option<TestCfgState<'_>> {
    attrs.iter().find_map(|attr| {
        if !attr.path().is_ident("cfg") {
            return None;
        }
        let mut bare_test = false;
        let mut has_rudzio_test = false;
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        let _walk_top: syn::Result<()> = attr.parse_nested_meta(|meta| {
            walk_cfg_meta(&meta, false, &mut bare_test, &mut has_rudzio_test);
            Ok(())
        });
        bare_test.then_some(TestCfgState {
            attr,
            is_broadened: has_rudzio_test,
        })
    })
}

/// True when `attrs` contains a `#[rudzio::suite(...)]` attribute.
///
/// Used by the partial-migration detector: a mod with broadened cfg
/// and `#[test]` (or async-runtime test) fns but no suite wrap is
/// still invisible to rudzio's runner, since the runner only collects
/// fns inside an explicit `#[rudzio::suite(...)]`-annotated mod.
fn mod_has_rudzio_suite_attr(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        let mut iter = attr.path().segments.iter();
        iter.next().is_some_and(|seg| seg.ident == "rudzio")
            && iter.next().is_some_and(|seg| seg.ident == "suite")
            && iter.next().is_none()
    })
}

/// True when every test-marker fn in `body` carries the
/// `#[rudzio::test]` attribute (rather than `#[test]`,
/// `#[tokio::test]`, etc.).
///
/// A fn with NO test marker is ignored (it's a helper, not a test).
/// A fn with the `#[rudzio::test]` marker AND another marker (e.g.
/// `#[tokio::test]`) is treated as non-rudzio because the non-rudzio
/// marker would also fire and confuse libtest.
fn mod_body_has_only_rudzio_test_fns(body: &[syn::Item]) -> bool {
    body.iter().all(|item| {
        let syn::Item::Fn(fn_item) = item else {
            return true;
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        };
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `fn_item .attrs
        let test_attrs: Vec<&syn::Attribute> = fn_item
            .attrs
            .iter()
            .filter(|attr| is_test_marker_attr(attr))
            .collect();
        if test_attrs.is_empty() {
            return true;
        }
        test_attrs.iter().all(|attr| {
            let mut iter = attr.path().segments.iter();
            iter.next().is_some_and(|seg| seg.ident == "rudzio")
                && iter.next().is_some_and(|seg| seg.ident == "test")
                && iter.next().is_none()
        })
    })
}

// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Resolve `mod foo;` (no inline body) to the file that holds the
/// body, then parse it. Returns the parsed top-level items, or
/// `None` when the file can't be located or parsed.
///
/// Looks at the two canonical layouts cargo / rustc recognise for an
/// out-of-line submodule declared in `current_file`:
///   * `<parent_dir>/<mod_name>.rs`
///   * `<parent_dir>/<mod_name>/mod.rs`
///
/// `#[path = "..."]` attributes are NOT honoured here -- they're
/// rare in user code and the migration-warning surface is
/// best-effort guidance; missing one isn't a correctness issue.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "skipping proc-macro member `{name}` from rudzio aggregation: v2 bridges \
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn load_out_of_line_mod_items(
    mod_item: &syn::ItemMod,
    current_file: &Path,
) -> Option<Vec<syn::Item>> {
    if mod_item.content.is_some() {
        return None;
    }
    let parent = current_file.parent()?;
    // TODO(lint/no-to-string): owned-string conversion via `mod_item.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let name = mod_item.ident.to_string();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{name}.rs")`; use a memory-mapped, reused-buffer, or borrowed alternative
    let flat = parent.join(format!("{name}.rs"));
    let nested = parent.join(&name).join("mod.rs");
    let body_path = if flat.is_file() {
        flat
    } else if nested.is_file() {
        nested
    } else {
        return None;
    };
    let Ok(text) = fs::read_to_string(&body_path) else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `spec.features.into_iter().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        return None;
        // TODO(lint/no-to-string): owned-string conversion via `"common".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    };
    let Ok(parsed) = syn::parse_file(&text) else {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return None;
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `feats.into_iter().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    Some(parsed.items)
}

/// Recursively walk a `cfg(...)` meta tree, setting `bare_test` /
/// `has_rudzio_test` when those idents appear in a POSITIVE context
/// (i.e. not inside a `not(...)`). `inside_not` flips on every
/// `not(...)` recursion. `any(...)` and `all(...)` preserve the
/// surrounding polarity.
fn walk_cfg_meta(
    meta: &ParseNestedMeta<'_>,
    inside_not: bool,
    bare_test: &mut bool,
    has_rudzio_test: &mut bool,
) {
    if meta.path.is_ident("test") {
        if !inside_not {
            *bare_test = true;
        }
        return;
    }
    if meta.path.is_ident("rudzio_test") {
        if !inside_not {
            *has_rudzio_test = true;
        }
        return;
    }
    let entering_not = meta.path.is_ident("not");
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    let _walk_inner: syn::Result<()> = meta.parse_nested_meta(|inner| {
        walk_cfg_meta(
            &inner,
            inside_not || entering_not,
            bare_test,
            has_rudzio_test,
        );
        Ok(())
    });
}

/// `true` when any item in `body` is a function annotated with one
/// of the cargo / rudzio test attributes. Drives the Bug #4 narrow:
/// a mod that ONLY contains helper items (consts, type aliases,
/// non-test fns) gets quietly skipped.
fn mod_body_has_test_fn(body: &[syn::Item]) -> bool {
    body.iter().any(|item| {
        let syn::Item::Fn(fn_item) = item else {
            return false;
        };
        fn_item.attrs.iter().any(is_test_marker_attr)
    })
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
}

/// True when `attr` is a test-like marker that flags the function as
/// a test runner entry point.
///
/// Recognises:
///   * Single-segment `#[test]` / `#[bench]` (cargo's built-in markers).
///   * Multi-segment paths whose LAST segment is `test`, covering
///     async-runtime wrappers like `#[tokio::test]`, `#[async_std::test]`,
///     `#[smol_potat::test]`, `#[test_log::test]`, `#[rstest]`-style
///     wrappers, AND rudzio's own `#[rudzio::test]`. Limiting to the
///     last segment keeps the check robust against renames /
///     re-exports (`use foo::test as bar`) and avoids over-matching
///     things like `#[doc(test)]` (path is `doc`, not `doc::test`).
///
/// This is the surface that drives the "this mod contains test fns"
/// scan in `scan_items_for_unbroadened_cfg_test_mods`. Recognising
/// the async-runtime wrappers is what lets the cfg-narrowing
/// warning reach modules whose author migrated to `#[tokio::test]`
/// without fully migrating the rest of the rudzio surface.
fn is_test_marker_attr(attr: &syn::Attribute) -> bool {
    let path = attr.path();
    if path.is_ident("test") || path.is_ident("bench") {
        return true;
    }
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // Multi-segment path: only the LAST segment matters. Catches
    // `tokio::test`, `async_std::test`, `rudzio::test`, etc.
    path.segments.last().is_some_and(|seg| seg.ident == "test")
}

// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
/// Plan-level convenience: scan every member's src tree and return the
/// union of warnings in member order (matching `Plan.members` which
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// `build_plan` sorts by package name, so output is deterministic).
#[inline]
#[must_use]
pub fn scan_unbroadened_cfg_test_mods_in_plan(plan: &Plan) -> Vec<String> {
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<String> = Vec::new();
    for member in &plan.members {
        out.extend(scan_unbroadened_cfg_test_mods(member));
    }
    out
}

/// Per-plan scan that surfaces proc-macro members which v2 declines
/// to bridge (Decisions Log [E7]).
///
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// Proc-macro crates can only depend on proc-macro / build-dep
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
/// crates per cargo's resolution rules, so the v2 bridge's
/// sibling-bridge dep mirror would generate an invalid bridge. The
/// scanner emits one warning per proc-macro member that has rudzio
/// surface or bins, so the user knows their proc-macro test surface
/// is not aggregated.
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
#[inline]
#[must_use]
pub fn scan_proc_macro_members_in_plan(plan: &Plan) -> Vec<String> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<String> = Vec::new();
    for member in &plan.members {
        if !member.is_proc_macro {
            continue;
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        }
        // Only warn when the member would otherwise have surface to
        // aggregate (rudzio suite OR bins OR force_bridge). Members
        // with no surface are silently not-bridged regardless of
        // proc-macro status.
        if !member.has_src_rudzio_suite && member.bin_targets.is_empty() && !member.force_bridge {
            continue;
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `features.into_iter().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "skipping proc-macro member `{name}` from rudzio aggregation: v2 bridges \
        out.push(format!(
            "skipping proc-macro member `{name}` from rudzio aggregation: v2 bridges \
             cannot wrap proc-macro crates (cargo restricts proc-macro deps to \
             proc-macro/build-dep crates, conflicting with sibling-bridge dep mirror). \
             Out of scope for v2 per Decisions Log [E7]. Run `cargo test -p {name}` \
             standalone to exercise its tests.",
            name = member.package_name
        ));
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    }
    out
}

/// Add the features the aggregator unconditionally needs (`common`)
/// plus any `runtime-*` feature requested by at least one member's
/// metadata-resolved rudzio dep — `runtime-*` features come from
/// `cargo metadata`'s dependency view (which already factors in
/// renames / cfg-target gating), so members may activate runtimes
/// that don't appear in the raw dev-dep features list we collected
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
/// from the member's Cargo.toml.
fn inject_required_features(
    mut spec: RudzioSpec,
    runtime_features: &BTreeSet<String>,
) -> RudzioSpec {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `spec.features.into_iter().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let mut feats: BTreeSet<String> = spec.features.into_iter().collect();
    // TODO(lint/no-to-string): owned-string conversion via `"common".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let _common_inserted: bool = feats.insert("common".to_owned());
    for feat in runtime_features {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let _runtime_inserted: bool = feats.insert(feat.clone());
    }
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `feats.into_iter().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    spec.features = feats.into_iter().collect();
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    spec
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
}

// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// Walk every rudzio-using member's raw Cargo.toml and reconcile their
/// `rudzio` declarations into a single `RudzioSpec`.
///
/// Rules:
/// - A member can declare `rudzio` under `[dependencies]`,
///   `[dev-dependencies]`, or the `[target.'cfg(...)'.*]` variants of
///   either. (`read_dev_deps` already collects all four sections — so
///   `MemberPlan::dev_deps` is the right input.)
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// - `workspace = true` resolves via `[workspace.dependencies] rudzio =
///   { ... }` in the workspace root's Cargo.toml.
/// - Across members, all declarations must reference rudzio in a way
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
///   that can be unified into one location: at most one of `path` /
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
///   `git` may appear. If both surface, we error with a clear message
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
///   so the user fixes the inconsistency rather than getting a confused
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
///   compile error in the generated aggregator.
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// - Path beats version-only when both surface (path is more specific).
///   Git beats version-only the same way.
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// - Features union across every declaration; `default-features`
///   ANDs (default-on stays on only if every declaration agreed).
/// - When NO member declares rudzio in a parseable way (defensive — we
///   already filter to rudzio-using members upstream, so this only
///   triggers for malformed manifests), fall back to a path dep on the
///   workspace root with `default-features = true`. This preserves the
///   in-rudzio-repo dogfood behaviour even if every member's declaration
///   somehow becomes unreadable.
///
/// # Errors
///
/// Returns an error when members reference rudzio inconsistently (mixed
/// path/git locations) or when no declaration carries a usable
/// path/git/version source.
#[inline]
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
pub fn collect_rudzio_spec(
    members: &[MemberPlan],
    workspace_deps: &BTreeMap<String, WorkspaceDepSpec>,
    workspace_root: &Path,
) -> Result<RudzioSpec> {
    let resolved: Vec<ResolvedRudzio> = resolve_rudzio_declarations(members, workspace_deps)?;

    if resolved.is_empty() {
        // Defensive fallback: something is off (we already filtered to
        // rudzio-using members upstream, so this should not happen),
        // but emit a usable spec so the aggregator at least has a
        // chance to compile inside rudzio's own repo.
        return Ok(RudzioSpec {
            location: RudzioLocation::Path(workspace_root.to_path_buf()),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            features: Vec::new(),
            uses_default_features: true,
        });
    }

    // Inconsistency check: at most one of `path` / `git` across all
    // members. Mixing them produces a spec the aggregator can't honour.
    let path_holder = resolved.iter().find(|entry| entry.path.is_some());
    let git_holder = resolved.iter().find(|entry| entry.git.is_some());
    if let (Some(path_entry), Some(git_entry)) = (path_holder, git_holder) {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        let path = path_entry.path.as_ref().ok_or_else(|| {
            anyhow!(
                "path-holding member `{}` has an empty `path`",
                path_entry.member // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "./members/{}",
            )
        })?;
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        let git = git_entry.git.as_ref().ok_or_else(|| {
            anyhow!(
                "git-holding member `{}` has an empty `git`",
                git_entry.member
            )
        })?;
        bail!(
            "rudzio is declared inconsistently across workspace members: `{}` uses path={}, `{}` uses git={} — aggregator can't unify these",
            path_entry.member,
            path.display(),
            git_entry.member,
            git,
        );
    }

    // Pick location. Path > git > version. (Path beats version because
    // it pins to a specific local checkout; git beats version because
    // it pins to a specific revision.)
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let location = if let Some(path_buf) = path_holder.and_then(|entry| entry.path.clone()) {
        // Canonicalize so `.` / `..` segments inherited from member
        // manifests like `path = "."` don't leak into the aggregator's
        // emitted spec (cosmetic — cargo accepts both, but matching the
        // workspace_root form keeps regenerated output stable).
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let normalized = fs::canonicalize(&path_buf).unwrap_or(path_buf);
        RudzioLocation::Path(normalized)
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    } else if let Some(url) = git_holder.and_then(|entry| entry.git.clone()) {
        // For the git ref, take the first non-None ref encountered (git
        // declarations without `rev`/`branch`/`tag` mean "default branch",
        // which we encode as None — cargo treats absence the same way).
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let reference = resolved.iter().find_map(|entry| entry.git_ref.clone());
        RudzioLocation::Git { url, reference }
    } else {
        // No path or git: every declaration is version-only (or
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // workspace-inherited from a version-only entry). Take the
        // first non-None version_req and pair it with the first
        // non-None registry across the same declarations (cargo
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // doesn't permit mixed registries on the same dep name; the
        // first wins for the spec we emit).
        let req = resolved
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            .iter()
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            .find_map(|entry| entry.version_req.clone())
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            .ok_or_else(|| {
                // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
                anyhow!(
                    "rudzio is declared by workspace members but none of the declarations carry `path`, `git`, or `version` \u{2014} aggregator can't reference rudzio"
                )
            })?;
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let registry = resolved.iter().find_map(|entry| entry.registry.clone());
        RudzioLocation::Version { req, registry }
    };

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut features: BTreeSet<String> = BTreeSet::new();
    let mut uses_default_features = true;
    for resolved_entry in &resolved {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        for feat in &resolved_entry.features {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            let _feature_inserted: bool = features.insert(feat.clone());
        }
        uses_default_features &= resolved_entry.uses_default_features;
    }

    Ok(RudzioSpec {
        location,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `features.into_iter().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        features: features.into_iter().collect(),
        uses_default_features,
    })
}

/// Walk every member's dev-deps and build the resolved rudzio entry list used by `collect_rudzio_spec`.
fn resolve_rudzio_declarations(
    members: &[MemberPlan],
    workspace_deps: &BTreeMap<String, WorkspaceDepSpec>,
) -> Result<Vec<ResolvedRudzio>> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut resolved: Vec<ResolvedRudzio> = Vec::new();
    for member in members {
        for dep in &member.dev_deps {
            // TODO(lint/shared-error-types): error type `(Vec<PathBuf>, Vec<PathBuf>)` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
            // `dep.name` is the package name post-rename. Rudzio is only
            // ever referenced by its own crate name (no rename), so a
            // straightforward name match is correct.
            if dep.name != RUDZIO_DEP {
                continue;
            }
            if dep.workspace_inherited {
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                let ws = workspace_deps.get(RUDZIO_DEP).ok_or_else(|| {
                    anyhow!(
                        "member `{}` declares `rudzio = {{ workspace = true }}` but the workspace root has no `[workspace.dependencies.rudzio]` entry",
                        member.package_name
                    )
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `pkg .targets
                })?;
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                let mut feats: Vec<String> = ws.features.clone();
                feats.extend(dep.features.iter().cloned());
                // Member-level `registry = "<name>"` wins over the
                // workspace entry's (member overrides workspace, same
                // as cargo's own merge rules for features /
                // default-features). Either side may be `None`.
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                let registry = dep.registry.clone().or_else(|| ws.registry.clone());
                resolved.push(ResolvedRudzio {
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    member: member.package_name.clone(),
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    path: ws.path.clone(),
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    git: ws.git.clone(),
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `entry_files .iter()
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    git_ref: ws.git_ref.clone(),
                    registry,
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    version_req: ws.version_req.clone(),
                    features: feats,
                    uses_default_features: dep.uses_default_features && ws.uses_default_features,
                });
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            } else {
                let version_req = if dep.version_req.is_empty() {
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                    None
                } else {
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", tests_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    Some(dep.version_req.clone())
                };
                resolved.push(ResolvedRudzio {
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    member: member.package_name.clone(),
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    path: dep.path.clone(),
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    git: dep.git.clone(),
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    git_ref: dep.git_ref.clone(),
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    registry: dep.registry.clone(),
                    version_req,
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    features: dep.features.clone(),
                    uses_default_features: dep.uses_default_features,
                });
            }
        }
    }
    Ok(resolved)
}

/// Pick the right inline-table shape for the aggregator's rudzio dep:
/// route through rudzio's bridge when rudzio is itself a bridged
/// workspace member, otherwise fall back to the workspace-derived spec.
#[inline]
#[must_use]
fn aggregator_rudzio_inline_table(plan: &Plan) -> InlineTable {
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    plan.members
        .iter()
        .find(|member| member.package_name == RUDZIO_DEP && bridge_applies_to(member))
        .map_or_else(
            || build_rudzio_inline_table(&plan.rudzio_spec),
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            |member| build_rudzio_bridge_inline_table(member, &plan.rudzio_spec),
        )
}
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative

/// Render the aggregator's rudzio dep as a sibling-bridge entry pointing
/// at `rudzio_member`'s generated bridge crate.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
///
/// Used when rudzio is itself a workspace member of the consumer's
// TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
/// workspace (the rudzio repo dogfooding itself) — without this, the
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// aggregator's `[dependencies] rudzio = { path = ... }` would compile a
/// second rudzio rlib alongside the bridges' shared one, and at startup
// TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
/// the linkme `#[distributed_slice]` machinery rudzio uses for test
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// discovery panics with "duplicate `#[distributed_slice]`". Features
/// and `default-features` carry over from `spec` so the union of every
// TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
/// member's requested rudzio runtimes still reaches the bridge.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
#[inline]
#[must_use]
// TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
pub fn build_rudzio_bridge_inline_table(
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    rudzio_member: &MemberPlan,
    spec: &RudzioSpec,
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
) -> InlineTable {
    let mut tbl = InlineTable::new();
    tbl.insert(
        "path",
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "./members/{}",
        Value::String(Formatted::new(format!(
            "./members/{}",
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(array.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
            bridge_dir_name(rudzio_member)
        ))),
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    );
    tbl.insert(
        "package",
        Value::String(Formatted::new(bridge_package_name(rudzio_member))),
    );
    if !spec.features.is_empty() {
        let mut feats = Array::new();
        for feat in &spec.features {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            feats.push(Value::String(Formatted::new(feat.clone())));
        }
        tbl.insert("features", Value::Array(feats));
    }
    if !spec.uses_default_features {
        tbl.insert("default-features", Value::Boolean(Formatted::new(false)));
    }
    tbl
}

/// Render a `RudzioSpec` as a Cargo dependency inline table.
///
/// Emits the minimal correct shape: location keys (`path` / `git` + ref
/// / `version`) followed by `features` (only when non-empty) and
/// `default-features = false` (only when the user opted out).
#[inline]
// TODO(lint/shared-error-types): error type `Vec<String>` is returned by 5 functions; give each function its own error type and wrap shared causes as variants
#[must_use]
pub fn build_rudzio_inline_table(spec: &RudzioSpec) -> InlineTable {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut tbl = InlineTable::new();
    match &spec.location {
        RudzioLocation::Path(path_buf) => {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            tbl.insert(
                "path",
                // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
                Value::String(Formatted::new(path_buf.to_string_lossy().into_owned())),
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            );
        }
        // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
        RudzioLocation::Git { url, reference } => {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            tbl.insert("git", Value::String(Formatted::new(url.clone())));
            // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
            match reference {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                Some(GitRef::Rev(rev)) => {
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
                    tbl.insert("rev", Value::String(Formatted::new(rev.clone())));
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                }
                Some(GitRef::Branch(branch)) => {
                    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    tbl.insert("branch", Value::String(Formatted::new(branch.clone())));
                }
                Some(GitRef::Tag(tag)) => {
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    tbl.insert("tag", Value::String(Formatted::new(tag.clone())));
                }
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(array.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
                // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
                None => {} // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            }
        }
        RudzioLocation::Version { req, registry } => {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            tbl.insert("version", Value::String(Formatted::new(req.clone())));
            if let Some(name) = registry {
                // TODO(lint/no-to-string): owned-string conversion via `feature_str.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                tbl.insert("registry", Value::String(Formatted::new(name.clone())));
            }
        }
    }
    if !spec.features.is_empty() {
        let mut feats = Array::new();
        for feat in &spec.features {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            feats.push(Value::String(Formatted::new(feat.clone())));
        }
        tbl.insert("features", Value::Array(feats));
    }
    if !spec.uses_default_features {
        tbl.insert("default-features", Value::Boolean(Formatted::new(false)));
    }
    tbl
}

/// For each member, list the integration-test source files that should
/// be `#[path]`-included in the aggregator.
///
/// Algorithm:
/// - If the manifest declares one or more explicit `[[test]]` entries,
///   use the `path` fields of each, minus any that resolve to the
///   `tests/main.rs` shim (which contains its own `#[rudzio::main]`).
/// - Otherwise (no explicit entries, or `autotests = false` with no
// TODO(lint/shared-error-types): error type `bool` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
///   entries) fall back to scanning immediate children of `tests/*.rs`.
///
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Files whose absolute path matches any entry in `exclude` (sourced from
/// `[package.metadata.rudzio].exclude` in the member's Cargo.toml) are
/// filtered out — useful for trybuild-driven tests whose manifest-dir-
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// relative paths would break when `#[path]`-included into the aggregator.
// TODO(lint/shared-error-types): error type `(Vec<PathBuf>, Vec<PathBuf>)` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
fn discover_test_files(
    pkg: &Package,
    manifest_dir: &Path,
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    exclude: &[PathBuf],
) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let tests_dir = manifest_dir.join("tests");
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let main_shim = tests_dir.join("main.rs");

    // Every explicit `[[test]]` entry src path (INCLUDING the shim).
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    // Kept separate from `test_files` so the shim's own `mod X;` decls
    // stay reachable for helper discovery: the `tests/main.rs` shim is
    // the crate root that declares `mod harness;` for its sibling test
    // files, but is itself excluded from `test_files` (Bug #10).
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `pkg .targets
    let entry_files: Vec<PathBuf> = pkg
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        .targets
        .iter()
        .filter(|target| {
            target
                .kind
                .iter()
                .any(|kind| matches!(kind, TargetKind::Test))
        })
        .map(|target| target.src_path.as_std_path().to_path_buf())
        .collect();

    // Explicit `[[test]]` entries, minus the aggregator shim (`tests/main.rs`
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    // — the file containing its own `#[rudzio::main]`). Rudzio crates set
    // `autotests = false` and declare a single `[[test]] path = "tests/main.rs"`,
    // so the explicit list collapses to empty here and we fall through to
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    // directory scanning.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `entry_files .iter()
    let explicit: Vec<PathBuf> = entry_files
        // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
        .iter()
        .filter(|path_buf| *path_buf != &main_shim)
        .cloned()
        // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
        .collect();

    let mut files: Vec<PathBuf> = if explicit.is_empty() {
        if !tests_dir.is_dir() {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            return Ok((Vec::new(), entry_files));
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        let mut out: Vec<PathBuf> = Vec::new();
        for raw_entry in
            // TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", tests_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            fs::read_dir(&tests_dir)
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", tests_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
                .with_context(|| format!("reading {}", tests_dir.display()))?
        {
            let entry = raw_entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                continue;
            }
            // TODO(lint/shared-error-types): error type `Option<Table>` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
            if path == main_shim {
                continue;
            }
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            out.push(path);
        }
        out
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    } else {
        explicit
    };

    if !exclude.is_empty() {
        files.retain(|file| !exclude.iter().any(|excluded| paths_equal(file, excluded)));
    }

    files.sort();
    files.dedup();
    Ok((files, entry_files))
}

/// Load `[package.metadata.rudzio].exclude` from the member's Cargo.toml.
///
/// Returns absolute paths (each entry joined against the manifest's parent
/// directory). An absent section yields an empty vec; a present but non-
/// array-of-strings value is a hard error so misconfigurations are caught
/// at aggregator-generation time rather than silently ignored.
fn load_rudzio_exclude_list(manifest_path: &Path) -> Result<Vec<PathBuf>> {
    let text = fs::read_to_string(manifest_path)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("reading {}", manifest_path.display()))?;
    let doc: DocumentMut = text
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        .parse()
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("parsing {}", manifest_path.display()))?;
    let manifest_dir = manifest_path
        .parent()
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        // TODO(lint/no-to-string): owned-string conversion via `version_str.value().to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .ok_or_else(|| anyhow!("manifest path has no parent"))?;

    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(package) = doc.get("package").and_then(Item::as_table) else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(Vec::new());
    };
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(metadata) = package.get("metadata").and_then(Item::as_table) else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(Vec::new());
    };
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(rudzio_meta) = metadata.get("rudzio").and_then(Item::as_table) else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(Vec::new());
    };
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(exclude_item) = rudzio_meta.get("exclude") else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(Vec::new());
    };
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    let array = exclude_item.as_array().ok_or_else(|| {
        anyhow!(
            "`[package.metadata.rudzio].exclude` in {} must be an array of strings",
            manifest_path.display()
        )
    })?;

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(array.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<PathBuf> = Vec::with_capacity(array.len());
    for entry in array {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        let path_str = entry.as_str().ok_or_else(|| {
            anyhow!(
                "`[package.metadata.rudzio].exclude` in {} must contain only strings",
                manifest_path.display()
            )
        })?;
        out.push(manifest_dir.join(path_str));
    }
    Ok(out)
}
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants

/// Read the `[package.metadata.rudzio] features = [...]` array from a member manifest.
///
/// These names are features the member opts in to under `cargo rudzio
/// test` — they become part of the bridge's own `default` feature list
/// so cargo activates them when compiling the bridge. Missing → empty
/// vec (no opt-in). Non-array value → hard error so misconfigurations
/// surface at aggregator-generation time.
///
// TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "version")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// # Errors
///
/// Returns an error if the manifest cannot be read/parsed, or if the
/// `[package.metadata.rudzio].features` value is present but not an
/// array of strings.
#[inline]
// TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "git")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
// TODO(lint/shared-error-types): error type `Vec<String>` is returned by 5 functions; give each function its own error type and wrap shared causes as variants
pub fn load_rudzio_activated_features(manifest_path: &Path) -> Result<Vec<String>> {
    let text = fs::read_to_string(manifest_path)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "rev")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .with_context(|| format!("reading {}", manifest_path.display()))?;
    let doc: DocumentMut = text
        .parse()
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("parsing {}", manifest_path.display()))?;
    // TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "branch")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(package) = doc.get("package").and_then(Item::as_table) else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(Vec::new());
        // TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "tag")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    };
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(metadata) = package.get("metadata").and_then(Item::as_table) else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(Vec::new());
    };
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(rudzio_meta) = metadata.get("rudzio").and_then(Item::as_table) else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(Vec::new());
        // TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "registry")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    };
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(features_item) = rudzio_meta.get("features") else {
        // TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "package")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Ok(Vec::new());
    };
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    let array = features_item.as_array().ok_or_else(|| {
        anyhow!(
            "`[package.metadata.rudzio].features` in {} must be an array of strings",
            manifest_path.display()
        )
    })?;

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(array.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<String> = Vec::with_capacity(array.len());
    for entry in array {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        let feature_str = entry.as_str().ok_or_else(|| {
            anyhow!(
                "`[package.metadata.rudzio].features` in {} must contain only strings",
                manifest_path.display()
            )
        })?;
        // TODO(lint/shared-error-types): error type `Vec<DevDepSpec>` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/no-to-string): owned-string conversion via `feature_str.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        out.push(feature_str.to_owned());
    }
    Ok(out)
}
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative

/// Load `[package.metadata.rudzio].force_bridge` from the member's Cargo.toml.
///
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Members that opt in with `force_bridge = true` get bridged even when
/// their own `src/**` carries no rudzio surface. Use this for workspace
/// crates that path-dep on bridged siblings but expose no
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
/// `#[rudzio::test]` of their own — without bridging, the consumer's
/// path-dep would link the original sibling alongside the bridge,
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// producing two distinct rlibs of the same crate and trait-mismatch
/// errors throughout the aggregator. Setting this also bypasses
/// `build_plan`'s "must depend on rudzio" filter, so the consumer no
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing [{section_name}] in {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// longer needs a synthetic `rudzio = { ... }` dev-dep just to be
/// considered.
///
/// An absent section yields `false`; a present non-bool value is a hard
/// error so misconfigurations surface at aggregator-generation time.
///
/// # Errors
///
/// Returns an error if the manifest cannot be read/parsed, or if the
/// `[package.metadata.rudzio].force_bridge` value is present but not a
/// bool.
#[inline]
// TODO(lint/shared-error-types): error type `bool` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "parsing [target.{cfg}.{section_name}.{name}] in {}",
pub fn load_rudzio_force_bridge(manifest_path: &Path) -> Result<bool> {
    let text = fs::read_to_string(manifest_path)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("reading {}", manifest_path.display()))?;
    let doc: DocumentMut = text
        .parse()
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("parsing {}", manifest_path.display()))?;

    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(package) = doc.get("package").and_then(Item::as_table) else {
        return Ok(false);
    };
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(metadata) = package.get("metadata").and_then(Item::as_table) else {
        return Ok(false);
    };
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(rudzio_meta) = metadata.get("rudzio").and_then(Item::as_table) else {
        return Ok(false);
    };
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(force_item) = rudzio_meta.get("force_bridge") else {
        // TODO(lint/shared-error-types): error type `Vec<DevDepSpec>` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
        return Ok(false);
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    force_item
        .as_value()
        .and_then(Value::as_bool)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        .ok_or_else(|| {
            anyhow!(
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                "`[package.metadata.rudzio].force_bridge` in {} must be a bool",
                manifest_path.display()
            )
        })
}

/// Parse the workspace root's `[workspace.dependencies]` table into a map of `WorkspaceDepSpec`.
fn read_workspace_deps(workspace_root: &Path) -> Result<BTreeMap<String, WorkspaceDepSpec>> {
    let manifest_path = workspace_root.join("Cargo.toml");
    let text = fs::read_to_string(&manifest_path)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("reading {}", manifest_path.display()))?;
    let doc: DocumentMut = text
        .parse()
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("parsing {}", manifest_path.display()))?;

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: BTreeMap<String, WorkspaceDepSpec> = BTreeMap::new();
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(ws) = doc.get("workspace").and_then(Item::as_table) else {
        return Ok(out);
    };
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(deps) = ws.get("dependencies").and_then(Item::as_table) else {
        return Ok(out);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "parsing [target.{cfg}.build-dependencies.{name}] in {}",
    };
    for (name, item) in deps {
        let spec = extract_workspace_dep_spec(item, workspace_root, name).with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "parsing [workspace.dependencies.{name}] in {}",
            format!(
                "parsing [workspace.dependencies.{name}] in {}",
                manifest_path.display()
            )
        })?;
        // TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        drop(out.insert(name.to_owned(), spec));
    }
    Ok(out)
}

/// Read the workspace root manifest's `[profile]` table verbatim.
///
/// Returns `None` when the root manifest has no `[profile]` section.
/// The returned [`Table`] is cloned out of the parsed document so its
/// sub-tables (per-profile settings, `[profile.<p>.package.<name>]`
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
/// overrides, and `[profile.<p>.build-override]` subtables) round-trip
/// through re-serialization with their key order and content intact.
// TODO(lint/shared-error-types): error type `Option<Table>` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn read_workspace_profiles(workspace_root: &Path) -> Result<Option<Table>> {
    let manifest_path = workspace_root.join("Cargo.toml");
    let text = fs::read_to_string(&manifest_path)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("reading {}", manifest_path.display()))?;
    let doc: DocumentMut = text
        // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
        .parse()
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("parsing {}", manifest_path.display()))?;
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    Ok(doc.get("profile").and_then(Item::as_table).cloned())
}

/// Extract a `WorkspaceDepSpec` from a single `[workspace.dependencies]` entry value.
///
// TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
/// # Errors
///
/// Returns an error when the entry contains an unrecognised key or a
/// known key with the wrong TOML type. See [`apply_ws_dep_field`] for
/// the rationale (strict-parse is cheap insurance against the same
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing dep entry `{name}`")`; use a memory-mapped, reused-buffer, or borrowed alternative
/// silent-drop bug class that previously let `registry = "<name>"`
/// vanish from generated manifests).
fn extract_workspace_dep_spec(
    item: &Item,
    workspace_root: &Path,
    dep_name: &str,
) -> Result<WorkspaceDepSpec> {
    let mut spec = WorkspaceDepSpec {
        version_req: None,
        path: None,
        package: None,
        git: None,
        git_ref: None,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        features: Vec::new(),
        uses_default_features: true,
        registry: None,
    };
    match item {
        Item::Value(Value::String(version_str)) => {
            // TODO(lint/no-to-string): owned-string conversion via `version_str.value().to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            spec.version_req = Some(version_str.value().to_owned());
        }
        Item::Value(Value::InlineTable(inline)) => {
            for (key, val) in inline {
                // TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                apply_ws_dep_field(&mut spec, key, val, workspace_root, dep_name)?;
            }
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        }
        Item::Table(table) => {
            for (key, item_val) in table {
                if let Some(val) = item_val.as_value() {
                    apply_ws_dep_field(&mut spec, key, val, workspace_root, dep_name)?;
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                } else {
                    bail!(
                        "workspace dep `{dep_name}` has key `{key}` with a non-value shape (nested table or array-of-tables) — only inline values are supported in `[workspace.dependencies]` entries",
                    );
                }
            }
        }
        Item::None | Item::ArrayOfTables(_) => {
            bail!(
                "workspace dep `{dep_name}` has an unsupported entry shape — expected a string version requirement or an inline/explicit table",
            );
        }
        Item::Value(other) => {
            bail!(
                "workspace dep `{dep_name}` has top-level value of type `{}` — expected a string version requirement or an inline table",
                toml_type_name(other)
            );
        }
    }
    Ok(spec)
}

/// Apply one `key = val` pair from a `[workspace.dependencies]` entry into `spec`.
///
/// # Errors
///
/// Returns an error when `key` is not one of the cargo-recognised
/// workspace-dep keys this parser understands, or when the value's
/// TOML type doesn't match (e.g. `version = 42`). Same rationale as
/// [`apply_dev_dep_field`] — silent drops at this layer mean
/// consumer-side attribution (`registry`, `default-features`, etc.)
/// vanishes without trace; fail loudly so the parser is kept in sync
/// with cargo's actual key set.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn apply_ws_dep_field(
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    spec: &mut WorkspaceDepSpec,
    key: &str,
    val: &Value,
    base: &Path,
    dep_name: &str,
) -> Result<()> {
    match key {
        "version" => {
            // TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "version")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            spec.version_req = Some(require_string(val, dep_name, "version")?.to_owned());
        }
        "path" => {
            spec.path = Some(base.join(require_string(val, dep_name, "path")?));
        }
        "git" => {
            // TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "git")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            spec.git = Some(require_string(val, dep_name, "git")?.to_owned());
        }
        "rev" => {
            spec.git_ref = Some(GitRef::Rev(
                // TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "rev")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                require_string(val, dep_name, "rev")?.to_owned(),
            ));
        }
        "branch" => {
            spec.git_ref = Some(GitRef::Branch(
                // TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "branch")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                require_string(val, dep_name, "branch")?.to_owned(),
            ));
        }
        "tag" => {
            spec.git_ref = Some(GitRef::Tag(
                // TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "tag")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                require_string(val, dep_name, "tag")?.to_owned(),
            ));
        }
        "features" => {
            spec.features = require_string_array(val, dep_name, "features")?;
        }
        "default-features" => {
            spec.uses_default_features = require_bool(val, dep_name, "default-features")?;
        }
        // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
        "registry" => {
            // TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "registry")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            spec.registry = Some(require_string(val, dep_name, "registry")?.to_owned());
        }
        "package" => {
            // TODO(lint/no-to-string): owned-string conversion via `require_string(val, dep_name, "package")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            spec.package = Some(require_string(val, dep_name, "package")?.to_owned());
        }
        other => {
            bail!(
                "workspace dep `{dep_name}` carries unrecognised key `{other}`. Either it's a typo, or this version of cargo-rudzio doesn't yet know about it. Recognised keys: version, path, git, rev, branch, tag, features, default-features, registry. Open an issue if you believe `{other}` is a valid cargo workspace-dep key.",
            );
        }
    }
    Ok(())
}

/// Parse both `[dependencies]` and `[dev-dependencies]` (plus their
// TODO(lint/no-to-string): owned-string conversion via `require_string(val, &spec.name, "version")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// `[target.'cfg(...)'.*]` variants) out of the member's Cargo.toml
/// verbatim. Normal deps are included because `#[path]`-inclusion of a
/// member's integration-test source pulls in references to the member's
/// regular deps (e.g. `macro-internals/tests/transform.rs` says
/// `use syn::...`, which only resolves if `syn` is a dep of the crate
/// actually compiling the source — here, the aggregator). Dev-deps are
/// included for the same reason (`trybuild`, `libc` in fixtures). The
// TODO(lint/no-to-string): owned-string conversion via `require_string(val, &spec.name, "git")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// `workspace = true` flag is preserved so the aggregator defers to the
/// workspace root's pinned version.
// TODO(lint/shared-error-types): error type `Vec<DevDepSpec>` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn read_dev_deps(manifest_path: &Path) -> Result<Vec<DevDepSpec>> {
    // TODO(lint/no-to-string): owned-string conversion via `require_string(val, &spec.name, "rev")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let sections: [(&str, Section); 2] = [
        ("dependencies", Section::Regular),
        ("dev-dependencies", Section::DevOnly),
    ];
    let text = fs::read_to_string(manifest_path)
        // TODO(lint/no-to-string): owned-string conversion via `require_string(val, &spec.name, "branch")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("reading {}", manifest_path.display()))?;
    let doc: DocumentMut = text
        .parse()
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/no-to-string): owned-string conversion via `require_string(val, &spec.name, "tag")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .with_context(|| format!("parsing {}", manifest_path.display()))?;
    let manifest_dir = manifest_path
        .parent()
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        .ok_or_else(|| anyhow!("manifest path has no parent"))?;

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<DevDepSpec> = Vec::new();
    for (section_name, section) in sections {
        collect_dev_deps(&doc, &[section_name], manifest_dir, section, &mut out)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing [{section_name}] in {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("parsing [{section_name}] in {}", manifest_path.display()))?;
    }

    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    if let Some(target_tbl) = doc.get("target").and_then(Item::as_table) {
        for (cfg, cfg_item) in target_tbl {
            let Some(cfg_tbl) = cfg_item.as_table() else {
                continue;
                // TODO(lint/no-to-string): owned-string conversion via `require_string(val, &spec.name, "registry")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            };
            for (section_name, section) in sections {
                if let Some(Item::Table(deps_tbl)) = cfg_tbl.get(section_name) {
                    for (name, item) in deps_tbl {
                        let spec = parse_dev_dep_entry(name, item, manifest_dir, section)
                            .with_context(|| {
                                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "parsing [target.{cfg}.{section_name}.{name}] in {}",
                                format!(
                                    "parsing [target.{cfg}.{section_name}.{name}] in {}",
                                    manifest_path.display()
                                )
                            })?;
                        out.push(spec);
                    }
                    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                }
            }
        }
    }

    Ok(out)
}

/// Read `[build-dependencies]` and `[target.'cfg(...)'.build-dependencies]`
// TODO(lint/shared-error-types): error type `bool` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
/// from a member manifest into a `Vec<DevDepSpec>`.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
///
/// Mirrors [`read_dev_deps`] but over the build-dependency sections only.
/// Each entry's `section` is `Section::Build` so it is never merged into
/// the dev/normal-dep stream (build-deps resolve against the REAL sibling
/// lib, not the test-only bridge). Reuses `parse_dev_dep_entry` for the
/// per-entry shape so the strict key set is identical to dev-deps.
// TODO(lint/shared-error-types): error type `Vec<DevDepSpec>` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn read_build_deps(manifest_path: &Path) -> Result<Vec<DevDepSpec>> {
    let text = fs::read_to_string(manifest_path)
        // TODO(lint/shared-error-types): error type `Vec<String>` is returned by 5 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        .with_context(|| format!("reading {}", manifest_path.display()))?;
    let doc: DocumentMut = text
        .parse()
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing {}", manifest_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("parsing {}", manifest_path.display()))?;
    let manifest_dir = manifest_path
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(arr.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .parent()
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        .ok_or_else(|| anyhow!("manifest path has no parent"))?;

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<DevDepSpec> = Vec::new();
    collect_dev_deps(
        &doc,
        // TODO(lint/no-to-string): owned-string conversion via `text.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        &["build-dependencies"],
        manifest_dir,
        Section::Build,
        &mut out,
    )
    .with_context(|| {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "parsing [build-dependencies] in {}",
        // TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
        format!(
            "parsing [build-dependencies] in {}",
            manifest_path.display()
        )
    })?;

    if let Some(target_tbl) = doc.get("target").and_then(Item::as_table) {
        for (cfg, cfg_item) in target_tbl {
            let Some(cfg_tbl) = cfg_item.as_table() else {
                continue;
            };
            if let Some(Item::Table(deps_tbl)) = cfg_tbl.get("build-dependencies") {
                for (name, item) in deps_tbl {
                    let spec = parse_dev_dep_entry(name, item, manifest_dir, Section::Build)
                        .with_context(|| {
                            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "parsing [target.{cfg}.build-dependencies.{name}] in {}",
                            format!(
                                "parsing [target.{cfg}.build-dependencies.{name}] in {}",
                                manifest_path.display()
                            )
                        })?;
                    out.push(spec);
                }
            }
        }
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    }

    Ok(out)
}

/// Walk `doc` to the table at `path` and append every entry as a `DevDepSpec` into `out`.
///
/// # Errors
///
/// Returns an error for the first dep entry that fails to parse.
/// Missing tables along `path` are NOT errors — they just mean the
/// section doesn't exist in this manifest, which is normal.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn collect_dev_deps(
    doc: &DocumentMut,
    path: &[&str],
    manifest_dir: &Path,
    section: Section,
    out: &mut Vec<DevDepSpec>,
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
) -> Result<()> {
    let mut cur: &Item = doc.as_item();
    for key in path {
        // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
        let Some(tbl) = cur.as_table() else {
            return Ok(());
        };
        // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
        let Some(next) = tbl.get(key) else {
            return Ok(());
        };
        cur = next;
    }
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(deps_tbl) = cur.as_table() else {
        return Ok(());
    };
    for (name, item) in deps_tbl {
        let spec = parse_dev_dep_entry(name, item, manifest_dir, section)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("parsing dep entry `{name}`")`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("parsing dep entry `{name}`"))?;
        out.push(spec);
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    Ok(())
}

/// Parse a single dev/normal dep entry into a `DevDepSpec`.
///
// TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![dir.to_path_buf()]`; use a memory-mapped, reused-buffer, or borrowed alternative
/// # Errors
///
/// Returns an error when the entry's TOML shape isn't a string
/// version requirement, an inline table, or an explicit table — or
/// when one of those tables contains an unrecognised key or a known
// TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
/// key with the wrong type. Strict-parse on purpose: every silent
/// drop in this layer caused a downstream debugging session
/// previously (see Bug #6: `registry = "fthm"` vanished without
/// trace), so we fail loudly and force the parser to track cargo's
/// real key set.
fn parse_dev_dep_entry(
    name: &str,
    item: &Item,
    manifest_dir: &Path,
    section: Section,
) -> Result<DevDepSpec> {
    let mut spec = DevDepSpec {
        section,
        // TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        name: name.to_owned(),
        rename: None,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        version_req: String::new(),
        path: None,
        registry: None,
        git: None,
        git_ref: None,
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        features: Vec::new(),
        uses_default_features: true,
        workspace_inherited: false,
        optional: false,
    };
    match item {
        Item::Value(Value::String(version_str)) => {
            version_str.value().clone_into(&mut spec.version_req);
        }
        Item::Value(Value::InlineTable(inline)) => {
            fill_dev_dep_from_pairs(&mut spec, inline.iter(), manifest_dir)?;
        }
        Item::Table(table) => {
            fill_dev_dep_from_table(&mut spec, table, manifest_dir)?;
        }
        Item::None | Item::ArrayOfTables(_) => {
            bail!(
                "dep `{name}` has an unsupported entry shape — expected a string version requirement or an inline/explicit table",
            );
        }
        Item::Value(other) => {
            bail!(
                "dep `{name}` has top-level value of type `{}` — expected a string version requirement or an inline table",
                toml_type_name(other)
            );
        }
    }
    Ok(spec)
}

/// Apply every `(key, value)` pair from an iterator into `spec`.
///
// TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// # Errors
///
/// Propagates the first error returned by [`apply_dev_dep_field`].
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn fill_dev_dep_from_pairs<'pair>(
    spec: &mut DevDepSpec,
    entries: impl Iterator<Item = (&'pair str, &'pair Value)>,
    manifest_dir: &Path,
) -> Result<()> {
    for (key, val) in entries {
        apply_dev_dep_field(spec, key, val, manifest_dir)?;
    }
    Ok(())
}

/// Apply every value-typed cell of a TOML `Table` into `spec`.
///
/// # Errors
///
/// Propagates the first error returned by [`apply_dev_dep_field`]. A
/// nested table or array-of-tables under a dep entry is itself an
/// error — cargo dep-table fields are strictly inline values.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn fill_dev_dep_from_table(
    spec: &mut DevDepSpec,
    table: &Table,
    manifest_dir: &Path,
) -> Result<()> {
    for (key, item) in table {
        let Some(val) = item.as_value() else {
            bail!(
                "dep `{}` has key `{key}` with a non-value shape (nested table or array-of-tables) — only inline values are supported",
                spec.name,
            );
        };
        apply_dev_dep_field(spec, key, val, manifest_dir)?;
    }
    Ok(())
}

/// Apply one `key = val` pair from a dev/normal dep entry into `spec`.
///
/// # Errors
///
/// Returns an error when `key` is not one of the cargo-recognised
/// dep-table keys this parser understands, or when the value's TOML
/// type doesn't match the key's expected shape (e.g. `version = 42`
/// instead of `version = "0.1"`). Silent drops let consumer-side
/// configuration (e.g. `registry = "fthm"`) vanish without diagnostic
/// — every silent drop costs a downstream debugging session, so we
/// fail loudly here and force the parser to be updated whenever cargo
/// grows new keys.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn apply_dev_dep_field(
    spec: &mut DevDepSpec,
    key: &str,
    val: &Value,
    manifest_dir: &Path,
) -> Result<()> {
    match key {
        "workspace" => {
            // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
            let flag = val.as_bool().ok_or_else(|| {
                anyhow!(
                    "dep `{}`: `workspace` must be a boolean, got {}",
                    spec.name,
                    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
                    toml_type_name(val) // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                )
            })?;
            if flag {
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                spec.workspace_inherited = true;
            }
        }
        "version" => {
            // TODO(lint/no-to-string): owned-string conversion via `require_string(val, &spec.name, "version")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            spec.version_req = require_string(val, &spec.name, "version")?.to_owned();
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::from( "rudzio surface found in cargo targets that the v2 bridge does not link \
        }
        "path" => {
            let text = require_string(val, &spec.name, "path")?;
            spec.path = Some(manifest_dir.join(text));
        }
        "git" => {
            // TODO(lint/no-to-string): owned-string conversion via `require_string(val, &spec.name, "git")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            spec.git = Some(require_string(val, &spec.name, "git")?.to_owned());
        }
        "rev" => {
            spec.git_ref = Some(GitRef::Rev(
                // TODO(lint/no-to-string): owned-string conversion via `require_string(val, &spec.name, "rev")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                require_string(val, &spec.name, "rev")?.to_owned(),
            ));
        }
        "branch" => {
            spec.git_ref = Some(GitRef::Branch(
                // TODO(lint/no-to-string): owned-string conversion via `require_string(val, &spec.name, "branch")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                require_string(val, &spec.name, "branch")?.to_owned(),
            ));
        }
        "tag" => {
            spec.git_ref = Some(GitRef::Tag(
                // TODO(lint/no-to-string): owned-string conversion via `require_string(val, &spec.name, "tag")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                require_string(val, &spec.name, "tag")?.to_owned(),
            ));
        }
        "features" => {
            spec.features = require_string_array(val, &spec.name, "features")?;
        }
        "default-features" => {
            spec.uses_default_features = require_bool(val, &spec.name, "default-features")?;
        }
        "optional" => {
            spec.optional = require_bool(val, &spec.name, "optional")?;
        }
        "package" => {
            let text = require_string(val, &spec.name, "package")?;
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            spec.rename = Some(spec.name.clone());
            text.clone_into(&mut spec.name);
        }
        "registry" => {
            // TODO(lint/no-to-string): owned-string conversion via `require_string(val, &spec.name, "registry")?.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            spec.registry = Some(require_string(val, &spec.name, "registry")?.to_owned());
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating aggregator dir {}", out_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        }
        other => {
            bail!(
                "dep `{}` carries unrecognised key `{other}`. Either it's a typo, or this version of cargo-rudzio doesn't yet know about it. Recognised keys: workspace, version, path, git, rev, branch, tag, features, default-features, optional, package, registry. Open an issue if you believe `{other}` is a valid cargo key.",
                spec.name,
            );
        } // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("opening aggregator lock file {}", lock_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    }
    Ok(())
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("acquiring aggregator lock {}", lock_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
}

/// Coerce a `Value` to `&str` or bail with a typed diagnostic.
fn require_string<'val>(val: &'val Value, dep: &str, key: &str) -> Result<&'val str> {
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    val.as_str().ok_or_else(|| {
        anyhow!(
            "dep `{dep}`: `{key}` must be a string, got {}",
            toml_type_name(val)
        )
    })
}

/// Coerce a `Value` to `bool` or bail with a typed diagnostic.
// TODO(lint/shared-error-types): error type `bool` is returned by 7 functions; give each function its own error type and wrap shared causes as variants
fn require_bool(val: &Value, dep: &str, key: &str) -> Result<bool> {
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    val.as_bool().ok_or_else(|| {
        anyhow!(
            "dep `{dep}`: `{key}` must be a boolean, got {}",
            toml_type_name(val)
        )
    })
}

/// Coerce a `Value` to a `Vec<String>` (array of strings) or bail.
// TODO(lint/shared-error-types): error type `Vec<String>` is returned by 5 functions; give each function its own error type and wrap shared causes as variants
fn require_string_array(val: &Value, dep: &str, key: &str) -> Result<Vec<String>> {
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    let arr = val.as_array().ok_or_else(|| {
        anyhow!(
            "dep `{dep}`: `{key}` must be an array of strings, got {}",
            toml_type_name(val)
        )
    })?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::with_capacity(arr.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<String> = Vec::with_capacity(arr.len());
    for (idx, entry) in arr.iter().enumerate() {
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        let text = entry.as_str().ok_or_else(|| {
            anyhow!(
                "dep `{dep}`: `{key}[{idx}]` must be a string, got {}",
                toml_type_name(entry)
            )
        })?;
        // TODO(lint/no-to-string): owned-string conversion via `text.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        out.push(text.to_owned());
    }
    Ok(out)
}

/// Render a `Value`'s TOML type as a human-readable string for use
/// in parse-error diagnostics.
// TODO(lint/no-static-lifetime): `'static` lifetime pins data to the program lifetime and hides the real owner; use a named lifetime or an owned value instead
const fn toml_type_name(val: &Value) -> &'static str {
    match val {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("removing {}", path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        Value::String(_) => "string",
        Value::Integer(_) => "integer",
        Value::Float(_) => "float",
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("removing {}", src_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        Value::Boolean(_) => "boolean",
        Value::Datetime(_) => "datetime",
        Value::Array(_) => "array",
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("removing {}", members_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        Value::InlineTable(_) => "inline table",
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating {}", src_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    }
}

/// True iff `path` is a `.rs` file with a rudzio TEST surface marker.
///
/// "Test surface" = `#[rudzio::test]`, `#[rudzio::suite]`, or the
/// `rudzio_test` cfg gate. Specifically excludes `#[rudzio::main]`
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing bridge crate for member `{}`", member.package_name)`; use a memory-mapped, reused-buffer, or borrowed alternative
/// — files with `rudzio::main` are standalone test runners that
/// self-aggregate (the existing rudzio dogfood pattern under
/// `fixtures/src/bin/*.rs` and `examples/*.rs`); their test
/// surface is intentional and must NOT be flagged as unmounted.
///
/// Substring scan, same convention as `detect_src_rudzio_suite` at
/// line 1323 — false positives from markers embedded in comments
/// are tolerated. Over-reporting in a hard-error path is fine;
/// under-reporting is the Bug #16 silent-failure class.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn rs_file_contains_rudzio_test_marker(path: &Path) -> bool {
    if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
        return false;
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "writing per-bin bridge crate for `{}::{}`",
    }
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    text.contains("rudzio::test") || text.contains("rudzio::suite") || text.contains("rudzio_test")
}

/// True iff `path` is a `.rs` file containing `rudzio::main`.
///
/// Used by the integrity check to distinguish standalone test
/// runners (self-aggregating: a `#[rudzio::main]` in the bin /
/// example / bench source means the target IS the runner, doesn't
/// need a bridge) from accidentally-invisible test surface (the
/// Bug #16 class: rudzio test markers in a bin source with no
/// `rudzio::main` anywhere — these vanish into a compile unit the
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "writing standalone-bin crate for `{}::{}`",
/// aggregator does not link).
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn rs_file_contains_rudzio_main(path: &Path) -> bool {
    if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
        return false;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    text.contains("rudzio::main")
}

/// Walk `dir` recursively, returning a tuple `(test_files, has_main)`.
///
/// `test_files` is every `.rs` file containing a rudzio TEST
/// surface marker (per `rs_file_contains_rudzio_test_marker`).
/// `has_main` is `true` iff any `.rs` file in the tree contains
/// `rudzio::main`. The integrity check skips the whole subtree
/// when `has_main` is true — it's a self-aggregating standalone
/// runner, not an accidentally-invisible surface.
///
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing test-binary proxies under {}", out_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Unreadable directories are tolerated silently — same convention
/// as `detect_src_rudzio_suite`: unreadable files surface their own
/// errors later in the build.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn walk_dir_for_test_markers_and_main(dir: &Path) -> (Vec<PathBuf>, bool) {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut test_files: Vec<PathBuf> = Vec::new();
    let mut has_main = false;
    if !dir.is_dir() {
        return (test_files, has_main);
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `vec![dir.to_path_buf()]`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut stack: Vec<PathBuf> = vec![dir.to_path_buf()];
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `proxies .iter()
    while let Some(current_dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current_dir) else {
            continue;
        };
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "generating bridge lib.rs for member `{}`",
            let path = entry.path();
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                stack.push(path);
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "writing bridge lib.rs at {}",
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            if text.contains("rudzio::main") {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing Cargo.toml under {}", out_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
                has_main = true;
            }
            if text.contains("rudzio::test")
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing src/main.rs under {}", out_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
                || text.contains("rudzio::suite")
                || text.contains("rudzio_test")
            {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing build.rs under {}", out_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
                test_files.push(path);
            }
        }
    }
    (test_files, has_main)
}

/// Enumerate every rudzio marker in `member`'s unmounted target trees.
///
/// Covers `[[bin]]`, `[[example]]`, and `[[bench]]` source trees.
/// Cargo conventions:
///
///   * `src/main.rs`            → default `[[bin]]`, flat
///   * `src/bin/<n>.rs`         → `[[bin]]` "n", flat
///   * `src/bin/<n>/main.rs`    → `[[bin]]` "n", directory-style
///   * `examples/<n>.rs`        → `[[example]]` "n", flat
///   * `examples/<n>/main.rs`   → `[[example]]` "n", directory-style
///   * `benches/<n>.rs`         → `[[bench]]` "n", flat
///   * `benches/<n>/main.rs`    → `[[bench]]` "n", directory-style
///
/// For directory-style targets (parent dir basename matches target
/// name) the helper walks the parent recursively, catching
/// submodule files like `src/bin/server/ops.rs`. For flat targets
/// only the single `src_path` file is checked — its parent dir is
/// shared with sibling targets and `MemberBin` doesn't carry
/// enough info to distinguish.
///
/// Examples/benches use the conventional `<manifest_dir>/examples/`
/// and `<manifest_dir>/benches/` paths; the function walks each
/// recursively when present.
fn enumerate_unmounted_markers(member: &MemberPlan) -> Vec<MarkerLocation> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<MarkerLocation> = Vec::new();

    // `[[bin]]` targets are handled structurally by per-bin bridge
    // crates (see `collect_bridged_bin_targets` and
    // `write_bin_bridge_crate`, Bug #19 fix): each bin whose source
    // contains rudzio test markers but no `rudzio::main` gets its own
    // sibling bridge crate whose `[lib] path` points at the bin's
    // `main.rs`, so the markers reach `TEST_TOKENS` via the
    // aggregator's link path against the per-bin bridge's rlib.
    // Standalone bins (with `rudzio::main` in the source tree) are
    // skipped — they self-aggregate. Either way, no `[[bin]]` finding
    // lands here.

    // `[[example]]` and `[[bench]]` have no structural support yet.
    // Walk each top-level dir. If ANY file in the tree has
    // `rudzio::main` the whole tree is treated as standalone runners
    // (the existing `examples/*.rs` pattern in this repo). Otherwise
    // every test-marker-bearing file is reported as unmounted.
    // Per-target granularity inside these dirs would require
    // threading example/bench target metadata through `MemberPlan`;
    // the all-or-nothing heuristic is sufficient for the Bug #16
    // family and gets refined when structural support for these
    // target kinds lands.
    let examples_dir = member.manifest_dir.join("examples");
    let (example_files, examples_have_main) = walk_dir_for_test_markers_and_main(&examples_dir);
    if !examples_have_main {
        for path in example_files {
            out.push(MarkerLocation {
                path,
                target_kind: UnmountedTargetKind::Example,
            });
        }
    }

    let benches_dir = member.manifest_dir.join("benches");
    let (bench_files, benches_have_main) = walk_dir_for_test_markers_and_main(&benches_dir);
    if !benches_have_main {
        for path in bench_files {
            out.push(MarkerLocation {
                path,
                target_kind: UnmountedTargetKind::Bench,
            });
        }
    }

    out
}

/// Bug #16 integrity invariant: refuse `write_runner` if any marker is unmounted.
///
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
/// Walks every member's `[[bin]]` / `[[example]]` / `[[bench]]`
/// source trees looking for rudzio surface markers
/// (`#[rudzio::test]` / `rudzio::suite` / `rudzio_test`). Any
/// finding surfaces as a hard error naming every offending file
/// path, rather than silently producing a green run with the
/// marker's test absent. Called from `write_runner` at its first
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("wiping stale bridge dir {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// line so the failure triggers before any filesystem state is
/// created.
///
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating bridge dir {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// # Errors
///
/// Returns `Err` when one or more markers are found in `[[bin]]`,
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing bridge Cargo.toml at {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// `[[example]]`, or `[[bench]]` source trees. The error message
/// lists every offending file path and target kind so the user
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing bridge build.rs at {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// can locate them without re-scanning.
#[inline]
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
pub fn validate_no_unmounted_markers(plan: &Plan) -> Result<()> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut findings: Vec<(String, MarkerLocation)> = Vec::new();
    for member in &plan.members {
        for loc in enumerate_unmounted_markers(member) {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            findings.push((member.package_name.clone(), loc));
        }
    }
    if findings.is_empty() {
        return Ok(());
    }

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::from( "rudzio surface found in cargo targets that the v2 bridge does not link \
    let mut msg = String::from(
        "rudzio surface found in cargo targets that the v2 bridge does not link \
         into the aggregator's `TEST_TOKENS` slice. As a result these tests \
         would silently never run.\n\n\
         Affected files:\n",
    );
    for (member_name, loc) in &findings {
        // `writeln!` into a `String` is infallible, but the return
        // value is `#[must_use]`. Bind it to a typed name so the
        // intent is explicit (same pattern as `suite_codegen.rs`'s
        // `_alias_emit: FmtResult = writeln!(...)`).
        let _line_emit: FmtResult = writeln!(
            msg,
            "  {kind} in member `{member}`: {path}",
            kind = loc.target_kind.label(),
            member = member_name,
            path = loc.path.display(),
        );
    }
    msg.push_str(
        "\nResolve EACH by either:\n\
         // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
         \x20\x201. Moving the testable surface to `src/lib.rs` (and its module \
         tree) or `tests/` (integration test target).\n\
         \x20\x202. Filing an upstream issue for structural bridge support of \
         the affected target kind. `[[bin]]` support is tracked under Bug #16; \
         `[[example]]` and `[[bench]]` have no active design.\n",
    );
    Err(anyhow!("{msg}"))
}

// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("wiping stale bin bridge dir {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Acquire the exclusive per-aggregator generation lock.
///
/// Creates the output directory and a `<out_dir>/.rudzio.lock` file if
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating bin bridge dir {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// absent, then blocks until the advisory lock is acquired. Returns the
/// open handle; dropping it releases the lock. Callers must hold the
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rendering bin bridge Cargo.toml at {}",
/// returned handle across both [`write_runner`] and the inner cargo
/// build.
///
/// Two `cargo rudzio test` invocations against the same workspace
/// resolve to the same [`Plan::aggregator_subdir_name`] (same workspace
/// hash + build stamp) and therefore regenerate the same files under the
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing bin bridge Cargo.toml at {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// same output directory. [`write_runner`] wipes and rewrites `src/` /
/// `members/` on every invocation; without serialisation one invocation
/// races another's `fs::write` (`ENOENT` / `ENOTEMPTY`). Cargo's build
/// lock serialises only the build phase, so the lock must also be held
/// across the inner build — otherwise a later invocation's regeneration
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing bin bridge build.rs at {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// can clobber an earlier invocation's in-flight build.
#[inline]
pub fn lock_aggregator_dir(out_dir: &Path) -> Result<fs::File> {
    fs::create_dir_all(out_dir)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating aggregator dir {}", out_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("creating aggregator dir {}", out_dir.display()))?;
    let lock_path = out_dir.join(".rudzio.lock");
    let file = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("opening aggregator lock file {}", lock_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("opening aggregator lock file {}", lock_path.display()))?;
    // TODO(lint/shared-error-types): error type `Table` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
    file.lock()
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("acquiring aggregator lock {}", lock_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("acquiring aggregator lock {}", lock_path.display()))?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    Ok(file)
}

/// Write the generated aggregator crate to `out_dir`.
///
/// Recreates `Cargo.toml`, `build.rs`, `src/main.rs`, `src/tests.rs`,
/// and the `members/` bridge crates each call. Existing `target/` and
/// `Cargo.lock` artefacts are preserved.
///
/// # Errors
///
/// Returns an error when any filesystem write fails or when the
/// generated bridge / Cargo.toml content cannot be produced.
#[inline]
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
pub fn write_runner(plan: &Plan, out_dir: &Path) -> Result<()> {
    // Integrity invariant for the Bug #16 defect family: refuse
    // to emit an aggregator if any member has rudzio surface in a
    // target kind the v2 bridge does not link. This is the first
    // line of `write_runner` so the failure triggers before any
    // TODO(lint/no-to-string): owned-string conversion via `dep.rename.as_deref().unwrap_or(&dep.name).to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    // filesystem state is touched.
    validate_no_unmounted_markers(plan)?;

    // Bug #18 orphan-detection note (deferred): a `cargo-rudzio`
    // version change creates a new aggregator dir alongside any
    // previous version's dir under the same target root. A future
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // enhancement could surface a one-line note pointing at the
    // manual cleanup command (`rm -rf <target>/rudzio-auto-runner-*`).
    // Held out of this commit because the canonical mechanism
    // (`eprintln!`) is forbidden by the workspace `print_stderr`
    // restriction lint and the Phase 0c policy forbids `#[expect]`
    // escape hatches. Routes via a structured logger or a
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // `cargo-rudzio`-level diagnostic API are the proper future-fix.

    // Regenerate our own files from scratch. Preserve the aggregator's
    // `target/` directory across invocations — blowing it away on every
    // run would force a full recompile of the entire workspace every
    // time, and on macOS `remove_dir_all` additionally races with cargo
    // lock files still being written (ENOTEMPTY under concurrent IO).
    //
    // ENOENT tolerance: two `cargo rudzio test` invocations against
    // the SAME workspace (same `aggregator_subdir_name`) can race on
    // the cleanup phase below — invocation A removes a file in the
    // ~5 ms window between B's `path.exists()` check (sees: yes) and
    // B's `fs::remove_file` call (sees: ENOENT). The original code
    // surfaced that race as a hard error
    // (`cargo-rudzio: removing .../Cargo.toml: No such file or
    // directory`); treating `NotFound` as success makes the cleanup
    // idempotent without introducing a lock. Other IO errors still
    // propagate.
    let src_dir = out_dir.join("src");
    for path in [
        out_dir.join("Cargo.toml"),
        out_dir.join("Cargo.lock"),
        out_dir.join("build.rs"),
    ] {
        // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
        remove_file_tolerating_missing(&path)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("removing {}", path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("removing {}", path.display()))?;
    }
    remove_dir_all_tolerating_missing(&src_dir)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("removing {}", src_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("removing {}", src_dir.display()))?;
    let members_dir = out_dir.join("members");
    remove_dir_all_tolerating_missing(&members_dir)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("removing {}", members_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("removing {}", members_dir.display()))?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating {}", src_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    fs::create_dir_all(&src_dir).with_context(|| format!("creating {}", src_dir.display()))?;

    for member in &plan.members {
        if !bridge_applies_to(member) {
            continue;
        }
        write_bridge_crate(plan, member, &members_dir).with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing bridge crate for member `{}`", member.package_name)`; use a memory-mapped, reused-buffer, or borrowed alternative
            format!("writing bridge crate for member `{}`", member.package_name)
        })?;
    }

    // Bug #19 fix: emit a per-bin bridge crate for every member-bin
    // that needs one. Each per-bin bridge's `[lib] path` points
    // directly at the bin's `main.rs` so `crate::*` inside bin code
    // resolves at the bin root (the prior `#[path]`-mount approach
    // made `crate::api` resolve at the member bridge's root, which
    // broke every bin-internal `crate::` import).
    // TODO(lint/no-to-string): owned-string conversion via `doc.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    for member in &plan.members {
        for bin in collect_bridged_bin_targets(member) {
            write_bin_bridge_crate(plan, member, bin, &members_dir).with_context(|| {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "writing per-bin bridge crate for `{}::{}`",
                format!(
                    "writing per-bin bridge crate for `{}::{}`",
                    member.package_name, bin.name
                )
            })?;
        }
    }

    // Per-bin isolation fix: emit a standalone-bin crate for every
    // self-aggregating `#[rudzio::main]` bin. Each crate links the REAL
    // sibling dep graph (no `cfg(rudzio_test)`), so the fixture runs only
    // its own linkme registrations rather than the whole workspace's.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    for member in &plan.members {
        for bin in collect_standalone_bin_targets(member) {
            write_standalone_bin_crate(plan, member, bin, &members_dir).with_context(|| {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "writing standalone-bin crate for `{}::{}`",
                format!(
                    "writing standalone-bin crate for `{}::{}`",
                    member.package_name, bin.name
                )
            })?;
        }
    }

    // Bug #10 collision detection: two `[[test]]` binaries declaring
    // `mod <name>;` against DIFFERENT source files must fail loudly
    // here, not silently first-wins or transparently scope. The
    // error chain names every offending binary so the user can
    // rename or alias.
    detect_helper_collisions(plan)?;

    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    // Materialise the per-test-binary proxy tree under each bridge's
    // `<bridge>/src/proxies/` BEFORE writing bridge `src/lib.rs` —
    // the lib.rs references proxy file paths via `#[path = ...]` and
    // cargo will fail at compile time if the files don't yet exist.
    let proxies = collect_test_binary_proxies(plan, out_dir)?;
    write_test_binary_proxies(&proxies)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing test-binary proxies under {}", out_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("writing test-binary proxies under {}", out_dir.display()))?;

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("wiping stale standalone-bin dir {}", crate_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    // Generate each bridged member's `src/lib.rs`. Lib-bearing members
    // get the member's lib content + appended cfg(rudzio_test) test
    // and helper inclusions; bin-only members get a one-line stub lib
    // body (Decisions Log [C2]) so the aggregator's uniform
    // `extern crate <bridge>;` (Decisions Log [C3]) resolves
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rendering standalone-bin Cargo.toml at {}",
    // regardless of whether the wrapped member is lib- or bin-only.
    for member in &plan.members {
        if !bridge_applies_to(member) {
            continue;
        }
        let bridge_dir = members_dir.join(bridge_dir_name(member));
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "writing standalone-bin Cargo.toml at {}",
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `proxies .iter()
        let bridge_proxies: Vec<&TestBinaryProxy> = proxies
            .iter()
            .filter(|proxy| {
                proxy
                    .proxy_test_root
                    .starts_with(bridge_dir.join("src").join("proxies"))
            })
            .collect();
        let lib_rs = build_bridge_lib_rs(member, &bridge_proxies).with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "generating bridge lib.rs for member `{}`",
            format!(
                "generating bridge lib.rs for member `{}`",
                member.package_name
            )
        })?;
        fs::write(bridge_dir.join("src").join("lib.rs"), lib_rs).with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "writing bridge lib.rs at {}",
            format!(
                "writing bridge lib.rs at {}",
                bridge_dir.join("src").join("lib.rs").display()
            )
        })?;
    }

    let cargo_toml = build_cargo_toml(plan)?;
    fs::write(out_dir.join("Cargo.toml"), cargo_toml)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing Cargo.toml under {}", out_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("writing Cargo.toml under {}", out_dir.display()))?;

    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    fs::write(src_dir.join("main.rs"), build_main_rs(plan, out_dir)?)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing src/main.rs under {}", out_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("writing src/main.rs under {}", out_dir.display()))?;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating bridge src dir {}", bridge_src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative

    fs::write(out_dir.join("build.rs"), build_build_rs(plan))
        // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing build.rs under {}", out_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("writing build.rs under {}", out_dir.display()))?;

    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    Ok(())
}

/// Gates a member must pass to get a bridge crate generated.
///
/// Bridges apply under either of two conditions:
///
/// 1. The member has a `[lib]` target AND (rudzio surface in `src/**`
///    OR `[package.metadata.rudzio] force_bridge = true`). This is the
///    classic rudzio-suite case: the bridge re-points `[lib] path` at
///    the member's real src and makes `[dev-dependencies]` visible
///    under `--cfg rudzio_test`.
/// 2. The member declares at least one `[[bin]]` target. Under v2 the
///    bridge OWNS the bin compile (declares `[[bin]]` entries in its
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "symlinking bridge src entry {} -> {}",
///    own `Cargo.toml`, with the bridge's `build.rs` emitting
///    `cargo:rustc-env=CARGO_BIN_EXE_<n>=<path>`). This replaces the
///    legacy `expose_member_bins` cascade that spawned a nested
///    `cargo build --bins` from the aggregator's build script.
#[inline]
#[must_use]
pub const fn bridge_applies_to(member: &MemberPlan) -> bool {
    // Decisions Log [E7]: proc-macro members are not bridged in v2.
    // Cargo restricts proc-macro crate deps to proc-macro/build-dep
    // crates, which conflicts with the bridge's sibling-bridge dep
    // rule. A diagnostic warning is surfaced separately at plan time
    // (see `scan_proc_macro_members_in_plan`).
    if member.is_proc_macro {
        return false;
    }
    let lib_eligible =
        member.src_lib_path.is_some() && (member.has_src_rudzio_suite || member.force_bridge);
    let bin_eligible = !member.bin_targets.is_empty();
    // Under v2 every test source file is mounted into the wrapping
    // bridge's lib.rs as a `#[cfg(rudzio_test)] #[path] mod __rudzio_test_<id>;`
    // (replacing pre-v2's `#[path]` inclusion into the aggregator's own
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    // src/main.rs). A member that contributes integration test files
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    // — but has no rudzio surface in src/** AND no bins — therefore
    // also needs a bridge so its `#[rudzio::test]` registrations get
    // linked into the aggregator binary via `extern crate <bridge>;`.
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    // Without this, the linkme `TEST_TOKENS` distributed-slice section
    // is left empty and `from_raw_parts(NULL, 0)` aborts at startup.
    let test_eligible = !member.test_files.is_empty();
    lib_eligible || bin_eligible || test_eligible
}

/// Emit `<out>/<normalized>/Cargo.toml` for a member's bridge crate.
///
/// The bridge:
/// - declares `[package] name = "<member>_rudzio_bridge"` so cargo sees
///   it as a distinct crate (avoids collisions with the real member
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "symlinking bridge entry {} -> {}",
///   that the IDE / `cargo test -p <member>` still target);
/// - declares `[lib] name = "<member>" path = "<abs>/src/lib.rs"` so
///   `extern crate <member>;` in the aggregator's `src/main.rs` resolves
///   to the bridge's rlib (renamed via `package =` in the aggregator's
///   `[dependencies]`) and the compilation unit is the REAL src tree;
/// - carries `build = "<abs>/build.rs"` when the real member has one,
///   so build-script env vars (e.g. `rustc-env=SOMETHING=...`) still
///   fire at the bridge's compilation;
/// - merges `[dependencies]` ∪ `[dev-dependencies]` ∪ the target-cfg
///   variants of both into a single `[dependencies]` table, so
///   `use ::rudzio::...` + any fake/mockito/serde-json etc. in src
///   tests resolve when cargo compiles under `--cfg rudzio_test`;
/// - carries an empty `[workspace]` stanza so the bridge becomes its
///   own workspace root (the enclosing rudzio-auto-runner aggregator is
///   also its own workspace, and cargo rejects nested workspaces that
///   share `[workspace]` tables).
///
/// Bridges with a `[lib]` target also get a generated `src/lib.rs`
/// whose body is the member's lib content followed by appended
/// cfg(rudzio_test)-gated `#[path]`-mod declarations for the test
/// proxies and helpers belonging to this member. Members without a
/// lib (bin-only) get no `src/lib.rs`; their `[[bin]]` entries
/// reference the bin source paths directly.
///
/// # Errors
///
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
/// Returns an error when the bridge directory cannot be wiped /
// TODO(lint/no-std-io): forbidden `use std::io::ErrorKind;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
/// recreated, when the bridge `Cargo.toml` / `build.rs` cannot be
/// emitted, or when symlinking the member tree fails.
#[inline]
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
pub fn write_bridge_crate(plan: &Plan, member: &MemberPlan, out: &Path) -> Result<()> {
    let bridge_dir = out.join(bridge_dir_name(member));
    // Wipe any pre-existing bridge directory so stale symlinks from a
    // prior run (member entry renamed or removed) don't survive.
    if bridge_dir.exists() {
        fs::remove_dir_all(&bridge_dir)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("wiping stale bridge dir {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("wiping stale bridge dir {}", bridge_dir.display()))?;
    }
    fs::create_dir_all(&bridge_dir)
        // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating bridge dir {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/no-std-io): forbidden `use std::io::{Error, ErrorKind};`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
        .with_context(|| format!("creating bridge dir {}", bridge_dir.display()))?;
    let manifest = build_bridge_cargo_toml(plan, member)?;
    fs::write(bridge_dir.join("Cargo.toml"), manifest)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing bridge Cargo.toml at {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("writing bridge Cargo.toml at {}", bridge_dir.display()))?;
    fs::write(bridge_dir.join("build.rs"), build_bridge_build_rs(member)?)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing bridge build.rs at {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("writing bridge build.rs at {}", bridge_dir.display()))?;
    symlink_member_tree_into_bridge(&member.manifest_dir, &bridge_dir)?;
    // Decisions Log [C2]: bin-only bridges still need `<bridge>/src/`
    // to exist so the bridge-generated stub `src/lib.rs` (written by
    // the caller via `build_bridge_lib_rs`) can land there. The
    // materialize step is a no-op when the member has no `src/`
    // directory at all (e.g. synthetic test fixtures), and idempotent
    // otherwise.
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    materialize_bridge_src_dir(&member.manifest_dir, &bridge_dir)?;
    // TODO(lint/no-std-io): forbidden `use std::io::ErrorKind;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    Ok(())
}

/// Emit a per-bin bridge crate for `bin` under `out/<bin_bridge_dir_name>/`.
///
/// Bug #19 fix: bin source trees can no longer be `#[path]`-mounted
/// into their member's bridge (the mount made `crate::*` inside bin
/// code resolve at the member-bridge root, not the bin's, breaking
/// every bin-internal `crate::api::...` import). Each non-standalone
/// bin with rudzio test surface (filter logic in
/// `collect_bridged_bin_targets`) instead gets a sibling per-bin
/// bridge crate whose `[lib] path` points directly at the bin's
/// `main.rs`, so the bin source IS the lib's crate root and
/// `crate::*` resolves natively.
///
/// The per-bin bridge:
/// - has no `[[bin]]` of its own (the member bridge keeps its
///   `[[bin]]` entries unchanged; the per-bin bridge is lib-only);
/// - has no `[workspace]` (attaches to the aggregator's workspace,
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
///   same as the member bridge);
// TODO(lint/no-std-io): forbidden `use std::io::ErrorKind;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
/// - depends on every dep the member bridge depends on PLUS the
///   member bridge itself (so bin source's `use <member_pkg>::*`
///   resolves through the member bridge's compile unit).
///
/// # Errors
///
/// Returns an error when the bin bridge directory cannot be wiped /
/// recreated, or when the bin bridge `Cargo.toml` / `build.rs`
/// cannot be emitted.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn write_bin_bridge_crate(
    plan: &Plan,
    member: &MemberPlan,
    bin: &MemberBin,
    out: &Path,
) -> Result<()> {
    let bridge_dir = out.join(bin_bridge_dir_name(member, bin));
    if bridge_dir.exists() {
        fs::remove_dir_all(&bridge_dir)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("wiping stale bin bridge dir {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("wiping stale bin bridge dir {}", bridge_dir.display()))?;
    }
    fs::create_dir_all(&bridge_dir)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating bin bridge dir {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("creating bin bridge dir {}", bridge_dir.display()))?;
    let manifest = build_bin_bridge_cargo_toml(plan, member, bin).with_context(|| {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rendering bin bridge Cargo.toml at {}",
        format!(
            "rendering bin bridge Cargo.toml at {}",
            bridge_dir.display()
        )
    })?;
    fs::write(bridge_dir.join("Cargo.toml"), manifest)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing bin bridge Cargo.toml at {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("writing bin bridge Cargo.toml at {}", bridge_dir.display()))?;
    fs::write(
        bridge_dir.join("build.rs"),
        build_bin_bridge_build_rs(member),
    )
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing bin bridge build.rs at {}", bridge_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    .with_context(|| format!("writing bin bridge build.rs at {}", bridge_dir.display()))?;
    Ok(())
}

/// Build the standalone-bin crate's `[dependencies]` table.
///
/// A self-aggregating `#[rudzio::main]` fixture must link the REAL
/// dependency graph, not the test-only bridges. Sibling members resolve
/// to their real manifest dir via `render_build_dep` (which routes
/// bridged siblings through `render_build_sibling_real_dep`), and
/// `rudzio` resolves to the real rudzio spec — never the rudzio bridge.
/// The crate is compiled WITHOUT `cfg(rudzio_test)`, so the bridged
/// siblings' `#[cfg(any(test, rudzio_test))]` src tests stay out of the
/// fixture binary and linkme only sees the fixture's own registrations.
// TODO(lint/shared-error-types): error type `Table` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn build_standalone_bin_dependencies(plan: &Plan, member: &MemberPlan) -> Result<Table> {
    let mut deps = Table::new();

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut merged: BTreeMap<String, DevDepSpec> = BTreeMap::new();
    for dep in &member.dev_deps {
        // A standalone bin gets NO dev-deps: plain `cargo build --bin`
        // links only `[dependencies]`. `member.dev_deps` is the merged
        // union of `[dependencies]` (Regular) and `[dev-dependencies]`
        // (DevOnly); dropping DevOnly here keeps the standalone bin's
        // graph identical to what a normal bin sees.
        if dep.section.is_dev_only() {
            continue;
        }
        if dep.name == member.package_name {
            continue;
        }
        // Key by the package name (or the rename for an
        // `alias = { package = "real" }` entry). `render_build_dep` →
        // `render_build_sibling_real_dep` emits `path = ...` with NO
        // `package =` for a non-renamed sibling, so the key must be the
        // package name — not `dev_dep_entry_name`'s `lib_ident()`
        // (underscored extern name), which made cargo hunt for a package
        // literally named e.g. `foo_helpers` and fail resolution.
        // TODO(lint/no-to-string): owned-string conversion via `dep.rename.as_deref().unwrap_or(&dep.name).to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let entry_name = dep.rename.as_deref().unwrap_or(&dep.name).to_owned();
        merged
            .entry(entry_name)
            .and_modify(|existing| {
                for feat in &dep.features {
                    if !existing.features.contains(feat) {
                        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                        existing.features.push(feat.clone());
                        // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
                    }
                }
                existing.uses_default_features &= dep.uses_default_features;
                existing.section = existing.section.merge(dep.section);
            })
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            .or_insert_with(|| dep.clone());
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative

    for (entry_name, dep) in &merged {
        let item = render_build_dep(dep, plan)?;
        deps.insert(entry_name, item);
    }

    if member.package_name != RUDZIO_DEP && !deps.contains_key(RUDZIO_DEP) {
        let tbl = build_rudzio_inline_table(&plan.rudzio_spec);
        deps.insert(RUDZIO_DEP, Item::Value(Value::InlineTable(tbl)));
    }

    Ok(deps)
}

/// Render the standalone-bin crate's `Cargo.toml` for `bin` of `member`.
///
/// A standalone `#[rudzio::main]` bin is emitted as its own bin-only
/// crate so it links the REAL sibling deps (not the test-only bridges).
/// The crate declares exactly one `[[bin]]` (the fixture's source), the
/// real dependency graph, and the member's `[features]` table (so
/// feature-gated fixture source resolves identically to the bridge's).
#[inline]
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
pub fn build_standalone_bin_cargo_toml(
    plan: &Plan,
    member: &MemberPlan,
    bin: &MemberBin,
) -> Result<String> {
    let mut doc = DocumentMut::new();

    let mut pkg = Table::new();
    pkg.insert("name", value(standalone_bin_package_name(member, bin)));
    pkg.insert("version", value("0.0.0"));
    pkg.insert("edition", value(member.edition.as_str()));
    pkg.insert("publish", value(false));
    pkg.insert("build", value("build.rs"));
    doc.insert("package", Item::Table(pkg));

    let mut bins = ArrayOfTables::new();
    let mut bin_table = Table::new();
    bin_table.insert("name", value(bin.name.as_str()));
    let path_str = bin.src_path.to_string_lossy().replace('\\', "/");
    bin_table.insert("path", value(path_str));
    bins.push(bin_table);
    doc.insert("bin", Item::ArrayOfTables(bins));

    let deps_tbl = build_standalone_bin_dependencies(plan, member)?;
    doc.insert("dependencies", Item::Table(deps_tbl));

    if let Some(features_tbl) = build_bridge_features(plan, member) {
        doc.insert("features", Item::Table(features_tbl));
    }

    // TODO(lint/no-to-string): owned-string conversion via `doc.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    Ok(doc.to_string())
}

/// Synthesize the standalone-bin crate's `build.rs`.
///
/// Unlike the member bridge's build.rs, this does NOT emit
/// `cargo:rustc-cfg=rudzio_test`: the standalone bin must compile its
/// dependency graph WITHOUT that cfg so bridged siblings'
/// `#[cfg(any(test, rudzio_test))]` src tests are NOT compiled in (they
/// would leak their linkme registrations into the fixture's
/// `TEST_TOKENS`). It emits the member's real `CARGO_MANIFEST_DIR` /
/// `CARGO_PKG_*` / `CARGO_CRATE_NAME` overrides so `env!()` callsites in
/// the bin source resolve exactly as they would under a real
/// `cargo build --bin`. `CARGO_BIN_EXE_<n>` is emitted by the member
/// bridge's build.rs (which the integration test runs under), not here.
fn build_standalone_bin_build_rs(member: &MemberPlan) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = String::new();
    out.push_str("fn main() {\n");
    emit_member_env_overrides(&mut out, member);
    out.push_str("}\n");
    out
}

/// Emit a standalone-bin crate for `bin` under `out/<standalone_bin_dir_name>/`.
///
/// This is the per-`[[bin]]` isolation fix: a self-aggregating fixture
/// bin is NOT compiled inside the member bridge (whose `[dependencies]`
/// redirect siblings to their test-only bridges, leaking every bridged
/// sibling's linkme registrations into the fixture binary). Instead it
/// lives in its own bin-only crate that links the REAL dep graph.
///
/// # Errors
///
/// Returns an error when the crate directory cannot be wiped / recreated,
/// or when the `Cargo.toml` / `build.rs` cannot be emitted.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn write_standalone_bin_crate(
    plan: &Plan,
    member: &MemberPlan,
    bin: &MemberBin,
    out: &Path,
) -> Result<()> {
    let crate_dir = out.join(standalone_bin_dir_name(member, bin));
    if crate_dir.exists() {
        fs::remove_dir_all(&crate_dir)
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("wiping stale standalone-bin dir {}", crate_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
            .with_context(|| format!("wiping stale standalone-bin dir {}", crate_dir.display()))?;
    }
    fs::create_dir_all(&crate_dir)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating standalone-bin dir {}", crate_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("creating standalone-bin dir {}", crate_dir.display()))?;
    let manifest = build_standalone_bin_cargo_toml(plan, member, bin).with_context(|| {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "rendering standalone-bin Cargo.toml at {}",
        format!(
            "rendering standalone-bin Cargo.toml at {}",
            crate_dir.display()
        )
    })?;
    fs::write(crate_dir.join("Cargo.toml"), manifest).with_context(|| {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "writing standalone-bin Cargo.toml at {}",
        format!(
            "writing standalone-bin Cargo.toml at {}",
            crate_dir.display()
        )
    })?;
    fs::write(
        crate_dir.join("build.rs"),
        build_standalone_bin_build_rs(member),
    )
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing standalone-bin build.rs at {}", crate_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    .with_context(|| format!("writing standalone-bin build.rs at {}", crate_dir.display()))?;
    Ok(())
}

/// Create `<bridge>/src/` as a real directory (not a symlink) so the
/// bridge generator can place a generated `lib.rs` at
/// `<bridge>/src/lib.rs` while the rest of `<member>/src/`'s children
/// remain reachable via per-entry symlinks.
///
/// Skips `lib.rs` because the bridge writes its own (member's lib.rs
/// content + appended test inclusions). Every other top-level child of
/// `<member>/src/` — submodule files (`foo.rs`), submodule directories
/// (`foo/`), `bin/`, resource dirs, etc. — gets a symlink inside
/// `<bridge>/src/`. The `mod foo;` declaration emitted by the bridge's
/// `src/lib.rs` (copied verbatim from the member) then resolves
/// against `<bridge>/src/foo.rs` (symlink), producing the same compile
/// unit as if the member's lib had compiled under stock cargo.
///
/// Idempotent: if the bridge dir was previously partially-populated
/// the function tolerates existing entries (per-entry
/// `create_symlink` is itself EEXIST-tolerant for matching targets).
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn materialize_bridge_src_dir(member_dir: &Path, bridge_dir: &Path) -> Result<()> {
    let bridge_src = bridge_dir.join("src");
    fs::create_dir_all(&bridge_src)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating bridge src dir {}", bridge_src.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("creating bridge src dir {}", bridge_src.display()))?;
    let member_src = member_dir.join("src");
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Ok(entries) = fs::read_dir(&member_src) else {
        return Ok(());
    };
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        // The bridge generates its own `lib.rs` (member content +
        // appended test inclusions); skip the symlink so the generated
        // file can land at `<bridge>/src/lib.rs` without conflict.
        if name_str == "lib.rs" {
            // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
            continue;
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading member build.rs at {}", build_rs.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        let source = entry.path();
        let target = bridge_src.join(&name);
        create_symlink(&source, &target).with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "symlinking bridge src entry {} -> {}",
            format!(
                "symlinking bridge src entry {} -> {}",
                target.display(),
                source.display()
            )
        })?;
    }
    Ok(())
}

/// Symlink every non-skiplist top-level entry of the member's manifest
/// dir into the bridge dir. This makes `CARGO_MANIFEST_DIR`-relative
/// path lookups (e.g. `include_str!("data.json")`,
/// `sqlx::migrate!("migrations")`) resolve transparently under bridge
/// compile — the bridge dir becomes a structural twin of the member's
/// root, minus the Cargo.toml / build.rs that the bridge overrides.
///
/// If the member's `manifest_dir` is unreadable (e.g. synthetic test
/// fixtures using a fake path), the symlink pass is a no-op. Bridge
/// compile would fail anyway in that case — the no-op keeps synthetic
/// unit tests of Cargo.toml emission unaffected.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn symlink_member_tree_into_bridge(member_dir: &Path, bridge_dir: &Path) -> Result<()> {
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Ok(entries) = fs::read_dir(member_dir) else {
        return Ok(());
    };
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if BRIDGE_SKIPLIST.contains(&name_str) {
            continue;
        }
        let source = entry.path();
        let target = bridge_dir.join(&name);
        create_symlink(&source, &target).with_context(|| {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "symlinking bridge entry {} -> {}",
            format!(
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{}_rudzio_bridge",
                "symlinking bridge entry {} -> {}",
                target.display(),
                source.display()
            )
        })?;
    }
    Ok(())
}

/// Create a filesystem symlink from `source` to `target` (Unix variant).
///
/// `AlreadyExists` is treated as success when the existing symlink
/// already points to `source`. This makes the bridge-symlinking step
/// idempotent under concurrent same-workspace invocations: invocation
/// A creates the symlink between invocation B's `Path::exists()` check
/// (sees: no) and B's `symlink()` syscall (sees: EEXIST). The original
/// behaviour surfaced that race as
/// `symlinking bridge entry ... -> ...: File exists (os error 17)`;
/// validating the existing target matches the requested source keeps
/// the operation safe without introducing a lock.
///
/// A genuine conflict (existing symlink points to a DIFFERENT source)
/// still errors with the original `AlreadyExists` so the user sees
/// the inconsistent state rather than silent overwrite.
#[cfg(unix)]
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn create_symlink(source: &Path, target: &Path) -> IoResult<()> {
    // TODO(lint/no-std-io): forbidden `use std::io::ErrorKind;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    use std::io::ErrorKind;
    use std::os::unix::fs::symlink;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `plan .members
    match symlink(source, target) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => match fs::read_link(target) {
            Ok(existing) if existing == source => Ok(()),
            Ok(_) | Err(_) => Err(err),
        },
        Err(err) => Err(err),
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
}

/// Create a filesystem symlink from `source` to `target` (Windows stub).
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
#[cfg(windows)]
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn create_symlink(_source: &Path, _target: &Path) -> IoResult<()> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{base}_{suffix}")`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-std-io): forbidden `use std::io::{Error, ErrorKind};`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    use std::io::{Error, ErrorKind};
    Err(Error::new(
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        ErrorKind::Unsupported,
        "cargo-rudzio bridge symlinking is not yet implemented on Windows",
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    ))
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
}

/// `fs::remove_dir_all` that treats `NotFound` as success.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
///
/// Same race-tolerance rationale as
/// [`remove_file_tolerating_missing`]: under concurrent same-workspace
/// invocations, one invocation may have already removed the directory
/// between this invocation's `exists()` check and its remove call.
/// Treating `NotFound` as a no-op keeps the cleanup phase idempotent
/// without locking.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn remove_dir_all_tolerating_missing(path: &Path) -> IoResult<()> {
    // TODO(lint/no-std-io): forbidden `use std::io::ErrorKind;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    use std::io::ErrorKind;
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{member_ident}__bin__{bin_ident}",
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// `fs::remove_file` that treats `NotFound` as success.
///
/// Required for safety under concurrent `cargo rudzio test`
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{bin_ident}_rudzio_bridge_lib",
/// invocations against the same workspace (and thus the same
/// `aggregator_subdir_name`). Two invocations enter `write_runner`
/// roughly simultaneously, both pass the `path.exists()` guard, then
/// invocation A's `fs::remove_file` succeeds and invocation B's hits
/// `ENOENT`. Without this helper the original code surfaced that race
/// as `cargo-rudzio: removing .../Cargo.toml: No such file or
/// directory` even though both invocations agree on what the post-
/// cleanup state should be: the file is gone, both can proceed.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{member_ident}__bin__{bin_ident}_rudzio_bridge",
fn remove_file_tolerating_missing(path: &Path) -> IoResult<()> {
    // TODO(lint/no-std-io): forbidden `use std::io::ErrorKind;`; only `#[from] std::io::Error` and a `std::io::Result` return type inside a `Framer` impl are permitted
    use std::io::ErrorKind;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Append `cargo:rustc-env=<var>=<escaped-value>` directives to
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{member_ident}__standalone__{bin_ident}",
/// `out` for every standard `CARGO_*` env var that a v2 bridge
/// overrides on behalf of the wrapped member (per Decisions Log
/// [I5]/[I6]/[I7]/[E10]). Also emits
/// `cargo:rerun-if-changed=<member's manifest dir>` (Decisions Log
/// [E16]) so cargo reruns the bridge build script when the MEMBER's
/// real source tree changes (not just the bridge's symlinks +
/// generated files).
///
/// Cargo treats absent manifest fields as empty strings (see
/// `environment-variables.html#environment-variables-cargo-sets-for-crates`),
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{member_ident}__standalone__{bin_ident}_rudzio_bin",
/// so emitting `<var>=` with no value is the correct mirror for an
/// unset field — preserves `env!()` parity with the member's own
/// build.
fn emit_member_env_overrides(out: &mut String, member: &MemberPlan) {
    let manifest_dir_str = member.manifest_dir.to_string_lossy();
    let crate_name = member.lib_ident();
    // Decisions Log [E16]: explicit `rerun-if-changed` targets the
    // REAL member directory so changes to source files reachable via
    // bridge symlinks invalidate the bridge cache reliably. Without
    // this, cargo's default file-watching scans the bridge dir, where
    // symlinks-vs-target tracking is subtle.
    let escaped_member_dir = escape_str_literal(manifest_dir_str.as_ref());
    let _rerun_emit: FmtResult = writeln!(
        out,
        "    println!(\"cargo:rerun-if-changed={escaped_member_dir}\");"
    );
    // Order is intentional: identity vars first (NAME / CRATE_NAME),
    // then path/manifest vars, then version family, then descriptive
    // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
    // metadata, then links. Keeps the generated build.rs readable
    // when a human inspects it.
    let pairs: [(&str, &str); 17] = [
        ("CARGO_MANIFEST_DIR", manifest_dir_str.as_ref()),
        ("CARGO_PKG_NAME", &member.package_name),
        ("CARGO_CRATE_NAME", &crate_name),
        ("CARGO_PKG_VERSION", &member.version),
        ("CARGO_PKG_VERSION_MAJOR", &member.version_major),
        ("CARGO_PKG_VERSION_MINOR", &member.version_minor),
        ("CARGO_PKG_VERSION_PATCH", &member.version_patch),
        ("CARGO_PKG_VERSION_PRE", &member.version_pre),
        ("CARGO_PKG_AUTHORS", &member.authors),
        ("CARGO_PKG_DESCRIPTION", &member.description),
        ("CARGO_PKG_LICENSE", &member.license),
        ("CARGO_PKG_LICENSE_FILE", &member.license_file),
        ("CARGO_PKG_HOMEPAGE", &member.homepage),
        ("CARGO_PKG_REPOSITORY", &member.repository),
        ("CARGO_PKG_README", &member.readme),
        ("CARGO_PKG_RUST_VERSION", &member.rust_version),
        ("CARGO_MANIFEST_LINKS", &member.links),
    ];
    for (var, val) in pairs {
        let escaped = escape_str_literal(val);
        let _env_emit: FmtResult =
            writeln!(out, "    println!(\"cargo:rustc-env={var}={escaped}\");");
    }
}

/// Synthesize the bridge's `build.rs`.
///
/// Every bridge gets one — it is the per-compile-unit emission site for
/// `cargo:rustc-cfg=rudzio_test` that scopes the cfg to the bridge's
/// rustc invocation only (as opposed to propagating it through ambient
/// `RUSTFLAGS`, which leaked into nested `cargo build --bins` and
/// caused thousands of unresolved-crate errors in downstream bin
/// crates).
///
/// The build.rs also emits per-member `cargo:rustc-env` overrides for
/// the cargo environment variables that would otherwise carry the
/// bridge's synthetic values (`<member>_rudzio_bridge`, version
/// `0.0.0`, the bridge dir as manifest dir) instead of the member's
/// real ones — `CARGO_MANIFEST_DIR`, the full `CARGO_PKG_*` family,
/// `CARGO_CRATE_NAME`, `CARGO_MANIFEST_LINKS`, and one
/// `CARGO_BIN_EXE_<n>` per `[[bin]]` target declared in the bridge's
/// own `Cargo.toml`. The full env! parity set is emitted via
/// `emit_member_env_overrides`.
///
/// `CARGO_BIN_EXE_<n>` is computed from cargo's documented build-script
/// env vars (`OUT_DIR`, `CARGO_CFG_TARGET_OS`) — no nested `cargo build`,
/// no `.package-cache` flock cascade. `rudzio::bin!()`'s runtime
/// `current_exe()` fallback catches any drift from cargo's documented
/// output convention.
#[inline]
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
pub fn build_bridge_build_rs(member: &MemberPlan) -> Result<String> {
    // Forward the member's build.rs only when its source is forwardable
    // (no leading inner attributes / inner doc comments, which cannot be
    // `include!`d into a nested `mod` block).
    if let Some(build_rs) = &member.build_rs {
        validate_member_build_rs(member, build_rs)?;
    }

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = String::new();

    // Forwarded member build.rs: splice its body into a nested module at
    // module scope; its `main()` is invoked at the tail of the synth main().
    emit_member_build_mod(&mut out, member)?;

    if member.bin_targets.is_empty() {
        // Bin-less bridge — no path arithmetic needed.
        out.push_str("fn main() {\n");
        out.push_str("    println!(\"cargo:rustc-cfg=rudzio_test\");\n");
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `member .bin_targets
        out.push_str("    println!(\"cargo::rustc-check-cfg=cfg(rudzio_test)\");\n");
        emit_member_env_overrides(&mut out, member);
        emit_member_build_invocation(&mut out, member);
        out.push_str("}\n");
        return Ok(out);
    }

    // Bin-bearing bridge: emit `cargo:rustc-env=CARGO_BIN_EXE_<n>=<path>`
    // per `[[bin]]` declared in the bridge's Cargo.toml. The path is
    // computed inside the build.rs at compile time from:
    //
    //   * `CARGO_TARGET_DIR` (or its default `<workspace>/target`) —
    //     cargo always sets `CARGO_TARGET_DIR` for build scripts when
    //     the user (or our cargo-rudzio CLI) sets it; under v2 the
    //     CLI sets it unconditionally to `<aggregator>/target` so the
    //     bin output dir is well-defined.
    //   * `PROFILE` — `debug` or `release`.
    //   * `TARGET` vs `HOST` — when cross-compiling, cargo nests the
    //     final binary at `<target_dir>/<TARGET>/<profile>/<bin>`
    //     instead of `<target_dir>/<profile>/<bin>`. Detect via
    //     `TARGET != HOST`.
    //   * `CARGO_CFG_TARGET_OS` — for the `.exe` suffix on Windows.
    //
    // Path arithmetic uses `CARGO_TARGET_DIR` (not `OUT_DIR`) because
    // cargo 1.92+ supports separate `CARGO_BUILD_BUILD_DIR` for
    // intermediate artefacts vs `CARGO_TARGET_DIR` for final outputs.
    // OUT_DIR lives under `build-dir`; final bin lives under
    // `target`. Walking from OUT_DIR lands in the wrong tree when the
    // two are split.
    out.push_str("use std::env;\n");
    out.push_str("use std::path::PathBuf;\n\n");
    out.push_str("fn main() {\n");
    out.push_str("    println!(\"cargo:rustc-cfg=rudzio_test\");\n");
    out.push_str("    println!(\"cargo::rustc-check-cfg=cfg(rudzio_test)\");\n");
    emit_member_env_overrides(&mut out, member);
    out.push('\n');
    out.push_str("    let target_dir: PathBuf = env::var_os(\"CARGO_TARGET_DIR\")\n");
    out.push_str("        .map(PathBuf::from)\n");
    out.push_str("        .or_else(|| {\n");
    out.push_str("            // Fallback when CARGO_TARGET_DIR is unset: walk up from\n");
    out.push_str("            // OUT_DIR (`<build_dir>/<profile>/build/<pkg-hash>/out`)\n");
    out.push_str("            // 4 ancestors to land at `<build_dir>`, then assume the\n");
    out.push_str("            // build-dir == target-dir convention cargo uses when\n");
    out.push_str("            // CARGO_BUILD_BUILD_DIR isn't separately set.\n");
    out.push_str("            env::var_os(\"OUT_DIR\").map(|out_dir| {\n");
    // TODO(lint/no-to-string): owned-string conversion via `"warn".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    out.push_str("                PathBuf::from(out_dir)\n");
    out.push_str("                    .ancestors()\n");
    // TODO(lint/no-to-string): owned-string conversion via `"cfg(rudzio_test)".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    out.push_str("                    .nth(4)\n");
    out.push_str("                    .expect(\"OUT_DIR walked above the filesystem root\")\n");
    out.push_str("                    .to_path_buf()\n");
    out.push_str("            })\n");
    out.push_str("        })\n");
    out.push_str("        .expect(\"neither CARGO_TARGET_DIR nor OUT_DIR is set\");\n");
    out.push_str("    let profile = env::var(\"PROFILE\").expect(\"PROFILE must be set inside a cargo build script\");\n");
    out.push_str("    let target_triple = env::var(\"TARGET\").unwrap_or_default();\n");
    out.push_str("    let host_triple = env::var(\"HOST\").unwrap_or_default();\n");
    out.push_str("    let mut profile_dir = target_dir;\n");
    // TODO(lint/no-to-string): owned-string conversion via `doc.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    out.push_str("    if !target_triple.is_empty() && target_triple != host_triple {\n");
    out.push_str("        profile_dir.push(&target_triple);\n");
    out.push_str("    }\n");
    out.push_str("    profile_dir.push(&profile);\n");
    out.push_str("    let target_os = env::var(\"CARGO_CFG_TARGET_OS\").unwrap_or_default();\n");
    out.push_str("    let exe_ext = if target_os == \"windows\" { \".exe\" } else { \"\" };\n");
    for bin in &member.bin_targets {
        out.push('\n');
        let _bin_emit: FmtResult = writeln!(
            out,
            "    let bin_path = profile_dir.join(format!(\"{name}{{exe_ext}}\", exe_ext = exe_ext));",
            name = bin.name
        );
        let _print_emit: FmtResult = writeln!(
            out,
            "    println!(\"cargo:rustc-env=CARGO_BIN_EXE_{name}={{path}}\", path = bin_path.display());",
            name = bin.name
        );
    }
    emit_member_build_invocation(&mut out, member);
    out.push_str("}\n");
    Ok(out)
    // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
}

/// Emit the module-scope splice of the member's forwarded build.rs.
///
/// `include!`d into a nested `mod __member_build` so the member's
/// `fn main()` (which is private to that module) is reachable. A
/// `pub fn __run()` shim inside the module calls `main()` and discards
/// its (possibly `Result`-typed) return, so the synth `fn main()` can
/// invoke it without depending on the member's exact `main` signature.
/// The member build.rs is compiled as part of the synth build script, so
/// any `[build-dependencies]` re-emitted on the bridge manifest resolve
/// for its `use` statements.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn emit_member_build_mod(out: &mut String, member: &MemberPlan) -> Result<()> {
    // TODO(lint/let-else-fallback): let-else diverts to `return Ok(..)` — the missing/error case is silently converted to success; propagate instead (`?`, `return Err(..)`, `bail!`) or use `ok_or(..)?`
    let Some(build_rs) = &member.build_rs else {
        return Ok(());
    };
    let path_lit = escape_rust_string_literal(&build_rs.to_string_lossy())?;
    let _mod_emit: FmtResult = writeln!(
        out,
        "mod __member_build {{\n    include!({path_lit});\n\n    pub fn __run() {{\n        let _ = main();\n    }}\n}}"
    );
    Ok(())
}

/// Emit one `std::env::set_var` line (4-space indented, `unsafe`-wrapped
/// so it compiles under edition 2024 where `set_var` is `unsafe fn`).
#[inline]
fn emit_set_var_line(out: &mut String, var: &str, val: &str) {
    let escaped = escape_str_literal(val);
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("building bin bridge deps for `{}`", bin.name)`; use a memory-mapped, reused-buffer, or borrowed alternative
    let _line: FmtResult = writeln!(
        out,
        "    unsafe {{ std::env::set_var(\"{var}\", \"{escaped}\"); }}"
    );
}

/// Emit the build-script runtime-env prologue + `__member_build::main()`
/// invocation (4-space indented, inside `fn main()`).
///
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("../{}", bridge_dir_name(member))`; use a memory-mapped, reused-buffer, or borrowed alternative
/// The forwarded member build.rs reads its build-script env at RUNTIME
/// (`std::env::var`), so repoint `CARGO_MANIFEST_DIR` / `CARGO_MANIFEST_PATH`
/// / `CARGO_PKG_*` / `CARGO_CRATE_NAME` at the MEMBER's real values before
/// invoking it. `OUT_DIR` is deliberately left untouched: the member
/// build.rs writes into the SYNTH build script's `OUT_DIR`, which is the
/// same dir the member's `src/env!("OUT_DIR")` reads under the bridge
/// compile.
fn emit_member_build_invocation(out: &mut String, member: &MemberPlan) {
    if member.build_rs.is_none() {
        return;
    }
    let crate_name = member.lib_ident();
    let manifest_dir = member.manifest_dir.to_string_lossy();
    let manifest_path = member.manifest_dir.join("Cargo.toml");
    let manifest_path_str = manifest_path.to_string_lossy();

    emit_set_var_line(out, "CARGO_MANIFEST_DIR", manifest_dir.as_ref());
    emit_set_var_line(out, "CARGO_MANIFEST_PATH", manifest_path_str.as_ref());
    emit_set_var_line(out, "CARGO_PKG_NAME", &member.package_name);
    // TODO(lint/no-to-string): owned-string conversion via `"warn".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    emit_set_var_line(out, "CARGO_CRATE_NAME", &crate_name);
    emit_set_var_line(out, "CARGO_PKG_VERSION", &member.version);
    // TODO(lint/no-to-string): owned-string conversion via `"cfg(rudzio_test)".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    emit_set_var_line(out, "CARGO_PKG_VERSION_MAJOR", &member.version_major);
    emit_set_var_line(out, "CARGO_PKG_VERSION_MINOR", &member.version_minor);
    emit_set_var_line(out, "CARGO_PKG_VERSION_PATCH", &member.version_patch);
    emit_set_var_line(out, "CARGO_PKG_VERSION_PRE", &member.version_pre);
    emit_set_var_line(out, "CARGO_PKG_AUTHORS", &member.authors);
    emit_set_var_line(out, "CARGO_PKG_DESCRIPTION", &member.description);
    emit_set_var_line(out, "CARGO_PKG_LICENSE", &member.license);
    emit_set_var_line(out, "CARGO_PKG_LICENSE_FILE", &member.license_file);
    emit_set_var_line(out, "CARGO_PKG_HOMEPAGE", &member.homepage);
    emit_set_var_line(out, "CARGO_PKG_REPOSITORY", &member.repository);
    // TODO(lint/no-to-string): owned-string conversion via `doc.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    emit_set_var_line(out, "CARGO_PKG_README", &member.readme);
    emit_set_var_line(out, "CARGO_PKG_RUST_VERSION", &member.rust_version);
    emit_set_var_line(out, "CARGO_MANIFEST_LINKS", &member.links);

    out.push_str("    __member_build::__run();\n");
}

/// Fail loudly when the member's build.rs source cannot be forwarded into
/// the nested `mod __member_build` block (leading inner attributes or
/// inner doc comments) rather than emitting a cryptic rustc error.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn validate_member_build_rs(member: &MemberPlan, build_rs: &Path) -> Result<()> {
    let text = fs::read_to_string(build_rs)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading member build.rs at {}", build_rs.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("reading member build.rs at {}", build_rs.display()))?;
    let trimmed = text.trim_start();
    if trimmed.starts_with("#![") {
        bail!(
            "member `{}` build script {} begins with an inner attribute (`#![...]`). Inner attributes cannot be spliced into the generated bridge's nested `mod __member_build` block. Hoist the attribute to outer form (`#[...]`) so the build script can be forwarded and re-run under `cargo rudzio test`.",
            member.package_name,
            build_rs.display()
        );
    }
    if trimmed.starts_with("//!") {
        bail!(
            "member `{}` build script {} begins with an inner doc comment (`//!`). Inner doc comments cannot be spliced into the generated bridge's nested `mod __member_build` block. Convert them to plain `//` comments so the build script can be forwarded and re-run under `cargo rudzio test`.",
            member.package_name,
            build_rs.display()
        );
    }
    Ok(())
}

/// Synthesize a per-bin bridge's `build.rs`.
///
/// Per-bin bridges have no `[[bin]]` entries (the member bridge owns
/// `[[bin]]` compilation), so the bin-path arithmetic of
/// `build_bridge_build_rs` is unneeded. Just emits
/// `cargo:rustc-cfg=rudzio_test` + the matching
/// `rustc-check-cfg=cfg(rudzio_test)` registration + the per-member
/// env-var overrides via `emit_member_env_overrides` so `env!()` /
/// `CARGO_PKG_*` callsites inside bin source resolve to the wrapped
/// member's real metadata, not the per-bin bridge's synthetic
// TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// `<bin>_rudzio_bridge_lib` / `0.0.0` placeholders.
#[must_use]
fn build_bin_bridge_build_rs(member: &MemberPlan) -> String {
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = String::new();
    out.push_str("fn main() {\n");
    out.push_str("    println!(\"cargo:rustc-cfg=rudzio_test\");\n");
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    out.push_str("    println!(\"cargo::rustc-check-cfg=cfg(rudzio_test)\");\n");
    emit_member_env_overrides(&mut out, member);
    out.push_str("}\n");
    out
}

/// Cargo `[package] name` to use for `member`'s bridge crate.
#[inline]
#[must_use]
pub fn bridge_package_name(member: &MemberPlan) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{}_rudzio_bridge",
    format!(
        "{}_rudzio_bridge",
        crate_name_to_ident(&member.package_name)
    )
}

/// Subdirectory name (under the aggregator's `members/` dir) that holds the bridge for `member`.
#[inline]
#[must_use]
pub fn bridge_dir_name(member: &MemberPlan) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    crate_name_to_ident(&member.package_name)
}

/// The bridge `[lib] name` (and aggregator `extern crate` ident) for
/// `member`, disambiguated so two members that independently declare the
/// same `[lib] name` still get distinct crate names.
///
/// Cargo permits distinct packages sharing a lib name in one workspace (it
/// warns about the `lib<name>.rlib` output collision), but a single crate
/// depending on both links only one of them (the colliding rlibs shadow one
/// another). The aggregator depends on every bridge, so colliding members
/// must get distinct bridge lib names. Non-colliding members keep
/// `lib_ident()`; colliding members get a deterministic `_2`, `_3`, … suffix
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// in package-name order. The member's source still refers to its own lib by
/// `lib_ident()` via the bridge's `extern crate self as <lib_ident>;` alias,
/// which is independent of this name.
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
fn member_bridge_lib_name(member: &MemberPlan, plan: &Plan) -> Result<String> {
    if !bridge_applies_to(member) {
        return Ok(member.lib_ident());
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `plan .members
    let mut bridged: Vec<&MemberPlan> = plan
        .members
        .iter()
        .filter(|entry| bridge_applies_to(entry))
        .collect();
    bridged.sort_by(|lhs, rhs| lhs.package_name.cmp(&rhs.package_name));

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut used: BTreeSet<String> = BTreeSet::new();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for entry in bridged {
        let base = entry.lib_ident();
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let mut name = base.clone();
        let mut suffix = 2_u32;
        while used.contains(&name) {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{base}_{suffix}")`; use a memory-mapped, reused-buffer, or borrowed alternative
            name = format!("{base}_{suffix}");
            suffix = suffix
                .checked_add(1)
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                .ok_or_else(|| anyhow!("bridge lib name suffix overflow"))?;
        }
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        used.insert(name.clone());
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        names.insert(entry.package_name.clone(), name);
    }
    // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants

    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    names.remove(&member.package_name).ok_or_else(|| {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading member lib.rs at {}", lib_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        anyhow!(
            "bridged member `{}` missing from bridge lib name table",
            member.package_name
        )
    })
}
// TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)

/// Subdirectory name (under the aggregator's `members/` dir) that holds the per-bin bridge for `bin` of `member`.
#[must_use]
// TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
// TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(body.len().saturating_add(512))`; use a memory-mapped, reused-buffer, or borrowed alternative
fn bin_bridge_dir_name(member: &MemberPlan, bin: &MemberBin) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{member_ident}__bin__{bin_ident}",
    format!(
        "{member_ident}__bin__{bin_ident}",
        member_ident = crate_name_to_ident(&member.package_name),
        bin_ident = crate_name_to_ident(&bin.name),
    )
}

/// Cargo `[lib] name` (and aggregator `extern crate` identifier) for the per-bin bridge of `bin`.
#[must_use]
fn bin_bridge_lib_ident(_member: &MemberPlan, bin: &MemberBin) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{bin_ident}_rudzio_bridge_lib",
    format!(
        "{bin_ident}_rudzio_bridge_lib",
        bin_ident = crate_name_to_ident(&bin.name),
    )
}

/// Cargo `[package] name` to use for `bin`'s per-bin bridge crate of `member`.
#[must_use]
fn bin_bridge_package_name(member: &MemberPlan, bin: &MemberBin) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{member_ident}__bin__{bin_ident}_rudzio_bridge",
    format!(
        "{member_ident}__bin__{bin_ident}_rudzio_bridge",
        member_ident = crate_name_to_ident(&member.package_name),
        bin_ident = crate_name_to_ident(&bin.name),
    )
}

/// Subdirectory name (under the aggregator's `members/` dir) that holds
/// the standalone-bin crate for `bin` of `member`.
#[must_use]
fn standalone_bin_dir_name(member: &MemberPlan, bin: &MemberBin) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{member_ident}__standalone__{bin_ident}",
    format!(
        "{member_ident}__standalone__{bin_ident}",
        member_ident = crate_name_to_ident(&member.package_name),
        bin_ident = crate_name_to_ident(&bin.name),
    )
}

/// Cargo `[package] name` for `bin`'s standalone-bin crate of `member`.
#[must_use]
fn standalone_bin_package_name(member: &MemberPlan, bin: &MemberBin) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "{member_ident}__standalone__{bin_ident}_rudzio_bin",
    format!(
        "{member_ident}__standalone__{bin_ident}_rudzio_bin",
        member_ident = crate_name_to_ident(&member.package_name),
        bin_ident = crate_name_to_ident(&bin.name),
    )
}

/// Render the bridge crate's `Cargo.toml` for `member` as a TOML document string.
///
/// Mirrors the merged `[dependencies]` ∪ `[dev-dependencies]` of the
/// member, points `[lib] path` at the real `src/lib.rs`, and synthesises
/// a `build.rs` that emits `cargo:rustc-cfg=rudzio_test`.
///
/// # Errors
///
/// Returns an error when the member has no `src_lib_path`, or when
/// rendering any dependency entry into TOML fails.
#[inline]
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
pub fn build_bridge_cargo_toml(plan: &Plan, member: &MemberPlan) -> Result<String> {
    if member.src_lib_path.is_none() && member.bin_targets.is_empty() {
        bail!(
            "bridge requested for `{}` but the member has neither a [lib] target nor any [[bin]] targets",
            member.package_name
        );
    }

    let mut doc = DocumentMut::new();

    let mut pkg = Table::new();
    pkg.insert("name", value(bridge_package_name(member)));
    pkg.insert("version", value("0.0.0"));
    pkg.insert("edition", value(member.edition.as_str()));
    pkg.insert("publish", value(false));
    // The bridge symlinks the member's whole tree (except the skip
    // list) into its own directory, so `src/bin/*.rs`, `tests/*.rs`,
    // `examples/*.rs` and `benches/*.rs` are all physically present
    // under the bridge root. Cargo's default `autobins` /
    // `autotests` / `autoexamples` / `autobenches` discovery would
    // therefore promote every symlinked entry into an implicit target
    // of the bridge — recompiling standalone `#[rudzio::main]` bins
    // (which must link the REAL dep graph in their own crates) as
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "//! Stub bridge lib for bin-only member `{name}`.\n\
    // bridge bins that link the test-only bridge siblings, leaking the
    // whole workspace's linkme registry into each fixture binary. The
    // bridge declares its targets explicitly (`[lib]` plus non-
    // standalone `[[bin]]` entries), so all auto-discovery is off.
    pkg.insert("autobins", value(false));
    pkg.insert("autotests", value(false));
    pkg.insert("autoexamples", value(false));
    pkg.insert("autobenches", value(false));
    // Every bridge gets its own synthesised build.rs that emits
    // `cargo:rustc-cfg=rudzio_test` and the per-member
    // `CARGO_PKG_NAME` / `CARGO_MANIFEST_DIR` / `CARGO_BIN_EXE_<n>`
    // overrides. The member's own build.rs is never forwarded — its
    // emissions would scope to the member's standalone compile unit,
    // but the cfg needs to land on the bridge's compile unit instead.
    pkg.insert("build", value("build.rs"));
    doc.insert("package", Item::Table(pkg));

    // No `[workspace]` stanza here: the bridge deliberately attaches to
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    // the enclosing aggregator's workspace (which lists the bridge under
    // `[workspace] members`). Declaring a second `[workspace]` would
    // produce nested workspaces, which cargo rejects ("multiple
    // workspace roots found").

    // Every bridge declares `[lib]` (Decisions Log [C2]). For
    // lib-bearing members the bridge's generated `src/lib.rs` wraps
    // the real lib content + cfg(rudzio_test) proxy mounts; for
    // bin-only members it carries a stub body. Either way the
    // aggregator's uniform `extern crate <bridge>;` ([C3]) resolves.
    let mut lib = Table::new();
    lib.insert("name", value(member_bridge_lib_name(member, plan)?));
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("__rudzio_test_{binary_id}", binary_id = proxy.binary_id)`; use a memory-mapped, reused-buffer, or borrowed alternative
    // Path is bridge-local `src/lib.rs`. `materialize_bridge_src_dir`
    // creates `<bridge>/src/` as a real dir and writes the generated
    // lib.rs into it (or symlinks the member's source for lib-bearing
    // members — handled by `build_bridge_lib_rs` + the writer).
    lib.insert("path", value("src/lib.rs"));
    doc.insert("lib", Item::Table(lib));

    // `[[bin]]` entries per member bin: the bridge owns the compile
    // for each member binary, replacing the legacy
    // `expose_member_bins` cascade (nested `cargo build --bins`).
    // `path` is the absolute path to the member's bin source; cargo
    // compiles it as part of the bridge package, and the bridge's
    // build.rs emits `cargo:rustc-env=CARGO_BIN_EXE_<n>=<path>` so
    // `env!()` / `rudzio::bin!()` callsites resolve to the compiled
    // artefact (which lands in the aggregator's target dir under the
    // bridge's normal cargo output convention).
    // Standalone `#[rudzio::main]` bins are NOT compiled here: they are
    // emitted as their own crates (see `write_standalone_bin_crate`) so
    // they link the REAL sibling deps instead of the test-only bridges,
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    // isolating each fixture's linkme registry from the bridged siblings'.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `member .bin_targets
    let non_standalone_bins: Vec<&MemberBin> = member
        .bin_targets
        .iter()
        .filter(|bin| !bin_is_standalone(member, bin))
        .collect();
    if !non_standalone_bins.is_empty() {
        let mut bins = ArrayOfTables::new();
        for bin in non_standalone_bins {
            let mut bin_table = Table::new();
            bin_table.insert("name", value(bin.name.as_str()));
            let path_str = bin.src_path.to_string_lossy().replace('\\', "/");
            bin_table.insert("path", value(path_str));
            bins.push(bin_table);
        }
        doc.insert("bin", Item::ArrayOfTables(bins));
    }

    let deps_tbl = build_bridge_dependencies(plan, member)?;
    doc.insert("dependencies", Item::Table(deps_tbl));

    // [build-dependencies]: the member's build.rs is now forwarded into
    // the bridge's synth build.rs (see `build_bridge_build_rs`), so any
    // crates the member's build script `use`s must be re-declared here.
    // A build-dep on a bridged sibling resolves to the REAL sibling lib
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `member .bin_targets
    // (absolute path), not the test-only bridge.
    if let Some(build_deps_tbl) = build_bridge_build_dependencies(plan, member)? {
        doc.insert("build-dependencies", Item::Table(build_deps_tbl));
    }

    if let Some(features_tbl) = build_bridge_features(plan, member) {
        doc.insert("features", Item::Table(features_tbl));
    }

    // [lints.rust] block registers `cfg(rudzio_test)` so member src
    // that uses `cfg_attr(any(test, rudzio_test), ...)` doesn't draw
    // `unexpected cfg condition name: rudzio_test` warnings. The
    // bridge's build.rs already emits
    // `cargo::rustc-check-cfg=cfg(rudzio_test)`, but in practice
    // downstream cargo/rustc combinations have produced the warning
    // anyway during the metadata / pre-build phase — likely against
    // the member's original Cargo.toml before the bridge build script
    // runs. Belt-and-suspenders: declare the cfg directly in the
    // bridge manifest where rustc can't miss it.
    let mut lints_rust = Table::new();
    let mut unexpected_cfgs = InlineTable::new();
    // TODO(lint/no-to-string): owned-string conversion via `"warn".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    unexpected_cfgs.insert("level", Value::String(Formatted::new("warn".to_owned())));
    let mut check_cfg = Array::new();
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    // TODO(lint/no-to-string): owned-string conversion via `"cfg(rudzio_test)".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    check_cfg.push(Value::String(Formatted::new("cfg(rudzio_test)".to_owned())));
    unexpected_cfgs.insert("check-cfg", Value::Array(check_cfg));
    lints_rust.insert(
        "unexpected_cfgs",
        Item::Value(Value::InlineTable(unexpected_cfgs)),
    );
    let mut lints_tbl = Table::new();
    lints_tbl.insert("rust", Item::Table(lints_rust));
    doc.insert("lints", Item::Table(lints_tbl));

    // TODO(lint/no-to-string): owned-string conversion via `doc.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    Ok(doc.to_string())
}

/// Render the per-bin bridge crate's `Cargo.toml` for `bin` of `member` as a TOML document string.
///
/// Mirrors `build_bridge_cargo_toml` but:
/// - `[lib] path` is the absolute path of the bin's `main.rs` so
///   `crate::*` inside bin source resolves at the bin's root
///   (Bug #19 fix — the prior `#[path]` mount made `crate::api`
///   resolve at the member bridge's root).
/// - no `[[bin]]` (member bridge owns `[[bin]]` compilation).
/// - no `[workspace]` (attaches to the aggregator's workspace).
/// - appends an explicit dep on the wrapped member (via the member
///   bridge's sibling path / package rename) so bin source's
///   `use <member_pkg>::*` resolves through the member bridge's
///   compile unit (one rlib of the member, shared between aggregator
///   and per-bin bridges).
///
/// # Errors
///
/// Returns an error when rendering any dependency entry into TOML
/// fails (propagated from `build_bridge_dependencies`).
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn build_bin_bridge_cargo_toml(
    plan: &Plan,
    member: &MemberPlan,
    bin: &MemberBin,
) -> Result<String> {
    let mut doc = DocumentMut::new();

    let mut pkg = Table::new();
    pkg.insert("name", value(bin_bridge_package_name(member, bin)));
    pkg.insert("version", value("0.0.0"));
    // TODO(lint/shared-error-types): error type `Table` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
    pkg.insert("edition", value(member.edition.as_str()));
    pkg.insert("publish", value(false));
    pkg.insert("build", value("build.rs"));
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    doc.insert("package", Item::Table(pkg));

    // No `[workspace]` stanza: the per-bin bridge attaches to the
    // enclosing aggregator's workspace (which lists the per-bin
    // bridge under `[workspace] members`), same rationale as the
    // member bridge.

    let mut lib = Table::new();
    lib.insert("name", value(bin_bridge_lib_ident(member, bin)));
    // Absolute path to the bin's entry file. Cargo accepts absolute
    // `[lib] path` values; using the bin's real `main.rs` makes the
    // bin source itself the per-bin bridge's crate root so `crate::*`
    // inside bin code resolves at the bin's root.
    let path_str = bin.src_path.to_string_lossy().replace('\\', "/");
    lib.insert("path", value(path_str));
    doc.insert("lib", Item::Table(lib));

    let mut deps_tbl = build_bridge_dependencies(plan, member)
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("building bin bridge deps for `{}`", bin.name)`; use a memory-mapped, reused-buffer, or borrowed alternative
        .with_context(|| format!("building bin bridge deps for `{}`", bin.name))?;
    // Explicit member-as-dep so bin source's `use <member_pkg>::*`
    // resolves through the MEMBER bridge (sibling-bridge path), not
    // through a second compile unit of the member. Mirrors the
    // aggregator's own member-bridge dep entry shape.
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let member_dep_key = member.lib_ident();
    let mut member_dep = InlineTable::new();
    member_dep.insert(
        "path",
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("../{}", bridge_dir_name(member))`; use a memory-mapped, reused-buffer, or borrowed alternative
        Value::String(Formatted::new(format!("../{}", bridge_dir_name(member)))),
    );
    member_dep.insert(
        "package",
        Value::String(Formatted::new(bridge_package_name(member))),
    );
    deps_tbl.insert(&member_dep_key, Item::Value(Value::InlineTable(member_dep)));
    doc.insert("dependencies", Item::Table(deps_tbl));

    if let Some(features_tbl) = build_bridge_features(plan, member) {
        doc.insert("features", Item::Table(features_tbl));
    }

    // [lints.rust] block registers `cfg(rudzio_test)` so member src
    // that uses `cfg_attr(any(test, rudzio_test), ...)` doesn't draw
    // `unexpected cfg condition name: rudzio_test` warnings. Mirrors
    // the member bridge's belt-and-suspenders declaration.
    let mut lints_rust = Table::new();
    let mut unexpected_cfgs = InlineTable::new();
    // TODO(lint/no-to-string): owned-string conversion via `"warn".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    unexpected_cfgs.insert("level", Value::String(Formatted::new("warn".to_owned())));
    let mut check_cfg = Array::new();
    // TODO(lint/no-to-string): owned-string conversion via `"cfg(rudzio_test)".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    check_cfg.push(Value::String(Formatted::new("cfg(rudzio_test)".to_owned())));
    unexpected_cfgs.insert("check-cfg", Value::Array(check_cfg));
    lints_rust.insert(
        "unexpected_cfgs",
        Item::Value(Value::InlineTable(unexpected_cfgs)),
    );
    let mut lints_tbl = Table::new();
    lints_tbl.insert("rust", Item::Table(lints_rust));
    doc.insert("lints", Item::Table(lints_tbl));

    // TODO(lint/no-to-string): owned-string conversion via `doc.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    Ok(doc.to_string())
}

/// Build the bridge's `[features]` table. Mirrors the member's own
/// `[features]` 1:1, then overwrites the `default` entry with the
/// sorted, deduped union of (member's own `default`) ∪
/// (`rudzio_activated_features`) ∪ (every feature any sibling
// TODO(lint/shared-error-types): error type `Option<Table>` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
/// workspace member activates on `member` via its `[dependencies]`
/// or `[dev-dependencies]`). Returns `None` when every source is
/// empty — no `[features]` section is emitted in that case.
///
/// Why the sibling union: under stock cargo, when consumer A says
/// `B = { features = ["mock"] }`, cargo activates `mock` on B by
// TODO(lint/no-to-string): owned-string conversion via `dep.rename.as_deref().unwrap_or(&dep.name).to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
/// feature unification across the dep graph. The bridge generator
/// produces multiple compile units of B (the bridge crate plus the
/// aggregator's own path-only reference), and unification only
/// activates a feature when SOMEONE asks for it. Folding consumer
/// requests into the bridge's `default` makes the activation
/// independent of which compile-unit cargo happens to drive feature
/// resolution from, and removes the need for members to carry a
/// `[package.metadata.rudzio] features = [...]` workaround that
/// duplicates information already present in consumer manifests.
fn build_bridge_features(plan: &Plan, member: &MemberPlan) -> Option<Table> {
    let consumer_requests = collect_sibling_feature_requests(plan, member);
    if member.features.is_empty()
        && member.rudzio_activated_features.is_empty()
        && consumer_requests.is_empty()
    {
        return None;
    }

    let mut tbl = Table::new();
    for (key, values) in &member.features {
        if key == "default" {
            continue;
        }
        let mut arr = Array::new();
        // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
        for feat in values {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::from( "#![allow(
            arr.push(feat.as_str());
        }
        tbl.insert(key, value(arr));
    }

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut default: BTreeSet<String> = BTreeSet::new();
    if let Some(member_default) = member.features.get("default") {
        for feat in member_default {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            let _default_inserted: bool = default.insert(feat.clone());
        }
    }
    for feat in &member.rudzio_activated_features {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let _default_inserted: bool = default.insert(feat.clone());
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    }
    for feat in consumer_requests {
        let _default_inserted: bool = default.insert(feat);
    }

    let mut default_arr = Array::new();
    for feat in &default {
        default_arr.push(feat.as_str());
    }
    tbl.insert("default", value(default_arr));

    Some(tbl)
}

/// Walk every other member's `dev_deps` (which carries both regular
/// `[dependencies]` and test-only `[dev-dependencies]`) and collect
/// the features they activate on `member`. Workspace-inherited
/// requests pull in the workspace dep's own features in addition to
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// any per-consumer overrides.
fn collect_sibling_feature_requests(plan: &Plan, member: &MemberPlan) -> BTreeSet<String> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut features: BTreeSet<String> = BTreeSet::new();
    for sibling in &plan.members {
        if sibling.package_name == member.package_name {
            continue;
        }
        for dep in &sibling.dev_deps {
            if dep.name != member.package_name {
                continue;
            }
            if dep.workspace_inherited
                && let Some(ws) = plan.workspace_deps.get(&dep.name)
            {
                for feat in &ws.features {
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    let _inserted: bool = features.insert(feat.clone());
                }
            }
            for feat in &dep.features {
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                let _inserted: bool = features.insert(feat.clone());
            }
        }
    }
    features
}

/// Generate the bridge's `src/lib.rs` content.
///
/// The result is the member's own `src/lib.rs` content (read from
/// disk verbatim) with cfg(rudzio_test)-gated `#[path]`-mod
/// declarations appended for every test proxy + helper this member
/// owns. Member's content is preserved byte-for-byte so `crate::`
/// path resolution inside member lib code works natively — the
/// bridge's crate root IS member's lib root.
///
/// Each helper mod becomes a top-level mod at the bridge's crate root
/// (synthesised name `__rudzio__<binary_id>__<helper>`), matching the
/// crate-path rewrite performed by `rewrite_crate_paths` on the proxy
/// source files. Each test root becomes a top-level mod named
/// `__rudzio_test_<binary_id>` so linkme's `TEST_TOKENS` distributed
/// slice picks up the test registrations when cargo compiles the
/// bridge under `--cfg rudzio_test`.
///
/// # Errors
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
///
/// Returns an error when the member has a `src_lib_path` that cannot
/// be read. Bin-only members (no `src_lib_path`) get a stub lib body
/// instead — under Decisions Log [C2], every bridge has a `[lib]` so
// TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
/// the aggregator's uniform `extern crate <bridge>;` link-in
/// (Decisions Log [C3]) resolves regardless of whether the wrapped
/// member is lib- or bin-only. The stub still mounts the member's
/// integration-test proxies, so a bin-only crate's `#[rudzio::test]`
/// surface is aggregated rather than dropped (Bug #8).
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn build_bridge_lib_rs(member: &MemberPlan, proxies: &[&TestBinaryProxy]) -> Result<String> {
    let body = match member.src_lib_path.as_ref() {
        Some(lib_path) => fs::read_to_string(lib_path)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading member lib.rs at {}", lib_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("reading member lib.rs at {}", lib_path.display()))?,
        // Bin-only member: the bridge's `[[bin]]` entries carry the
        // actual member-bin compile; this stub gives the bridge a lib
        // crate root so the aggregator's `extern crate <bridge>;`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // resolves, and hosts the integration-test proxy mounts
        // appended below (Bug #8).
        // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
        None => stub_bridge_lib_body(member),
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    };

    // TODO(lint/unchecked-arithmetic): saturating/wrapping/overflowing arithmetic silently discards overflow; use checked arithmetic and propagate the error (e.g. `a.checked_add(b).ok_or(E)?`)
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(body.len().saturating_add(512))`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = String::with_capacity(body.len().saturating_add(512));
    out.push_str(&body);
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "helper `{helper_name}` resolves to {n} distinct files across binaries:",

    // Bug #19 fix: bin source trees are no longer `#[path]`-mounted
    // here. Each non-standalone bin with rudzio test surface gets its
    // own per-bin bridge crate at
    // `<aggregator>/members/<member_ident>__bin__<bin_ident>/` whose
    // `[lib] path` points directly at the bin's entry file so
    // `crate::*` inside bin source resolves at the bin's root rather
    // than the member bridge's root. See `collect_bridged_bin_targets`
    // and `write_bin_bridge_crate`.

    if proxies.is_empty() {
        return Ok(out);
    }

    out.push_str(
        "\n\n// \u{2500}\u{2500} rudzio v2: auto-generated test + helper inclusions \u{2500}\u{2500}\n\
         // Bridge's `[lib] path = \"src/lib.rs\"` points at this file.\n\
         // The appended `#[cfg(rudzio_test)]` mod declarations mount the\n\
         // per-binary test proxies + helper modules so their\n\
         // `#[linkme::distributed_slice(TEST_TOKENS)]` statics get\n\
         // aggregated into the bridge's compile unit, which the\n\
         // aggregator links via `extern crate <bridge>;`.\n\n",
    );
    // Make the member's lib reachable under its own crate name from
    // within the bridge crate (the bridge's `[lib].name` is the
    // member's name, but a crate doesn't see itself by name in
    // edition 2018+ without an explicit `extern crate self as <name>;`).
    // The proxy test sources retain their original
    // `use <member_lib_name>::Foo;` statements; this self-alias is
    // what makes those resolve when the proxies compile inside the
    // bridge's compile unit instead of as standalone integration-test
    // binaries. Bin-only members have no lib target for their
    // integration tests to import, so the alias is omitted (Bug #8).
    //
    // Bug #7: when the member's own lib.rs already declares a root
    // item named `<member>` (e.g. `mod project;` in a crate named
    // `project`), this prelude entry would collide with it (E0260).
    // Such a member instead gets a dedicated alias module whose sole
    // item is `use crate as <member>;`; `rewrite_crate_paths` glob-
    // imports it into every proxied module, so `<member>::` resolves
    // by name lookup, including inside macro bodies and invocation
    // arguments that a syntax-tree rewrite cannot reach.
    //
    // The re-export is `#[allow(unused_imports)]` because whether any
    // proxied test actually *uses* the `<member>` name is undecidable at
    // generation time: a bare `<member>::` reference can hide inside a
    // macro body, which the syntax-tree rewriter cannot inspect. Emitting
    // the alias conservatively is correct, so the false-positive
    // `unused import: crate as <member>` warning (when the test resolves
    // the member through `crate::<member>` instead) is silenced on the
    // generated code — the same allowance the companion
    // `use crate::__rudzio_self_alias::*;` glob already carries.
    let self_named_root = proxies.iter().any(|proxy| proxy.member_has_self_named_root);
    if member.src_lib_path.is_some() {
        let lib_ident = member.lib_ident();
        let _alias_emit: FmtResult = if self_named_root {
            writeln!(
                out,
                "#[cfg(rudzio_test)]\n\
                 #[doc(hidden)]\n\
                 mod {SELF_ALIAS_MOD} {{\n\
                 \x20   #[allow(unused_imports)]\n\
                 // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                 \x20   pub(crate) use crate as {lib_ident};\n\
                 }}\n"
            )
        } else {
            writeln!(
                out,
                "#[cfg(rudzio_test)]\nextern crate self as {lib_ident};\n"
            )
        };
    }

    emit_proxy_mounts(&mut out, proxies)?;

    Ok(out)
}

/// Stub `[lib]` body for a bin-only member.
///
/// The member's binaries are declared as `[[bin]]` entries in the
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading member lib.rs at {}", lib_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// bridge's `Cargo.toml`; this stub gives the bridge a lib crate root
/// so the aggregator's uniform `extern crate <bridge>;` resolves, and
/// hosts the `#[cfg(rudzio_test)]` integration-test proxy mounts that
// TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
/// `build_bridge_lib_rs` appends (Bug #8).
fn stub_bridge_lib_body(member: &MemberPlan) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "//! Stub bridge lib for bin-only member `{name}`.\n\
    format!(
        "//! Stub bridge lib for bin-only member `{name}`.\n\
         //! Generated by cargo-rudzio under Decisions Log [C2].\n\
         //! The actual member binaries are declared as `[[bin]]`\n\
         //! entries in the bridge's `Cargo.toml`; this stub lib\n\
         //! exists so the aggregator's `extern crate <bridge>;`\n\
         //! link-in (Decisions Log [C3]) has a crate root to\n\
         //! resolve to, and to host the `#[cfg(rudzio_test)]`\n\
         //! integration-test proxy mounts appended below.\n",
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `member .test_entry_files
        name = member.package_name
    )
}

/// Append the `#[cfg(rudzio_test)] #[path]` mod declarations for each
/// proxy's helper modules and test root to `out`. Shared by the
/// lib-bearing and bin-only bridge-lib paths so both mount the same
/// test surface (Bug #8: bin-only members previously emitted a stub
/// with zero mounts, dropping their integration tests).
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn emit_proxy_mounts(out: &mut String, proxies: &[&TestBinaryProxy]) -> Result<()> {
    for proxy in proxies {
        for (synth_name, proxy_path) in &proxy.helper_mods {
            let path_lit = escape_rust_string_literal(&proxy_path.to_string_lossy())?;
            let _helper_emit: FmtResult = writeln!(
                // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
                out,
                "#[cfg(rudzio_test)]\n\
                 #[path = {path_lit}]\n\
                 // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                 #[allow(unused, dead_code, non_snake_case)]\n\
                 // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                 mod {synth_name};",
            );
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("__rudzio__{binary_id}__{helper_name}")`; use a memory-mapped, reused-buffer, or borrowed alternative
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("__rudzio_test_{binary_id}", binary_id = proxy.binary_id)`; use a memory-mapped, reused-buffer, or borrowed alternative
        let test_mod_name = format!("__rudzio_test_{binary_id}", binary_id = proxy.binary_id);
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        let path_lit = escape_rust_string_literal(&proxy.proxy_test_root.to_string_lossy())?;
        let _test_emit: FmtResult = writeln!(
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            out,
            "#[cfg(rudzio_test)]\n\
             #[path = {path_lit}]\n\
             #[allow(unused, dead_code, non_snake_case)]\n\
             // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("__rudzio__{binary_id}__{helper_name}")`; use a memory-mapped, reused-buffer, or borrowed alternative
             mod {test_mod_name};",
        );
    }
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    Ok(())
}
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// True iff `bin` is a self-aggregating standalone `#[rudzio::main]`
/// runner.
///
/// Directory-style bins (`src/bin/<n>/main.rs` whose parent differs
/// from the `[lib]` dir) are checked by walking the bin's own subdir;
/// flat-style bins are checked by scanning the single entry file.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn bin_is_standalone(member: &MemberPlan, bin: &MemberBin) -> bool {
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let lib_dir = member.src_lib_path.as_ref().and_then(|lib| lib.parent());
    let parent = bin.src_path.parent();
    let is_directory_style_bin = bin
        .src_path
        .file_name()
        .and_then(|os_name| os_name.to_str())
        == Some("main.rs")
        && parent != lib_dir;
    if is_directory_style_bin {
        parent.is_some_and(|parent_dir| walk_dir_for_test_markers_and_main(parent_dir).1)
    } else {
        rs_file_contains_rudzio_main(&bin.src_path)
    }
}

/// Collect member bins that are self-aggregating standalone runners.
///
/// A standalone bin is a `#[rudzio::main]` fixture (the
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
/// `fixtures/src/bin/*.rs` pattern): its own `#[rudzio::test]` /
/// `#[rudzio::suite]` surface self-registers via linkme, so it must NOT
/// be compiled as a `[[bin]]` of the member bridge (which would link the
// TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
/// bridged siblings' test registries into it). Each standalone bin is
/// instead compiled by its own crate that links the REAL dependency graph
/// without `cfg(rudzio_test)`.
fn collect_standalone_bin_targets(member: &MemberPlan) -> Vec<&MemberBin> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `member .bin_targets
    member
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        .bin_targets
        .iter()
        .filter(|bin| bin_is_standalone(member, bin))
        .collect()
}
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{member_part}__{}", sanitize_ident(parent_part))`; use a memory-mapped, reused-buffer, or borrowed alternative

/// Collect bin targets that need their own per-bin bridge crate (Bug #19 fix).
///
/// Returns references to every `[[bin]]` in `member` whose source tree
/// contains rudzio test surface but no `rudzio::main`. Standalone bins
/// (self-aggregating test runners — the `fixtures/src/bin/*.rs`
/// pattern) are skipped to avoid double-registering their tests.
///
/// Each returned bin gets a sibling per-bin bridge crate under
/// `<aggregator>/members/<member_ident>__bin__<bin_ident>/` whose
/// `[lib] path` points directly at the bin's entry file so `crate::*`
/// path resolution inside bin source code resolves at the bin root
/// (Bug #19 was: the prior `#[path]` synth-mod mount inside the member
/// bridge made `crate::api::foo` resolve at the member bridge's root,
/// not the bin's, breaking every bin-internal `crate::` import).
///
/// Filtering logic preserved verbatim from the pre-Bug-#19 mounting
/// helper: directory-style detection (Bug #17 fix) and the
/// standalone-bin skip.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn collect_bridged_bin_targets<'member>(member: &'member MemberPlan) -> Vec<&'member MemberBin> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<&'member MemberBin> = Vec::new();
    // Cargo's directory-style bin convention requires BOTH:
    // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
    //   1. entry file basename == "main.rs"
    //   2. entry file's parent dir is non-shared (not the same as
    //      `[lib]`'s parent dir)
    // Computed once outside the loop because `member.src_lib_path`
    // does not vary across bins. Bug #17 (PLAN.md Phase 0a): the
    // prior heuristic keyed on `parent.file_name() == bin.name`,
    // which silently fell through to flat-style for layouts like
    // `[[bin]] name = "myproject-server", path = "src/bin/server/main.rs"`
    // (parent name "server" != bin name "myproject-server"). See
    // PLAN.md "Phase 0a — Bug #17 fix" edge-case coverage matrix.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating {}", proxy_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let lib_dir = member.src_lib_path.as_ref().and_then(|lib| lib.parent());
    for bin in &member.bin_targets {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `proxy.helper_synth_lookup.keys().cloned().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        if bin_is_standalone(member, bin) {
            continue;
        }
        let parent = bin.src_path.parent();
        let is_directory_style_bin = bin
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "strip-prefix {} from {}",
            .src_path
            .file_name()
            .and_then(|os_name| os_name.to_str())
            == Some("main.rs")
            && parent != lib_dir;
        let has_test_surface = if is_directory_style_bin {
            parent.is_some_and(|parent_dir| {
                !walk_dir_for_test_markers_and_main(parent_dir).0.is_empty()
            })
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating {}", parent.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        } else {
            rs_file_contains_rudzio_test_marker(&bin.src_path)
        };
        if !has_test_surface {
            // Nothing to bridge — skip the bin entirely.
            continue;
        }
        out.push(bin);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("copying {}", source_file.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    }
    out
}

// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", source_file.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// Merge the member's `[dependencies]` + `[dev-dependencies]` + both
/// target-cfg variants into one flat `[dependencies]` table for the
/// bridge, plus inject `rudzio` if the member didn't already declare
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("stripping mod decls in {}", source_file.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
/// it. Anyhow is intentionally NOT injected: rudzio's void-fn rewrite
/// uses `::rudzio::BoxError` (defined in rudzio itself) as the error
/// type, so no anyhow dependency leaks onto users through the bridge.
// TODO(lint/shared-error-types): error type `Table` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn build_bridge_dependencies(plan: &Plan, member: &MemberPlan) -> Result<Table> {
    let mut deps = Table::new();

    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("rewriting crate paths in {}", source_file.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut merged: BTreeMap<String, DevDepSpec> = BTreeMap::new();
    for dep in &member.dev_deps {
        // Skip self-references in the member's own [dev-dependencies]
        // (typical of dogfooding setups, e.g. rudzio's own root manifest
        // declares `rudzio = { path = "." }` to test itself). Without
        // this guard, the sibling-bridge redirect in `render_dev_dep`
        // would point the bridge at its own package and cargo halts with
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("rewriting crate paths in {}", source_file.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        // a `cyclic package dependency` error. The rudzio-injection
        // block below fills the entry back in from the workspace spec.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing {}", dest.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
        if dep.name == member.package_name {
            continue;
        }
        let entry_name = dev_dep_entry_name(dep, plan);
        merged
            .entry(entry_name)
            .and_modify(|existing| {
                for feat in &dep.features {
                    if !existing.features.contains(feat) {
                        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                        existing.features.push(feat.clone());
                    }
                }
                existing.uses_default_features &= dep.uses_default_features;
                existing.section = existing.section.merge(dep.section);
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            })
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            .or_insert_with(|| dep.clone());
    }

    for (entry_name, dep) in &merged {
        // Under v2 every bridge that has tests needs each sibling-bridge
        // dep present in its own `[dependencies]` (tests live in the
        // bridge compile unit and need `use <sibling>::Foo;` to
        // resolve). The pre-v2 dev-only skip relied on the aggregator
        // pulling siblings in for test-time use — that path is gone
        // because the aggregator no longer compiles test source. If two
        // members declare mutual sibling-bridge dev-deps the resulting
        // cycle surfaces as `error: cyclic package dependency` at
        // cargo-build time, which is a user-fixable situation (rename
        // one side or move the dep) rather than a silent omission.
        let item = render_dev_dep(dep, plan)?;
        deps.insert(entry_name, item);
    }

    // Bridges exist to expose dev-deps under `--cfg rudzio_test`, and
    // rudzio itself is the universally-required one. If the member
    // declared rudzio only under `[dev-dependencies]` the merge above
    // already surfaces it; if the member didn't declare rudzio at all
    // (defensive — we already filter to rudzio-using members) we inject
    // the aggregator's unified spec so `use ::rudzio::*` still resolves.
    //
    // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
    // Skip the inject for rudzio's own bridge: a `rudzio` dep on the
    // rudzio bridge would either self-loop (after sibling-bridge
    // redirection) or pull in `/rudzio` as a second compile unit
    // alongside the bridge, leading to duplicate `#[distributed_slice]`
    // registrations at runtime. Rudzio's own src uses `crate::*` for
    // self-references; an extern `rudzio` crate isn't needed.
    if member.package_name != RUDZIO_DEP && !deps.contains_key(RUDZIO_DEP) {
        // TODO(lint/no-to-string): owned-string conversion via `source.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let tbl = build_rudzio_inline_table(&plan.rudzio_spec);
        deps.insert(RUDZIO_DEP, Item::Value(Value::InlineTable(tbl)));
    }

    Ok(deps)
}

/// Build the bridge's `[build-dependencies]` table from the member's
/// build-dep entries.
///
/// Returns `Ok(None)` when the member has no build-deps (the common
/// case), so the bridge manifest omits the table entirely. Unlike
/// `build_bridge_dependencies`, entries are NOT merged into a single
/// name key (build-deps are not subject to the dev/normal-section
/// union), and `render_build_dep` — not `render_dev_dep` — drives each
/// entry so a build-dep on a bridged sibling resolves to the REAL
/// sibling lib rather than the test-only bridge.
// TODO(lint/shared-error-types): error type `Option<Table>` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn build_bridge_build_dependencies(plan: &Plan, member: &MemberPlan) -> Result<Option<Table>> {
    if member.build_deps.is_empty() {
        return Ok(None);
    }
    let mut deps = Table::new();
    for dep in &member.build_deps {
        // TODO(lint/no-to-string): owned-string conversion via `dep.rename.as_deref().unwrap_or(&dep.name).to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let entry_name = dep.rename.as_deref().unwrap_or(&dep.name).to_owned();
        let item = render_build_dep(dep, plan)?;
        deps.insert(&entry_name, item);
    }
    Ok(Some(deps))
}

/// Build the aggregator's `src/main.rs`.
///
/// Under v2 the aggregator is thin linker glue: one
/// `extern crate <bridge>;` per bridged member that has a `[lib]`,
/// plus an empty `#[rudzio::main] fn main() {}`. Tests live in their
/// bridges' compile units under `cfg(rudzio_test)`; linkme's
/// `distributed_slice(TEST_TOKENS)` aggregates them across all linked
/// rlibs into the aggregator's final binary at link time.
///
/// `extern crate` forces rustc to actually pull the bridge rlib into
/// the final binary — without it, link-time DCE drops unreferenced
/// rlibs and linkme's `#[link_section]` statics in those bridges
/// (even with `#[used]`, which only blocks in-object DCE) never reach
/// the binary. Bin-only members (no `[lib]`) are not extern-crated
/// because there's nothing to link from them; their bins compile as
/// standalone binaries inside the bridge crate.
#[inline]
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
pub fn build_main_rs(plan: &Plan, _out_dir: &Path) -> Result<String> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::from( "#![allow(
    let mut out = String::from(
        "#![allow(
    non_snake_case,
    unsafe_code,
    unreachable_pub,
    unused_crate_dependencies,
    unused_extern_crates,
    clippy::tests_outside_test_module,
    clippy::single_component_path_imports,
    reason = \"auto-generated rudzio test aggregator\"
)]

",
    );

    // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
    let workspace_root_abs = plan.workspace_root.as_std_path();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    // TODO(lint/no-to-string): owned-string conversion via `source.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for member in &plan.members {
        if is_injected_rudzio_root(member, workspace_root_abs) {
            continue;
        }
        // Decisions Log [C3]: aggregator extern-crates EVERY bridge
        // TODO(lint/no-to-string): owned-string conversion via `mod_item.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // uniformly (lib-bearing AND bin-only-with-stub-lib). Linkme
        // cross-crate aggregation harmlessly registers nothing from
        // stub libs (no `#[distributed_slice]` content), so the cost
        // is one trivial `extern crate` per bin-only bridge — well
        // worth the simpler invariant.
        if !bridge_applies_to(member) {
            continue;
        }
        // `member_bridge_lib_name` is unique per bridged member, so the
        // `seen` guard no longer drops a member sharing a lib name; it only
        // cross-checks against the per-bin bridge idents below.
        let ident = member_bridge_lib_name(member, plan)?;
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        if !seen.insert(ident.clone()) {
            continue;
        }
        let _ignored: FmtResult = writeln!(out, "extern crate {ident};");
    }

    // Bug #19 fix: each per-bin bridge contributes its own rlib
    // carrying the bin's `#[rudzio::test]` registrations. Force link-in
    // via `extern crate <bin_bridge_lib_ident>;` so link-time DCE
    // doesn't drop the rlib and lose its `TEST_TOKENS` entries.
    for member in &plan.members {
        if is_injected_rudzio_root(member, workspace_root_abs) {
            continue;
        }
        for bin in collect_bridged_bin_targets(member) {
            let ident = bin_bridge_lib_ident(member, bin);
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            if !seen.insert(ident.clone()) {
                continue;
            }
            let _ignored: FmtResult = writeln!(out, "extern crate {ident};");
            // TODO(lint/no-to-string): owned-string conversion via `path.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        }
    }

    out.push_str("\n#[rudzio::main]\nfn main() {}\n");
    Ok(out)
    // TODO(lint/no-to-string): owned-string conversion via `name.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
}
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

/// Bug #10 collision detection: when two `[[test]]` binaries declare
/// `mod <name>;` decls that resolve to DIFFERENT source HELPER
/// files, emit a single error chain naming every offender (helper
/// name, each binary id, each source path). Same-helper-name
/// pointing at the SAME canonical file is deduplicated (legitimate
/// shared helper via `#[path]` — Bug #8B edge).
///
/// **Test files are exempt.** A `mod foo;` declaration that resolves
/// to a file containing `#[rudzio::test]` / `#[rudzio::suite]` is a
/// per-binary test file, NOT a helper — different binaries
// TODO(lint/no-to-string): owned-string conversion via `rename.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// naturally have differently-named-but-same-stem test files
/// (`a/foo.rs` vs `b/foo.rs`) without that being a user error. The
/// per-binary synth-name scoping handles them automatically.
/// Only helpers (files without test markers) are subject to the
/// strict collision rule.
///
/// # Errors
///
/// Returns an error whose context chain lists each colliding helper
/// name and every binary/file pair involved.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn detect_helper_collisions(plan: &Plan) -> Result<()> {
    // helper_name → distinct canonical paths → list of binary_ids
    // referencing that path. Two distinct canonical paths under the
    // same helper_name == collision.
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut by_helper: BTreeMap<String, BTreeMap<PathBuf, BTreeSet<String>>> = BTreeMap::new();
    for member in &plan.members {
        for test_file in &member.test_files {
            let binary_id = compute_test_binary_id(member, test_file);
            for (helper_name, source_path) in discover_test_root_helpers(test_file) {
                if file_carries_test_markers(&source_path) {
                    continue;
                }
                let canon = canonicalize_or_keep(&source_path);
                let _newly_inserted: bool = by_helper
                    .entry(helper_name)
                    .or_default()
                    .entry(canon)
                    .or_default()
                    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                    .insert(binary_id.clone());
            }
        }
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut collision_lines: Vec<String> = Vec::new();
    for (helper_name, paths_to_bins) in &by_helper {
        if paths_to_bins.len() < 2 {
            continue;
        }
        // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
        // Build a "helper `common`:\n  bin a → path X\n  bin b → path Y" block.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "helper `{helper_name}` resolves to {n} distinct files across binaries:",
        let mut block = format!(
            "helper `{helper_name}` resolves to {n} distinct files across binaries:",
            n = paths_to_bins.len()
        );
        for (canon, bins) in paths_to_bins {
            for bin_id in bins {
                let _written: FmtResult = write!(
                    block,
                    "\n  binary `{bin_id}` → {path}",
                    path = canon.display()
                );
            }
        }
        collision_lines.push(block);
    }
    if collision_lines.is_empty() {
        return Ok(());
    }
    bail!(
        "Bug #10 helper collisions detected. Rename one of the helper modules, \
         or use `#[path = \"…\"]` on the `mod` decls to point them at the same \
         file when sharing is intended.\n\n{}",
        collision_lines.join("\n\n"),
    );
}

/// `true` when the file at `path` carries `#[rudzio::test]` /
/// `#[rudzio::suite]` markers (substring scan, tolerates absolute
/// paths like `#[::rudzio::test]`). Used by collision detection to
/// distinguish per-binary test files from cross-binary helpers.
/// Read failures (missing file, permission denied) return `false`
/// — defensive: an unreadable file can't be confirmed to be a test
/// file, so the conservative answer is "treat as helper" and let
/// the strict collision rule fire.
fn file_carries_test_markers(path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    text.contains("rudzio::test") || text.contains("rudzio::suite")
}

/// Walk every member's `test_files`, build a [`TestBinaryProxy`] for
/// each `[[test]]` entry, and discover the helpers it declares.
/// Pure: no filesystem writes. The proxy paths returned are the
/// paths the on-disk proxies WILL live at after
/// [`write_test_binary_proxies`] runs; `build_bridge_lib_rs` uses
/// those paths in `#[path = ...]` attributes regardless of whether
/// they exist yet.
///
/// Under v2 each member's proxies live inside that member's bridge
/// directory at `<out_dir>/members/<bridge_dir>/src/proxies/<id>/`.
/// The proxy tree is therefore compiled as part of the bridge's lib
/// (gated by `cfg(rudzio_test)`), and linkme's `distributed_slice`
/// aggregates `TEST_TOKENS` across all bridges linked into the
/// aggregator via `extern crate <bridge>;`.
///
/// Members without a bridge (i.e. without rudzio surface, without
/// `force_bridge`, without any bins, without any tests) are skipped:
/// they contribute nothing to the aggregator and have no place to
/// host proxy files.
fn collect_test_binary_proxies(plan: &Plan, out_dir: &Path) -> Result<Vec<TestBinaryProxy>> {
    let members_dir = out_dir.join("members");
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<TestBinaryProxy> = Vec::new();
    for member in &plan.members {
        if member.test_files.is_empty() {
            continue;
        }
        let bridge_root = members_dir.join(bridge_dir_name(member));
        let proxies_root = bridge_root.join("src").join("proxies");
        // Bug #7: a member whose own lib.rs declares a root-level item
        // named after itself (e.g. `mod project;` in a crate named
        // `project`) cannot take the bridge's
        // `extern crate self as <name>;` prelude entry. Detect that
        // once per member (not per test file) and stamp the flag onto
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        // every proxy so the alias skip in `build_bridge_lib_rs` and
        // the `<name>::` → `crate::` rewrite in `rewrite_crate_paths`
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        // agree. Bin-only members have no lib root to collide with, so
        // they default to `false`.
        let member_has_self_named_root = match &member.src_lib_path {
            Some(lib_path) => {
                let source = fs::read_to_string(lib_path)
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading member lib.rs at {}", lib_path.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
                    .with_context(|| format!("reading member lib.rs at {}", lib_path.display()))?;
                crate_root_declares_ident(&source, &member.lib_ident())
            }
            // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
            None => false,
        };
        // Bug #10 (main.rs shim): the `[[test]]` entry shim (e.g.
        // `tests/main.rs`) is the crate root that declares the
        // `mod X;` decls its sibling test files rely on, but it is
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        // excluded from `test_files` (it carries only `#[rudzio::main]`,
        // no test surface). Its non-test helper mods (`mod harness;`)
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        // would otherwise never be discovered or mounted, leaving every
        // sibling test's `use crate::harness::…` unresolved. Discover
        // those helpers once per member and hoist them into every proxy
        // so the bridge crate root carries them under per-binary synth
        // names (distinct synth per binary ⇒ no duplicate-module clash).
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{name}.rs")`; use a memory-mapped, reused-buffer, or borrowed alternative
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `member .test_entry_files
        let shim_helpers: Vec<(String, PathBuf)> = member
            .test_entry_files
            .iter()
            .filter(|entry| !member.test_files.contains(entry))
            .flat_map(|entry| discover_test_root_helpers(entry))
            .filter(|(_, source_path)| !file_carries_test_markers(source_path))
            .collect();
        for test_file in &member.test_files {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{name}.rs")`; use a memory-mapped, reused-buffer, or borrowed alternative
            let Some(test_root_dir) = test_file.parent() else {
                continue;
            };
            let binary_id = compute_test_binary_id(member, test_file);
            let proxy_dir = proxies_root.join(&binary_id);
            let proxy_test_root = match test_file.file_name() {
                Some(name) => proxy_dir.join(name),
                // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
                None => continue,
            };
            let helpers_raw = discover_test_root_helpers(test_file);
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            let mut helper_synth_lookup: BTreeMap<String, String> = BTreeMap::new();
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            let mut helper_mods: Vec<(String, PathBuf)> = Vec::new();
            // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
            for (helper_name, source_path) in helpers_raw {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("__rudzio__{binary_id}__{helper_name}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                let synth = format!("__rudzio__{binary_id}__{helper_name}");
                let proxy_path = match source_path.strip_prefix(test_root_dir) {
                    Ok(rel) => proxy_dir.join(rel),
                    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
                    Err(_) => continue,
                };
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                helper_mods.push((synth.clone(), proxy_path));
                let _previous_synth = helper_synth_lookup.insert(helper_name, synth);
            }
            for (helper_name, source_path) in &shim_helpers {
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("__rudzio__{binary_id}__{helper_name}")`; use a memory-mapped, reused-buffer, or borrowed alternative
                // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
                let synth = format!("__rudzio__{binary_id}__{helper_name}");
                let proxy_path = match source_path.strip_prefix(test_root_dir) {
                    Ok(rel) => proxy_dir.join(rel),
                    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
                    Err(_) => continue,
                    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
                };
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                helper_mods.push((synth.clone(), proxy_path));
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                let _previous_synth = helper_synth_lookup.insert(helper_name.clone(), synth);
            }
            out.push(TestBinaryProxy {
                binary_id,
                helper_synth_lookup,
                helper_mods,
                member_lib_ident: member.lib_ident(),
                member_has_self_named_root,
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                test_root: test_file.clone(),
                test_root_dir: test_root_dir.to_path_buf(),
                proxy_test_root,
            });
        }
    }
    Ok(out)
}

// TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// Stable per-test-binary id: `<sanitize(member_pkg)>__<sanitize(parent_dir_name)>`.
///
/// Combines the member package name and the test-root's parent
/// directory name so two binaries inside the same crate
/// (`tests/integration/mod.rs` + `tests/e2e/mod.rs`) get distinct
/// ids without conflict, and the same binary across two members
/// (each named `tests/integration/mod.rs`) also stays distinct.
/// Flat single-file test files (`tests/foo.rs`, no parent dir per se
/// — parent is `tests/`) fall back to the file stem.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn compute_test_binary_id(member: &MemberPlan, test_file: &Path) -> String {
    let member_part = sanitize_ident(&member.package_name);
    let parent_part = if test_file.file_name().and_then(|name| name.to_str()) == Some("mod.rs") {
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        test_file
            .parent()
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str())
            .map_or("root", |part| part)
    } else {
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        test_file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map_or("test", |stem| stem)
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{member_part}__{}", sanitize_ident(parent_part))`; use a memory-mapped, reused-buffer, or borrowed alternative
    format!("{member_part}__{}", sanitize_ident(parent_part))
}

/// Write the per-test-binary proxy files under
/// `<out_dir>/src/proxies/<binary_id>/`. Each proxy is a copy of the
/// original source with two transformations:
///
/// * `mod <helper>;` declarations in the test-root mod.rs are
///   stripped (the helper is hoisted to the aggregator's crate root
///   under a synthesised name; leaving the declaration in mod.rs
///   would compile the helper twice and produce duplicate-type errors
///   when something passes one through API expecting the other).
///
/// * `crate::<helper>` paths in every file are rewritten to
///   `crate::<synth_name>` via a syn `visit_mut::VisitMut` walker,
///   then re-emitted with `prettyplease`. Correct under every Rust
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "members/{}",
///   syntax (comments, raw strings, macros).
///
/// # Errors
///
/// Returns an error when any source file fails to parse, any proxy
/// file fails to write, or any directory creation fails. Read-fail
/// on an individual source file is fatal so missing helpers don't
/// silently degrade to a "first source wins" cascade.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "members/{}",
fn write_test_binary_proxies(proxies: &[TestBinaryProxy]) -> Result<()> {
    // Each proxy's `proxy_test_root` already encodes its bridge-dir
    // location (`<bridge>/src/proxies/<binary_id>/<test_file>.rs`)
    // computed inside `collect_test_binary_proxies`. We trust those
    // paths and write files relative to each proxy's own directory.
    for proxy in proxies {
        let Some(proxy_dir) = proxy.proxy_test_root.parent() else {
            continue;
        };
        fs::create_dir_all(proxy_dir)
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating {}", proxy_dir.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            .with_context(|| format!("creating {}", proxy_dir.display()))?;
        let source_files = walk_proxy_files(&proxy.test_root_dir);
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `proxy.helper_synth_lookup.keys().cloned().collect`; use a memory-mapped, reused-buffer, or borrowed alternative
        let helper_names: BTreeSet<String> = proxy.helper_synth_lookup.keys().cloned().collect();
        for source_file in source_files {
            let rel = source_file
                .strip_prefix(&proxy.test_root_dir)
                .with_context(|| {
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "strip-prefix {} from {}",
                    format!(
                        "strip-prefix {} from {}",
                        proxy.test_root_dir.display(),
                        source_file.display()
                    )
                })?;
            let dest = proxy_dir.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("creating {}", parent.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
                    .with_context(|| format!("creating {}", parent.display()))?;
            }
            if source_file.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                // Non-Rust fixture files (`*.me`, `*.json`, …) resolve
                // relative to the proxied test file's location when read
                // via `include_str!` / `include_bytes!`, so they must be
                // copied verbatim next to the proxy (Bug #10).
                fs::copy(&source_file, &dest)
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("copying {}", source_file.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
                    .with_context(|| format!("copying {}", source_file.display()))?;
                continue;
            }
            let original = fs::read_to_string(&source_file)
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("reading {}", source_file.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
                .with_context(|| format!("reading {}", source_file.display()))?;
            let rewritten = if source_file == proxy.test_root {
                let stripped = strip_helper_mod_decls(&original, &helper_names)
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("stripping mod decls in {}", source_file.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
                    .with_context(|| format!("stripping mod decls in {}", source_file.display()))?;
                rewrite_crate_paths(
                    &stripped,
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
                    &proxy.helper_synth_lookup,
                    &proxy.member_lib_ident,
                    proxy.member_has_self_named_root,
                )
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("rewriting crate paths in {}", source_file.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
                .with_context(|| format!("rewriting crate paths in {}", source_file.display()))?
            } else {
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                rewrite_crate_paths(
                    &original,
                    &proxy.helper_synth_lookup,
                    &proxy.member_lib_ident,
                    proxy.member_has_self_named_root,
                )
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "./members/{}",
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("rewriting crate paths in {}", source_file.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
                .with_context(|| format!("rewriting crate paths in {}", source_file.display()))?
            };
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("writing {}", dest.display())`; use a memory-mapped, reused-buffer, or borrowed alternative
            fs::write(&dest, rewritten).with_context(|| format!("writing {}", dest.display()))?;
        }
    }
    Ok(())
}

/// Depth-first walk of `dir`, returning every file inside it
/// (recursive). Used to enumerate the full source set of a test
/// binary so the proxy emit covers every file `mod.rs` reaches
/// transitively — including non-Rust fixtures referenced by
/// `include_str!` / `include_bytes!` (Bug #10). Errors during
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
/// traversal are dropped: a unreadable subdir yields fewer files
/// (which surfaces later as an unresolved mod or missing fixture),
/// but doesn't abort the whole proxy emission.
fn walk_proxy_files(dir: &Path) -> Vec<PathBuf> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<PathBuf> = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry_result in entries {
        let Ok(entry) = entry_result else { continue };
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk_proxy_files(&path));
        } else {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// Parse `source` with syn, rewrite every `crate::<helper>::...` path
/// to `crate::<synth>::...` where the substitution is given by
/// `helpers` (`helper_name -> synth_name`), and re-emit via
/// `prettyplease`. AST-level (not regex) so raw strings, comments,
/// and macros cannot trick the substitution.
///
/// # Errors
///
/// Returns an error when `source` is not valid Rust — the
/// `prettyplease::unparse` step itself is infallible.
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn rewrite_crate_paths(
    source: &str,
    helpers: &BTreeMap<String, String>,
    member_lib_ident: &str,
    self_named_member: bool,
) -> Result<String> {
    if helpers.is_empty() && member_lib_ident.is_empty() && !self_named_member {
        // TODO(lint/no-to-string): owned-string conversion via `source.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return Ok(source.to_owned());
    }
    let mut file: syn::File = syn::parse_str(source).context("parsing test-binary source file")?;
    let mut rewriter = CratePathRewriter {
        helpers,
        member_lib_ident,
        self_named_member,
    };
    rewriter.visit_file_mut(&mut file);
    if self_named_member {
        inject_self_alias_glob(&mut file.items, member_lib_ident);
    }
    Ok(prettyplease::unparse(&file))
}

/// Prepend `use crate::__rudzio_self_alias::*;` to `items` and to every
/// inline module nested in them, so `<member>::...` resolves by name in
/// each proxied module of a self-named member (Bug #7).
///
/// Name resolution is what makes this cover macro token streams: a
/// `macro_rules!` body or invocation argument that spells
/// `<member>::x` is resolved at its expansion site, where the glob is
/// in scope. Glob imports are the lowest-priority binding, so an item
/// or explicit `use` that a test module itself names `<member>` wins.
///
/// A module that declares an item named `<member>` gets no glob: its
/// own paths mean that local item. A module that binds `<member>`
/// through a `use` keeps the glob, because the import's own path
/// (`use <member>::<member>;`) resolves through it. Either way the
/// module's subtree is left untouched: its children reach the local
/// binding through `use super::*;`, and a second glob naming
/// `<member>` differently would make that lookup ambiguous (E0659).
fn inject_self_alias_glob(items: &mut Vec<syn::Item>, member_lib_ident: &str) {
    let binds_by_use = items.iter().any(|item| {
        matches!(item, syn::Item::Use(use_item) if use_tree_binds_ident(&use_item.tree, member_lib_ident))
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "./members/{}",
    });
    let binds_by_item = items
        .iter()
        .any(|item| !matches!(item, syn::Item::Use(_)) && item_binds_ident(item, member_lib_ident));
    if binds_by_item {
        return;
    }
    let alias_mod = syn::Ident::new(SELF_ALIAS_MOD, proc_macro2::Span::call_site());
    let glob: syn::Item = syn::parse_quote! {
        #[allow(unused_imports)]
        use crate::#alias_mod::*;
    };
    items.insert(0, glob);
    if binds_by_use {
        return;
    }
    for item in items.iter_mut() {
        if let syn::Item::Mod(mod_item) = item
            && let Some((_brace, nested)) = &mut mod_item.content
        {
            inject_self_alias_glob(nested, member_lib_ident);
        }
    }
}

/// Parse `source` with syn, drop every top-level `mod <name>;`
/// declaration whose `<name>` is in `helpers`, and re-emit via
/// `prettyplease`. Used on the proxy test-root mod.rs so the helpers
/// hoisted to the aggregator's crate root don't get redeclared
/// nested (which would compile them twice as distinct types).
// TODO(lint/no-implicit-alloc): implicit heap allocation via `plan .members
///
/// # Errors
///
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// Returns an error when `source` is not valid Rust.
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
fn strip_helper_mod_decls(source: &str, helpers: &BTreeSet<String>) -> Result<String> {
    if helpers.is_empty() {
        // TODO(lint/no-to-string): owned-string conversion via `source.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return Ok(source.to_owned());
    }
    let mut file: syn::File = syn::parse_str(source).context("parsing test-root mod.rs")?;
    file.items.retain(|item| {
        if let syn::Item::Mod(mod_item) = item
            && mod_item.content.is_none()
            // TODO(lint/no-to-string): owned-string conversion via `mod_item.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            && helpers.contains(&mod_item.ident.to_string())
        {
            false
        } else {
            true
        }
    });
    Ok(prettyplease::unparse(&file))
}

/// Rewrite the first identifier inside a `UseTree` when it matches a
/// helper-name key. Called after detecting the `crate::` head; the
/// first ident OF THE SUB-TREE is the helper name (e.g. for
/// `use crate::common::X`, the sub-tree starts at `common`).
///
/// Handles every `UseTree` variant cargo accepts after the head
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// segment: another `Path` (`crate::common::X`), a leaf `Name`
/// (`crate::common`), a `Rename` (`crate::common as foo`), a `Group`
/// (`crate::{common, other}`), or `Glob` (`crate::*` — no helper
/// match possible).
///
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// **Bare leaf `Name`**: a `use crate::common;` import binds `common`
/// in the surrounding scope. Naively replacing the ident with the
/// synth name would change the binding to
/// `__rudzio__<member>__<bin>__common`, breaking every body
/// reference that spells the helper as `common`. The fix promotes the
/// `Name` variant to a `Rename`, emitting
/// `use crate::__rudzio__...__common as common;` so the local binding
/// survives the rewrite (Bug #12). The same promotion runs for each
/// `Group` item by recursion, so `use crate::{common, other};` aliases
/// each matching leaf independently.
fn rewrite_first_use_tree_ident(tree: &mut syn::UseTree, helpers: &BTreeMap<String, String>) {
    match tree {
        syn::UseTree::Path(path) => {
            // TODO(lint/no-to-string): owned-string conversion via `path.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            if let Some(synth) = helpers.get(&path.ident.to_string()) {
                path.ident = syn::Ident::new(synth, path.ident.span());
            }
        }
        syn::UseTree::Name(name) => {
            // TODO(lint/no-to-string): owned-string conversion via `name.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            if let Some(synth) = helpers.get(&name.ident.to_string()) {
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                let original = name.ident.clone();
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                let span = name.ident.span();
                let synth_ident = syn::Ident::new(synth, span);
                *tree = syn::UseTree::Rename(syn::UseRename {
                    ident: synth_ident,
                    as_token: syn::Token![as](span),
                    rename: original,
                });
            }
        }
        syn::UseTree::Rename(rename) => {
            // TODO(lint/no-to-string): owned-string conversion via `rename.ident.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            if let Some(synth) = helpers.get(&rename.ident.to_string()) {
                rename.ident = syn::Ident::new(synth, rename.ident.span());
            }
        }
        syn::UseTree::Group(group) => {
            for item in &mut group.items {
                rewrite_first_use_tree_ident(item, helpers);
            }
        }
        syn::UseTree::Glob(_) => {}
    }
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
}

/// Normalise a Cargo package name (which allows hyphens) into the Rust
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// identifier cargo actually uses for `extern crate` / path references.
fn crate_name_to_ident(name: &str) -> String {
    name.replace('-', "_")
}

// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// Detect whether a member's `src/lib.rs` (`lib_source`) declares a
/// root-level item whose name is `ident`. Used to decide whether the
/// bridge can emit `extern crate self as <ident>;` without colliding
/// (E0260) with an item the member already owns at its crate root.
///
/// Parses with syn (not a substring scan) so a `mod project;` that only
/// appears inside a doc comment, string literal, or a nested module does
/// not false-positive.
///
/// `syn::parse_file` consumes a leading shebang (`#!...`) that
/// `parse_str` rejects, and is otherwise equivalent — a lib.rs that
/// rustc accepts with a shebang must still be inspected.
///
/// When syn cannot parse the copy at all (rustc-accepted syntax the
/// pinned syn does not yet know), fall back to a lexical scan for a
/// crate-root `mod <ident>;`. That declaration is the exact binding the
/// bridge's `extern crate self as <ident>;` collides with (E0260), and
/// is itself always syn-parseable; a false positive here is safe — it
/// routes the member through the `__rudzio_self_alias` glob path, which
/// is equivalent to the alias for non-self-named members — whereas the
/// pre-fix `return false` silently re-emitted the alias and collided.
fn crate_root_declares_ident(lib_source: &str, ident: &str) -> bool {
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    // TODO(lint/error-discard): `.ok()`/`.err()`/`.is_ok()`/`.is_err()` (or their path/UFCS forms) discard the error instead of propagating it
    if let Ok(file) = syn::parse_file(lib_source) {
        return file.items.iter().any(|item| item_binds_ident(item, ident));
    }
    lib_source
        .lines()
        .any(|line| parse_top_level_mod_decl(line).as_deref() == Some(ident))
}
// TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)

/// Whether an [`syn::Item`] introduces a crate-root binding named
/// `ident`. Covers every `Item` variant that names a binding (mod,
/// struct, enum, union, trait, trait-alias, type, const, static, fn,
/// macro, extern-crate, and a `use` whose top-level tree is a bare name
/// or an `as` rename). `use x::y;` (a qualified path) binds `y`, not
/// `x`, so it is excluded.
fn item_binds_ident(item: &syn::Item, ident: &str) -> bool {
    match item {
        syn::Item::Const(i) => i.ident == ident,
        syn::Item::Enum(i) => i.ident == ident,
        syn::Item::ExternCrate(i) => i.ident == ident,
        syn::Item::Fn(i) => i.sig.ident == ident,
        syn::Item::Macro(i) => i.ident.as_ref().is_some_and(|n| *n == ident),
        syn::Item::Mod(i) => i.ident == ident,
        syn::Item::Static(i) => i.ident == ident,
        syn::Item::Struct(i) => i.ident == ident,
        syn::Item::Trait(i) => i.ident == ident,
        syn::Item::TraitAlias(i) => i.ident == ident,
        syn::Item::Type(i) => i.ident == ident,
        syn::Item::Union(i) => i.ident == ident,
        syn::Item::Use(i) => use_tree_binds_ident(&i.tree, ident),
        // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
        syn::Item::ForeignMod(_) | syn::Item::Impl(_) | syn::Item::Verbatim(_) | _ => false,
    }
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
}

/// Whether a `use` tree introduces a binding named `ident`: a leaf
/// name, an `as` rename, or any such leaf reached through a path or
/// group (`use other::project;` binds `project`). Globs bind no name.
fn use_tree_binds_ident(tree: &syn::UseTree, ident: &str) -> bool {
    match tree {
        syn::UseTree::Name(name) => name.ident == ident,
        syn::UseTree::Rename(rename) => rename.rename == ident,
        syn::UseTree::Path(path) => use_tree_binds_ident(&path.tree, ident),
        syn::UseTree::Group(group) => group
            .items
            .iter()
            .any(|item| use_tree_binds_ident(item, ident)),
        syn::UseTree::Glob(_) => false,
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    }
}

/// Discover the sibling-file helpers a test entry declares via `mod <name>;`.
///
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// Parses `test_file` (a member's integration-test entry point) for top-level
/// `mod <name>;` declarations and resolves each to its source file, returning
/// `(name, abs_path)` pairs in declaration order.
///
/// Cargo resolves a test entry's `mod X;` in the entry's own directory
/// (`<dir>/X.rs` / `<dir>/X/mod.rs`), because a test entry is a crate root. As
/// a fallback for fixtures that place a flat entry's helper in a subdir named
/// after the entry's stem (`tests/foo/helper.rs`), that subdir is also probed
/// so the helper is discovered instead of left dangling (E0583).
///
/// Detection is line-based, not syn-driven, so the patterns recognised are
/// intentionally narrow:
///
///   `mod foo;`            (private)
///   `pub mod foo;`        (re-exported)
///   `pub(crate) mod foo;` (crate-visible)
///   `pub(super) mod foo;` (parent-visible).
///
/// `cfg`-gated `#[cfg(...)] mod foo;` is matched only when the cfg
/// attribute is on its own line above `mod foo;` (the cfg is dropped
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
/// from the re-export — the helper is unconditionally available at
/// the aggregator root, which is the right semantics: cfg-gated
/// helpers were already opt-in at the test-binary level, and the
/// aggregator's `--cfg rudzio_test` activation broadens that gate).
#[inline]
#[must_use]
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("../{}", bridge_dir_name(sibling))`; use a memory-mapped, reused-buffer, or borrowed alternative
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
pub fn discover_test_root_helpers(test_file: &Path) -> Vec<(String, PathBuf)> {
    let Some(dir) = test_file.parent() else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Vec::new();
    };
    // Cargo resolves `mod X;` in a test entry (flat `tests/<name>.rs` or
    // directory-style `tests/<name>/mod.rs`) to the entry's own directory
    // (`<dir>/X.rs` / `<dir>/X/mod.rs`), because a test entry is a crate
    // root, not a submodule. Some fixtures also place a flat entry's helper
    // in a subdir named after the entry's stem (`tests/foo/helper.rs`);
    // probe that as a fallback so those helpers are discovered instead of
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    // leaving a dangling `mod helper;` that cargo cannot resolve (E0583).
    let resolution_base: PathBuf = dir.to_path_buf();
    let subdir_base = test_file
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(|stem| dir.join(stem));
    let Ok(text) = fs::read_to_string(test_file) else {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
        return Vec::new();
    };
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `Vec::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for raw_line in text.lines() {
        let Some(name) = parse_top_level_mod_decl(raw_line) else {
            continue;
        };
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{name}.rs")`; use a memory-mapped, reused-buffer, or borrowed alternative
        let child_file = resolution_base.join(format!("{name}.rs"));
        let child_dir_mod = resolution_base.join(&name).join("mod.rs");
        let resolved = if child_file.is_file() {
            child_file
        } else if child_dir_mod.is_file() {
            child_dir_mod
        } else {
            match &subdir_base {
                Some(base) => {
                    // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("{name}.rs")`; use a memory-mapped, reused-buffer, or borrowed alternative
                    let sub_file = base.join(format!("{name}.rs"));
                    let sub_mod = base.join(&name).join("mod.rs");
                    if sub_file.is_file() {
                        sub_file
                    } else if sub_mod.is_file() {
                        sub_mod
                    } else {
                        // `mod foo;` with no matching file — either a typo
                        // TODO(lint/shared-error-types): error type `Item` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
                        // in the member's source or the file is generated at
                        // build.rs time. Either way the re-export would point
                        // at a missing file and break the aggregator build, so
                        // skip it.
                        continue;
                    }
                }
                // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
                None => continue,
            }
        };
        out.push((name, resolved));
    }
    out
}

/// Match a single source line against the `[pub(...) ] mod NAME;`
/// pattern and return `NAME` when present. `None` for any other
/// shape (comments, attributes, inline `mod NAME { ... }` blocks,
/// nested mods inside fns or impls — those don't introduce
/// crate-root submodules under stock cargo either, so the
/// re-export must skip them).
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn parse_top_level_mod_decl(raw_line: &str) -> Option<String> {
    let trimmed = raw_line.trim();
    if trimmed.starts_with("//") {
        return None;
    }
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let after_vis = trimmed
        .strip_prefix("pub(crate) ")
        .or_else(|| trimmed.strip_prefix("pub(super) "))
        .or_else(|| trimmed.strip_prefix("pub "))
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        .map_or(trimmed, |value| value);
    let rest = after_vis.strip_prefix("mod ")?;
    let semi_idx = rest.find(';')?;
    let brace_idx = rest.find('{');
    if let Some(brace) = brace_idx
        && brace < semi_idx
    {
        // `mod NAME { ... }` — inline module, no sibling file.
        return None;
    }
    let name = rest.get(..semi_idx)?.trim();
    if name.is_empty()
        || !name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
    {
        return None;
    }
    // TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    Some(name.to_owned())
}

/// Clone `dep` with `optional` cleared.
///
/// Used at the aggregator's emit site. A member declaring
// TODO(lint/shared-error-types): error type `Item` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
/// `foo = { ..., optional = true }` + a `[features] X = ["dep:foo"]`
/// gate relies on its own `[features]` table to activate the dep.
/// The aggregator merges every member's deps into a single
/// `[dependencies]` table but has no analogous `[features]` table —
/// so re-emitting `optional = true` verbatim leaves the dep gated by
/// nothing, cargo never compiles it, and `#[path]`-included test
/// files referencing the dep fail with `unresolved import`. The
/// aggregator's contract is "every referenced dep must compile";
/// force-enable matches that contract.
fn force_enable(dep: &DevDepSpec) -> DevDepSpec {
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let mut out = dep.clone();
    out.optional = false;
    out
}

/// Build the aggregator crate's `[package]` section.
fn aggregator_package_table() -> Table {
    let mut pkg = Table::new();
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    pkg.insert("name", value(AGGREGATOR_NAME));
    pkg.insert("version", value("0.0.0"));
    pkg.insert("edition", value("2024"));
    pkg.insert("publish", value(false));
    pkg
}
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

/// Build the aggregator crate's `[workspace]` section.
///
/// Lists every bridged member as `members/<bridge-dir>`. If no member
/// qualifies for bridging, the `members` key is omitted so the
/// aggregator stays a single-crate virtual workspace.
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
fn aggregator_workspace_table(plan: &Plan) -> Table {
    let mut ws_tbl = Table::new();
    let mut members_arr = Array::new();
    for member in &plan.members {
        if !bridge_applies_to(member) {
            continue;
        }
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "members/{}",
        members_arr.push(Value::String(Formatted::new(format!(
            "members/{}",
            bridge_dir_name(member)
        ))));
    }
    // Bug #19 fix: per-bin bridges are also workspace members so cargo
    // picks them up alongside the member bridges.
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    for member in &plan.members {
        for bin in collect_bridged_bin_targets(member) {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "members/{}",
            members_arr.push(Value::String(Formatted::new(format!(
                "members/{}",
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                bin_bridge_dir_name(member, bin) // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                                                 // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            ))));
        }
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    }
    // Per-bin isolation fix: standalone-bin crates are workspace members
    // too, so `cargo build --workspace --bins` compiles each fixture bin
    // as its own binary.
    for member in &plan.members {
        for bin in collect_standalone_bin_targets(member) {
            // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "members/{}",
            members_arr.push(Value::String(Formatted::new(format!(
                // TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
                "members/{}",
                standalone_bin_dir_name(member, bin)
            ))));
        }
    }
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    if !members_arr.is_empty() {
        ws_tbl.insert("members", Item::Value(Value::Array(members_arr)));
    }
    ws_tbl
}

/// Build the aggregator's `[[bin]]` array (always exactly one entry —
/// the rudzio-auto-runner binary).
fn aggregator_bin_array() -> ArrayOfTables {
    let mut bin = Table::new();
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    bin.insert("name", value(AGGREGATOR_NAME));
    bin.insert("path", value("src/main.rs"));
    bin.insert("test", value(false));
    let mut bins = ArrayOfTables::new();
    bins.push(bin);
    bins
}

/// Append a `[dependencies]` entry for every per-bin bridge crate.
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
///
/// Bug #19 fix: aggregator depends on every per-bin bridge so its
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// `[lib]` (rooted at the bin's `main.rs`) gets compiled and linked
/// into the aggregator binary. Without this dep, the
/// `extern crate <bin_bridge_lib_ident>;` in main.rs would fail to
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// resolve and the bin's `#[rudzio::test]` `TEST_TOKENS` entries
/// would never reach the dispatcher.
///
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// Duplicate `dep_key`s are silently coalesced (`BTreeSet` guard):
/// two bins with the same name across different members would render
/// to the same lib ident; the first wins and subsequent ones are
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// skipped. The bin name collision itself is still surfaced upstream
/// via `bin_bridge_dir_name`'s member-prefixed dir, so this dedupe
// TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
/// only guards the `extern crate` ident namespace.
fn add_bin_bridge_deps(deps: &mut Table, plan: &Plan, workspace_root_abs: &Path) {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeSet::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut bin_bridge_seen: BTreeSet<String> = BTreeSet::new();
    for member in &plan.members {
        if is_injected_rudzio_root(member, workspace_root_abs) {
            continue;
        }
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        for bin in collect_bridged_bin_targets(member) {
            let dep_key = bin_bridge_lib_ident(member, bin);
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            if !bin_bridge_seen.insert(dep_key.clone()) {
                continue;
            }
            let mut tbl = InlineTable::new();
            tbl.insert(
                "path",
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "./members/{}",
                Value::String(Formatted::new(format!(
                    "./members/{}",
                    bin_bridge_dir_name(member, bin)
                ))),
            );
            tbl.insert(
                "package",
                Value::String(Formatted::new(bin_bridge_package_name(member, bin))),
            );
            deps.insert(&dep_key, Item::Value(Value::InlineTable(tbl)));
        }
    }
}

/// Build the aggregator crate's `Cargo.toml` from the resolved `Plan`.
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn build_cargo_toml(plan: &Plan) -> Result<String> {
    let mut doc = DocumentMut::new();
    doc.insert("package", Item::Table(aggregator_package_table()));
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // `[workspace]` makes the aggregator its own workspace root so
    // cargo doesn't complain that its manifest is missing from the
    // enclosing rudzio workspace's `members` list (the aggregator
    // lives at `<target-dir>/rudzio-auto-runner`, outside that
    // list). It also insulates feature unification from the parent
    // graph. Bridge crates live at `members/<name>/Cargo.toml`;
    // listing them as explicit workspace members makes cargo treat
    // them as part of this workspace.
    doc.insert("workspace", Item::Table(aggregator_workspace_table(plan)));
    doc.insert("bin", Item::ArrayOfTables(aggregator_bin_array()));

    let mut deps = Table::new();

    // The aggregator injects rudzio (directly, with the union of
    // requested runtime features). anyhow is NOT injected — the
    // migrator emits `::rudzio::BoxError` rather than `::anyhow::Result`
    // for void-fn rewrites, and user-written tests that use anyhow
    // declare it in their own `[dev-dependencies]`; those surface here
    // TODO(lint/no-to-string): owned-string conversion via `url.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // through the dev-dep union below.
    //
    // rudzio: derived from how workspace members declare it (path, git,
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // or version — never hardcoded to the workspace root, which is wrong
    // for downstream users whose workspace root is NOT rudzio). When
    // rudzio is itself a bridged workspace member (rudzio's own repo
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // dogfooding), route through that member's bridge so the aggregator
    // and the bridges link to a single rudzio rlib — otherwise the
    // linkme `#[distributed_slice]` machinery rudzio uses for test
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // discovery panics with `duplicate #[distributed_slice]` at startup
    // because two distinct rudzio compile units each register the
    // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
    // collection.
    deps.insert(
        "rudzio",
        Item::Value(Value::InlineTable(aggregator_rudzio_inline_table(plan))),
    );
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

    // Every rudzio-using member as a path dep with default features.
    // Skip only the rudzio crate itself when it IS the workspace root
    // (already injected above as `rudzio = { path = ..., features = [...] }`),
    // and skip non-bridged bin-only members (cargo rejects libless path
    // deps; they participate via the aggregator's `[workspace.members]`
    // list so they appear in cargo-metadata output).
    //
    // Members that carry src-embedded rudzio suites go through a
    // generated bridge crate (see `bridge_applies_to`): instead of the
    // aggregator depending on the member's real manifest dir (which
    // only has `[dev-dependencies]` visible when cargo compiles the
    // member's own `[[test]]` target — NOT when the aggregator pulls
    // it in as a plain lib), the aggregator depends on the bridge at
    // `./members/<name>/` with `package = "<name>_rudzio_bridge"`. The
    // bridge re-points `[lib] path` at the real `src/lib.rs` but owns
    // the deps cargo sees, so `use ::rudzio::...` inside the member's
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // src tests compiles under `--cfg rudzio_test` without the member's
    // own Cargo.toml carrying any rudzio-specific machinery.
    let workspace_root_abs = plan.workspace_root.as_std_path();
    for member in &plan.members {
        if is_injected_rudzio_root(member, workspace_root_abs) {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            continue;
        }
        // Decisions Log [C3]: aggregator depends on every bridged
        // member (lib-bearing AND bin-only-with-stub-lib) via the
        // bridge's package name. Non-bridged members are deps via
        // their real path so cargo can still resolve direct deps
        // (e.g. when the aggregator references a workspace member
        // that doesn't trigger bridge generation).
        let bridged = bridge_applies_to(member);
        if !bridged && !member.has_lib() {
            // Non-bridged bin-only member: nothing to link in (no lib,
            // no test surface, no bridge). Skip the dep entry.
            continue;
        }
        let mut tbl = InlineTable::new();
        if bridged {
            tbl.insert(
                "path",
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "./members/{}",
                Value::String(Formatted::new(format!(
                    "./members/{}",
                    bridge_dir_name(member)
                ))),
            );
            tbl.insert(
                "package",
                Value::String(Formatted::new(bridge_package_name(member))),
                // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
            );
        } else {
            tbl.insert(
                "path",
                Value::String(Formatted::new(
                    member.manifest_dir.to_string_lossy().into_owned(),
                )),
            );
        }
        deps.insert(
            &member_bridge_lib_name(member, plan)?,
            Item::Value(Value::InlineTable(tbl)),
        );
        // TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
    }

    add_bin_bridge_deps(&mut deps, plan, workspace_root_abs);

    // Union of deps (normal + dev) across all members. First spec
    // encountered wins on path/version/rename; features accumulate
    // across all appearances. Skip rudzio (injected above), the
    // aggregator itself, and intra-workspace sibling members (added
    // separately as path deps).
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `plan .members
    let member_names: BTreeSet<String> = plan
        .members
        .iter()
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        .map(|member| member.package_name.clone())
        .collect();
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut merged: BTreeMap<String, DevDepSpec> = BTreeMap::new();
    for member in &plan.members {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(value.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
        for dep in &member.dev_deps {
            // TODO(lint/no-to-string): owned-string conversion via `dep.rename.as_deref().unwrap_or(&dep.name).to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
            let entry_name = dep.rename.as_deref().unwrap_or(&dep.name).to_owned();
            if entry_name == RUDZIO_DEP || entry_name == AGGREGATOR_NAME {
                continue;
            }
            // Skip intra-workspace sibling deps by their REAL package
            // name, not the entry name. A renamed dep
            // (`alias = { package = "b", path = "../b" }`) has
            // `entry_name == "alias"` but `dep.name == "b"`; matching on
            // the entry name lets it slip past this guard and reach
            // `render_dev_dep` → `render_sibling_bridge_dep`, which emits
            // a `../`-prefixed bridge path into the AGGREGATOR manifest.
            // `../` is only valid from a bridge manifest
            // (`members/<x>/Cargo.toml`); from the aggregator root it
            // escapes the tree and cargo compiles the sibling bridge at
            // two paths (Bug #6). Matching the real package name routes
            // every reference — renamed or not — through the `./members/...`
            // path dep emitted by the member loop above.
            if member_names.contains(real_package_name(dep, plan)) {
                continue;
            }
            merged
                .entry(entry_name)
                .and_modify(|existing| {
                    for feat in &dep.features {
                        if !existing.features.contains(feat) {
                            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                            existing.features.push(feat.clone());
                        }
                    }
                    existing.uses_default_features &= dep.uses_default_features;
                })
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                .or_insert_with(|| dep.clone());
        }
    }
    for (entry_name, dep) in &merged {
        let item = render_dev_dep(&force_enable(dep), plan)?;
        deps.insert(entry_name, item);
    }

    doc.insert("dependencies", Item::Table(deps));
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`

    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    // No `[build-dependencies]` needed — the aggregator's `build.rs`
    // shells out to `cargo build --bins` directly (std-only), which can
    // reach bin-only workspace members even when the aggregator is its own
    // workspace.

    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    emit_features_table(&mut doc, plan);

    // Re-emit the user's `[profile]` table verbatim so cargo applies the
    // TODO(lint/no-to-string): owned-string conversion via `stem.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // workspace-root profile settings (e.g. `panic = "abort"`) to the
    // aggregator binary. Cargo honors `[profile.*]` only at the workspace
    // TODO(lint/no-to-string): owned-string conversion via `stem.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // root; the aggregator is its own root, so without this copy those
    // settings silently vanish and the compiled runner keeps the default
    // unwind-on-panic behavior (Bug #4). Bridge crates are workspace
    // members, so they inherit the table automatically.
    if let Some(profile) = &plan.profile {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(value.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
        doc.insert("profile", Item::Table(profile.clone()));
    }

    // TODO(lint/no-to-string): owned-string conversion via `doc.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    Ok(doc.to_string())
}

/// Emit the aggregator's `[features]` table as the union of every
/// member's `[features]` table so `cargo rudzio test --features X`
/// works the same as `cargo test --features X` would in the consumer
/// (Bug #2). Two members declaring the same feature name produce one
/// entry whose activation list is the union of both.
///
/// `dep:foo` activations are STRIPPED at the aggregator level:
/// Bug #9's force-enable already pulls every optional dep in
/// unconditionally, so the feature no longer needs to gate
/// dep activation. Worse, keeping `dep:foo` would make the
/// aggregator's Cargo.toml invalid because the dep is no
/// longer optional in the aggregator's `[dependencies]` table
/// ("feature includes `dep:foo`, but `foo` is not an optional
/// dependency"). A feature with no surviving activations is
/// emitted as `name = []` — still reachable via `--features X`,
/// just doesn't activate anything (the deps are already on).
fn emit_features_table(doc: &mut DocumentMut, plan: &Plan) {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `BTreeMap::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut features_table: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for member in &plan.members {
        for (name, activations) in &member.features {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            let entry = features_table.entry(name.clone()).or_default();
            for activation in activations {
                if activation.starts_with("dep:") {
                    continue;
                }
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                let _newly_inserted: bool = entry.insert(activation.clone());
            }
        }
    }
    if features_table.is_empty() {
        return;
    }
    let mut feats = Table::new();
    for (name, activations) in features_table {
        let mut arr = Array::new();
        for activation in activations {
            arr.push(activation);
        }
        feats.insert(&name, Item::Value(Value::Array(arr)));
    }
    doc.insert("features", Item::Table(feats));
}

/// The real package name `dep` refers to, resolving a workspace-level
/// rename (`[workspace.dependencies] bee = { package = "b", ... }`) back
// TODO(lint/shared-error-types): error type `Plan` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
/// to the concrete package. Non-inherited deps already carry the
/// post-rename name in `dep.name`.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn real_package_name<'spec>(dep: &'spec DevDepSpec, plan: &'spec Plan) -> &'spec str {
    if dep.workspace_inherited {
        match plan
            .workspace_deps
            .get(&dep.name)
            .and_then(|ws| ws.package.as_deref())
        {
            Some(name) => name,
            // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
            None => &dep.name,
        }
    } else {
        &dep.name
    }
}

/// Find the bridged sibling member `dep` refers to, when `dep` resolves to a
/// workspace member that is itself bridged.
fn find_bridged_sibling<'plan>(dep: &DevDepSpec, plan: &'plan Plan) -> Option<&'plan MemberPlan> {
    // TODO(lint/shared-error-types): error type `Plan` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
    let real_name = real_package_name(dep, plan);
    plan.members
        .iter()
        .find(|member| member.package_name == real_name && bridge_applies_to(member))
}

/// The key under which a dev-dep appears in the bridge's `[dependencies]`.
// TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "failed to run `cargo metadata --no-deps --manifest-path {}`",
///
/// For a non-renamed bridged sibling this is the sibling's lib identifier
/// (cargo's extern-name rule: a non-renamed dep's crate name is its lib name,
/// not its package name), so `use <lib_name>::…` in the consumer's test source
/// resolves. Renamed and non-sibling deps keep their rename / package name.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn dev_dep_entry_name(dep: &DevDepSpec, plan: &Plan) -> String {
    if let Some(rename) = &dep.rename {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return rename.clone();
    }
    // A workspace-level rename (`[workspace.dependencies] bee = { package = "b", … }`
    // inherited via `bee = { workspace = true }`) keeps the member's key (`bee`) as
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    // the extern name. `find_bridged_sibling` resolves the real package (`b`) through
    // `real_package_name`, but the bridge's `[dependencies]` key must match the
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    // `use bee::…` the consumer's test source spells — i.e. `dep.name`, not the
    // sibling's lib ident.
    if dep.workspace_inherited
        && plan
            .workspace_deps
            // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
            .get(&dep.name)
            .and_then(|ws| ws.package.as_deref())
            // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
            .is_some_and(|pkg| pkg != dep.name.as_str())
    {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        return dep.name.clone();
    }
    if let Some(sibling) = find_bridged_sibling(dep, plan) {
        return sibling.lib_ident();
    }
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    dep.name.clone()
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
}

/// Render `dep` as a sibling-bridge dependency entry when its package name
/// matches another bridged member of `plan`.
///
/// Without this redirection, the bridge's `[dependencies]` would point at
/// the original member path/version while the aggregator's `[dependencies]`
// TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
/// points at the sibling's bridge — cargo would then compile the same crate
/// twice (different package IDs because the paths differ) and the aggregator
/// would drown in `the trait bound X: Y is not satisfied` errors at link
// TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
/// time.
///
/// Matches against `member.package_name` (cargo's `[package].name`) so
/// renamed deps (`alias = { package = "real-pkg", ... }`) still resolve to
/// the right sibling — `dep.name` is already the post-rename real package
/// name (see `apply_dev_dep_field`'s `package` branch). Features and
/// `default-features` propagate using the same merge rules as the
// TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
/// workspace-inherited / direct branches in `render_dev_dep`, so feature
/// flags reach the bridge's mirrored `[features]` table.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
// TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
fn render_sibling_bridge_dep(dep: &DevDepSpec, plan: &Plan) -> Option<Item> {
    let sibling = find_bridged_sibling(dep, plan)?;

    let mut tbl = InlineTable::new();
    tbl.insert(
        "path",
        // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!("../{}", bridge_dir_name(sibling))`; use a memory-mapped, reused-buffer, or borrowed alternative
        Value::String(Formatted::new(format!("../{}", bridge_dir_name(sibling)))),
    );
    // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    tbl.insert(
        "package",
        Value::String(Formatted::new(bridge_package_name(sibling))),
    );

    let ws_entry = if dep.workspace_inherited {
        plan.workspace_deps.get(&dep.name)
    } else {
        None
    };
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let mut feats: Vec<String> = ws_entry.map_or_else(Vec::new, |ws| ws.features.clone());
    feats.extend(dep.features.iter().cloned());
    feats.sort();
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    feats.dedup();
    if !feats.is_empty() {
        let mut arr = Array::new();
        for feat in feats {
            arr.push(Value::String(Formatted::new(feat)));
        }
        tbl.insert("features", Value::Array(arr));
    }

    let uses_defaults =
        ws_entry.is_none_or(|ws| ws.uses_default_features) && dep.uses_default_features;
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
    if !uses_defaults {
        tbl.insert("default-features", Value::Boolean(Formatted::new(false)));
    }

    if dep.optional {
        tbl.insert("optional", Value::Boolean(Formatted::new(true)));
    }

    Some(Item::Value(Value::InlineTable(tbl)))
}

// TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
/// Render a single build-dep `DevDepSpec` as a TOML inline table (or bare
/// version string for trivial entries).
///
/// Deliberately does NOT use `render_sibling_bridge_dep`: a build script
/// must link the REAL sibling crate, not the test-only bridge (the bridge
/// wraps the sibling's src under `cfg(rudzio_test)` and would compile the
/// crate a second time, breaking link-time type identity). A build-dep on
/// a bridged sibling resolves to the sibling's manifest dir (absolute); a
/// build-dep on a non-bridged sibling keeps its own resolved path; and
/// workspace / registry entries keep the exact dev-dep resolution rules.
// TODO(lint/shared-error-types): error type `Item` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
// TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
fn render_build_dep(dep: &DevDepSpec, plan: &Plan) -> Result<Item> {
    if let Some(item) = render_build_sibling_real_dep(dep, plan) {
        return Ok(item);
    }
    render_dev_dep(dep, plan)
    // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
}

/// Resolve a build-dep on a bridged sibling to the sibling's REAL manifest
/// dir (absolute path), instead of the test-only bridge.
///
/// Returns `None` when `dep` is not a bridged sibling, letting the caller
/// fall back to the normal dev-dep resolution (`render_dev_dep`), which
/// already handles non-bridged siblings via their resolved `path`, plus
/// workspace and registry entries.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn render_build_sibling_real_dep(dep: &DevDepSpec, plan: &Plan) -> Option<Item> {
    let sibling = plan
        .members
        .iter()
        .find(|member| member.package_name == dep.name && bridge_applies_to(member))?;

    let mut tbl = InlineTable::new();
    tbl.insert(
        "path",
        Value::String(Formatted::new(
            sibling.manifest_dir.to_string_lossy().into_owned(),
        )),
    );

    let ws_entry = if dep.workspace_inherited {
        plan.workspace_deps.get(&dep.name)
    } else {
        None
    };
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let mut feats: Vec<String> = ws_entry.map_or_else(Vec::new, |ws| ws.features.clone());
    feats.extend(dep.features.iter().cloned());
    feats.sort();
    feats.dedup();
    if !feats.is_empty() {
        let mut arr = Array::new();
        for feat in feats {
            arr.push(Value::String(Formatted::new(feat)));
        }
        tbl.insert("features", Value::Array(arr));
    }

    let uses_defaults =
        ws_entry.is_none_or(|ws| ws.uses_default_features) && dep.uses_default_features;
    if !uses_defaults {
        tbl.insert("default-features", Value::Boolean(Formatted::new(false)));
    }

    if dep.rename.is_some() {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        tbl.insert("package", Value::String(Formatted::new(dep.name.clone())));
    }

    Some(Item::Value(Value::InlineTable(tbl)))
}

/// Render a single `DevDepSpec` as a TOML inline table (or bare version string for trivial entries).
// TODO(lint/shared-error-types): error type `Item` is returned by 2 functions; give each function its own error type and wrap shared causes as variants
fn render_dev_dep(dep: &DevDepSpec, plan: &Plan) -> Result<Item> {
    if let Some(item) = render_sibling_bridge_dep(dep, plan) {
        return Ok(item);
    }
    let registry = resolve_dev_dep_registry(dep, plan);
    let mut tbl = InlineTable::new();
    if dep.workspace_inherited {
        fill_workspace_inherited_body(&mut tbl, dep, plan)?;
    } else if let Some(path_buf) = &dep.path {
        fill_path_dep_body(&mut tbl, dep, path_buf);
    } else if let Some(url) = &dep.git {
        fill_git_dep_body(&mut tbl, dep, url);
    } else if dep.features.is_empty()
        && dep.uses_default_features
        && dep.rename.is_none()
        && !dep.optional
        && registry.is_none()
    {
        return Ok(Item::Value(Value::String(Formatted::new(
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            dep.version_req.clone(),
        ))));
    } else {
        fill_version_dep_body(&mut tbl, dep);
    }
    if dep.rename.is_some() {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        tbl.insert("package", Value::String(Formatted::new(dep.name.clone())));
    }
    if dep.optional {
        tbl.insert("optional", Value::Boolean(Formatted::new(true)));
    }
    if let Some(name) = &registry {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        tbl.insert("registry", Value::String(Formatted::new(name.clone())));
    }
    Ok(Item::Value(Value::InlineTable(tbl)))
}

/// Resolve the effective `registry = "<name>"` for a dev-dep entry.
///
/// - Workspace-inherited: member-level `registry` overrides the
///   workspace entry's (cargo's own merge rule for the same key).
/// - Direct: the member's own `registry` is the only source.
///
/// Path-based and git-based locations conceptually can't carry a
/// registry — cargo rejects `registry` alongside `path`/`git` — but
/// we still preserve and emit the field when set so manifests that
/// happen to carry it round-trip unchanged.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn resolve_dev_dep_registry(dep: &DevDepSpec, plan: &Plan) -> Option<String> {
    if dep.workspace_inherited {
        let ws_registry = plan
            .workspace_deps
            .get(&dep.name)
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            .and_then(|ws| ws.registry.clone());
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        dep.registry.clone().or(ws_registry)
    } else {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        dep.registry.clone()
    }
}

/// Populate `tbl` with the inline-table body for a workspace-inherited
/// dev-dep entry, expanding the `workspace = true` flag into the
/// concrete location keys (`path`, `version`, or `git` + refs) the
/// aggregator's own (empty) `[workspace]` stanza couldn't resolve.
// TODO(lint/shared-error-types): error type `()` is returned by 93 functions; give each function its own error type and wrap shared causes as variants
fn fill_workspace_inherited_body(
    tbl: &mut InlineTable,
    dep: &DevDepSpec,
    plan: &Plan,
) -> Result<()> {
    // TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
    let ws = plan.workspace_deps.get(&dep.name).ok_or_else(|| {
        anyhow!(
            "dev-dep `{}` says `workspace = true` but root Cargo.toml has no `[workspace.dependencies.{}]` entry",
            dep.name,
            dep.name
        )
    })?;
    if let Some(real_package) = &ws.package {
        tbl.insert(
            "package",
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            Value::String(Formatted::new(real_package.clone())),
        );
    }
    if let Some(path_buf) = &ws.path {
        tbl.insert(
            "path",
            Value::String(Formatted::new(path_buf.to_string_lossy().into_owned())),
        );
    } else if let Some(version) = &ws.version_req {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        tbl.insert("version", Value::String(Formatted::new(version.clone())));
    } else if let Some(url) = &ws.git {
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        tbl.insert("git", Value::String(Formatted::new(url.clone())));
        match &ws.git_ref {
            Some(GitRef::Rev(rev)) => {
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                tbl.insert("rev", Value::String(Formatted::new(rev.clone())));
            }
            Some(GitRef::Branch(branch)) => {
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                tbl.insert("branch", Value::String(Formatted::new(branch.clone())));
            }
            Some(GitRef::Tag(tag)) => {
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                tbl.insert("tag", Value::String(Formatted::new(tag.clone())));
            }
            // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
            None => {}
        }
    } else {
        bail!(
            "workspace dep `{}` has neither `path`, `version`, nor `git` to inherit",
            dep.name
        );
    }
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let mut feats: Vec<String> = ws.features.clone();
    feats.extend(dep.features.iter().cloned());
    feats.sort();
    feats.dedup();
    if !feats.is_empty() {
        let mut arr = Array::new();
        for feat in feats {
            arr.push(Value::String(Formatted::new(feat)));
        }
        tbl.insert("features", Value::Array(arr));
    }
    let dflt = dep.uses_default_features && ws.uses_default_features;
    if !dflt {
        tbl.insert("default-features", Value::Boolean(Formatted::new(false)));
    }
    Ok(())
}

/// Populate `tbl` with the inline-table body for a direct path-based
/// dev-dep entry — the simplest shape: just `path = "..."` plus any
/// non-default `features` / `default-features = false`.
fn fill_path_dep_body(tbl: &mut InlineTable, dep: &DevDepSpec, path_buf: &Path) {
    tbl.insert(
        "path",
        Value::String(Formatted::new(path_buf.to_string_lossy().into_owned())),
    );
    if !dep.features.is_empty() {
        let mut arr = Array::new();
        for feat in &dep.features {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            arr.push(Value::String(Formatted::new(feat.clone())));
        }
        tbl.insert("features", Value::Array(arr));
    }
    if !dep.uses_default_features {
        tbl.insert("default-features", Value::Boolean(Formatted::new(false)));
    }
}

/// Populate `tbl` with the inline-table body for a direct git-based
/// dev-dep entry — `git = "..."` plus the `rev`/`branch`/`tag` pin and
/// any non-default `features` / `default-features = false`.
///
/// Mirrors the git branch of [`build_rudzio_inline_table`] and
/// [`fill_workspace_inherited_body`] so a DIRECT git declaration
/// round-trips through the bridge the same way the aggregator's own
/// `rudzio` entry and workspace-inherited entries already do.
fn fill_git_dep_body(tbl: &mut InlineTable, dep: &DevDepSpec, url: &str) {
    // TODO(lint/no-to-string): owned-string conversion via `url.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    tbl.insert("git", Value::String(Formatted::new(url.to_owned())));
    match &dep.git_ref {
        Some(GitRef::Rev(rev)) => {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            tbl.insert("rev", Value::String(Formatted::new(rev.clone())));
        }
        Some(GitRef::Branch(branch)) => {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            tbl.insert("branch", Value::String(Formatted::new(branch.clone())));
        }
        Some(GitRef::Tag(tag)) => {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            tbl.insert("tag", Value::String(Formatted::new(tag.clone())));
        }
        // TODO(lint/hand-written-fallback): hand-rolled `None` fallback silently substitutes a value where the missing case must propagate as a typed error (return `Err`, `bail!`, or use `?`)
        None => {}
    }
    if !dep.features.is_empty() {
        let mut arr = Array::new();
        for feat in &dep.features {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            arr.push(Value::String(Formatted::new(feat.clone())));
        }
        tbl.insert("features", Value::Array(arr));
    }
    if !dep.uses_default_features {
        tbl.insert("default-features", Value::Boolean(Formatted::new(false)));
    }
}

/// Populate `tbl` with the inline-table body for a direct version-based
/// dev-dep entry — `version = "..."` plus any non-default `features` /
/// `default-features = false`. Used when the entry is non-trivial
/// enough (features / rename / optional / registry) that the bare
/// version-string shape won't do.
fn fill_version_dep_body(tbl: &mut InlineTable, dep: &DevDepSpec) {
    tbl.insert(
        "version",
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Value::String(Formatted::new(dep.version_req.clone())),
    );
    if !dep.features.is_empty() {
        let mut arr = Array::new();
        for feat in &dep.features {
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            arr.push(Value::String(Formatted::new(feat.clone())));
        }
        tbl.insert("features", Value::Array(arr));
    }
    if !dep.uses_default_features {
        tbl.insert("default-features", Value::Boolean(Formatted::new(false)));
    }
}

/// Build the aggregator's `build.rs` content.
///
/// Under v2 the aggregator's build script does the bare minimum: emit
/// `cargo:rustc-cfg=rudzio_test` so the aggregator's own compile unit
/// sees the cfg, plus a matching `cargo::rustc-check-cfg` to silence
/// the `unexpected_cfgs` lint. Everything else — per-member
/// `CARGO_MANIFEST_DIR` overrides, `CARGO_BIN_EXE_<n>` resolution for
/// member bins, `CARGO_PKG_NAME` overrides — happens inside each
/// bridge's own build.rs, where the emission is correctly scoped to
/// the member's bridge compile unit.
///
/// The aggregator does not spawn `cargo` here. The legacy
/// `expose_member_bins` shim (which executed
/// `cargo build --bins -p <member>` from this build script and was the
/// proximate cause of the `.package-cache` flock cascade) is gone.
#[inline]
#[must_use]
pub fn build_build_rs(_plan: &Plan) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::new()`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = String::new();
    out.push_str("fn main() {\n");
    out.push_str("    println!(\"cargo:rustc-cfg=rudzio_test\");\n");
    out.push_str("    println!(\"cargo::rustc-check-cfg=cfg(rudzio_test)\");\n");
    out.push_str("}\n");
    out
}

/// Render `value` as a complete Rust `&str` literal (`"…"` form),
/// escaping `\`, `"`, control characters, and DEL the same way `{value:?}`
/// would but without tripping the workspace-wide `clippy::use_debug`
/// forbid. Used by the bridge-lib codegen path that splices member-side
/// proxy paths into `#[path = …]` attributes.
// TODO(lint/shared-error-types): error type `String` is returned by 26 functions; give each function its own error type and wrap shared causes as variants
fn escape_rust_string_literal(value: &str) -> Result<String> {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity( value
    let mut buf = String::with_capacity(
        value
            .len()
            .checked_add(2)
            .ok_or_else(|| anyhow::anyhow!("string literal length overflow"))?,
    );
    buf.push('"');
    buf.push_str(&escape_str_literal(value));
    buf.push('"');
    Ok(buf)
}

/// Escape `value` for safe inclusion inside a Rust `&str` literal whose
/// surrounding quotes the caller already wrote. Mirrors `quote_str`'s
/// inner-character handling but skips the leading/trailing quotes so
/// the result can be spliced directly into a literal that's part of a
/// larger string.
fn escape_str_literal(value: &str) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(value.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut buf = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => buf.push_str("\\\\"),
            '"' => buf.push_str("\\\""),
            '\n' => buf.push_str("\\n"),
            '\r' => buf.push_str("\\r"),
            '\t' => buf.push_str("\\t"),
            '\0' => buf.push_str("\\0"),
            other if u32::from(other) < 0x20 || other == '\u{7f}' => {
                let _ignored: FmtResult = write!(buf, "\\u{{{:x}}}", u32::from(other));
            }
            other => buf.push(other),
        }
    }
    buf
}

/// Pick the Rust module identifier for a `#[path]`-included test
/// file in the aggregator's `src/tests.rs`.
///
/// Naive `file.file_stem()` breaks on two filenames:
///
/// * `tests/<name>/mod.rs` — stem is literally `mod`, a Rust reserved
///   keyword. Emitting `mod mod;` halts compilation with
///   `expected identifier, found keyword "mod"`. The idiomatic
///   replacement is the parent directory's name (cargo's own
///   convention: a `mod.rs` file IS the parent dir as a module).
///
/// * Any other reserved keyword as the stem (`type.rs`, `fn.rs`,
///   `pub.rs`, …). These can be promoted to raw identifiers
///   (`r#type`) which Rust accepts everywhere including module
///   declarations.
///
/// All other stems pass through [`sanitize_ident`] unchanged.
/// Return the `[[test]]` binary name cargo would assign to `file`.
///
/// Same convention as `inner_module_ident_for` for selecting the
/// human-readable name but WITHOUT sanitisation / reserved-keyword
/// escaping — cargo's `[[test]] name = "<...>"` accepts arbitrary
/// strings, so the test-binary filter compares against the literal
/// directory / stem name the user wrote.
///
/// Used by [`Plan::restrict_to_test_binaries`] to match `--test foo`
/// against the workspace's `[[test]]` entries.
// TODO(lint/error-handling-requires-result): this scope handles errors but does not return a `Result`; errors are swallowed or converted to absence — return a `Result` and propagate with `?`
fn test_binary_name_for(file: &Path) -> String {
    // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
    let stem = file
        .file_stem()
        .and_then(|os_stem| os_stem.to_str())
        .map_or("test", |stem| stem);
    if matches!(stem, "mod" | "main" | "lib") {
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        file.parent()
            .and_then(|parent| parent.file_name())
            .and_then(|os_name| os_name.to_str())
            // TODO(lint/no-to-string): owned-string conversion via `stem.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            .map_or_else(|| stem.to_owned(), str::to_owned)
    } else {
        // TODO(lint/no-to-string): owned-string conversion via `stem.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        stem.to_owned()
    }
}

/// Replace any non `[a-zA-Z0-9_]` chars in `value` with `_`, prefixing a digit-starter with `_`.
fn sanitize_ident(value: &str) -> String {
    // TODO(lint/no-implicit-alloc): implicit heap allocation via `String::with_capacity(value.len())`; use a memory-mapped, reused-buffer, or borrowed alternative
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_ascii_alphanumeric() || character == '_' {
            out.push(character);
        } else {
            out.push('_');
        }
    }
    if out
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_digit())
    {
        out.insert(0, '_');
    }
    out
}

/// Two paths refer to the same canonicalized location.
///
/// Falls back to direct equality when canonicalization fails (the paths
/// may not exist on disk yet — e.g. synthetic test fixtures).
fn paths_equal(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    if let (Ok(left_canon), Ok(right_canon)) = (fs::canonicalize(left), fs::canonicalize(right)) {
        return left_canon == right_canon;
    }
    false
}

/// A workspace-root member is bridged like any other member, with one
/// exception: when it IS rudzio itself (rudzio's own repo dogfooding
/// itself). In that shape the aggregator already injects `rudzio`
/// directly (routed through rudzio's bridge by
/// `aggregator_rudzio_inline_table`), so a second path-dep or
/// `extern crate` for it would collide with that injection.
///
/// Every OTHER workspace-root member — a standalone crate that is its
/// own workspace root (`manifest_dir == workspace_root`, no enclosing
/// `[workspace]`) — must be processed normally. Unconditionally skipping
/// the workspace-root member was Bug #8: its bridge rlib was never
/// `extern crate`d into the runner, leaving linkme's `TEST_TOKENS` slice
/// empty and aborting at `distributed_slice.rs` `from_raw_parts(NULL, 0)`.
fn is_injected_rudzio_root(member: &MemberPlan, workspace_root_abs: &Path) -> bool {
    member.package_name == RUDZIO_DEP && paths_equal(&member.manifest_dir, workspace_root_abs)
}

/// Build a `Plan` by querying `cargo metadata` from the current working directory.
///
/// # Errors
///
/// Returns an error when `cargo metadata` fails or when reconciling
/// member metadata into a `Plan` fails.
#[inline]
// TODO(lint/shared-error-types): error type `Plan` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
pub fn plan_from_cwd() -> Result<Plan> {
    let metadata = MetadataCommand::new()
        .no_deps()
        .exec()
        .context("failed to run `cargo metadata --no-deps` from the current directory")?;
    build_plan(&metadata)
}

/// Build a `Plan` by querying `cargo metadata --manifest-path PATH`.
///
/// Used when the user invokes `cargo rudzio test --manifest-path PATH`
/// to operate on a workspace other than the current directory's.
///
/// `env` supplies extra `KEY=VALUE` pairs for the `cargo metadata`
/// subprocess ONLY — the parent process environment is never mutated.
/// Pass `&[]` when the subprocess needs no additional environment.
///
/// # Errors
///
/// Returns an error when `cargo metadata` fails or when reconciling
/// member metadata into a `Plan` fails.
#[inline]
// TODO(lint/shared-error-types): error type `Plan` is returned by 4 functions; give each function its own error type and wrap shared causes as variants
pub fn plan_from_manifest(manifest_path: &Path, env: &[(&str, &str)]) -> Result<Plan> {
    let mut cmd = MetadataCommand::new();
    cmd.manifest_path(manifest_path).no_deps();
    for (key, value) in env {
        cmd.env(*key, *value);
    }
    let metadata = cmd.exec().with_context(|| {
        // TODO(lint/no-implicit-alloc): implicit heap allocation via `format!( "failed to run `cargo metadata --no-deps --manifest-path {}`",
        format!(
            "failed to run `cargo metadata --no-deps --manifest-path {}`",
            manifest_path.display(),
        )
    })?;
    build_plan(&metadata)
}

#[cfg(test)]
mod self_named_root_detection_tests {
    use super::crate_root_declares_ident;

    /// The parseable, private `mod X;` case the guard has always handled.
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    fn private_mod_is_detected_when_parseable() -> anyhow::Result<()> {
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(crate_root_declares_ident("mod project;\n", "project"));
        Ok(())
    }

    /// A crate-root `pub fn project()` also binds the ident.
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    fn fn_binding_is_detected() -> anyhow::Result<()> {
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(crate_root_declares_ident(
            "pub fn project() {}\n",
            "project"
        ));
        Ok(())
    }

    /// A non-self-named root has no binding for the ident.
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    fn unrelated_ident_is_not_detected() -> anyhow::Result<()> {
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(!crate_root_declares_ident("pub fn other() {}\n", "project"));
        Ok(())
    }

    /// The faithful Bug #7 shape: a leading shebang (`#!`) that
    /// `syn::parse_str` rejects but rustc accepts. `syn::parse_file`
    /// consumes it, so the private `mod selfmod;` is still detected.
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    fn shebang_prefixed_private_mod_is_detected() -> anyhow::Result<()> {
        let source = "#!/usr/bin/env rust\nmod selfmod;\n\npub fn answer() -> u32 { 42 }\n";
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(crate_root_declares_ident(source, "selfmod"));
        Ok(())
    }

    /// When syn cannot parse the copy at all (rustc-accepted syntax the
    /// pinned syn does not yet know), the lexical fallback still finds the
    /// crate-root `mod selfmod;` and skips the alias.
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    fn lexical_fallback_finds_self_named_mod_when_syn_rejects() -> anyhow::Result<()> {
        let source = "mod selfmod;\n\npub struct Cfg { pub n: u32 = 7 }\n";
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(crate_root_declares_ident(source, "selfmod"));
        Ok(())
    }

    /// The same unparseable source without a self-named `mod` must not
    /// false-positive.
    // TODO(lint/non-rudzio-test-attribute): Non-rudzio test registration attributes are forbidden — the workspace has migrated to rudzio. Replace `#[test]`, `#[tokio::test]`, `#[compio::test]`, `#[async_std::test]`, `#[rstest]`, `#[test_case]`, or `#[bench]` with `#[rudzio::test]` inside a `#[rudzio::suite(...)]` module. `#[cfg(test)]`/`#[cfg(any(test, rudzio_test))]` gates are allowed and not flagged.
    #[test]
    fn lexical_fallback_does_not_false_positive_on_other_mod() -> anyhow::Result<()> {
        let source = "mod other;\n\npub struct Cfg { pub n: u32 = 7 }\n";
        // TODO(lint/assert-macros): `assert!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert!(!crate_root_declares_ident(source, "selfmod"));
        Ok(())
    }
}

#[rudzio::suite([
    (runtime = Multithread::new, suite = Suite, test = Test),
])]
#[cfg(any(test, rudzio_test))]
mod escape_literal_tests {
    use super::{Test, escape_rust_string_literal};

    /// Plain input is wrapped in the two surrounding quotes.
    #[rudzio::test]
    async fn wraps_plain(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(
            escape_rust_string_literal("abc")?,
            "\"abc\"",
            "plain input is wrapped in quotes"
        );
        Ok(())
    }

    /// Empty input yields a bare `""`.
    #[rudzio::test]
    async fn wraps_empty(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(
            escape_rust_string_literal("")?,
            "\"\"",
            "empty input yields a bare empty literal"
        );
        Ok(())
    }

    /// `"` and `\` are escaped the same way `{value:?}` would.
    #[rudzio::test]
    async fn escapes_quote_and_backslash(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(
            escape_rust_string_literal("a\"b\\c")?,
            "\"a\\\"b\\\\c\"",
            "quotes and backslashes are escaped",
        );
        Ok(())
    }

    /// Control characters are rendered as Rust escape sequences.
    #[rudzio::test]
    async fn escapes_control_characters(_ctx: &Test) -> anyhow::Result<()> {
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(
            escape_rust_string_literal("line\nbreak")?,
            "\"line\\nbreak\"",
            "newline is rendered as an escape sequence",
        );
        // TODO(lint/assert-macros): `assert_eq!` panics when the assertion fails. Replace with an error-returning comparison (return a `Result` and use `?`).
        assert_eq!(
            escape_rust_string_literal("tab\there")?,
            "\"tab\\there\"",
            "tab is rendered as an escape sequence"
        );
        Ok(())
    }
}
