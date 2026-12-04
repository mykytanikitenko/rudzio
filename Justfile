# TODO(lint/no-non-fish-script): set shell points to a non-fish shell
set shell := ["bash", "-euo", "pipefail", "-c"]

# List available recipes
default:
    @just --list

# Enter nix development shell (just is aliased to use Justfile.nix inside)
nix:
    nix develop

# Activate the in-repo git hooks (.githooks/) for this checkout.
# Currently installs a commit-msg hook that rejects AI-attribution
# trailers (`Co-Authored-By: Claude`, etc.). Run once per clone.
setup-hooks:
    git config core.hooksPath .githooks
    @echo "Hooks active: .githooks/"

# Format Rust code
fix-fmt:
    cargo fmt --all

# Check Rust formatting
check-fmt:
    cargo fmt --all --check

# Format TOML files
fix-taplo:
    taplo fmt **/Cargo.toml Cargo.toml

# Check TOML formatting
check-taplo:
    taplo fmt **/Cargo.toml Cargo.toml --check

# --- Linting ---

# Run cargo check
check:
    cargo check --workspace --all-features --all-targets

# Fix clippy warnings automatically
fix-clippy:
    cargo clippy --workspace --no-deps --all-features --all-targets --all --fix --allow-dirty --allow-staged -- -D warnings

# Check clippy lints
check-clippy:
    cargo clippy --workspace --no-deps --all-features --all-targets --all -- -D warnings

# Check for unused dependencies
check-udeps:
    cargo +nightly udeps --workspace --all-features --all-targets

# Resolve + build with the MINIMAL version of every DIRECT dependency,
# proving each `^X.Y.Z` floor actually compiles (operator decision,
# REL020-DEPRANGES). Runs under a pinned nightly with
# `-Z direct-minimal-versions`, which constrains only DIRECT deps (the `^`
# floors), not transitive ones — exactly what a caret promise means. Full
# `-Z minimal-versions` would also force unrelated transitive crates to
# their own minimal versions and report breakage we do not control.
#
# The nightly binary comes from `$RUDZIO_NIGHTLY_CARGO` (a rust-overlay
# `fromRustupToolchainFile ./rust-toolchain-nightly.toml` derivation exposed
# by flake.nix) rather than `cargo +nightly` — there is no rustup in the
# devShell, so the `+` channel selector cannot resolve. Fall back to the
# ambient `cargo` when the env var is unset (e.g. outside `nix develop`).
#
# The throwaway copy keeps the repo's Cargo.lock untouched: a fresh lock is
# resolved inside `$tmp`, so this gate never mutates the checked-in lock.
check-minimal-versions:
    # TODO(lint/no-non-fish-script): recipe shebang interpreter is 'bash', not fish
    #!/usr/bin/env bash
    set -euo pipefail
    NIGHTLY_CARGO="${RUDZIO_NIGHTLY_CARGO:-cargo}"
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    # Copy tracked sources (excludes target/, .git, and nix caches) into the
    # throwaway dir. `git archive HEAD` is deterministic and mirrors what CI
    # checks out.
    git archive HEAD | tar -x -C "$tmp"
    cd "$tmp"
    # `-Z direct-minimal-versions` resolves each direct dep to its `^` floor
    # and writes a NEW Cargo.lock inside the copy; the repo's lock is intact.
    "$NIGHTLY_CARGO" -Z direct-minimal-versions check --workspace --all-features --all-targets

# Run all custom code-audit linters under `linters/`.
#
# Each linter under `linters/` is its own binary crate; this recipe
# invokes every one in turn against the repo root. Linters print
# summary counts to stdout and write detailed reports to
# `linters/*-report.txt`.
#
# Every linter runs unconditionally even if a predecessor exits
# non-zero, accumulating the worst status into the recipe's exit code
# so a failing linter does not mask failures in the ones that follow.
#
# `check-lints` runs as part of the `ci` aggregate below: CI is strict
# on purpose, so a linter failure blocks the pipeline like any other
# gate.
check-lints:
    # TODO(lint/no-non-fish-script): recipe shebang interpreter is 'bash', not fish
    #!/usr/bin/env bash
    set -uo pipefail
    status=0
    cargo run --manifest-path linters/Cargo.toml -p dep-version-ranges || status=$?
    cargo run --manifest-path linters/Cargo.toml -p non-result-fns || status=$?
    cargo run --manifest-path linters/Cargo.toml -p expect-allow-ban || status=$?
    cargo run --manifest-path linters/Cargo.toml -p no-default-impls || status=$?
    # `dep-version-ranges` carries unit tests asserting the caret/exact split
    # (caret accepted for library dep, caret rejected for binary/dev dep,
    # bare `1.2` / `>=` rejected, exact accepted where required).
    cargo test --manifest-path linters/Cargo.toml -p dep-version-ranges --quiet || status=$?
    # Hard gate: silent-fallback / swallowed-error patterns across all crates
    # and test code. Expected to be red today — hits are real, never baselined.
    fish scripts/lint/check-fallbacks.fish || status=$?
    exit $status

# Hard gate for silent-fallback / swallowed-error patterns (ast-grep rules
# only — todo-comments, no-cloning, default-construction are excluded). Runs
# over every Rust source in the repo except target/ and tmp/. Expected to be
# red today: the hits are real fallbacks to fix, not to baseline or allowlist.
check-fallbacks:
    @fish scripts/lint/check-fallbacks.fish

# Run every ported recproc linter plus rudzio's existing check-lints, then
# annotate findings (auto-commits TODO(lint/<rule>) markers) and run
# todo-precedence. Aggregates: a failing lint does not mask the others.
# Deliberately NOT in `ci` (the release gate keeps `check-lints` only).
lint:
    @fish scripts/lint/run-all.fish

# --- Testing ---

# Run the full aggregated rudzio suite via the auto-generated runner.
# Uses `cargo run -p cargo-rudzio -- test` so the recipe works on a fresh
# clone without requiring `cargo install cargo-rudzio`.
# `--threads-parallel-hardlimit=none` disables the process-wide parallel
# gate so concurrent-heavy suites don't park on it during local/CI runs.
test:
    cargo run -p cargo-rudzio -- test -- --threads-parallel-hardlimit=none

# Run the full rudzio suite under LLVM source-based coverage.
#
# Three-step flow (mirrors the Bug #3 repro): `cargo llvm-cov show-env`
# emits the RUSTC_WRAPPER / LLVM_PROFILE_FILE environment that
# instruments the build and run; `cargo rudzio test` then builds and
# runs the single aggregator binary; `cargo llvm-cov report` merges the
# `.profraw` files and prints the line/region summary. A second report
# pass also emits an lcov trace at `target/lcov.info` for CI/ingestion.
#
# Requires the `llvm-tools` rustup component (rust-toolchain.toml) and
# `cargo-llvm-cov` (flake.nix devShell).
coverage:
    # TODO(lint/no-non-fish-script): recipe shebang interpreter is 'bash', not fish
    #!/usr/bin/env bash
    set -euo pipefail
    eval "$(cargo llvm-cov show-env --sh)"
    just test
    cargo llvm-cov report
    cargo llvm-cov report --lcov --output-path target/lcov.info

# --- Security & policy ---

# Check for security advisories in the dep graph (RustSec)
check-audit:
    cargo audit

# Check license / advisory / source / banned-crate policy (deny.toml)
check-deny:
    cargo deny check

# Check API semver compatibility against the most recent crates.io release
check-semver:
    cargo semver-checks check-release --workspace \
        --exclude rudzio-fixtures

# --- CI/CD ---

# Recent CI runs
ci-status:
    gh run list --workflow=ci.yml --limit 10

# Trigger CI on the current branch
ci-trigger:
    gh workflow run ci.yml --ref "$(git rev-parse --abbrev-ref HEAD)"

# Watch the most recent CI run
ci-watch:
    gh run watch

# Recent release runs
release-status:
    gh run list --workflow=release.yml --limit 10

# Watch the most recent release run
release-watch:
    gh run watch

# Dry-run packaging of every publishable crate before tagging, in a single
# `--workspace` pass. `cargo package --workspace` stages the workspace
# siblings into a local overlay registry, so unpublished same-version path
# deps (e.g. `rudzio-macro` -> `rudzio-macro-internals = "^0.2.0"`) resolve
# from the staged siblings instead of crates.io — no `--no-verify` needed.
# Each crate is packaged AND verified (built) exactly as CI/release would.
# `--exclude` drops the `publish = false` crates (`rudzio-fixtures`,
# `cargo-rudzio-test-helpers`) that `--workspace` would otherwise try to
# package.
release-dry-run:
    cargo package --workspace --exclude rudzio-fixtures --exclude cargo-rudzio-test-helpers

# Publish every workspace crate to crates.io in dependency order — the local
# stand-in for the `release.yml` "Publish in dep order" step, for when the
# self-hosted runner is down. A publish is irrevocable, so this refuses to
# run unless CARGO_REGISTRY_TOKEN is set (the same token the CI runner
# holds) AND the working tree is clean. Each `cargo publish` also runs that
# crate's build-time verification before uploading (the per-crate equivalent
# of `just release-dry-run`).
#
# Order is a strict topological sort of the workspace dep graph:
#   rudzio-macro-internals -> rudzio-macro -> rudzio -> rudzio-migrate -> cargo-rudzio
# with a 30s sleep between publishes so crates.io's index propagates before
# the next crate's dep resolution.
release-publish:
    # TODO(lint/no-non-fish-script): recipe shebang interpreter is 'bash', not fish
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -z "${CARGO_REGISTRY_TOKEN:-}" ]]; then
        echo "error: CARGO_REGISTRY_TOKEN is not set" >&2
        echo "       export it (the same token the CI runner holds) before publishing." >&2
        exit 1
    fi
    if ! git diff --quiet; then
        echo "error: working tree has uncommitted changes — publish is irrevocable, commit first" >&2
        exit 1
    fi
    if ! git diff --cached --quiet; then
        echo "error: staged changes present — publish is irrevocable, commit first" >&2
        exit 1
    fi
    publish() {
        local crate="$1"
        echo "==> cargo publish -p $crate"
        cargo publish -p "$crate" || echo "cargo publish failed for $crate with exit code $?"
        # Wait for crates.io index propagation so the next crate's dep
        # resolution sees the just-published version.
        sleep 30
    }
    publish rudzio-macro-internals
    publish rudzio-macro
    publish rudzio
    publish rudzio-migrate
    publish cargo-rudzio

# Create the GitHub release for a published tag — the local stand-in for the
# `softprops/action-gh-release` step in release.yml. e.g. `just release-gh 0.2.0`.
release-gh VERSION:
    gh release create "v{{VERSION}}" --generate-notes

# Tag current commit, then publish locally (self-hosted runner is down), e.g.
# `just release-tag 0.2.0` followed by `just release-publish`.
release-tag VERSION:
    git tag -a "v{{VERSION}}" -m "Release v{{VERSION}}"
    @echo "Created tag v{{VERSION}}. Publish locally with:"
    @echo "    export CARGO_REGISTRY_TOKEN=..."
    @echo "    just release-publish"

# --- Demo ---

# Regenerate assets/demo.gif from assets/demo.sh.
#   * asciinema records the script to a .cast file (terminal-native, no
#     headless browser involved — works on minimal nix shells).
#   * agg (asciinema-agg) renders the cast as a gif.
# Requires asciinema and agg on PATH. The gif is committed so consumers
# don't need either tool to view the README.
demo:
    @command -v asciinema >/dev/null || { echo "missing: asciinema"; exit 1; }
    @command -v agg       >/dev/null || { echo "missing: agg (asciinema-agg)"; exit 1; }
    @# Make sure `cargo rudzio` resolves as a cargo subcommand during the
    @# recording — otherwise the demo would have to fall back to `cargo run`.
    cargo install --path cargo-rudzio --locked --quiet
    asciinema rec --quiet --overwrite \
        --cols 140 --rows 40 \
        --command 'bash assets/demo.sh' \
        /tmp/rudzio-demo.cast
    agg --speed 2.0 --theme monokai --cols 140 --rows 40 \
        /tmp/rudzio-demo.cast assets/demo.gif
    rm -f /tmp/rudzio-demo.cast
    @echo "→ assets/demo.gif regenerated ($(du -h assets/demo.gif | cut -f1))"

# --- Aggregate ---

# Apply all automatic fixes
fix: fix-fmt fix-taplo fix-clippy

# Run all checks and tests (pre-commit)
pre-commit: check-fmt check-taplo check check-clippy check-udeps test

# One command for the entire CI/CD pipeline — every gate the
# self-hosted runner executes on push to main runs here. `check-semver`
# is intentionally NOT in this aggregate until the first crates.io
# publish creates a baseline (it errors with "not found in registry"
# pre-publish). After v0.1.0 lands, add `check-semver` to this list.
#
# `check-lints` is part of this aggregate because CI is strict on
# purpose: a linter failure blocks the pipeline like any other gate.
ci: check-fmt check-taplo check-clippy check-lints check-minimal-versions check-audit check-deny test
