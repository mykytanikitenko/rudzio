#!/usr/bin/env fish
# check-fallbacks — HARD GATE for silent-fallback / swallowed-error patterns.
#
# Runs ONLY the fallback-related ast-grep rules over every Rust source in the
# repo, and fails (exit 1) on any hit. This is the strict subset of `just
# lint`'s no-fallbacks channel that ships in `ci` via `check-lints`, and it is
# EXPECTED to be red today: the hits are real fallbacks to fix, not to
# baseline or allowlist.
#
# Gated rules (anchored id regex — a future rule id cannot silently slip in or
# out of the gate):
#   fallback-methods, error-discard, error-source-lost, hand-written-fallback,
#   unchecked-arithmetic, error-handling-requires-result, log-and-swallow,
#   or-pattern-discard, let-else-fallback, drop-call
#
# Deliberately NOT gated:
#   todo-comments   — `just lint` annotates `TODO(lint/..)` markers on purpose;
#                     gating them would self-conflict.
#   no-cloning, default-construction — out of scope for the fallback gate.
#
# Scope: every Rust source in the repo — src/, tests/, */tests/, fixtures/,
# linters/, migrate/, macro/, macro-internals/, cargo-rudzio/,
# cargo-rudzio-test-helpers/, examples/, example-projects/ — excluding only
# generated/vendored dirs (target/, tmp/). ast-grep skips those automatically
# because they are gitignored; the explicit exclusion list is target/ and tmp/.
#
# Usage (run from the repo root):
#   fish scripts/lint/check-fallbacks.fish
#
# Exit status:
#   0 — rule self-tests passed and no fallback patterns found.
#   1 — fallback patterns found (the expected state today).
#   2 — ast-grep missing, rule self-tests failed, or the scan errored.

set -l script_dir (status dirname)
set -l repo_root (path resolve "$script_dir/../..")
set -l config (path resolve "$script_dir/no-fallbacks/sgconfig.yml")

cd "$repo_root"

# Fail loudly if ast-grep is missing. No fallback.
if not command -q ast-grep
    echo "✗ check-fallbacks: ast-grep not found on PATH — run `nix develop` first" >&2
    exit 2
end

set -l filter '^(fallback-methods|error-discard|error-source-lost|hand-written-fallback|unchecked-arithmetic|error-handling-requires-result|log-and-swallow|or-pattern-discard|let-else-fallback|drop-call)$'

set -l out "tmp/check-fallbacks.ndjson"
mkdir -p (path dirname "$out")

# 1. Self-test the rules before scanning. A rule that fails its own tests is
#    broken and must fail loudly — never scan with a silently no-op rule set.
echo "ℹ check-fallbacks: running rule self-tests..."
if not ast-grep test --config "$config" --skip-snapshot-tests
    echo "✗ check-fallbacks: rule self-tests failed — aborting" >&2
    exit 2
end

# 2. ast-grep structural scan of the whole repo with only the fallback rules.
#    ast-grep exits 0 with no findings and 1 when it finds `severity: error`
#    matches, so both are "the gate ran". A higher exit code means ast-grep
#    itself failed.
echo "ℹ check-fallbacks: scanning Rust source (fallback rules only)..."
set -l stderr_file (mktemp)
ast-grep scan --config "$config" --filter "$filter" --json=stream . >"$out" 2>"$stderr_file"
set -l scan_status $status
if test $scan_status -gt 1
    echo "✗ check-fallbacks: ast-grep scan failed (exit $scan_status)" >&2
    cat "$stderr_file" >&2
    rm -f "$stderr_file"
    exit 2
end
rm -f "$stderr_file"

# 3. Human-readable diagnostics. ast-grep reports lines and columns 0-based,
#    so bump by one for editor-friendly 1-based `file:line:col`.
set -l total 0
if test -s "$out"
    set total (string trim (wc -l < "$out"))
end

if test $total -gt 0
    echo "✗ check-fallbacks: $total fallback finding(s):"
    echo
    jq -r 'if .range then "\(.file):\(.range.start.line + 1):\(.range.start.column + 1)  \(.ruleId)  \(.message)" else "\(.file):\(.ruleId)  \(.message)" end' "$out"
    echo
    echo "Per-rule counts:"
    jq -r '.ruleId' "$out" | sort | uniq -c | sort -rn
    echo
    echo "Per-rule × per-crate (crate = top-level dir):"
    jq -rs '
      group_by([.ruleId, (.file | split("/")[0])])
      | .[]
      | "\(.[0].ruleId)\t\(.[0].file | split("/")[0])\t\(length)"
    ' "$out" | sort -k1,1 -k2,2
else
    echo "✓ check-fallbacks: no fallback patterns found"
end
echo "ℹ check-fallbacks: JSON stream → $out"

if test $total -gt 0
    echo "✗ check-fallbacks: fallback patterns found — failing gate" >&2
    exit 1
end
exit 0
