# TODO(lint/no-non-fish-script): shebang interpreter is 'bash', not fish
#!/usr/bin/env bash
# Load `.devshell.local.env` with strict validation (REL020-DEVSHELL-ENV).
#
# Sourced from the flake.nix devShell `shellHook` (bash). Reads the
# machine-local env file line by line — it is NEVER sourced or `eval`'d,
# so no shell code in the file can execute. Values are treated as literal
# strings: quoting and `$` expansion are NOT processed, and any value
# containing a quote or `$` is rejected.
#
# The file provides the three temp-dir variables sccache needs:
#   TMPDIR, TMP, TEMP
# All three are REQUIRED (no defaults, no fallback) — inside
# `nix develop`, the ambient TMPDIR is a nested temp dir that sccache
# 0.14.0 cannot write, so builds fail unless these point at a writable
# dir. On the operator's machine that is /var/mnt/data-cache/tmp.
#
# Any violation prints a message naming the file / line / key and exits
# non-zero, which aborts the devshell (`nix develop` propagates the code).

ENV_FILE="${1:-$PWD}/.devshell.local.env"
ALLOWED_KEYS="TMPDIR TMP TEMP"

fail() {
  echo "devshell-env: ERROR: $*" >&2
  exit 1
}

if [ ! -f "$ENV_FILE" ]; then
  fail "missing $ENV_FILE — create it at the repo root with exactly these three keys (all required, no defaults):"$'\n'"    TMPDIR=/abs/writable/dir"$'\n'"    TMP=/abs/writable/dir"$'\n'"    TEMP=/abs/writable/dir"$'\n'"    Example line: TMPDIR=/var/mnt/data-cache/tmp"
fi

seen=""
lineno=0

while IFS= read -r raw || [ -n "$raw" ]; do
  lineno=$((lineno + 1))
  line="${raw%$'\r'}"

  # Blank lines and full-line `#` comments are allowed (leading
  # whitespace tolerated only for these; data lines must be flush-left).
  [[ "$line" =~ ^[[:space:]]*$ ]] && continue
  [[ "$line" =~ ^[[:space:]]*# ]] && continue

  key="${line%%=*}"
  value="${line#*=}"

  # Must contain a '='.
  [ "$key" != "$line" ] || fail "$ENV_FILE:$lineno: not KEY=VALUE: '$line'"

  # KEY must match ^[A-Z_][A-Z0-9_]*$
  [[ "$key" =~ ^[A-Z_][A-Z0-9_]*$ ]] ||
    fail "$ENV_FILE:$lineno: invalid key '$key' (must match ^[A-Z_][A-Z0-9_]*$)"

  # KEY must be in the allowlist.
  case " $ALLOWED_KEYS " in
    *" $key "*) : ;;
    *) fail "$ENV_FILE:$lineno: unexpected key '$key' (allowed: $ALLOWED_KEYS)" ;;
  esac

  # KEY must not be duplicated.
  case " $seen " in
    *" $key "*) fail "$ENV_FILE:$lineno: duplicate key '$key'" ;;
  esac
  seen="$seen $key"

  # VALUE must be literal: no quotes, no `$`.
  case "$value" in
    *'"'*|*"'"*|*'$'*) fail "$ENV_FILE:$lineno: value for '$key' must be a literal path (no quotes or '\$')" ;;
  esac

  # VALUE must be an absolute path.
  case "$value" in
    /*) : ;;
    *) fail "$ENV_FILE:$lineno: value for '$key' is not an absolute path: '$value'" ;;
  esac

  # VALUE dir must exist and be writable.
  [ -d "$value" ] || fail "$ENV_FILE:$lineno: value for '$key' is not an existing directory: '$value'"
  [ -w "$value" ] || fail "$ENV_FILE:$lineno: value for '$key' is not writable: '$value'"

  case "$key" in
    TMPDIR) _val_TMPDIR="$value" ;;
    TMP) _val_TMP="$value" ;;
    TEMP) _val_TEMP="$value" ;;
  esac
done < "$ENV_FILE"

# All three required keys must be present (no defaults, no fallback).
for req in TMPDIR TMP TEMP; do
  case " $seen " in
    *" $req "*) : ;;
    *) fail "$ENV_FILE: missing required key '$req' (all of TMPDIR, TMP, TEMP are required)" ;;
  esac
done

export TMPDIR="$_val_TMPDIR"
export TMP="$_val_TMP"
export TEMP="$_val_TEMP"
