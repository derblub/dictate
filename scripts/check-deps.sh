#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Step `deps` of scripts/check.sh: no workspace crate links a package that scripts/deps-policy.txt forbids for it, and
# a crate with an allow list links nothing else.
#
# Policy line: `crate deny|allow package-pattern [feature-set]`, whitespace separated (format: header of
# scripts/deps-policy.txt). `deny`: no package of the crate's tree may match. `allow`: once a crate has one allow rule,
# every package of its tree must match an allow rule of the crate for that feature set (a rule without a set counts in
# every set); anything else fails, also a package that only comes with an allowed one. Every other line that is not
# blank and does not start with `#` is an error: wrong field count, a verb other than `deny` or `allow`, an unknown
# feature set, a `#` inside a rule (comments go on their own line), a crate
# that is not a workspace member. A missing, unreadable or rule-less policy file is an error as well. Nothing is skipped
# silently.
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

# Workspace members and their features: "name feature feature ..." per line. A failing cargo metadata is an error.
members=$(cargo metadata --offline --locked --no-deps --format-version 1 |
  python3 -c 'import json, sys; [print(p["name"], *sorted(p["features"])) for p in json.load(sys.stdin)["packages"]]') ||
  fail "cargo metadata did not run (stale Cargo.lock or packages missing from the cache? CI runs cargo fetch --locked first)"
is_member() { printf '%s\n' "$members" | awk -v n="$1" '$1 == n { found = 1 } END { exit !found }'; }
has_feature() { printf '%s\n' "$members" | awk -v n="$1" -v f="$2" '$1 == n { for (i = 2; i <= NF; i++) if ($i == f) found = 1 } END { exit !found }'; }

# Parse and validate the policy: one rule per line as "crate pattern set" (set "*" = every set).
[[ -f "$POLICY" && -r "$POLICY" ]] || fail "policy file $POLICY is missing or unreadable"
rules=""
lineno=0
while IFS= read -r line || [[ -n "$line" ]]; do
  lineno=$((lineno + 1))
  [[ "$line" =~ ^[[:space:]]*(#|$) ]] && continue
  where="$POLICY:$lineno"
  [[ "$line" != *"#"* ]] || fail "$where: a comment must be on its own line, not after a rule: $line"
  read -ra f <<<"$line"
  [[ ${#f[@]} -eq 3 || ${#f[@]} -eq 4 ]] || fail "$where: expected 'crate deny|allow package-pattern [feature-set]', got ${#f[@]} fields: $line"
  [[ "${f[1]}" == deny || "${f[1]}" == allow ]] || fail "$where: unknown verb '${f[1]}' (only 'deny' or 'allow'): $line"
  is_member "${f[0]}" || fail "$where: '${f[0]}' is not a workspace member: $line"
  set_name="${f[3]:-*}"
  if [[ "$set_name" != "*" ]]; then
    [[ " $SETS " == *" $set_name "* ]] || fail "$where: unknown feature set '$set_name' (one of: $SETS): $line"
    [[ "$set_name" != onnx ]] || has_feature "${f[0]}" onnx || fail "$where: '${f[0]}' has no feature onnx, the rule would never be checked: $line"
  fi
  rules+="${f[0]} ${f[1]} ${f[2]} $set_name"$'\n'
done <"$POLICY"
[[ -n "$rules" ]] || fail "policy file $POLICY has no rules"

if [[ "$mode" == list ]]; then
  printf '%s' "$rules" | awk '{ print $1, $2, $3, ($4 == "*" ? "(every feature set)" : $4) }'
  exit 0
fi

crates=$(printf '%s' "$rules" | awk '{print $1}' | sort -u)
if [[ -n "$only" ]]; then
  IFS=, read -ra wanted <<<"${only:1:-1}"
  for w in "${wanted[@]}"; do
    printf '%s\n' "$crates" | grep -qxF -- "$w" || { echo "--only: no rules for crate '$w' in $POLICY" >&2; exit 2; }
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
echo "deps: ok ($((SECONDS - start)) s)"
