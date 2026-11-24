#!/usr/bin/env fish
# run-all.fish — the `just lint` aggregate for rudzio.
#
# Runs rudzio's existing `check-lints` plus every ported recproc sub-lint,
# then annotate (which inserts and auto-commits TODO(lint/<rule>) markers),
# then todo-precedence. Aggregates: every step runs even when a predecessor
# fails, so a failing lint does not mask the ones after it; exit is non-zero
# while any finding remains.

set -l script_dir (status dirname)
set -l repo_root (path resolve "$script_dir/../..")
cd "$repo_root"

set -g failed 0

function _run --argument-names label
    echo
    echo "════════════════════════════════════════════════════════════"
    echo "  $label"
    echo "════════════════════════════════════════════════════════════"
    $argv[2..-1]
    set -l rc $status
    if test $rc -ne 0
        set -g failed 1
    end
end

# 1. rudzio's own linters (the ones `ci` also runs).
_run "check-lints (rudzio)" just check-lints

# 1b. The four `linters/` crates again, this time emitting
#     tmp/<name>.ndjson for annotate. Their text output and exit code are
#     identical to `check-lints`; the `--ndjson <path>` flag only adds the file.
mkdir -p tmp
for linter in dep-version-ranges expect-allow-ban no-default-impls non-result-fns
    _run "lint/$linter (ndjson)" cargo run --quiet --manifest-path linters/Cargo.toml -p $linter -- --ndjson tmp/$linter.ndjson
end

# 2. Ported ast-grep rule packs + top-level rules + suppressions.
for lint in no-fallbacks shared-error-types no-std-io no-new-get no-tokio-runtime no-implicit-alloc no-materialize no-manual-fmt no-std-fs no-static-lifetime no-global-allocator no-to-string module-only no-suppressions
    _run "lint/$lint" fish "$script_dir/$lint.fish"
end
_run "lint/panic" fish "$script_dir/panic.fish"
_run "lint/non-rudzio" fish "$script_dir/non-rudzio.fish"

# 3. Ported tool linters.
_run "lint/clippy" fish "$script_dir/clippy.fish"
_run "lint/cargo-audit" fish "$script_dir/cargo-audit.fish"
_run "lint/cargo-deny" fish "$script_dir/cargo-deny.fish"
_run "lint/cargo-machete" fish "$script_dir/cargo-machete.fish"
_run "lint/nix-provenance" fish "$script_dir/nix-provenance.fish"
_run "lint/forbidden-word" fish "$script_dir/forbidden-word.fish"
_run "lint/non-fish" fish "$script_dir/non-fish.fish"
_run "lint/no-banner-comments" fish "$script_dir/no-banner-comments.fish"
_run "lint/workspace-deps" fish "$script_dir/workspace-deps.fish"

# 4. Annotate (inserts + auto-commits TODO(lint/<rule>) markers), then
#    todo-precedence (drops acknowledged markers, keeps the rest).
_run "lint/annotate" fish "$script_dir/annotate.fish"
_run "lint/todo-precedence" fish "$script_dir/todo-precedence.fish"

echo
if test $failed -eq 1
    echo "✗ lint: one or more lints reported findings (or failed)"
    exit 1
end
echo "✓ lint: all lints passed"
exit 0
