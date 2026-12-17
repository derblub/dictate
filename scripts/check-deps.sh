#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Step `deps` of scripts/check.sh: no workspace crate links a package that scripts/deps-policy.txt forbids for it.
#
# For each crate of the policy and each feature set (no default features, default, `--features onnx`; a set the crate has
# no feature for is skipped) it runs `cargo tree --offline --locked -e normal -p <crate> --prefix none --format {p}`,
# looks at every package of the result and, at the first forbidden one, prints crate, feature set, rule and the path
# from `cargo tree -i <package>`. Reads only the lock file and the local registry cache, builds nothing (a few seconds).
#
# Usage:
#   scripts/check-deps.sh                 check every rule
#   scripts/check-deps.sh --list          print the rules
#   scripts/check-deps.sh --only a,b      only the rules of these crates
#   DICTATE_DEPS_POLICY=file              another policy file (the tests of this script use it)
set -euo pipefail

cd "$(dirname "$0")/.."
POLICY="${DICTATE_DEPS_POLICY:-scripts/deps-policy.txt}"

rules() { grep -Ev '^[[:space:]]*(#|$)' "$POLICY"; }

case "${1:-}" in
  "") only="" ;;
  --list) rules; exit 0 ;;
  --only)
    [[ $# -eq 2 && -n "$2" ]] || { echo "--only needs a comma separated list of crates" >&2; exit 2; }
    only=",$2,"
    ;;
  *) echo "Usage: scripts/check-deps.sh [--list | --only crate,crate]" >&2; exit 2 ;;
esac

# Does the package declare the feature? (`cargo tree --features x` is an error for a package without it.)
has_feature() {
  cargo metadata --offline --locked --no-default-features --no-deps --format-version 1 |
    python3 -c 'import json, sys; name, feat = sys.argv[1:3]; sys.exit(0 if any(name == p["name"] and feat in p["features"] for p in json.load(sys.stdin)["packages"]) else 1)' "$1" "$2"
}

# set name -> cargo flags
flags_of() {
  case "$1" in
    no-default) echo "--no-default-features" ;;
    default) echo "" ;;
    onnx) echo "--features onnx" ;;
  esac
}

start=$SECONDS
status=0
for crate in $(rules | awk '{print $1}' | sort -u); do
  [[ -z "$only" || "$only" == *",$crate,"* ]] || continue
  for set in no-default default onnx; do
    [[ "$set" != onnx ]] || has_feature "$crate" onnx || continue
    # shellcheck disable=SC2046  # the flags are one or two words on purpose
    tree=$(cargo tree --offline --locked -e normal -p "$crate" --prefix none --format '{p}' $(flags_of "$set")) || {
      echo "FAILED: cargo tree for $crate ($set) did not run" >&2
      exit 1
    }
    # first line is the crate itself; the other lines are packages ("name vX.Y.Z (source)"), duplicates folded
    packages=$(printf '%s\n' "$tree" | tail -n +2 | awk '{print $1}' | sort -u)
    while read -r rule_crate verb pattern rule_set; do
      [[ "$rule_crate" == "$crate" && "$verb" == deny ]] || continue
      [[ -z "${rule_set:-}" || "$rule_set" == "$set" ]] || continue
      # shellcheck disable=SC2254  # the pattern is a shell pattern on purpose
      while read -r package; do
        case "$package" in
          $pattern)
            echo "FAILED: $crate links $package (rule: deny $pattern${rule_set:+ in $rule_set}; feature set: $set)" >&2
            # shellcheck disable=SC2046
            cargo tree --offline --locked -e normal -p "$crate" -i "$package" $(flags_of "$set") 2>&1 | head -20 >&2 || true
            status=1
            break 2
            ;;
        esac
      done <<<"$packages"
    done < <(rules)
    [[ $status -eq 0 ]] || exit 1
  done
done
echo "deps: ok ($((SECONDS - start)) s)"
