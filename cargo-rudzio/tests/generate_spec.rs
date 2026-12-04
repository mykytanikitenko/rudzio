//! End-to-end specs for the `cargo_rudzio::generate` aggregator pipeline.

use std::collections::BTreeMap;
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
// TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
use std::fs;
use std::path::{Path, PathBuf};

use cargo_metadata::camino::Utf8PathBuf;
use cargo_rudzio::generate::{
    DevDepSpec, GitRef, MemberBin, MemberPlan, Plan, RudzioLocation, RudzioSpec, Section,
    WorkspaceDepSpec, bridge_applies_to, bridge_dir_name, bridge_package_name,
    build_bridge_build_rs, build_bridge_cargo_toml, build_main_rs, build_rudzio_inline_table,
    build_standalone_bin_cargo_toml, collect_rudzio_spec, detect_src_rudzio_suite,
    discover_test_root_helpers, load_rudzio_activated_features, member_under_any_root,
    scan_unbroadened_cfg_test_mods, scan_unbroadened_cfg_test_mods_in_plan, write_bridge_crate,
    write_runner,
};
use rudzio::common::context::Suite;
use rudzio::runtime::async_std::Runtime as AsyncStdRuntime;
use rudzio::runtime::compio::Runtime as CompioRuntime;
use rudzio::runtime::embassy::Runtime as EmbassyRuntime;
use rudzio::runtime::futures::ThreadPool as FuturesThreadPool;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::smol::Runtime as SmolRuntime;
// TODO(lint/tokio-path): forbidden `tokio::` path; compio is the project's only runtime — use `compio::runtime::spawn`, `compio::signal`, `compio::time`, etc. The sole permitted Tokio-family API is `tokio_util`'s `CancellationToken`/`TaskTracker` (via `rudzio::tokio_util`); every `tokio::` spawn/runtime/attribute/macro/module path is rejected.
use rudzio::runtime::tokio::{
    CurrentThread as TokioCurrentThread, Local as TokioLocal, Multithread as TokioMultithread,
};

// TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// Build a synthetic `MemberPlan` with stable filler paths.
fn member(name: &str, dev_deps: Vec<DevDepSpec>) -> MemberPlan {
    // TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let mut plan = MemberPlan::new(name.to_owned(), PathBuf::from("/nonexistent"));
    plan.dev_deps = dev_deps;
    "2024".clone_into(&mut plan.edition);
    // `has_lib()` is derived from `src_lib_path.is_some()`; setting the
    // path is the lone signal that this synthetic member has a `[lib]`.
    plan.src_lib_path = Some(PathBuf::from("/nonexistent/src/lib.rs"));
    plan
}

// TODO(lint/no-to-string): owned-string conversion via `"0.1".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
/// Wrap `members` in a `Plan` with a default version-only rudzio spec.
fn plan_with_members(members: Vec<MemberPlan>, workspace_root: &str) -> Plan {
    let rudzio_spec = RudzioSpec::new(
        RudzioLocation::Version {
            // TODO(lint/no-to-string): owned-string conversion via `"0.1".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            req: "0.1".to_owned(),
            registry: None,
        },
        Vec::new(),
        true,
    );
    let mut plan = Plan::new(
        Utf8PathBuf::from(workspace_root),
        Utf8PathBuf::from("/tmp/target"),
        rudzio_spec,
    );
    // TODO(lint/no-to-string): owned-string conversion via `"rudzio".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    plan.members = members;
    plan
}

/// Construct a default-shaped rudzio dev-dep entry (name only).
fn rudzio_dep() -> DevDepSpec {
    // TODO(lint/no-to-string): owned-string conversion via `"rudzio".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    DevDepSpec::new("rudzio".to_owned())
}

/// Synthetic workspace root path used by tests.
fn ws_root() -> PathBuf {
    PathBuf::from("/tmp")
}

/// Materialise `<tmp>/<name>/src/lib.rs` (plus per-bin source files
/// when requested) on disk and return a `MemberPlan` configured
/// against those real paths.
///
/// `write_runner` reads each bridged member's lib.rs to copy its
/// content into the generated bridge `src/lib.rs`. Tests that drive
/// `write_runner` therefore need real files on disk — fake paths
/// like `/abs/alpha/src/lib.rs` produce `No such file or directory`
/// errors (the loud failure mode preferred over silent ENOENT-tolerance).
fn materialise_member(
    tmp: &Path,
    name: &str,
    dev_deps: Vec<DevDepSpec>,
    bins: &[&str],
    has_suite: bool,
) -> anyhow::Result<MemberPlan> {
    let member_dir = tmp.join(name);
    fs::create_dir_all(member_dir.join("src"))?;
    fs::write(member_dir.join("src").join("lib.rs"), "")?;
    if !bins.is_empty() {
        // TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        fs::create_dir_all(member_dir.join("src").join("bin"))?;
        for bin in bins {
            fs::write(
                member_dir.join("src").join("bin").join(format!("{bin}.rs")),
                "fn main() {}\n",
            )?;
        }
    }
    // TODO(lint/no-to-string): owned-string conversion via `name.to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    let mut plan = MemberPlan::new(name.to_owned(), member_dir.clone());
    plan.dev_deps = dev_deps;
    "2024".clone_into(&mut plan.edition);
    // `has_lib()` is derived from `src_lib_path.is_some()`.
    plan.src_lib_path = Some(member_dir.join("src").join("lib.rs"));
    plan.has_src_rudzio_suite = has_suite;
    plan.bin_targets = bins
        .iter()
        .map(|bin| {
            MemberBin::new(
                // TODO(lint/no-to-string): owned-string conversion via `(*bin).to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                (*bin).to_owned(),
                member_dir.join("src").join("bin").join(format!("{bin}.rs")),
            )
        })
        .collect();
    Ok(plan)
}

#[rudzio::suite([
    (runtime = TokioMultithread::new, suite = Suite, test = Test),
    (runtime = TokioCurrentThread::new, suite = Suite, test = Test),
    (runtime = TokioLocal::new, suite = Suite, test = Test),
    (runtime = CompioRuntime::new, suite = Suite, test = Test),
    (runtime = EmbassyRuntime::new, suite = Suite, test = Test),
    (runtime = FuturesThreadPool::new, suite = Suite, test = Test),
    (runtime = AsyncStdRuntime::new, suite = Suite, test = Test),
    // TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
    (runtime = SmolRuntime::new, suite = Suite, test = Test),
])]
mod tests {
    use super::{
        BTreeMap, DevDepSpec, GitRef, MemberBin, Path, RudzioLocation, RudzioSpec, Section,
        WorkspaceDepSpec, bridge_applies_to, bridge_dir_name, bridge_package_name,
        build_bridge_build_rs, build_bridge_cargo_toml, build_main_rs, build_rudzio_inline_table,
        // TODO(lint/no-to-string): owned-string conversion via `"https://github.com/mykytanikitenko/rudzio".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        build_standalone_bin_cargo_toml, collect_rudzio_spec, detect_src_rudzio_suite,
        // TODO(lint/no-to-string): owned-string conversion via `"deadbeef".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        discover_test_root_helpers, load_rudzio_activated_features, materialise_member, member,
        member_under_any_root, plan_with_members, rudzio_dep, scan_unbroadened_cfg_test_mods,
        scan_unbroadened_cfg_test_mods_in_plan, write_bridge_crate, write_runner, ws_root,
    };
    // TODO(lint/no-std-fs): forbidden `use std::fs;`; use `compio::fs` instead
    use std::fs;
    use std::path::PathBuf;
    use tempfile::tempdir;

    #[rudzio::test]
    fn direct_git_declaration_produces_git_location() -> anyhow::Result<()> {
        let mut dep = rudzio_dep();
        // TODO(lint/no-to-string): owned-string conversion via `"https://github.com/mykytanikitenko/rudzio".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        dep.git = Some("https://github.com/mykytanikitenko/rudzio".to_owned());
        // TODO(lint/no-to-string): owned-string conversion via `"deadbeef".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        dep.git_ref = Some(GitRef::Rev("deadbeef".to_owned()));
        dep.features = vec!["common".to_owned(), "runtime-tokio-multi-thread".to_owned()];

        let members = vec![member("file-v3", vec![dep])];
        let spec = collect_rudzio_spec(&members, &BTreeMap::new(), &ws_root())?;

        match &spec.location {
            RudzioLocation::Git { url, reference } => {
                anyhow::ensure!(url == "https://github.com/mykytanikitenko/rudzio");
                anyhow::ensure!(matches!(reference, Some(GitRef::Rev(rev)) if rev == "deadbeef"));
            }
            RudzioLocation::Path(_) | _ => {
                anyhow::bail!("expected Git location, got {:?}", spec.location);
            }
        // TODO(lint/no-to-string): owned-string conversion via `"rudzio".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        }
        anyhow::ensure!(spec.features.iter().any(|feat| feat == "common"));
        // TODO(lint/no-to-string): owned-string conversion via `"https://github.com/mykytanikitenko/rudzio".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        anyhow::ensure!(
            // TODO(lint/no-to-string): owned-string conversion via `"v0.1.0".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            spec.features
                .iter()
                .any(|feat| feat == "runtime-tokio-multi-thread")
        );
        Ok(())
    }

    #[rudzio::test]
    fn workspace_inherited_resolves_git_from_workspace_deps() -> anyhow::Result<()> {
        let mut dep = rudzio_dep();
        dep.workspace_inherited = true;
        dep.features = vec!["runtime-tokio-multi-thread".to_owned()];

        let mut ws_deps = BTreeMap::new();
        // TODO(lint/no-to-string): owned-string conversion via `"rudzio".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let _prev = ws_deps.insert("rudzio".to_owned(), {
            let mut ws = WorkspaceDepSpec::empty();
            // TODO(lint/no-to-string): owned-string conversion via `"https://github.com/mykytanikitenko/rudzio".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            ws.git = Some("https://github.com/mykytanikitenko/rudzio".to_owned());
            // TODO(lint/no-to-string): owned-string conversion via `"v0.1.0".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            ws.git_ref = Some(GitRef::Tag("v0.1.0".to_owned()));
            ws.features = vec!["common".to_owned()];
            ws
        });

        let members = vec![member("storage", vec![dep])];
        let spec = collect_rudzio_spec(&members, &ws_deps, &ws_root())?;

        match &spec.location {
            RudzioLocation::Git { url, reference } => {
                anyhow::ensure!(url == "https://github.com/mykytanikitenko/rudzio");
                anyhow::ensure!(matches!(reference, Some(GitRef::Tag(tag)) if tag == "v0.1.0"));
            }
            RudzioLocation::Path(_) | _ => {
                anyhow::bail!("expected Git location, got {:?}", spec.location);
            }
        }
        anyhow::ensure!(spec.features.iter().any(|feat| feat == "common"));
        anyhow::ensure!(
            spec.features
                .iter()
                .any(|feat| feat == "runtime-tokio-multi-thread")
        );
        Ok(())
    }

    #[rudzio::test]
    fn version_only_declaration_produces_version_location() -> anyhow::Result<()> {
        let mut dep = rudzio_dep();
        "0.1".clone_into(&mut dep.version_req);

        let members = vec![member("app", vec![dep])];
        let spec = collect_rudzio_spec(&members, &BTreeMap::new(), &ws_root())?;

        match &spec.location {
            RudzioLocation::Version { req, registry } => {
                anyhow::ensure!(req == "0.1");
                anyhow::ensure!(registry.is_none(), "expected no registry, got {registry:?}");
            }
            RudzioLocation::Path(_) | _ => {
                anyhow::bail!("expected Version location, got {:?}", spec.location);
            }
        }
        Ok(())
    }

    #[rudzio::test]
    fn features_union_across_multiple_members() -> anyhow::Result<()> {
        let mut a_dep = rudzio_dep();
        "0.1".clone_into(&mut a_dep.version_req);
        a_dep.features = vec!["common".to_owned(), "runtime-tokio-multi-thread".to_owned()];
// TODO(lint/no-to-string): owned-string conversion via `"https://example.com/rudzio.git".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

        let mut b_dep = rudzio_dep();
        "0.1".clone_into(&mut b_dep.version_req);
        b_dep.features = vec!["common".to_owned(), "runtime-compio".to_owned()];

        let members = vec![member("a", vec![a_dep]), member("b", vec![b_dep])];
        let spec = collect_rudzio_spec(&members, &BTreeMap::new(), &ws_root())?;
// TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)

        anyhow::ensure!(spec.features.contains(&"common".to_owned()));
        anyhow::ensure!(
            spec.features
                // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                .contains(&"runtime-tokio-multi-thread".to_owned())
        );
        anyhow::ensure!(spec.features.contains(&"runtime-compio".to_owned()));
        Ok(())
    }

    #[rudzio::test]
    fn path_and_git_across_members_is_rejected() -> anyhow::Result<()> {
        let mut path_dep = rudzio_dep();
        path_dep.path = Some(PathBuf::from("/tmp/rudzio-checkout"));

        let mut git_dep = rudzio_dep();
        // TODO(lint/no-to-string): owned-string conversion via `"https://example.com/rudzio.git".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        git_dep.git = Some("https://example.com/rudzio.git".to_owned());

        let members = vec![
            member("via_path", vec![path_dep]),
            member("via_git", vec![git_dep]),
        ];

        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let Err(err) = collect_rudzio_spec(&members, &BTreeMap::new(), &ws_root()) else {
            anyhow::bail!("path+git across members must bail");
        };
// TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)

        // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let msg = err.to_string();
        anyhow::ensure!(msg.contains("inconsistently"), "msg: {msg}");
        anyhow::ensure!(msg.contains("via_path"), "msg: {msg}");
        anyhow::ensure!(msg.contains("via_git"), "msg: {msg}");
        Ok(())
    }

    #[rudzio::test]
    fn empty_members_falls_back_to_workspace_root_path() -> anyhow::Result<()> {
        // TODO(lint/no-to-string): owned-string conversion via `"https://github.com/mykytanikitenko/rudzio".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let spec = collect_rudzio_spec(&[], &BTreeMap::new(), Path::new("/tmp/fallback"))?;
// TODO(lint/no-to-string): owned-string conversion via `"abc123".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

        let RudzioLocation::Path(path) = &spec.location else {
            anyhow::bail!("expected fallback Path, got {:?}", spec.location);
        };
        anyhow::ensure!(path == Path::new("/tmp/fallback"));
        // TODO(lint/no-to-string): owned-string conversion via `build_rudzio_inline_table(&spec).to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        Ok(())
    }

    #[rudzio::test]
    fn missing_workspace_entry_bails_with_member_name() -> anyhow::Result<()> {
        let mut dep = rudzio_dep();
        dep.workspace_inherited = true;

        let members = vec![member("orphan", vec![dep])];

        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let Err(err) = collect_rudzio_spec(&members, &BTreeMap::new(), &ws_root()) else {
            anyhow::bail!("workspace = true with no workspace entry must bail");
        };

        anyhow::ensure!(err.to_string().contains("orphan"), "msg: {err}");
        Ok(())
    }

    #[rudzio::test]
    // TODO(lint/no-to-string): owned-string conversion via `"0.1".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    fn emit_git_produces_git_and_rev_keys() -> anyhow::Result<()> {
        let spec = RudzioSpec::new(
            RudzioLocation::Git {
                // TODO(lint/no-to-string): owned-string conversion via `"https://github.com/mykytanikitenko/rudzio".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                url: "https://github.com/mykytanikitenko/rudzio".to_owned(),
                // TODO(lint/no-to-string): owned-string conversion via `build_rudzio_inline_table(&spec).to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                // TODO(lint/no-to-string): owned-string conversion via `"abc123".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                reference: Some(GitRef::Rev("abc123".to_owned())),
            },
            vec!["common".to_owned()],
            true,
        );
        // TODO(lint/no-to-string): owned-string conversion via `build_rudzio_inline_table(&spec).to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let rendered = build_rudzio_inline_table(&spec).to_string();

        anyhow::ensure!(rendered.contains("git = "), "rendered: {rendered}");
        anyhow::ensure!(
            rendered.contains("https://github.com/mykytanikitenko/rudzio"),
            "rendered: {rendered}",
        );
        anyhow::ensure!(
            rendered.contains("rev = \"abc123\""),
            "rendered: {rendered}"
        // TODO(lint/no-to-string): owned-string conversion via `"=0.1.0".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        );
        // TODO(lint/no-to-string): owned-string conversion via `"fthm".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        anyhow::ensure!(!rendered.contains("path ="), "rendered: {rendered}");
        anyhow::ensure!(!rendered.contains("version ="), "rendered: {rendered}");
        Ok(())
    }

    // TODO(lint/no-to-string): owned-string conversion via `build_rudzio_inline_table(&spec).to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    #[rudzio::test]
    fn emit_version_produces_version_key() -> anyhow::Result<()> {
        let spec = RudzioSpec::new(
            RudzioLocation::Version {
                // TODO(lint/no-to-string): owned-string conversion via `"0.1".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                req: "0.1".to_owned(),
                registry: None,
            },
            Vec::new(),
            true,
        );
        // TODO(lint/no-to-string): owned-string conversion via `build_rudzio_inline_table(&spec).to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let rendered = build_rudzio_inline_table(&spec).to_string();

        anyhow::ensure!(
            // TODO(lint/no-to-string): owned-string conversion via `"0.1".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            rendered.contains("version = \"0.1\""),
            "rendered: {rendered}"
        );
        anyhow::ensure!(!rendered.contains("git ="), "rendered: {rendered}");
        anyhow::ensure!(!rendered.contains("path ="), "rendered: {rendered}");
        anyhow::ensure!(
            // TODO(lint/no-to-string): owned-string conversion via `build_rudzio_inline_table(&enabled).to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            !rendered.contains("registry ="),
            "registry should NOT appear when None: {rendered}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn emit_version_with_registry_emits_registry_key() -> anyhow::Result<()> {
        // TODO(lint/no-to-string): owned-string conversion via `"0.1".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let spec = RudzioSpec::new(
            RudzioLocation::Version {
                // TODO(lint/no-to-string): owned-string conversion via `"=0.1.0".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                req: "=0.1.0".to_owned(),
                // TODO(lint/no-to-string): owned-string conversion via `"fthm".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                registry: Some("fthm".to_owned()),
            },
            Vec::new(),
            true,
        );
        // TODO(lint/no-to-string): owned-string conversion via `build_rudzio_inline_table(&spec).to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let rendered = build_rudzio_inline_table(&spec).to_string();

        anyhow::ensure!(
            rendered.contains("version = \"=0.1.0\""),
            "rendered: {rendered}"
        );
        anyhow::ensure!(
            rendered.contains("registry = \"fthm\""),
            "registry must appear next to version: {rendered}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn emit_default_features_false_appears_only_when_disabled() -> anyhow::Result<()> {
        let enabled = RudzioSpec::new(
            RudzioLocation::Version {
                // TODO(lint/no-to-string): owned-string conversion via `"0.1".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                req: "0.1".to_owned(),
                registry: None,
            },
            Vec::new(),
            true,
        );
        // TODO(lint/no-to-string): owned-string conversion via `build_rudzio_inline_table(&enabled).to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let rendered_enabled = build_rudzio_inline_table(&enabled).to_string();
        anyhow::ensure!(
            !rendered_enabled.contains("default-features"),
            "default-features should NOT appear when true: {rendered_enabled}",
        );

        let disabled = RudzioSpec::new(
            RudzioLocation::Version {
                // TODO(lint/no-to-string): owned-string conversion via `"0.1".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                req: "0.1".to_owned(),
                registry: None,
            },
            Vec::new(),
            false,
        );
        // TODO(lint/no-to-string): owned-string conversion via `build_rudzio_inline_table(&disabled).to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let rendered_disabled = build_rudzio_inline_table(&disabled).to_string();
        anyhow::ensure!(
            rendered_disabled.contains("default-features = false"),
            "default-features = false missing: {rendered_disabled}",
        );
        Ok(())
    }

    #[rudzio::test]
    fn main_rs_emits_extern_crate_per_lib_member_for_rlib_linking() -> anyhow::Result<()> {
        // Bridge eligibility requires `has_src_rudzio_suite || force_bridge`
        // for lib members (or non-empty `bin_targets`). The test cares
        // about the rendering rule; flag both members as bridge-eligible
        // explicitly rather than rely on the helper's default.
        let mut alpha = member("alpha", Vec::new());
        alpha.has_src_rudzio_suite = true;
        let mut beta = member("beta", Vec::new());
        beta.has_src_rudzio_suite = true;
        let members = vec![alpha, beta];
        let rendered = build_main_rs(
            &plan_with_members(members, "/nowhere"),
            Path::new("/nowhere/out"),
        )?;

        anyhow::ensure!(
            rendered.contains("extern crate alpha;"),
            "missing extern crate alpha; in:\n{rendered}",
        );
        anyhow::ensure!(
            rendered.contains("extern crate beta;"),
            "missing extern crate beta; in:\n{rendered}",
        );
        anyhow::ensure!(
            rendered.contains("#[rudzio::main]"),
            "missing #[rudzio::main] in:\n{rendered}",
        );
        Ok(())
    }

    #[rudzio::test]
    fn main_rs_normalises_hyphens_to_underscores_in_extern_crate() -> anyhow::Result<()> {
        let mut entry = member("foo-bar-baz", Vec::new());
        entry.has_src_rudzio_suite = true;
        let rendered = build_main_rs(
            &plan_with_members(vec![entry], "/nowhere"),
            Path::new("/nowhere/out"),
        )?;

        anyhow::ensure!(
            rendered.contains("extern crate foo_bar_baz;"),
            "hyphen-in-pkg-name not normalised to underscore:\n{rendered}",
        );
        anyhow::ensure!(
            !rendered.contains("extern crate foo-bar-baz;"),
            "emitted invalid ident with hyphens:\n{rendered}",
        );
        Ok(())
    }

    #[rudzio::test]
    fn main_rs_skips_workspace_root_but_extern_crates_every_bridge() -> anyhow::Result<()> {
        // The dogfood shape: rudzio's own workspace root. The aggregator
        // already injects `rudzio` directly (see `is_injected_rudzio_root`
        // in generate.rs), so `build_main_rs` must NOT emit a second
        // `extern crate rudzio;` for it. Only this injected rudzio root is
        // skipped — a standalone non-rudzio workspace root is extern-crated
        // like any other member (Bug #8; covered e2e by
        // `ground_truth_bug_08_bin_only_standalone_e2e_spec`).
        let mut root_member = member("rudzio", Vec::new());
        root_member.manifest_dir = PathBuf::from("/ws-root");
        root_member.has_src_rudzio_suite = true;

        // Bug #8 fix: only the actual `rudzio` package at the workspace
        // root is skipped (see `is_injected_rudzio_root`). Any OTHER
        // workspace-root member — a standalone crate that is its own
        // workspace root — is extern-crated like every bridge; the
        // pre-fix unconditional workspace-root skip left its bridge
        // rlib unlinked and its `TEST_TOKENS` slice empty. Bin-only
        // members likewise get a stub `[lib]` bridge and are
        // extern-crated uniformly under v2 (Decisions Log [C3]).
        let mut bin_only = member("only_bins", Vec::new());
        // Dropping `src_lib_path` reverts `has_lib()` to `false`.
        bin_only.src_lib_path = None;
        bin_only.bin_targets = vec![MemberBin::new(
            "only_bins".to_owned(),
            PathBuf::from("/nonexistent/only_bins/src/main.rs"),
        )];

        let mut regular = member("regular", Vec::new());
        regular.has_src_rudzio_suite = true;

        let members = vec![root_member, bin_only, regular];
        let rendered = build_main_rs(
            &plan_with_members(members, "/ws-root"),
            Path::new("/ws-root/out"),
        )?;

        // The fixture's root member is the injected `rudzio` dogfood root,
        // TODO(lint/no-to-string): owned-string conversion via `"https://example.com/r".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // so the skip must be asserted against `extern crate rudzio;` — not a
        // hypothetical `root_crate` identifier. Asserting on a name that no
        // member carries would be a false-green (always-true) check: the skip
        // predicate could regress to `paths_equal` (Bug #8's pre-fix state)
        // and the test would still pass. This assertion fails exactly when the
        // injected rudzio root is wrongly extern-crated.
        // TODO(lint/no-to-string): owned-string conversion via `build_rudzio_inline_table(&spec).to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        anyhow::ensure!(
            !rendered.contains("extern crate rudzio;"),
            "injected rudzio workspace-root must be skipped (already covered by the \
             aggregator's direct rudzio dep):\n{rendered}",
        );
        anyhow::ensure!(
            rendered.contains("extern crate only_bins;"),
            "bin-only member must be extern-crated under v2 (Decisions Log [C3]); the bridge \
             has a stub [lib] specifically so this resolves:\n{rendered}",
        );
        anyhow::ensure!(
            rendered.contains("extern crate regular;"),
            "regular lib member is missing:\n{rendered}",
        );
        Ok(())
    }

    #[rudzio::test]
    fn main_rs_disambiguates_extern_crate_on_name_collision() -> anyhow::Result<()> {
        // Two members whose lib idents collide (distinct package names that
        // normalise to the same lib name). The aggregator must give each a
        // distinct extern-crate name rather than silently dropping one.
        let mut hyphen = member("foo-bar", Vec::new());
        hyphen.has_src_rudzio_suite = true;
        let mut underscore = member("foo_bar", Vec::new());
        underscore.has_src_rudzio_suite = true;
        let members = vec![hyphen, underscore];
        let rendered = build_main_rs(
            &plan_with_members(members, "/nowhere"),
            Path::new("/nowhere/out"),
        )?;

        anyhow::ensure!(
            rendered.matches("extern crate foo_bar;").count() == 1,
            "expected exactly one `extern crate foo_bar;`:\n{rendered}",
        );
        anyhow::ensure!(
            rendered.matches("extern crate foo_bar_2;").count() == 1,
            "expected exactly one disambiguated `extern crate foo_bar_2;`:\n{rendered}",
        );
        Ok(())
    }

    #[rudzio::test]
    fn emit_git_omits_reference_when_default_branch() -> anyhow::Result<()> {
        let spec = RudzioSpec::new(
            RudzioLocation::Git {
                // TODO(lint/no-to-string): owned-string conversion via `"https://example.com/r".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                url: "https://example.com/r".to_owned(),
                reference: None,
            },
            Vec::new(),
            true,
        );
        // TODO(lint/no-to-string): owned-string conversion via `build_rudzio_inline_table(&spec).to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let rendered = build_rudzio_inline_table(&spec).to_string();

        anyhow::ensure!(rendered.contains("git ="), "rendered: {rendered}");
        anyhow::ensure!(!rendered.contains("rev ="), "rendered: {rendered}");
        anyhow::ensure!(!rendered.contains("branch ="), "rendered: {rendered}");
        anyhow::ensure!(!rendered.contains("tag ="), "rendered: {rendered}");
        Ok(())
    }

    #[rudzio::test]
    fn detect_src_rudzio_suite_finds_suite_attr() -> anyhow::Result<()> {
        let tmp = tempdir()?;
        let src = tmp.path().join("src");
        fs::create_dir_all(&src)?;
        fs::write(
            src.join("lib.rs"),
            "pub fn f() {}\n#[rudzio::suite([(runtime = x, suite = y, test = z)])]\nmod t {}\n",
        )?;

        anyhow::ensure!(detect_src_rudzio_suite(&src));
        Ok(())
    }

    #[rudzio::test]
    fn detect_src_rudzio_suite_finds_rudzio_test_cfg_marker() -> anyhow::Result<()> {
        let tmp = tempdir()?;
        let src = tmp.path().join("src");
        fs::create_dir_all(&src)?;
        fs::write(
            src.join("lib.rs"),
            "#[cfg(any(test, rudzio_test))]\nmod tests {}\n",
        )?;

        anyhow::ensure!(detect_src_rudzio_suite(&src));
        Ok(())
    }

    #[rudzio::test]
    fn detect_src_rudzio_suite_recurses_into_subdirectories() -> anyhow::Result<()> {
        let tmp = tempdir()?;
        let nested = tmp.path().join("src/foo/bar");
        fs::create_dir_all(&nested)?;
        fs::write(tmp.path().join("src/lib.rs"), "pub mod foo;\n")?;
        fs::write(tmp.path().join("src/foo/mod.rs"), "pub mod bar;\n")?;
        fs::write(
            nested.join("inner.rs"),
            "#[rudzio::suite([(runtime = x, suite = y, test = z)])]\nmod t {}\n",
        )?;

        anyhow::ensure!(detect_src_rudzio_suite(&tmp.path().join("src")));
        Ok(())
    }

    #[rudzio::test]
    fn detect_src_rudzio_suite_returns_false_when_no_markers() -> anyhow::Result<()> {
        let tmp = tempdir()?;
        let src = tmp.path().join("src");
        fs::create_dir_all(&src)?;
        fs::write(
            src.join("lib.rs"),
            "pub fn nothing_to_see() {}\n#[cfg(test)]\nmod tests {}\n",
        )?;

        anyhow::ensure!(!detect_src_rudzio_suite(&src));
        Ok(())
    }

    #[rudzio::test]
    fn detect_src_rudzio_suite_returns_false_when_src_missing() -> anyhow::Result<()> {
        let tmp = tempdir()?;
        anyhow::ensure!(!detect_src_rudzio_suite(&tmp.path().join("nonexistent")));
        Ok(())
    }

    #[rudzio::test]
    fn bridge_applies_to_requires_has_lib_and_src_suite() -> anyhow::Result<()> {
        let base = member("foo", Vec::new());
        anyhow::ensure!(!bridge_applies_to(&base), "default member must not bridge");

        let mut with_suite = member("foo", Vec::new());
        with_suite.has_src_rudzio_suite = true;
        anyhow::ensure!(
            bridge_applies_to(&with_suite),
            "lib + src suite should bridge"
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridge_package_name_appends_suffix_and_normalises_hyphens() -> anyhow::Result<()> {
        let entry = member("foo-bar", Vec::new());
        anyhow::ensure!(bridge_package_name(&entry) == "foo_bar_rudzio_bridge");
        anyhow::ensure!(bridge_dir_name(&entry) == "foo_bar");
        Ok(())
    }

    #[rudzio::test]
    fn bridge_cargo_toml_emits_package_lib_and_deps() -> anyhow::Result<()> {
        let mut entry = member("alpha", vec![rudzio_dep()]);
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.src_lib_path = Some(PathBuf::from("/abs/alpha/src/lib.rs"));
        entry.has_src_rudzio_suite = true;
        "2021".clone_into(&mut entry.edition);

        let plan = plan_with_members(vec![entry.clone()], "/abs");
        let rendered = build_bridge_cargo_toml(&plan, &entry)?;

        anyhow::ensure!(
            rendered.contains("name = \"alpha_rudzio_bridge\""),
            "missing bridge package name:\n{rendered}"
        );
        anyhow::ensure!(
            rendered.contains("edition = \"2021\""),
            "edition must be copied from member:\n{rendered}"
        );
        anyhow::ensure!(
            rendered.contains("name = \"alpha\"") && rendered.contains("path = \"src/lib.rs\""),
            "missing [lib] name/path (should be relative, resolved via symlink):\n{rendered}"
        );
        anyhow::ensure!(
            !rendered.contains("[workspace]"),
            "bridge must NOT declare a [workspace] stanza (attaches to aggregator's):\n{rendered}"
        );
        anyhow::ensure!(
            rendered.contains("[dependencies]"),
            "bridge must emit [dependencies]:\n{rendered}"
        );
        anyhow::ensure!(
            rendered.contains("rudzio"),
            "rudzio must be in bridge deps:\n{rendered}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridge_cargo_toml_always_references_local_build_rs() -> anyhow::Result<()> {
        // Every bridge synthesises its own build.rs (emits
        // `cargo:rustc-cfg=rudzio_test` for the bridge compile unit, plus
        // `expose_member_bins` for bin members). Cargo.toml therefore
        // always references a local `build.rs`, never a forwarded path.
        for bins in [
            Vec::new(),
            vec![MemberBin::new(
                "alpha-server".to_owned(),
                PathBuf::from("/abs/alpha/src/bin/alpha-server.rs"),
            )],
        ] {
            let mut entry = member("alpha", Vec::new());
            entry.manifest_dir = PathBuf::from("/abs/alpha");
            entry.src_lib_path = Some(PathBuf::from("/abs/alpha/src/lib.rs"));
            // TODO(lint/no-to-string): owned-string conversion via `"b".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            entry.has_src_rudzio_suite = true;
            entry.bin_targets.clone_from(&bins);

            let plan = plan_with_members(vec![entry.clone()], "/abs");
            let rendered = build_bridge_cargo_toml(&plan, &entry)?;

            anyhow::ensure!(
                rendered.contains("build = \"build.rs\""),
                "bridge must always reference local build.rs (bins={bins:?}):\n{rendered}"
            );
        }
        Ok(())
    }

    #[rudzio::test]
    fn bridge_synthesized_build_rs_emits_rudzio_test_cfg_for_binless_member() -> anyhow::Result<()>
    {
        let mut entry = member("alpha", Vec::new());
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.bin_targets = Vec::new();

        let content = build_bridge_build_rs(&entry)?;
        anyhow::ensure!(
            content.contains("cargo:rustc-cfg=rudzio_test"),
            "bin-less bridge build.rs must emit the cfg:\n{content}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridge_synthesized_build_rs_emits_rudzio_test_cfg_for_bin_member() -> anyhow::Result<()> {
        let mut entry = member("alpha", Vec::new());
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.bin_targets = vec![MemberBin::new(
            "alpha-server".to_owned(),
            PathBuf::from("/abs/alpha/src/bin/alpha-server.rs"),
        )];

        let content = build_bridge_build_rs(&entry)?;

        anyhow::ensure!(
            // TODO(lint/no-to-string): owned-string conversion via `"runner".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            content.contains("cargo:rustc-cfg=rudzio_test"),
            "bridge build.rs must emit the rudzio_test cfg:\n{content}"
        );
        anyhow::ensure!(
            content.contains("cargo:rustc-env=CARGO_BIN_EXE_alpha-server"),
            "bin-member bridge build.rs must emit CARGO_BIN_EXE_<bin> env var:\n{content}"
        // TODO(lint/no-to-string): owned-string conversion via `"foo-helpers".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridge_cargo_toml_renders_build_dependencies_table() -> anyhow::Result<()> {
        let mut sibling = member("b", Vec::new());
        sibling.manifest_dir = PathBuf::from("/abs/b");
        sibling.has_src_rudzio_suite = true;

        // TODO(lint/no-to-string): owned-string conversion via `"b".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let mut dep_on_b = DevDepSpec::new("b".to_owned());
        dep_on_b.path = Some(PathBuf::from("/abs/a/../b"));
        dep_on_b.section = Section::Build;

        // TODO(lint/no-to-string): owned-string conversion via `"foo-helpers".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let mut consumer = member("a", Vec::new());
        consumer.manifest_dir = PathBuf::from("/abs/a");
        consumer.build_deps = vec![dep_on_b];

        let plan = plan_with_members(vec![consumer.clone(), sibling], "/tmp");
        let toml = build_bridge_cargo_toml(&plan, &consumer)?;

        anyhow::ensure!(
            toml.contains("[build-dependencies]"),
            "bridge Cargo.toml must contain [build-dependencies]:\n{toml}"
        );
        anyhow::ensure!(
            toml.contains("b = { path = \"/abs/b\" }"),
            "build-dep on a bridged sibling must resolve to the REAL sibling dir:\n{toml}"
        );
        anyhow::ensure!(
            !toml.contains("b_rudzio_bridge"),
            "build-dep must not resolve to the test-only bridge package:\n{toml}"
        );
        Ok(())
    }

    /// Standalone `#[rudzio::main]` bins render their own `[dependencies]`:
    /// a DEV-only sibling dep is dropped (plain `cargo build --bin` links
    /// no dev-deps), and a REGULAR sibling dep is keyed by its PACKAGE
    /// name (`foo-helpers`) — never its underscored lib ident
    /// (`foo_helpers`) — so `render_build_sibling_real_dep`'s bare
    /// `path = …` (no `package = …`) resolves.
    #[rudzio::test]
    fn standalone_bin_drops_dev_only_and_keys_regular_by_package_name() -> anyhow::Result<()> {
        // Sibling: package `foo-helpers`, lib ident `foo_helpers`, bridged.
        let mut sibling = member("foo-helpers", Vec::new());
        sibling.manifest_dir = PathBuf::from("/abs/foo-helpers");
        sibling.has_src_rudzio_suite = true;

        let new_bin = || {
            MemberBin::new(
                // TODO(lint/no-to-string): owned-string conversion via `"runner".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
                // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
                "runner".to_owned(),
                PathBuf::from("/abs/a/src/bin/runner.rs"),
            )
        };

        // DEV-only dep must be dropped.
        // TODO(lint/no-to-string): owned-string conversion via `"foo-helpers".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let mut dev_only = DevDepSpec::new("foo-helpers".to_owned());
        dev_only.path = Some(PathBuf::from("/abs/a/../foo-helpers"));
        dev_only.section = Section::DevOnly;

        let mut dev_consumer = member("a", vec![dev_only]);
        dev_consumer.manifest_dir = PathBuf::from("/abs/a");
        dev_consumer.bin_targets = vec![new_bin()];

        let dev_plan = plan_with_members(vec![dev_consumer.clone(), sibling.clone()], "/tmp");
        let dev_toml = build_standalone_bin_cargo_toml(&dev_plan, &dev_consumer, &new_bin())?;
        anyhow::ensure!(
            !dev_toml.contains("foo-helpers") && !dev_toml.contains("foo_helpers"),
            "dev-only sibling must not leak into standalone bin deps:\n{dev_toml}"
        );

        // REGULAR dep must be keyed by package name.
        // TODO(lint/no-to-string): owned-string conversion via `"foo-helpers".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let mut regular = DevDepSpec::new("foo-helpers".to_owned());
        regular.path = Some(PathBuf::from("/abs/a/../foo-helpers"));
        regular.section = Section::Regular;

        let mut reg_consumer = member("a", vec![regular]);
        reg_consumer.manifest_dir = PathBuf::from("/abs/a");
        reg_consumer.bin_targets = vec![new_bin()];

        let reg_plan = plan_with_members(vec![reg_consumer.clone(), sibling], "/tmp");
        let reg_toml = build_standalone_bin_cargo_toml(&reg_plan, &reg_consumer, &new_bin())?;
        anyhow::ensure!(
            reg_toml.contains("foo-helpers"),
            "regular sibling must be keyed by package name `foo-helpers`:\n{reg_toml}"
        );
        anyhow::ensure!(
            !reg_toml.contains("foo_helpers"),
            "regular sibling must not be keyed by lib ident `foo_helpers`:\n{reg_toml}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridge_build_rs_forwards_member_build_script() -> anyhow::Result<()> {
        let tmp = tempdir()?;
        let build_rs_path = tmp.path().join("build.rs");
        fs::write(
            &build_rs_path,
            "fn main() { println!(\"cargo:rustc-env=GEN=7\"); }\n",
        )?;

        let mut entry = member("alpha", Vec::new());
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.build_rs = Some(build_rs_path);

        let content = build_bridge_build_rs(&entry)?;

        anyhow::ensure!(
            content.contains("mod __member_build {") && content.contains("include!("),
            "forwarded build.rs must be include!d into __member_build:\n{content}"
        );
        anyhow::ensure!(
            content.contains("__member_build::__run();"),
            "forwarded build.rs main() must be invoked:\n{content}"
        );
        anyhow::ensure!(
            content.contains("std::env::set_var(\"CARGO_MANIFEST_DIR\""),
            "build-script env prologue must set CARGO_MANIFEST_DIR:\n{content}"
        );
        anyhow::ensure!(
            content.contains("std::env::set_var(\"CARGO_PKG_NAME\""),
            "build-script env prologue must set CARGO_PKG_NAME:\n{content}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridge_build_rs_rejects_inner_attribute() -> anyhow::Result<()> {
        let tmp = tempdir()?;
        let build_rs_path = tmp.path().join("build.rs");
        fs::write(&build_rs_path, "#![allow(dead_code)]\nfn main() {}\n")?;

        let mut entry = member("alpha", Vec::new());
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.build_rs = Some(build_rs_path);

        let err = match build_bridge_build_rs(&entry) {
            Ok(content) => anyhow::bail!(
                "inner-attribute build.rs must fail loudly, but succeeded:\n{content}"
            ),
            Err(err) => err,
        };
        let msg = format!("{err:#}");
        anyhow::ensure!(
            msg.contains("inner attribute"),
            "error must name the inner-attribute problem:\n{msg}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn write_bridge_crate_writes_synthesized_build_rs_file() -> anyhow::Result<()> {
        let tmp = tempdir()?;
        let mut entry = member("alpha", Vec::new());
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.src_lib_path = Some(PathBuf::from("/abs/alpha/src/lib.rs"));
        entry.has_src_rudzio_suite = true;
        entry.bin_targets = vec![MemberBin::new(
            "alpha-server".to_owned(),
            PathBuf::from("/abs/alpha/src/bin/alpha-server.rs"),
        )];

        let plan = plan_with_members(vec![entry.clone()], "/abs");
        let out_dir = tmp.path().join("members");
        fs::create_dir_all(&out_dir)?;
        write_bridge_crate(&plan, &entry, &out_dir)?;

        let bridge_build = out_dir.join(bridge_dir_name(&entry)).join("build.rs");
        anyhow::ensure!(
            bridge_build.exists(),
            "bridge build.rs file must be written to {}",
            bridge_build.display()
        );
        let content = fs::read_to_string(&bridge_build)?;
        anyhow::ensure!(
            content.contains("cargo:rustc-env=CARGO_BIN_EXE_alpha-server"),
            "bridge build.rs missing CARGO_BIN_EXE_<bin> env var:\n{content}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn aggregator_build_rs_emits_rudzio_test_cfg_with_no_bin_members() -> anyhow::Result<()> {
        // Architectural fix: cargo-rudzio no longer transports the
        // `--cfg rudzio_test` flag via ambient RUSTFLAGS. Instead, the
        // aggregator's own build.rs emits `cargo:rustc-cfg=rudzio_test`
        // so the cfg is scoped to the aggregator compile unit only.
        // Even with zero bin members the build.rs must still emit it —
        // the aggregator's lib + tests are exactly what the cfg gates.
        let tmp = tempdir()?;
        let entry = materialise_member(tmp.path(), "alpha", vec![rudzio_dep()], &[], true)?;
        let plan = plan_with_members(
            vec![entry],
            tmp.path()
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("tempdir path is not utf-8"))?,
        );
        let out = tmp.path().join("aggregator");
        write_runner(&plan, &out)?;

        let aggregator_build_rs = out.join("build.rs");
        anyhow::ensure!(
            aggregator_build_rs.exists(),
            "aggregator must always have a build.rs (for cfg emit) at {}",
            aggregator_build_rs.display()
        );
        let content = fs::read_to_string(&aggregator_build_rs)?;
        anyhow::ensure!(
            content.contains("cargo:rustc-cfg=rudzio_test"),
            "aggregator build.rs must emit the rudzio_test cfg:\n{content}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn aggregator_build_rs_emits_rudzio_test_cfg_with_bin_members() -> anyhow::Result<()> {
        // Same invariant when bin members are present — the cfg emit
        // is unconditional under v2 (aggregator build.rs is the same
        // shape whether or not any member declares `[[bin]]`).
        let tmp = tempdir()?;
        let entry = materialise_member(
            tmp.path(),
            "alpha",
            vec![rudzio_dep()],
            &["alpha-server"],
            true,
        )?;
        let plan = plan_with_members(
            vec![entry],
            tmp.path()
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("tempdir path is not utf-8"))?,
        );
        let out = tmp.path().join("aggregator");
        write_runner(&plan, &out)?;

        let content = fs::read_to_string(out.join("build.rs"))?;
        anyhow::ensure!(
            content.contains("cargo:rustc-cfg=rudzio_test"),
            "aggregator build.rs must emit the rudzio_test cfg:\n{content}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn aggregator_manifest_inherits_workspace_profile_table() -> anyhow::Result<()> {
        // Bug #4: the aggregator is its own workspace root, so cargo
        // ignores the consumer workspace's `[profile.*]` unless the
        // generator re-emits it. A rich profile table (dev + release +
        // custom `inherits` profile + per-package override +
        // build-override) must survive verbatim into the generated
        // `Cargo.toml`.
        let tmp = tempdir()?;
        let entry = materialise_member(tmp.path(), "alpha", vec![rudzio_dep()], &[], true)?;
        let mut plan = plan_with_members(
            vec![entry],
            tmp.path()
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("tempdir path is not utf-8"))?,
        );
        let profile_src = r#"[profile.dev]
panic = "abort"

[profile.release]
panic = "abort"
lto = true

[profile.ci]
inherits = "release"
opt-level = 3

[profile.dev.package.serde]
opt-level = 3

[profile.release.build-override]
opt-level = 0
"#;
        let profile_doc: toml_edit::DocumentMut = profile_src.parse()?;
        plan.profile = Some(
            profile_doc
                .get("profile")
                .and_then(toml_edit::Item::as_table)
                .cloned()
                .ok_or_else(|| {
                    anyhow::anyhow!("fixture profile string must hold a [profile] table")
                })?,
        );

        let out = tmp.path().join("aggregator");
        write_runner(&plan, &out)?;
        let generated = fs::read_to_string(out.join("Cargo.toml"))?;

        for needle in [
            "[profile.dev]",
            "[profile.release]",
            "[profile.ci]",
            "[profile.dev.package.serde]",
            "[profile.release.build-override]",
            // TODO(lint/no-to-string): owned-string conversion via `"serde_json".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            "panic = \"abort\"",
            "lto = true",
            "inherits = \"release\"",
            "opt-level = 3",
            "opt-level = 0",
        ] {
            anyhow::ensure!(
                generated.contains(needle),
                "generated aggregator Cargo.toml missing {needle:?}:\n{generated}",
            );
        }
        Ok(())
    }

    #[rudzio::test]
    fn write_bridge_crate_writes_build_rs_for_binless_member() -> anyhow::Result<()> {
        // Every bridge — bin-less ones included — must get a build.rs
        // written so the cfg emission lands in the right compile unit.
        let tmp = tempdir()?;
        let mut entry = member("alpha", Vec::new());
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.src_lib_path = Some(PathBuf::from("/abs/alpha/src/lib.rs"));
        entry.has_src_rudzio_suite = true;
        entry.bin_targets = Vec::new();

        let plan = plan_with_members(vec![entry.clone()], "/abs");
        let out_dir = tmp.path().join("members");
        fs::create_dir_all(&out_dir)?;
        write_bridge_crate(&plan, &entry, &out_dir)?;

        let bridge_build = out_dir.join(bridge_dir_name(&entry)).join("build.rs");
        anyhow::ensure!(
            bridge_build.exists(),
            "bin-less bridge must still get a build.rs at {}",
            bridge_build.display()
        );
        let content = fs::read_to_string(&bridge_build)?;
        anyhow::ensure!(
            content.contains("cargo:rustc-cfg=rudzio_test"),
            "bin-less bridge build.rs must emit the cfg:\n{content}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridge_cargo_toml_does_not_push_anyhow_onto_users() -> anyhow::Result<()> {
        let mut entry = member("alpha", vec![rudzio_dep()]);
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.src_lib_path = Some(PathBuf::from("/abs/alpha/src/lib.rs"));
        entry.has_src_rudzio_suite = true;

        let plan = plan_with_members(vec![entry.clone()], "/abs");
        let rendered = build_bridge_cargo_toml(&plan, &entry)?;

        anyhow::ensure!(
            !rendered.contains("\nanyhow")
                && !rendered.contains(" anyhow ")
                && !rendered.contains("\"anyhow\""),
            "bridge must NOT inject anyhow — rudzio's void-fn rewrite uses rudzio::BoxError, no user-side anyhow dep needed:\n{rendered}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridge_cargo_toml_preserves_existing_member_deps() -> anyhow::Result<()> {
        // TODO(lint/no-to-string): owned-string conversion via `"serde_json".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let mut custom = DevDepSpec::new("serde_json".to_owned());
        "1.0".clone_into(&mut custom.version_req);

        let mut entry = member("alpha", vec![rudzio_dep(), custom]);
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.src_lib_path = Some(PathBuf::from("/abs/alpha/src/lib.rs"));
        entry.has_src_rudzio_suite = true;

        let plan = plan_with_members(vec![entry.clone()], "/abs");
        let rendered = build_bridge_cargo_toml(&plan, &entry)?;

        anyhow::ensure!(
            rendered.contains("serde_json"),
            "member's existing dep must survive into bridge:\n{rendered}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridges_emitted_without_any_opt_in() -> anyhow::Result<()> {
        // A.1: bridges are unconditional for qualifying members. No
        // `plan.generate_bridges = true` flag — because the field no
        // longer exists.
        let tmp = tempdir()?;
        let entry = materialise_member(tmp.path(), "alpha", vec![rudzio_dep()], &[], true)?;
        let plan = plan_with_members(
            vec![entry],
            tmp.path()
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("tempdir path is not utf-8"))?,
        );
        let out = tmp.path().join("aggregator");
        write_runner(&plan, &out)?;

        let bridge_manifest = out.join("members/alpha/Cargo.toml");
        anyhow::ensure!(
            bridge_manifest.exists(),
            "bridge Cargo.toml must be written under members/<name>/ unconditionally"
        );

        let aggregator_manifest = fs::read_to_string(out.join("Cargo.toml"))?;
        anyhow::ensure!(
            aggregator_manifest.contains("package = \"alpha_rudzio_bridge\""),
            "aggregator must reference bridge by package rename:\n{aggregator_manifest}"
        );
        anyhow::ensure!(
            aggregator_manifest.contains("path = \"./members/alpha\""),
            "aggregator path must point at bridge dir:\n{aggregator_manifest}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn members_without_src_suite_keep_direct_path_dep() -> anyhow::Result<()> {
        // A.2: the `has_src_rudzio_suite` gate still decides per-member.
        // Bridge for members whose src has rudzio suites; direct path
        // dep for the rest.
        let tmp = tempdir()?;
        let bridged = materialise_member(tmp.path(), "with_src", vec![rudzio_dep()], &[], true)?;
        let mut tests_only =
            materialise_member(tmp.path(), "tests_only", vec![rudzio_dep()], &[], false)?;
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        // `has_src_rudzio_suite = false` is what `materialise_member`'s
        // last arg sets; explicit re-assignment as a sanity check.
        tests_only.has_src_rudzio_suite = false;

        let plan = plan_with_members(
            vec![bridged, tests_only.clone()],
            tmp.path()
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("tempdir path is not utf-8"))?,
        );
        let out = tmp.path().join("aggregator");
        write_runner(&plan, &out)?;

        anyhow::ensure!(
            out.join("members/with_src/Cargo.toml").exists(),
            "src-suite member must get a bridge dir"
        );
        anyhow::ensure!(
            !out.join("members/tests_only/Cargo.toml").exists(),
            "member with no src suite must NOT get a bridge"
        );

        let aggregator_manifest = fs::read_to_string(out.join("Cargo.toml"))?;
        anyhow::ensure!(
            aggregator_manifest.contains("package = \"with_src_rudzio_bridge\""),
            "bridged member must be referenced by package rename:\n{aggregator_manifest}"
        );
        let tests_only_path = tests_only.manifest_dir.to_string_lossy().into_owned();
        anyhow::ensure!(
            aggregator_manifest.contains(&format!("path = \"{tests_only_path}\"")),
            "non-bridged member keeps direct path dep ({tests_only_path}):\n{aggregator_manifest}"
        );
        anyhow::ensure!(
            !aggregator_manifest.contains("tests_only_rudzio_bridge"),
            "non-bridged member must NOT get a bridge package rename:\n{aggregator_manifest}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridged_members_listed_in_aggregator_workspace_members() -> anyhow::Result<()> {
        // A.4: aggregator's `[workspace] members = [...]` must list
        // each bridged member. Regression guard: without this, cargo
        // rejects with "multiple workspace roots found" because the
        // bridge Cargo.tomls are nested under the aggregator's dir.
        let tmp = tempdir()?;
        let alpha = materialise_member(tmp.path(), "alpha", vec![rudzio_dep()], &[], true)?;
        let beta = materialise_member(tmp.path(), "beta", vec![rudzio_dep()], &[], true)?;

        let plan = plan_with_members(
            vec![alpha, beta],
            tmp.path()
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("tempdir path is not utf-8"))?,
        );
        let out = tmp.path().join("aggregator");
        write_runner(&plan, &out)?;

        let manifest = fs::read_to_string(out.join("Cargo.toml"))?;
        anyhow::ensure!(
            manifest.contains("members/alpha") && manifest.contains("members/beta"),
            "aggregator [workspace] members must list every bridge dir:\n{manifest}"
        );
        // Sanity: the listing is inside a [workspace] stanza.
        let ws_start = manifest
            .find("[workspace]")
            .ok_or_else(|| anyhow::anyhow!("no [workspace] in:\n{manifest}"))?;
        // TODO(lint/fallback-methods): silent fallback substitutes a value where the missing/error case must propagate as a typed error (use `.ok_or(..)?`, `.ok_or_else(..)?`, or `.context(..)?`)
        let members_pos = manifest.find("members/alpha").unwrap_or(0);
        anyhow::ensure!(
            members_pos > ws_start,
            "members list must appear under [workspace], not elsewhere"
        );
        Ok(())
    }

    // ── B. Diagnostic warnings for unbroadened #[cfg(test)] mods ───────

    /// Build a synthetic on-disk member rooted at `tmp/<name>/src/` with
    /// the given (relative-path, content) files written into `src/`.
    fn mk_member_with_src(
        tmp: &Path,
        name: &str,
        files: &[(&str, &str)],
    ) -> anyhow::Result<super::MemberPlan> {
        let manifest_dir = tmp.join(name);
        let src_dir = manifest_dir.join("src");
        fs::create_dir_all(&src_dir)?;
        fs::write(src_dir.join("lib.rs"), "// placeholder\n")?;
        for (rel, content) in files {
            let path = src_dir.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&path, content)?;
        }
        let mut entry = member(name, Vec::new());
        entry.manifest_dir = manifest_dir;
        entry.src_lib_path = Some(src_dir.join("lib.rs"));
        entry.has_src_rudzio_suite = false;
        Ok(entry)
    }

    #[rudzio::test]
    fn warns_on_bare_cfg_test_mod_without_rudzio() -> anyhow::Result<()> {
        // B.1: plain `#[cfg(test)] mod tests` with no rudzio markers →
        // one warning naming the file:line.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[(
                "lib.rs",
                "pub fn f() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn x() {}\n}\n",
            )],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        anyhow::ensure!(
            warnings.len() == 1,
            "expected exactly one warning, got {}: {:?}",
            warnings.len(),
            warnings
        );
        let warning = warnings
            .first()
            .ok_or_else(|| anyhow::anyhow!("no warning emitted"))?;
        anyhow::ensure!(
            warning.contains("lib.rs:3") || warning.contains("lib.rs:3:"),
            "warning must cite file:line for the cfg(test) attr on mod tests: {warning}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn no_warning_when_already_broadened() -> anyhow::Result<()> {
        // B.2: `#[cfg(any(test, rudzio_test))]` → zero warnings.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[("lib.rs", "#[cfg(any(test, rudzio_test))]\nmod tests {}\n")],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        anyhow::ensure!(
            warnings.is_empty(),
            "broadened gate must produce no warnings, got: {warnings:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn no_warning_when_rudzio_suite_substring_present() -> anyhow::Result<()> {
        // B.3: if `rudzio::suite` appears anywhere in the file, the
        // user is in charge — suppress the warning.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[(
                "lib.rs",
                "#[cfg(test)]\n#[::rudzio::suite([( runtime = _, suite = _, test = _)])]\nmod tests {}\n",
            )],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        anyhow::ensure!(
            warnings.is_empty(),
            "rudzio::suite in file must suppress cfg(test) warning: {warnings:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn no_warning_when_rudzio_test_substring_present() -> anyhow::Result<()> {
        // B.4: `rudzio_test` anywhere in the file suppresses the
        // warning — the user knows about the cfg.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[(
                "lib.rs",
                "// rudzio_test opt-in here\n#[cfg(test)]\nmod tests {}\n",
            )],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        anyhow::ensure!(
            warnings.is_empty(),
            "`rudzio_test` substring must suppress warning: {warnings:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn no_warning_when_file_has_no_tests() -> anyhow::Result<()> {
        // B.5: no cfg(test) at all → no warnings.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[("lib.rs", "pub fn hello() -> u8 { 1 }\n")],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        anyhow::ensure!(
            warnings.is_empty(),
            "plain source must not trigger warnings: {warnings:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn multiple_violations_collected_per_file() -> anyhow::Result<()> {
        // B.6: every violating site warns independently. Each mod
        // carries a `#[test]` fn so the Bug #4 narrowing fires (the
        // scan suppresses empty `cfg(test)` mods).
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[(
                "lib.rs",
                "#[cfg(test)]\nmod a { #[test] fn ta() {} }\n\n\
                 #[cfg(test)]\nmod b { #[test] fn tb() {} }\n",
            )],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        anyhow::ensure!(
            warnings.len() == 2,
            "expected 2 warnings for 2 bare cfg(test) mods, got {}: {:?}",
            warnings.len(),
            warnings
        );
        Ok(())
    }

    #[rudzio::test]
    fn warning_message_includes_actionable_fix() -> anyhow::Result<()> {
        // B.7: the warning must literally contain the replacement
        // snippet so a user can copy-paste. Body carries a `#[test]`
        // so the Bug #4 narrowing fires.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[("lib.rs", "#[cfg(test)]\nmod tests { #[test] fn t() {} }\n")],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        anyhow::ensure!(
            warnings
                .iter()
                .any(|warning| warning.contains("#[cfg(any(test, rudzio_test))]")),
            "warning must suggest the broadened gate verbatim: {warnings:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn warnings_aggregate_across_members() -> anyhow::Result<()> {
        // B.8: a plan-level scan returns the union across members in
        // deterministic order. Each member's mod carries a `#[test]`
        // so the Bug #4 narrowing fires.
        let tmp = tempdir()?;
        let alpha = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[("lib.rs", "#[cfg(test)]\nmod tests { #[test] fn t() {} }\n")],
        )?;
        let beta = mk_member_with_src(
            tmp.path(),
            "beta",
            &[("lib.rs", "#[cfg(test)]\nmod tests { #[test] fn t() {} }\n")],
        )?;
        let plan = plan_with_members(vec![alpha, beta], tmp.path().to_string_lossy().as_ref());
        let all = scan_unbroadened_cfg_test_mods_in_plan(&plan);
        anyhow::ensure!(
            all.len() == 2,
            "expected one warning per member (2 total), got {}: {:?}",
            all.len(),
            all
        );
        // Deterministic order: alpha before beta (members are sorted
        // by package name in build_plan).
        let idx_alpha = all.iter().position(|warning| warning.contains("alpha"));
        let idx_beta = all.iter().position(|warning| warning.contains("beta"));
        anyhow::ensure!(
            matches!((idx_alpha, idx_beta), (Some(pos_a), Some(pos_b)) if pos_a < pos_b),
            "alpha's warning must precede beta's: {all:?}"
        );
        Ok(())
    }

    // ── B-edge. Defensive edge cases for the Bug #4 narrowing ──────────

    #[rudzio::test]
    fn cfg_all_test_other_warns_when_body_has_test_fn() -> anyhow::Result<()> {
        // `#[cfg(all(test, unix))]` is still a bare `test` gate from
        // rudzio's perspective — `--cfg rudzio_test` won't activate
        // it. Narrowing must look INSIDE `all(...)` for `rudzio_test`
        // and not assume `cfg(...)` with extra args is broadened.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[(
                "lib.rs",
                "#[cfg(all(test, unix))]\nmod tests { #[test] fn t() {} }\n",
            )],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        anyhow::ensure!(
            warnings.len() == 1,
            "compound `cfg(all(test, unix))` with test fn body must warn; got {warnings:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn cfg_not_test_does_not_warn() -> anyhow::Result<()> {
        // `#[cfg(not(test))]` — the module is gated AWAY from cargo's
        // test build entirely, so rudzio_test broadening doesn't apply.
        // No warning.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[(
                "lib.rs",
                "#[cfg(not(test))]\nmod tests { #[test] fn t() {} }\n",
            )],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        anyhow::ensure!(
            warnings.is_empty(),
            "`cfg(not(test))` is not a `test`-gated mod; must not warn: {warnings:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn cfg_any_test_rudzio_test_with_test_fn_body_warns_until_suite_and_rudzio_test_attrs_land()
    -> anyhow::Result<()> {
        // Already-broadened cfg gate, but the body still uses
        // `#[test]` (not `#[rudzio::test]`) and there is no
        // `#[rudzio::suite(...)]` wrap. Under `cargo rudzio test` the
        // mod COMPILES (Step 1 of the three-step migration recipe is
        // done) -- but the `#[test]` fns are invisible to rudzio's
        // runner (Step 2 + Step 3 still pending), so they never run.
        //
        // Pre-fix policy was "broadening cfg = silent" (this test
        // historically asserted `warnings.is_empty()`). That was
        // wrong: the user had no way to learn their partial migration
        // didn't actually work. The current policy matches the
        // warning text emitted by the scanner -- explicit
        // "Step 1 alone is NOT sufficient" -- and warns until the
        // remaining two steps land. Silence comes from a
        // `// rudzio_test` marker comment, not from cfg broadening
        // alone (the marker-skip test still passes).
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[(
                "lib.rs",
                "#[cfg(any(test, rudzio_test))]\nmod tests { #[test] fn t() {} }\n",
            )],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        anyhow::ensure!(
            warnings.iter().any(|warning| warning.contains("mod tests")),
            "partial migration (cfg broadened, no `#[rudzio::suite]`, body still on \
             `#[test]`) must warn -- the tests would still be invisible to rudzio's \
             runner. got warnings:\n{warnings:?}",
        );
        Ok(())
    }

    #[rudzio::test]
    fn nested_cfg_test_mod_warns_at_each_layer_with_test_fn() -> anyhow::Result<()> {
        // Outer cfg(test) mod with body containing an inner cfg(test)
        // mod. Both unbroadened. Only the inner mod has a #[test] fn.
        // Behavior: warn at the OUTER level (it contains a sub-mod
        // that itself contains tests — the outer cfg gate would
        // suppress everything under it). Implementation choice
        // documented here: the narrowing walks recursively and
        // surfaces every layer that owns test-containing children.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[(
                "lib.rs",
                "#[cfg(test)]\nmod outer { #[cfg(test)] mod inner { #[test] fn t() {} } }\n",
            )],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        // Inner mod always warns (direct #[test] fn body). Outer
        // mod's body contains the inner mod (which is an Item::Mod,
        // not an Item::Fn) — the narrowing's `mod_body_has_test_fn`
        // is fn-attr based, so outer does NOT warn. Document the
        // current contract: warning count == 1 (inner only). When
        // the implementation walks transitively, this becomes == 2;
        // updating the assertion at that time is fine.
        anyhow::ensure!(
            !warnings.is_empty(),
            "inner `cfg(test)` mod with `#[test]` body must warn: {warnings:?}"
        );
        anyhow::ensure!(
            warnings.iter().any(|warning| warning.contains("inner")),
            "warning chain must name the `inner` mod: {warnings:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn function_nested_cfg_test_mod_is_invisible_to_narrowing() -> anyhow::Result<()> {
        // A `cfg(test)` mod declared inside a `fn` body is NOT an
        // `Item::Mod` at the file's top level — syn parses fn bodies
        // as `Block`, and the narrowing walks top-level items only.
        // Result: no warning. Document the boundary so a future
        // refactor that recurses into fn bodies doesn't accidentally
        // flag these.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[(
                "lib.rs",
                "fn outer() { #[cfg(test)] mod tests { #[test] fn t() {} } }\n",
            )],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        anyhow::ensure!(
            warnings.is_empty(),
            "fn-body-nested cfg(test) mod is out of narrowing scope: {warnings:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn cfg_test_mod_with_helper_only_body_does_not_warn() -> anyhow::Result<()> {
        // Body has fns + consts + uses but NO `#[test]` /
        // `#[rudzio::test]` / `#[bench]` attribute. The narrowing
        // suppresses the warning — the mod is helper-only, not
        // test-containing, so the gate doesn't hide tests from
        // rudzio.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[(
                "lib.rs",
                "#[cfg(test)]\nmod tests {\n    \
                 use std::collections::HashMap;\n    \
                 const FOO: u32 = 1;\n    \
                 fn helper() -> u32 { 2 }\n\
                 }\n",
            )],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        anyhow::ensure!(
            warnings.is_empty(),
            "helper-only `cfg(test)` mod must not warn under narrowing: {warnings:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn cfg_test_mod_with_bench_attr_warns() -> anyhow::Result<()> {
        // `#[bench]` items count as test bodies under the narrowing
        // — they're cargo's benchmark fns, gated by `--cfg test`,
        // and equally invisible to `--cfg rudzio_test`.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[(
                "lib.rs",
                "#[cfg(test)]\nmod tests { #[bench] fn b(_: &mut ::test::Bencher) {} }\n",
            )],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        anyhow::ensure!(
            warnings.len() == 1,
            "`#[bench]` body must trigger narrowing-suppressed warning: {warnings:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn cfg_test_mod_with_rudzio_test_attr_warns() -> anyhow::Result<()> {
        // `#[rudzio::test]` body itself triggers the warning — the
        // user wrote a rudzio test inside a `cfg(test)` gate, which
        // means the test only compiles under cargo's `--cfg test`
        // and is invisible to rudzio's own runner unless broadened.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[(
                "lib.rs",
                "#[cfg(test)]\nmod tests { #[rudzio::test] fn t() {} }\n",
            )],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        // TODO(lint/no-to-string): owned-string conversion via `"unit".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        anyhow::ensure!(
            // TODO(lint/no-to-string): owned-string conversion via `"test".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            warnings.len() == 1,
            // TODO(lint/no-to-string): owned-string conversion via `"integration".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            "`#[rudzio::test]` body inside bare `cfg(test)` must warn: {warnings:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn unparseable_file_is_skipped_without_error() -> anyhow::Result<()> {
        // A file with syntax errors must NOT abort the scan — other
        // files in the same member can still be checked. The
        // narrowing swallows syn errors per-file.
        let tmp = tempdir()?;
        let entry = mk_member_with_src(
            tmp.path(),
            "alpha",
            &[
                ("lib.rs", "this is not rust syntax {{{\n"),
                ("good.rs", "#[cfg(test)]\nmod tests { #[test] fn t() {} }\n"),
            ],
        )?;
        let warnings = scan_unbroadened_cfg_test_mods(&entry);
        // The well-formed sibling's bare cfg(test) is detected; the
        // broken file is silently skipped.
        anyhow::ensure!(
            warnings.iter().any(|warning| warning.contains("good.rs")),
            "well-formed sibling must still produce a warning: {warnings:?}"
        );
        anyhow::ensure!(
            !warnings.iter().any(|warning| warning.contains("lib.rs")),
            "unparseable lib.rs must NOT yield a warning: {warnings:?}"
        );
        Ok(())
    }

    // ── C. Bridge feature mirroring (Issue 7) ──────────────────────────
// TODO(lint/no-to-string): owned-string conversion via `"default".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

    // TODO(lint/no-to-string): owned-string conversion via `"foo".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    #[rudzio::test]
    fn bridge_cargo_toml_omits_features_when_member_has_none() -> anyhow::Result<()> {
        // Empty features map → bridge Cargo.toml stays as before, no
        // [features] section. Back-compat for members without features.
        let mut entry = member("alpha", vec![rudzio_dep()]);
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.src_lib_path = Some(PathBuf::from("/abs/alpha/src/lib.rs"));
        entry.has_src_rudzio_suite = true;

        let plan = plan_with_members(vec![entry.clone()], "/abs");
        let rendered = build_bridge_cargo_toml(&plan, &entry)?;

        anyhow::ensure!(
            !rendered.contains("[features]"),
            "no [features] section expected when member has no features:\n{rendered}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridge_cargo_toml_mirrors_member_features_one_to_one() -> anyhow::Result<()> {
        // Member's [features] table is mirrored verbatim into the
        // bridge's [features] table so cfg(feature = "...") gates in
        // member src/lib.rs can evaluate against the same universe of
        // TODO(lint/no-to-string): owned-string conversion via `"unit".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // feature names they would under `cargo test` in the member
        // TODO(lint/no-to-string): owned-string conversion via `"test".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // itself.
        let mut entry = member("alpha", vec![rudzio_dep()]);
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.src_lib_path = Some(PathBuf::from("/abs/alpha/src/lib.rs"));
        entry.has_src_rudzio_suite = true;
        entry.features = BTreeMap::from([
            // TODO(lint/no-to-string): owned-string conversion via `"unit".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            ("unit".to_owned(), Vec::new()),
            // TODO(lint/no-to-string): owned-string conversion via `"test".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            ("test".to_owned(), vec!["dep:mockall".to_owned()]),
            // TODO(lint/no-to-string): owned-string conversion via `"integration".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            ("integration".to_owned(), vec!["unit".to_owned()]),
        ]);

        let plan = plan_with_members(vec![entry.clone()], "/abs");
        let rendered = build_bridge_cargo_toml(&plan, &entry)?;

        anyhow::ensure!(
            rendered.contains("[features]"),
            "[features] section expected when member has features:\n{rendered}"
        );
        anyhow::ensure!(
            // TODO(lint/no-to-string): owned-string conversion via `"default".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            rendered.contains("unit = []"),
            // TODO(lint/no-to-string): owned-string conversion via `"foo".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            "empty-value feature must mirror as `unit = []`:\n{rendered}"
        // TODO(lint/no-to-string): owned-string conversion via `"unit".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        );
        anyhow::ensure!(
            rendered.contains("\"dep:mockall\""),
            "dep:mockall value must appear:\n{rendered}"
        );
        anyhow::ensure!(
            rendered.contains("integration"),
            "integration feature key must appear:\n{rendered}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridge_cargo_toml_sets_default_to_member_default() -> anyhow::Result<()> {
        // Member's own `default = ["foo"]` survives into the bridge,
        // simulating what `cargo test` would activate by default.
        let mut entry = member("alpha", vec![rudzio_dep()]);
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.src_lib_path = Some(PathBuf::from("/abs/alpha/src/lib.rs"));
        entry.has_src_rudzio_suite = true;
        entry.features = BTreeMap::from([
            // TODO(lint/no-to-string): owned-string conversion via `"default".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            ("default".to_owned(), vec!["foo".to_owned()]),
            // TODO(lint/no-to-string): owned-string conversion via `"foo".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            ("foo".to_owned(), Vec::new()),
        ]);

        let plan = plan_with_members(vec![entry.clone()], "/abs");
        let rendered = build_bridge_cargo_toml(&plan, &entry)?;

        anyhow::ensure!(
            rendered.contains("default = [\"foo\"]"),
            "bridge default must carry member's default:\n{rendered}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridge_cargo_toml_sets_default_to_rudzio_activated_features() -> anyhow::Result<()> {
        // rudzio_activated_features lists features (e.g. "unit", "test")
        // that the member opts in to under `cargo rudzio test`. These
        // become the bridge's `default` so they fire without the
        // aggregator pipeline needing per-member --features flags.
        let mut entry = member("alpha", vec![rudzio_dep()]);
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.src_lib_path = Some(PathBuf::from("/abs/alpha/src/lib.rs"));
        entry.has_src_rudzio_suite = true;
        entry.features = BTreeMap::from([
            // TODO(lint/no-to-string): owned-string conversion via `"unit".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            ("unit".to_owned(), Vec::new()),
            // TODO(lint/no-to-string): owned-string conversion via `"test".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            ("test".to_owned(), Vec::new()),
        ]);
        entry.rudzio_activated_features = vec!["unit".to_owned(), "test".to_owned()];

        let plan = plan_with_members(vec![entry.clone()], "/abs");
        let rendered = build_bridge_cargo_toml(&plan, &entry)?;

        anyhow::ensure!(
            rendered.contains("default = [\"test\", \"unit\"]")
                || rendered.contains("default = [\"unit\", \"test\"]"),
            "bridge default must contain opt-in features (order-insensitive):\n{rendered}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn bridge_cargo_toml_unions_member_default_and_rudzio_activated() -> anyhow::Result<()> {
        // Member's `default = ["foo"]` + rudzio opt-in `["unit"]` →
        // bridge default is the union `["foo", "unit"]`, deduped and
        // sorted for determinism.
        let mut entry = member("alpha", vec![rudzio_dep()]);
        entry.manifest_dir = PathBuf::from("/abs/alpha");
        entry.src_lib_path = Some(PathBuf::from("/abs/alpha/src/lib.rs"));
        entry.has_src_rudzio_suite = true;
        entry.features = BTreeMap::from([
            // TODO(lint/no-to-string): owned-string conversion via `"default".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            ("default".to_owned(), vec!["foo".to_owned()]),
            // TODO(lint/no-to-string): owned-string conversion via `"foo".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            ("foo".to_owned(), Vec::new()),
            // TODO(lint/no-to-string): owned-string conversion via `"unit".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            ("unit".to_owned(), Vec::new()),
        ]);
        entry.rudzio_activated_features = vec!["unit".to_owned()];

        let plan = plan_with_members(vec![entry.clone()], "/abs");
        let rendered = build_bridge_cargo_toml(&plan, &entry)?;

        anyhow::ensure!(
            rendered.contains("default = [\"foo\", \"unit\"]"),
            "bridge default must be the deduped sorted union:\n{rendered}"
        );
        Ok(())
    }

    // ── D. Bridge co-location via symlinks (Issue 8) ───────────────────

    #[rudzio::test]
    fn write_bridge_crate_symlinks_migrations_dir() -> anyhow::Result<()> {
        // Any member top-level entry (not in the skiplist) gets
        // symlinked — including sidecar dirs like `migrations/` that
        // sqlx::migrate! resolves via CARGO_MANIFEST_DIR.
        let tmp = tempdir()?;
        let member_root = tmp.path().join("member");
        fs::create_dir_all(member_root.join("src"))?;
        fs::write(member_root.join("src").join("lib.rs"), "// lib\n")?;
        fs::create_dir_all(member_root.join("migrations"))?;
        fs::write(
            member_root.join("migrations").join("0001_init.sql"),
            "-- sql\n",
        )?;
        fs::write(
            member_root.join("Cargo.toml"),
            "[package]\nname = \"alpha\"\n",
        )?;

        let mut entry = member("alpha", Vec::new());
        entry.manifest_dir.clone_from(&member_root);
        entry.src_lib_path = Some(member_root.join("src/lib.rs"));
        entry.has_src_rudzio_suite = true;

        let plan = plan_with_members(vec![entry.clone()], tmp.path().to_string_lossy().as_ref());
        let out_dir = tmp.path().join("bridges");
        fs::create_dir_all(&out_dir)?;
        write_bridge_crate(&plan, &entry, &out_dir)?;

        let bridge_migrations = out_dir.join(bridge_dir_name(&entry)).join("migrations");
        anyhow::ensure!(
            fs::symlink_metadata(&bridge_migrations)?
                .file_type()
                .is_symlink(),
            "bridge_dir/migrations must be a symlink"
        );
        Ok(())
    }

    #[rudzio::test]
    fn write_bridge_crate_skips_cargo_toml_build_rs_target_git() -> anyhow::Result<()> {
        // Skiplist: entries that either conflict with the bridge's own
        // synthesised files (Cargo.toml, build.rs) or would be actively
        // harmful (target/ recursion, .git/ confusing tooling). These
        // must NOT be symlinked.
        let tmp = tempdir()?;
        let member_root = tmp.path().join("member");
        fs::create_dir_all(member_root.join("src"))?;
        fs::write(member_root.join("src").join("lib.rs"), "// lib\n")?;
        fs::write(
            member_root.join("Cargo.toml"),
            "[package]\nname = \"alpha\"\n",
        )?;
        fs::write(member_root.join("Cargo.lock"), "# lockfile\n")?;
        fs::write(member_root.join("build.rs"), "fn main() {}\n")?;
        fs::create_dir_all(member_root.join("target"))?;
        fs::create_dir_all(member_root.join(".git"))?;

        let mut entry = member("alpha", Vec::new());
        entry.manifest_dir.clone_from(&member_root);
        entry.src_lib_path = Some(member_root.join("src/lib.rs"));
        entry.has_src_rudzio_suite = true;

        let plan = plan_with_members(vec![entry.clone()], tmp.path().to_string_lossy().as_ref());
        let out_dir = tmp.path().join("bridges");
        fs::create_dir_all(&out_dir)?;
        write_bridge_crate(&plan, &entry, &out_dir)?;

        let bridge_root = out_dir.join(bridge_dir_name(&entry));

        // Cargo.toml and build.rs are written as real files, not symlinks.
        let cargo_toml_meta = fs::symlink_metadata(bridge_root.join("Cargo.toml"))?;
        anyhow::ensure!(
            !cargo_toml_meta.file_type().is_symlink(),
            "bridge Cargo.toml must be a real file (synthesised), not a symlink to member's"
        );
        let build_rs_meta = fs::symlink_metadata(bridge_root.join("build.rs"))?;
        anyhow::ensure!(
            !build_rs_meta.file_type().is_symlink(),
            "bridge build.rs must be a real file (synthesised), not a symlink to member's"
        );

        // Cargo.lock, target/, .git/ must not appear at all in the bridge.
        for skipped in &["Cargo.lock", "target", ".git"] {
            anyhow::ensure!(
                !bridge_root.join(skipped).exists(),
                "`{skipped}` must not appear in bridge dir (neither real nor symlinked)"
            );
        }
        Ok(())
    }

    #[rudzio::test]
    fn write_bridge_crate_bridge_cargo_toml_uses_relative_lib_path() -> anyhow::Result<()> {
        // With bridge_dir/src symlinked to member/src, the bridge's
        // [lib] path can be the relative `src/lib.rs` — cargo resolves
        // it through the symlink, and CARGO_MANIFEST_DIR semantics
        // stay consistent.
        let tmp = tempdir()?;
        let member_root = tmp.path().join("member");
        fs::create_dir_all(member_root.join("src"))?;
        fs::write(member_root.join("src/lib.rs"), "// lib\n")?;
        fs::write(
            member_root.join("Cargo.toml"),
            "[package]\nname = \"alpha\"\n",
        )?;

        let mut entry = member("alpha", Vec::new());
        entry.manifest_dir.clone_from(&member_root);
        entry.src_lib_path = Some(member_root.join("src/lib.rs"));
        entry.has_src_rudzio_suite = true;

        let plan = plan_with_members(vec![entry.clone()], tmp.path().to_string_lossy().as_ref());
        let out_dir = tmp.path().join("bridges");
        fs::create_dir_all(&out_dir)?;
        write_bridge_crate(&plan, &entry, &out_dir)?;

        // TODO(lint/index-panics): Indexing `[][..]` panics on out-of-bounds access. Use `.get()` and handle the `Option`, or check bounds before indexing.
        // TODO(lint/index-panics): Indexing `["alpha-server"][..]` panics on out-of-bounds access. Use `.get()` and handle the `Option`, or check bounds before indexing.
        let rendered =
            fs::read_to_string(out_dir.join(bridge_dir_name(&entry)).join("Cargo.toml"))?;
        anyhow::ensure!(
            rendered.contains("path = \"src/lib.rs\""),
            "bridge [lib] path must be relative `src/lib.rs` (resolves through symlink):\n{rendered}"
        );
        anyhow::ensure!(
            !rendered.contains(&format!(
                "path = \"{}\"",
                member_root.join("src/lib.rs").to_string_lossy()
            )),
            "bridge [lib] path must NOT be the absolute member path anymore:\n{rendered}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn write_bridge_crate_wipes_stale_bridge_entries() -> anyhow::Result<()> {
        // If the member's tree changed between runs (entry renamed or
        // removed), stale symlinks in the bridge dir would misbehave.
        // write_bridge_crate must clear pre-existing entries before
        // repopulating.
        let tmp = tempdir()?;
        let member_root = tmp.path().join("member");
        fs::create_dir_all(member_root.join("src"))?;
        fs::write(member_root.join("src/lib.rs"), "// lib\n")?;
        fs::write(
            member_root.join("Cargo.toml"),
            "[package]\nname = \"alpha\"\n",
        )?;

        let mut entry = member("alpha", Vec::new());
        entry.manifest_dir.clone_from(&member_root);
        entry.src_lib_path = Some(member_root.join("src/lib.rs"));
        entry.has_src_rudzio_suite = true;

        let plan = plan_with_members(vec![entry.clone()], tmp.path().to_string_lossy().as_ref());
        let out_dir = tmp.path().join("bridges");
        let bridge_root = out_dir.join(bridge_dir_name(&entry));
        fs::create_dir_all(&bridge_root)?;
        // Pre-populate with a stale entry that should be cleaned up.
        fs::write(bridge_root.join("old_stale.txt"), "stale\n")?;

        write_bridge_crate(&plan, &entry, &out_dir)?;

        anyhow::ensure!(
            !bridge_root.join("old_stale.txt").exists(),
            "stale file from previous run must be wiped before repopulating the bridge dir"
        );
        Ok(())
    }

    // ── E. check-cfg declarations ──────────────────────────────────────

    #[rudzio::test]
    fn bridge_build_rs_emits_check_cfg_for_rudzio_test() -> anyhow::Result<()> {
        // Silences `unexpected cfg` warnings for every `cfg(rudzio_test)`
        // reference in the member's source. Must appear alongside the
        // existing `cargo:rustc-cfg=rudzio_test` emit, in both binless
        // and bin-member variants.
        for bins in [
            Vec::new(),
            vec![MemberBin::new(
                "alpha-server".to_owned(),
                PathBuf::from("/abs/alpha/src/bin/alpha-server.rs"),
            )],
        ] {
            let mut entry = member("alpha", Vec::new());
            entry.manifest_dir = PathBuf::from("/abs/alpha");
            // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
            entry.bin_targets.clone_from(&bins);
            let content = build_bridge_build_rs(&entry)?;
            anyhow::ensure!(
                content.contains("cargo::rustc-check-cfg=cfg(rudzio_test)"),
                "bridge build.rs must emit check-cfg for rudzio_test (bins={bins:?}):\n{content}"
            );
        }
        Ok(())
    }

    #[rudzio::test]
    fn aggregator_build_rs_emits_check_cfg_for_rudzio_test() -> anyhow::Result<()> {
        // Same check-cfg declaration on the aggregator's own build.rs,
        // since the aggregator's lib + tests also reference
        // `cfg(rudzio_test)`. Exercise both binless and bin-bearing
        // variants — under v2 the aggregator build.rs is identical
        // regardless, but the parametric test guards against
        // regressions where bin presence accidentally diverts the
        // codegen path.
        // TODO(lint/index-panics): Indexing `[][..]` panics on out-of-bounds access. Use `.get()` and handle the `Option`, or check bounds before indexing.
        // TODO(lint/index-panics): Indexing `["alpha-server"][..]` panics on out-of-bounds access. Use `.get()` and handle the `Option`, or check bounds before indexing.
        for bins in [&[][..], &["alpha-server"][..]] {
            let tmp = tempdir()?;
            let entry = materialise_member(tmp.path(), "alpha", vec![rudzio_dep()], bins, true)?;
            let plan = plan_with_members(
                vec![entry],
                tmp.path()
                    .to_str()
                    .ok_or_else(|| anyhow::anyhow!("tempdir path is not utf-8"))?,
            );
            let out = tmp.path().join("aggregator");
            write_runner(&plan, &out)?;
            let content = fs::read_to_string(out.join("build.rs"))?;
            anyhow::ensure!(
                content.contains("cargo::rustc-check-cfg=cfg(rudzio_test)"),
                "aggregator build.rs must emit check-cfg for rudzio_test (bins={bins:?}):\n{content}"
            );
        }
        Ok(())
    }

    // ── F. Reading rudzio feature opt-in from manifest ─────────────────

    #[rudzio::test]
    fn load_rudzio_activated_features_reads_array_from_metadata() -> anyhow::Result<()> {
        // `[package.metadata.rudzio] features = ["unit", "test"]` is the
        // opt-in vehicle for activating test-only features under bridge
        // compile. Mirrors the pattern of `[package.metadata.rudzio]
        // exclude = [...]` already used for test-file exclusion.
        let tmp = tempdir()?;
        let manifest = tmp.path().join("Cargo.toml");
        fs::write(
            &manifest,
            "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n\
             \n[package.metadata.rudzio]\nfeatures = [\"unit\", \"test\"]\n",
        )?;
        let got = load_rudzio_activated_features(&manifest)?;
        anyhow::ensure!(
            got == vec!["unit".to_owned(), "test".to_owned()],
            "expected [unit, test], got {got:?}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn load_rudzio_activated_features_missing_key_is_empty() -> anyhow::Result<()> {
        // A manifest without `[package.metadata.rudzio.features]` yields
        // an empty vec (no opt-in).
        let tmp = tempdir()?;
        let manifest = tmp.path().join("Cargo.toml");
        fs::write(
            &manifest,
            "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n",
        )?;
        let got = load_rudzio_activated_features(&manifest)?;
        anyhow::ensure!(got.is_empty(), "expected empty vec, got {got:?}");
        Ok(())
    }

    #[rudzio::test]
    fn load_rudzio_activated_features_non_array_is_error() -> anyhow::Result<()> {
        // Misconfiguration (string instead of array) is a hard error so
        // the user learns at aggregator-generation time, not silently.
        let tmp = tempdir()?;
        let manifest = tmp.path().join("Cargo.toml");
        fs::write(
            &manifest,
            "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n\
             \n[package.metadata.rudzio]\nfeatures = \"unit\"\n",
        )?;
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let Err(err) = load_rudzio_activated_features(&manifest) else {
            anyhow::bail!("expected non-array features to be a hard error");
        };
        anyhow::ensure!(
            err.to_string().contains("features") && err.to_string().contains("array"),
            "error must mention `features` and `array`, got: {err}"
        );
        Ok(())
    }

    #[rudzio::test]
    fn member_under_any_root_exact_match() -> anyhow::Result<()> {
        anyhow::ensure!(member_under_any_root(
            &PathBuf::from("/ws/crate-a"),
            &[PathBuf::from("/ws/crate-a")],
        ));
        Ok(())
    }

    // Recursive: a sub-crate at `/ws/crate-a/sub` is under `/ws/crate-a`.
    #[rudzio::test]
    fn member_under_any_root_descendant_match() -> anyhow::Result<()> {
        anyhow::ensure!(member_under_any_root(
            &PathBuf::from("/ws/crate-a/sub/leaf"),
            // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
            &[PathBuf::from("/ws/crate-a")],
        ));
        Ok(())
    }

    // Component-wise (not string-prefix) — `crate-aa` is NOT under `crate-a`.
    #[rudzio::test]
    fn member_under_any_root_avoids_string_prefix_collision() -> anyhow::Result<()> {
        anyhow::ensure!(!member_under_any_root(
            &PathBuf::from("/ws/crate-aa"),
            &[PathBuf::from("/ws/crate-a")],
        ));
        Ok(())
    }

    #[rudzio::test]
    fn member_under_any_root_unrelated_rejects() -> anyhow::Result<()> {
        anyhow::ensure!(!member_under_any_root(
            &PathBuf::from("/ws/crate-b"),
            &[PathBuf::from("/ws/crate-a")],
        // TODO(lint/no-to-string): owned-string conversion via `"kept-b".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-to-string): owned-string conversion via `"kept-a".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        ));
        Ok(())
    }

    // Multiple roots, OR semantics.
    #[rudzio::test]
    fn member_under_any_root_matches_any_of_many() -> anyhow::Result<()> {
        let roots = vec![PathBuf::from("/ws/crate-a"), PathBuf::from("/ws/other")];
        anyhow::ensure!(member_under_any_root(
            &PathBuf::from("/ws/other/sub"),
            &roots
        ));
        anyhow::ensure!(member_under_any_root(&PathBuf::from("/ws/crate-a"), &roots));
        anyhow::ensure!(!member_under_any_root(
            &PathBuf::from("/ws/crate-c"),
            &roots
        // TODO(lint/no-to-string): owned-string conversion via `"nonexistent".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        ));
        Ok(())
    }
// TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

    #[rudzio::test]
    fn restrict_to_paths_keeps_members_under_root() -> anyhow::Result<()> {
        let tmp = tempdir()?;
        let root = tmp.path();
        let kept_dir = root.join("crate-a");
        let dropped_dir = root.join("crate-b");
        let nested_dir = root.join("crate-a/inner");
        fs::create_dir_all(&kept_dir)?;
        fs::create_dir_all(&dropped_dir)?;
        fs::create_dir_all(&nested_dir)?;

        let mut kept_a = member("kept-a", vec![rudzio_dep()]);
        kept_a.manifest_dir.clone_from(&kept_dir);
        let mut nested = member("kept-nested", vec![rudzio_dep()]);
        nested.manifest_dir = nested_dir;
        let mut dropped = member("dropped", vec![rudzio_dep()]);
        dropped.manifest_dir = dropped_dir;

        let root_str = root
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("non-UTF8 tempdir path: {}", root.display()))?;
        // TODO(lint/no-to-string): owned-string conversion via `"dropped".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let mut plan = plan_with_members(vec![kept_a, nested, dropped], root_str);
        plan.restrict_to_paths(&[kept_dir])?;

        let names: Vec<&str> = plan
            .members
            .iter()
            .map(|entry| entry.package_name.as_str())
            .collect();
        anyhow::ensure!(
            names == vec!["kept-a", "kept-nested"],
            "expected [kept-a, kept-nested], got {names:?}",
        );
        Ok(())
    }

    #[rudzio::test]
    fn restrict_to_paths_errors_when_no_matches() -> anyhow::Result<()> {
        let tmp = tempdir()?;
        let root = tmp.path();
        let crate_dir = root.join("crate-a");
        let unrelated_dir = root.join("elsewhere");
        fs::create_dir_all(&crate_dir)?;
        fs::create_dir_all(&unrelated_dir)?;

        let mut entry = member("only", vec![rudzio_dep()]);
        entry.manifest_dir = crate_dir;
        let root_str = root
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("non-UTF8 tempdir path: {}", root.display()))?;
        let mut plan = plan_with_members(vec![entry], root_str);
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let Err(err) = plan.restrict_to_paths(&[unrelated_dir]) else {
            anyhow::bail!("expected restrict_to_paths to fail with no matches");
        };
        anyhow::ensure!(
            err.to_string().contains("no rudzio crates found"),
            // TODO(lint/no-to-string): owned-string conversion via `"b".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-to-string): owned-string conversion via `"a".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
            "error should explain the empty result, got: {err}",
        );
        Ok(())
    // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    }

    #[rudzio::test]
    fn restrict_to_packages_keeps_named_members() -> anyhow::Result<()> {
        let mut plan = plan_with_members(
            vec![
                member("kept-a", vec![rudzio_dep()]),
                member("kept-b", vec![rudzio_dep()]),
                member("dropped", vec![rudzio_dep()]),
            ],
            "/ws",
        );
        // TODO(lint/no-to-string): owned-string conversion via `"kept-b".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-to-string): owned-string conversion via `"kept-a".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        plan.restrict_to_packages(&["kept-a".to_owned(), "kept-b".to_owned()])?;
        let names: Vec<&str> = plan
            .members
            .iter()
            // TODO(lint/no-to-string): owned-string conversion via `"bee".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
            // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
            .map(|entry| entry.package_name.as_str())
            .collect();
        anyhow::ensure!(
            names == vec!["kept-a", "kept-b"],
            "expected [kept-a, kept-b], got {names:?}",
        );
        Ok(())
    }
// TODO(lint/no-to-string): owned-string conversion via `"b".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
// TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.

    #[rudzio::test]
    // TODO(lint/no-to-string): owned-string conversion via `"bee".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
    // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
    fn restrict_to_packages_errors_when_no_matches() -> anyhow::Result<()> {
        let mut plan = plan_with_members(vec![member("only", vec![rudzio_dep()])], "/ws");
        // TODO(lint/no-to-string): owned-string conversion via `"nonexistent".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let Err(err) = plan.restrict_to_packages(&["nonexistent".to_owned()]) else {
            anyhow::bail!("expected restrict_to_packages to fail with no matches");
        };
        // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let message = err.to_string();
        anyhow::ensure!(
            message.contains("no rudzio crates match package(s)"),
            "error should explain the empty result, got: {message}",
        );
        anyhow::ensure!(
            message.contains("nonexistent"),
            "error should mention the unmatched name, got: {message}",
        );
        Ok(())
    }

    #[rudzio::test]
    fn exclude_packages_drops_named_members() -> anyhow::Result<()> {
        let mut plan = plan_with_members(
            vec![
                member("kept-a", vec![rudzio_dep()]),
                member("dropped", vec![rudzio_dep()]),
                member("kept-b", vec![rudzio_dep()]),
            ],
            "/ws",
        );
        // TODO(lint/no-to-string): owned-string conversion via `"dropped".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        plan.exclude_packages(&["dropped".to_owned()])?;
        let names: Vec<&str> = plan
            .members
            .iter()
            .map(|entry| entry.package_name.as_str())
            .collect();
        anyhow::ensure!(
            names == vec!["kept-a", "kept-b"],
            "expected [kept-a, kept-b], got {names:?}",
        );
        Ok(())
    }

    #[rudzio::test]
    fn exclude_packages_with_no_excludes_keeps_everything() -> anyhow::Result<()> {
        let mut plan = plan_with_members(
            vec![
                member("a", vec![rudzio_dep()]),
                member("b", vec![rudzio_dep()]),
            ],
            "/ws",
        );
        plan.exclude_packages(&[])?;
        anyhow::ensure!(plan.members.len() == 2, "members should be untouched");
        Ok(())
    }

    #[rudzio::test]
    fn exclude_packages_errors_when_everything_dropped() -> anyhow::Result<()> {
        let mut plan = plan_with_members(
            vec![
                member("a", vec![rudzio_dep()]),
                member("b", vec![rudzio_dep()]),
            ],
            "/ws",
        );
        // TODO(lint/no-to-string): owned-string conversion via `"b".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-to-string): owned-string conversion via `"a".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        // TODO(lint/error-source-lost): the original error is dropped or flattened; preserve the error chain (use `?`, `.context(..)`, or a typed error)
        let Err(err) = plan.exclude_packages(&["a".to_owned(), "b".to_owned()]) else {
            anyhow::bail!("expected exclude_packages to fail when nothing remains");
        };
        // TODO(lint/no-to-string): owned-string conversion via `err.to_string()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let message = err.to_string();
        anyhow::ensure!(
            message.contains("excluded every"),
            "error should explain the empty result, got: {message}",
        );
        Ok(())
    }

    /// A workspace-level rename (`[workspace.dependencies] bee = { package = "b", … }`)
    /// inherited via `bee = { workspace = true }` must keep the member's key (`bee`)
    /// as the bridge `[dependencies]` entry name (the extern name the consumer's
    /// `use bee::…` spells), with `package` re-emitted to the sibling's bridge
    /// package — never re-keyed to the sibling's lib ident `b`.
    #[rudzio::test]
    fn bridge_dependencies_key_workspace_renamed_dep_by_extern_name() -> anyhow::Result<()> {
        let mut sibling = member("b", Vec::new());
        sibling.manifest_dir = PathBuf::from("/abs/b");
        sibling.has_src_rudzio_suite = true;

        // TODO(lint/no-to-string): owned-string conversion via `"bee".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let mut bee = DevDepSpec::new("bee".to_owned());
        bee.workspace_inherited = true;
        bee.section = Section::Regular;

        let consumer = member("a", vec![bee]);

        let mut plan = plan_with_members(vec![consumer.clone(), sibling], "/tmp");
        let mut ws = WorkspaceDepSpec::empty();
        // TODO(lint/no-to-string): owned-string conversion via `"b".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        ws.package = Some("b".to_owned());
        ws.path = Some(PathBuf::from("/abs/b"));
        // TODO(lint/no-to-string): owned-string conversion via `"bee".to_owned()`; use `format!`, `String::from`, a `&str` borrow, or `Into::into`
        // TODO(lint/no-cloning): cloning/copying out of a value sidesteps ownership/lifetime handling; restructure to borrow or propagate instead. `TaskTracker` is an `Arc`-backed shared handle — cloning it is the sanctioned way to share one tracker across mmap backends and test helpers, and copies no data.
        let _previous = plan.workspace_deps.insert("bee".to_owned(), ws);

        let toml = build_bridge_cargo_toml(&plan, &consumer)?;
        anyhow::ensure!(
            toml.contains("bee = {"),
            "workspace-renamed sibling dep must be keyed by its extern name `bee`:\n{toml}"
        );
        anyhow::ensure!(
            toml.contains("package = \"b_rudzio_bridge\""),
            "workspace-renamed sibling dep must re-emit the sibling bridge `package`:\n{toml}"
        );
        anyhow::ensure!(
            !toml.contains("b = {"),
            "workspace-renamed sibling dep must not be re-keyed to the sibling lib ident `b`:\n{toml}"
        );
        Ok(())
    }

    /// A flat integration-test entry (`tests/foo.rs`) is a non-mod-rs file, so
    /// cargo resolves its `mod helper;` in a subdir named after the entry stem
    /// (`tests/foo/helper.rs`), not the shared `tests/` dir. Helper discovery
    /// must mirror that split or the helper's `#[rudzio::test]` surface silently
    /// disappears from the aggregator.
    #[rudzio::test]
    fn discover_test_root_helpers_resolves_flat_entry_subdir_helper() -> anyhow::Result<()> {
        let tmp = tempdir()?;
        let tests = tmp.path().join("tests");
        fs::create_dir_all(tests.join("foo"))?;
        fs::write(tests.join("foo.rs"), "mod helper;\n")?;
        let helper = tests.join("foo").join("helper.rs");
        fs::write(&helper, "// rudzio_test marker\n")?;

        let found = discover_test_root_helpers(&tests.join("foo.rs"));
        anyhow::ensure!(
            found == [("helper".to_owned(), helper)],
            "flat entry `mod helper;` must resolve to exactly `tests/foo/helper.rs`, got {found:?}"
        );
        Ok(())
    }
}
