#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Step `deps` of scripts/check.sh: no workspace crate links a package that scripts/deps-policy.txt forbids for it, and
# a crate with an allow list links nothing else.
#
# Policy line: `crate deny|allow package-pattern [feature-set]`, or `crate deny-src source-token`, whitespace separated
# (format: header of scripts/deps-policy.txt). `deny`: no package of the crate's tree may match. `allow`: once a crate
# has one allow rule, every package of its tree must match an allow rule of the crate for that feature set (a rule
# without a set counts in every set); anything else fails, also a package that only comes with an allowed one.
# `deny-src`: no non-test, non-comment Rust source under the crate's `src/` directory may contain the given token
# (catches standard-library imports such as `std::net` or `std::fs` that `cargo tree` cannot see). Every other line
# that is not blank and does not start with `#` is an error: wrong field count, a verb other than `deny`, `allow` or
# `deny-src`, an unknown feature set (or a feature set on `deny-src`), a `#` inside a rule (comments go on their own
# line), a crate that is not a workspace member. A missing, unreadable or rule-less policy file is an error as well.
# Nothing is skipped silently.
#
# Feature sets. Each rule is checked in the sets it names; a rule without a fourth field is checked in all of them:
#   no-default    cargo tree -p <crate> --no-default-features
#   default       cargo tree -p <crate>                          (the crate's default features)
#   onnx          cargo tree -p <crate> --features onnx          (default features plus onnx; only for a crate that
#                                                                 declares `onnx`, otherwise this set does not exist
#                                                                 for it and a rule naming it is an error)
#   all-features  cargo tree -p <crate> --all-features           (every feature of the crate, also ones not listed here)
#   workspace     the crate's subtree in the unified build of the whole workspace with every feature of every member
#                 (`cargo tree --workspace --all-features --no-dedupe`): catches a package that reaches the crate only
#                 because another member turns on a feature of the crate or of a shared dependency.
# Features are additive, so `all-features` covers every feature combination of the crate itself, and `workspace` every
# combination that any member can switch on. Edges: a crate without an allow list is checked with `-e normal,build`
# (normal dependencies and build dependencies, whose build scripts run on the build machine; since the review of block 8,
# N8); its dev dependencies are not checked, because they are linked only into its tests, never into a program. A crate
# with an allow list is checked with `-e normal,build,dev`, so that its
# tests, its build script and the build scripts of its dependencies cannot bring in anything unlisted either (both its
# deny and its allow rules see that tree). Always for the host platform (cargo tree default). The package pattern is a
# shell glob on the package name as cargo prints it (`gtk4*`, `dictate-*`); `-` and `_` are different characters, `|`
# is no alternative; the crate itself never matches.
#
# Reads only the lock file and the local registry cache (`--offline --locked`: a stale lock file or a package missing
# from the cache is an error, never an empty tree), builds nothing (a few seconds). At the first forbidden package it
# prints crate, package, rule, feature set and the path from `cargo tree -i`, then exits 1.
#
# Usage:
#   scripts/check-deps.sh                 check every rule
#   scripts/check-deps.sh --list          check the policy file and print its rules
#   scripts/check-deps.sh --only a,b      only the rules of these crates (each must have rules)
#   DICTATE_DEPS_POLICY=file              another policy file (tests/deps/run.sh uses it)
#
# Tests: tests/deps/run.sh (part of the step `deps`) copies this script into a generated workspace and plants every
# false-pass case: malformed rules, a missing or empty policy, edges behind a feature and through another member, and
# packages outside an allow list (a direct one, one behind an allowed package, a dev-dependency).
set -euo pipefail

SETS="no-default default onnx all-features workspace"
POLICY="${DICTATE_DEPS_POLICY:-$(dirname "$0")/deps-policy.txt}"
POLICY=$(realpath -m -- "$POLICY")
cd "$(dirname "$0")/.."

fail() {
  echo "FAILED: $*" >&2
  exit 1
}

case "${1:-}" in
  "") mode=check only="" ;;
  --list) mode=list only="" ;;
  --only)
    [[ $# -eq 2 && -n "$2" ]] || { echo "--only needs a comma separated list of crates" >&2; exit 2; }
    mode=check only=",$2,"
    ;;
  *) echo "Usage: scripts/check-deps.sh [--list | --only crate,crate]" >&2; exit 2 ;;
esac

# Workspace members, their directories and their features. A failing cargo metadata is an error.
meta_json=$(cargo metadata --offline --locked --no-deps --format-version 1) ||
  fail "cargo metadata did not run (stale Cargo.lock or packages missing from the cache? CI runs cargo fetch --locked first)"
members=$(python3 -c 'import json, sys; [print(p["name"], *sorted(p["features"])) for p in json.load(sys.stdin)["packages"]]' <<<"$meta_json")
member_dirs=$(python3 -c 'import json, os, sys; [print(p["name"] + "\t" + os.path.dirname(p["manifest_path"])) for p in json.load(sys.stdin)["packages"]]' <<<"$meta_json")
is_member() { printf '%s\n' "$members" | awk -v n="$1" '$1 == n { found = 1 } END { exit !found }'; }
has_feature() { printf '%s\n' "$members" | awk -v n="$1" -v f="$2" '$1 == n { for (i = 2; i <= NF; i++) if ($i == f) found = 1 } END { exit !found }'; }
dir_of() { printf '%s\n' "$member_dirs" | awk -F'\t' -v n="$1" '$1 == n { print $2; exit }'; }

# Parse and validate the policy:
#   dep rules: "crate verb pattern set" (set "*" = every set)
#   src rules: "crate token"
[[ -f "$POLICY" && -r "$POLICY" ]] || fail "policy file $POLICY is missing or unreadable"
rules=""
src_rules=""
list_lines=""
lineno=0
while IFS= read -r line || [[ -n "$line" ]]; do
  lineno=$((lineno + 1))
  [[ "$line" =~ ^[[:space:]]*(#|$) ]] && continue
  where="$POLICY:$lineno"
  [[ "$line" != *"#"* ]] || fail "$where: a comment must be on its own line, not after a rule: $line"
  read -ra f <<<"$line"
  [[ ${#f[@]} -eq 3 || ${#f[@]} -eq 4 ]] || fail "$where: expected 'crate deny|allow|deny-src pattern [feature-set]', got ${#f[@]} fields: $line"
  [[ "${f[1]}" == deny || "${f[1]}" == allow || "${f[1]}" == deny-src ]] || fail "$where: unknown verb '${f[1]}' (only 'deny', 'allow' or 'deny-src'): $line"
  is_member "${f[0]}" || fail "$where: '${f[0]}' is not a workspace member: $line"
  if [[ "${f[1]}" == deny-src ]]; then
    [[ ${#f[@]} -eq 3 ]] || fail "$where: 'deny-src' takes no feature set: $line"
    src_rules+="${f[0]} ${f[2]}"$'\n'
    list_lines+="${f[0]} deny-src ${f[2]} (source)"$'\n'
    continue
  fi
  set_name="${f[3]:-*}"
  if [[ "$set_name" != "*" ]]; then
    [[ " $SETS " == *" $set_name "* ]] || fail "$where: unknown feature set '$set_name' (one of: $SETS): $line"
    [[ "$set_name" != onnx ]] || has_feature "${f[0]}" onnx || fail "$where: '${f[0]}' has no feature onnx, the rule would never be checked: $line"
  fi
  rules+="${f[0]} ${f[1]} ${f[2]} $set_name"$'\n'
  if [[ "$set_name" == "*" ]]; then
    list_lines+="${f[0]} ${f[1]} ${f[2]} (every feature set)"$'\n'
  else
    list_lines+="${f[0]} ${f[1]} ${f[2]} $set_name"$'\n'
  fi
done <"$POLICY"
[[ -n "$rules$src_rules" ]] || fail "policy file $POLICY has no rules"

if [[ "$mode" == list ]]; then
  printf '%s' "$list_lines"
  exit 0
fi

all_crates=$(printf '%s%s' "$rules" "$src_rules" | awk '{print $1}' | sort -u)
crates=$(printf '%s' "$rules" | awk '{print $1}' | sort -u)
src_crates=$(printf '%s' "$src_rules" | awk '{print $1}' | sort -u)
if [[ -n "$only" ]]; then
  IFS=, read -ra wanted <<<"${only:1:-1}"
  for w in "${wanted[@]}"; do
    printf '%s\n' "$all_crates" | grep -qxF -- "$w" || { echo "--only: no rules for crate '$w' in $POLICY" >&2; exit 2; }
  done
fi

flags_of() {
  case "$1" in
    no-default) echo "--no-default-features" ;;
    default) echo "" ;;
    onnx) echo "--features onnx" ;;
    all-features) echo "--all-features" ;;
  esac
}

has_allow() { printf '%s' "$rules" | awk -v c="$1" '$1 == c && $2 == "allow" { found = 1 } END { exit !found }'; }
edges_of() { if has_allow "$1"; then echo normal,build,dev; else echo normal,build; fi; }

# "name vX.Y.Z (source)" lines -> "name version" lines, the crate itself and duplicates dropped
packages_of() { tail -n +2 | awk '{ sub(/^v/, "", $2); print $1, $2 }' | sort -u; }

# first package of $2 ("name version" lines) that a rule of crate $1 forbids in set $3, as "name version reason"
first_forbidden() {
  local crate=$1 packages=$2 set=$3 rule_crate verb pattern rule_set name version suffix allowed=() ok
  while read -r rule_crate verb pattern rule_set; do
    [[ "$rule_crate" == "$crate" && ("$rule_set" == "*" || "$rule_set" == "$set") ]] || continue
    [[ "$verb" == allow ]] && { allowed+=("$pattern"); continue; }
    suffix=""
    [[ "$rule_set" == "*" ]] || suffix=" $rule_set"
    while read -r name version; do
      [[ -n "$name" && "$name" != "$crate" ]] || continue
      # shellcheck disable=SC2254  # the pattern is a shell glob on purpose
      case "$name" in $pattern) echo "$name $version rule: $crate deny $pattern$suffix"; return 0 ;; esac
    done <<<"$packages"
  done <<<"$rules"
  has_allow "$crate" || return 1
  while read -r name version; do
    [[ -n "$name" && "$name" != "$crate" ]] || continue
    ok=""
    for pattern in "${allowed[@]}"; do
      # shellcheck disable=SC2254
      case "$name" in $pattern) ok=1; break ;; esac
    done
    [[ -n "$ok" ]] || { echo "$name $version not in the allow list of $crate"; return 0; }
  done <<<"$packages"
  return 1
}

report() { # crate set "name version reason" path-command...
  local crate=$1 set=$2 hit=$3 name version reason
  shift 3
  read -r name version reason <<<"$hit"
  echo "FAILED: $crate links $name ($reason; feature set: $set)" >&2
  "$@" 2>&1 | head -20 >&2 || true
  exit 1
}

start=$SECONDS
declare -A workspace_trees=()
for crate in $crates; do
  [[ -z "$only" || "$only" == *",$crate,"* ]] || continue
  for set in no-default default onnx all-features; do
    [[ "$set" != onnx ]] || has_feature "$crate" onnx || continue
    # shellcheck disable=SC2046  # the flags are one or two words on purpose
    edges=$(edges_of "$crate")
    # shellcheck disable=SC2046
    tree=$(cargo tree --offline --locked -e "$edges" -p "$crate" --prefix none --format '{p}' $(flags_of "$set")) ||
      fail "cargo tree for $crate ($set) did not run"
    if hit=$(first_forbidden "$crate" "$(packages_of <<<"$tree")" "$set"); then
      read -r name version _ <<<"$hit"
      # shellcheck disable=SC2046
      report "$crate" "$set" "$hit" cargo tree --offline --locked -e "$edges" -p "$crate" -i "$name@$version" $(flags_of "$set")
    fi
  done
  # workspace: the crate's own subtree in the unified build of every member with every feature
  edges=$(edges_of "$crate")
  if [[ -z "${workspace_trees[$edges]:-}" ]]; then
    workspace_trees[$edges]=$(cargo tree --offline --locked -e "$edges" --workspace --all-features --no-dedupe --prefix depth --format '{p}') ||
      fail "cargo tree for the workspace did not run"
  fi
  # lines "<depth>name vX.Y.Z (source)"; depth 0 starts the tree of a member, `--no-dedupe` prints every subtree in full
  packages=$(printf '%s\n' "${workspace_trees[$edges]}" | awk -v c="$crate" '
    /^0/ { sub(/^0/, ""); inside = ($1 == c); next }
    inside { sub(/^[0-9]+/, ""); sub(/^v/, "", $2); print $1, $2 }' | sort -u)
  if hit=$(first_forbidden "$crate" "$packages" workspace); then
    read -r name version _ <<<"$hit"
    report "$crate" workspace "$hit" cargo tree --offline --locked -e "$edges" --workspace --all-features -i "$name@$version"
  fi
done

check_src_rules() {
  local crate=$1 crate_dir=$2 patterns=$3
  python3 - "$crate" "$crate_dir" "$PWD" "$patterns" <<'PY'
import os, pathlib, re, sys

crate, crate_dir, repo_root, raw_patterns = sys.argv[1:5]
patterns = [p for p in raw_patterns.splitlines() if p]
src_dir = pathlib.Path(crate_dir) / "src"
if not src_dir.is_dir():
    print(f"FAILED: {crate} has no src/ directory at {src_dir}", file=sys.stderr)
    sys.exit(1)

def module_end(src: str, open_at: int) -> int:
    """Index just after the `}` that closes the `{` at `open_at` (comments are already gone). Braces inside string, raw
    string and char literals do not count. -1 if the braces never balance."""
    n = len(src)
    depth = 0
    i = open_at
    while i < n:
        ch = src[i]
        if ch == "'" and (
            (i + 2 < n and src[i + 2] == "'" and src[i + 1] != "\\")
            or (i + 3 < n and src[i + 1] == "\\" and src[i + 3] == "'")
        ):
            i += 4 if src[i + 1] == "\\" else 3
            continue
        if ch == "r" and i + 1 < n and src[i + 1] in ('"', "#") and (i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_")):
            j = i + 1
            while j < n and src[j] == "#":
                j += 1
            if j < n and src[j] == '"':
                end_tok = '"' + "#" * (j - i - 1)
                end_pos = src.find(end_tok, j + 1)
                i = n if end_pos == -1 else end_pos + len(end_tok)
                continue
        if ch == '"':
            i += 1
            while i < n and src[i] != '"':
                i += 2 if src[i] == "\\" else 1
            i += 1
            continue
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return i + 1
        i += 1
    return -1

def cut_test_module(src: str) -> str:
    """Drops `#[cfg(test)] mod tests { ... }` (the module only, with its braces matched, so code after it is still scanned;
    review of block 10b-1, N2). The line count stays. `src` has no comments."""
    needle = "#[cfg(test)]"
    idx = 0
    while True:
        pos = src.find(needle, idx)
        if pos == -1:
            return src
        rest_at = pos + len(needle)
        rest = src[rest_at:].lstrip()
        while rest.startswith("#["):
            nl = rest.find("\n")
            rest = "" if nl == -1 else rest[nl + 1:].lstrip()
        if rest.startswith("mod tests") and rest[len("mod tests"):].lstrip().startswith(";"):
            # a module in a file of its own (`#[cfg(test)] mod tests;`): nothing to cut here, the file is skipped below
            idx = rest_at
            continue
        if rest.startswith("mod tests"):
            brace = src.find("{", len(src) - len(rest))
            end = module_end(src, brace) if brace != -1 else -1
            if end == -1:
                print("FAILED: the braces of a test module do not balance; the source rules cannot tell where it ends", file=sys.stderr)
                sys.exit(1)
            return src[:pos] + "\n" * src.count("\n", pos, end) + cut_test_module(src[end:])
        idx = rest_at

def strip_comments_keep_lines(src: str) -> str:
    out = []
    n = len(src)
    i = 0
    while i < n:
        ch = src[i]
        if ch == "/" and i + 1 < n and src[i + 1] == "/":
            i += 2
            while i < n and src[i] != "\n":
                i += 1
            continue
        if ch == "/" and i + 1 < n and src[i + 1] == "*":
            depth = 1
            i += 2
            while i < n and depth > 0:
                if src[i] == "/" and i + 1 < n and src[i + 1] == "*":
                    depth += 1
                    i += 2
                elif src[i] == "*" and i + 1 < n and src[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    if src[i] == "\n":
                        out.append("\n")
                    i += 1
            continue
        if ch == "'" and (
            (i + 2 < n and src[i + 2] == "'" and src[i + 1] != "\\")
            or (i + 3 < n and src[i + 1] == "\\" and src[i + 3] == "'")
        ):
            step = 4 if src[i + 1] == "\\" else 3
            out.append(src[i:i + step])
            i += step
            continue
        if ch == "r" and i + 1 < n and src[i + 1] in ('"', "#") and (i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_")):
            j = i + 1
            while j < n and src[j] == "#":
                j += 1
            if j < n and src[j] == '"':
                end_tok = '"' + "#" * (j - i - 1)
                end_pos = src.find(end_tok, j + 1)
                end_i = n if end_pos == -1 else end_pos + len(end_tok)
                out.append(src[i:end_i])
                i = end_i
                continue
        if ch == '"':
            start = i
            i += 1
            while i < n and src[i] != '"':
                i += 2 if src[i] == "\\" else 1
            if i < n:
                i += 1
            out.append(src[start:i])
            continue
        out.append(ch)
        i += 1
    return "".join(out)

def declares_test_file(path: pathlib.Path) -> bool:
    """True for `tests.rs` whose parent module declares it as `#[cfg(test)] mod tests;` (a test module in a file of its own,
    like the braced one cut above): `src/a/tests.rs` is declared in `src/a.rs` or `src/a/mod.rs`, `src/tests.rs` in
    `src/lib.rs` or `src/main.rs`."""
    if path.name != "tests.rs":
        return False
    parent = path.parent
    candidates = [parent.with_suffix(".rs"), parent / "mod.rs"] if parent != src_dir else [src_dir / "lib.rs", src_dir / "main.rs"]
    for c in candidates:
        if c.is_file():
            text = strip_comments_keep_lines(c.read_text(encoding="utf-8"))
            if re.search(r"#\[cfg\(test\)\]\s*(?:#\[[^\n]*\]\s*)*mod\s+tests\s*;", text):
                return True
    return False

rs_files = sorted(f for f in src_dir.rglob("*.rs") if not declares_test_file(f))
if not rs_files:
    print(f"FAILED: {crate} has no .rs files under {src_dir}", file=sys.stderr)
    sys.exit(1)

for path in rs_files:
    raw = path.read_text(encoding="utf-8")
    code = cut_test_module(strip_comments_keep_lines(raw))
    for pat in patterns:
        pos = code.find(pat)
        if pos != -1:
            lineno = code.count("\n", 0, pos) + 1
            rel = os.path.relpath(path, repo_root)
            print(f"FAILED: {crate} source {rel}:{lineno} uses {pat} (rule: {crate} deny-src {pat})", file=sys.stderr)
            sys.exit(1)
PY
}

for crate in $src_crates; do
  [[ -z "$only" || "$only" == *",$crate,"* ]] || continue
  crate_dir=$(dir_of "$crate")
  patterns=$(printf '%s' "$src_rules" | awk -v c="$crate" '$1 == c { print $2 }')
  check_src_rules "$crate" "$crate_dir" "$patterns"
done

echo "deps: ok ($((SECONDS - start)) s)"
