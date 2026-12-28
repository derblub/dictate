#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Tests of scripts/check-deps.sh (run by the step `deps` of scripts/check.sh before the real check, also in CI).
#
# Generates a small workspace of path crates in a temporary folder (no registry, works offline), copies the script
# under test into its `scripts/` and runs it against one policy file per case. Each case plants one way the step could
# pass falsely (review of PR #68: S1 malformed rules, S2 missing or empty policy, S3 edges behind a feature or through
# another member; review of block 4: packages outside an allow list, among them a dev-dependency; review of block 8, N8:
# a build-dependency of a crate without an allow list) or is a control. Prints one line per case; exit 1 if any case fails.
#
# Usage: tests/deps/run.sh [script]   (default scripts/check-deps.sh; another script shows which cases it would miss)
set -euo pipefail

repo=$(cd "$(dirname "$0")/../.." && pwd)
script=$(realpath -- "${1:-$repo/scripts/check-deps.sh}")
fx=$(mktemp -d "${TMPDIR:-/tmp}/dictate-deps-test.XXXXXX")
trap 'rm -rf -- "$fx"' EXIT

# crate name, [dependencies] lines, [features] lines, [dev-dependencies] lines (optional), [build-dependencies] lines
# (optional)
crate() {
  mkdir -p "$fx/$1/src"
  : >"$fx/$1/src/lib.rs"
  printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2021"\npublish = false\n\n[dependencies]\n%s\n\n[features]\n%s\n\n[dev-dependencies]\n%s\n\n[build-dependencies]\n%s\n' \
    "$1" "$2" "$3" "${4:-}" "${5:-}" >"$fx/$1/Cargo.toml"
}
# a: q only behind the feature `extra` (neither default nor onnx)
crate a 'q = { path = "../q", optional = true }' 'extra = ["dep:q"]'
# b turns on the feature f of p, which pulls r; c uses p without features and reaches r only in the workspace build
crate b 'p = { path = "../p", features = ["f"] }' ''
crate c 'p = { path = "../p" }' ''
# d: q only behind its feature onnx
crate d 'q = { path = "../q", optional = true }' 'onnx = ["dep:q"]'
# e: p as a normal dependency (r behind p only in the workspace build, where b turns on f), q only for its tests
crate e 'p = { path = "../p" }' '' 'q = { path = "../q" }'
# f: q only for its build script, r only for its tests (no allow list: build edges count, dev edges do not)
crate f '' '' 'r = { path = "../r" }' 'q = { path = "../q" }'
crate p 'r = { path = "../r", optional = true }' 'f = ["dep:r"]'
# The overlay must not reach AI configuration through another crate.
crate dictate-settings 'bridge = { path = "../bridge" }' ''
crate dictate-ui 'bridge = { path = "../bridge" }' ''
crate bridge 'dictate-ai-config = { path = "../dictate-ai-config" }' ''
crate dictate-ai-config '' ''
crate q '' ''
crate r '' ''
printf '[workspace]\nresolver = "2"\nmembers = ["a", "b", "c", "d", "e", "f", "p", "q", "r", "dictate-ui", "dictate-settings", "bridge", "dictate-ai-config"]\n' >"$fx/Cargo.toml"
# same toolchain as the repository (rustup has no default toolchain in CI, the folder lies outside the repository)
cp -- "$repo/rust-toolchain.toml" "$fx/"
mkdir -p "$fx/scripts"
cp -- "$script" "$fx/scripts/check-deps.sh"
(cd "$fx" && cargo generate-lockfile --offline --quiet)

failed=0
# name, expected exit code, expected text in the output ("" = any), policy text, [extra argument]
case_() {
  local name=$1 want_rc=$2 want_text=$3 policy=$4 rc=0 out
  shift 4
  printf '%s\n' "$policy" >"$fx/policy.txt"
  out=$(cd "$fx" && DICTATE_DEPS_POLICY="$fx/policy.txt" scripts/check-deps.sh "$@" 2>&1) || rc=$?
  if [[ $rc -eq $want_rc && ( -z "$want_text" || "$out" == *"$want_text"* ) ]]; then
    echo "ok      $name"
  else
    echo "FAILED  $name: exit $rc (want $want_rc), output: $(head -2 <<<"$out" | tr '\n' ' ')"
    failed=1
  fi
}
# a missing policy needs its own call (no file is written)
missing_policy() {
  local rc=0 out
  out=$(cd "$fx" && DICTATE_DEPS_POLICY="$fx/nowhere/policy.txt" scripts/check-deps.sh 2>&1) || rc=$?
  if [[ $rc -eq 1 && "$out" == *"missing or unreadable"* ]]; then echo "ok      S2 missing policy file"; else
    echo "FAILED  S2 missing policy file: exit $rc (want 1), output: $(head -2 <<<"$out" | tr '\n' ' ')"
    failed=1
  fi
}

case_ "overlay: indirect AI configuration dependency" 1 "dictate-ui links dictate-ai-config" \
  "$(awk '$1 == "dictate-ui" && $2 == "deny" && $3 == "dictate-ai-config"' "$repo/scripts/deps-policy.txt")"

case_ "settings: indirect AI configuration dependency" 1 "dictate-settings links dictate-ai-config" \
  "$(awk '$1 == "dictate-settings" && $2 == "deny" && $3 == "dictate-ai-config"' "$repo/scripts/deps-policy.txt")"

# controls: a real edge fails, the sets are exact, a clean policy passes
case_ "control: direct edge fails" 1 "feature set: no-default" 'b deny p'
case_ "control: glob matches" 1 "b links r" 'b deny [r-z]'
case_ "control: clean policy passes" 0 "deps: ok" $'# comment line\nb deny a\nc deny a'
case_ "control: --list prints the rules" 0 "c deny a (every feature set)" 'c deny a' --list
# S1: malformed rules are errors, never skipped
case_ "S1 comment after a rule" 1 "comment must be on its own line" 'b deny p  # until block 11'
case_ "S1 unknown feature set" 1 "unknown feature set 'nodefault'" 'b deny p nodefault'
case_ "S1 unknown verb" 1 "unknown verb 'Deny'" 'b Deny p'
case_ "S1 too few fields" 1 "got 2 fields" 'b deny'
case_ "S1 too many fields" 1 "got 5 fields" 'b deny p default more'
case_ "S1 crate is no workspace member" 1 "is not a workspace member" 'zz deny p'
case_ "S1 onnx rule for a crate without onnx" 1 "has no feature onnx" 'b deny p onnx'
# S2: no rules is an error
missing_policy
case_ "S2 policy without rules" 1 "has no rules" '# only a comment'
case_ "S2 --only with a crate without rules" 2 "no rules for crate 'zz'" 'b deny a' --only zz
# S3: edges behind other features and through other members
case_ "S3 edge behind a non-default feature" 1 "a links q (rule: a deny q; feature set: all-features)" 'a deny q'
case_ "S3 edge switched on by another member" 1 "c links r (rule: c deny r; feature set: workspace)" 'c deny r'
case_ "S3 onnx set means the onnx feature" 1 "feature set: onnx" 'd deny q onnx'
case_ "S3 a rule holds only in its set" 0 "deps: ok" 'd deny q no-default'
# build edges (review of block 8, N8): a build script runs at build time, so a crate without an allow list may not
# reach a denied package through it; dev edges stay allowed there (tests are not linked into the program)
case_ "N8 a build-dependency is checked" 1 "f links q (rule: f deny q; feature set: no-default)" 'f deny q'
case_ "N8 a dev-dependency is not checked without an allow list" 0 "deps: ok" 'f deny r'
# allow lists (review of block 4, S1): a crate with one allow rule links only listed packages, its tests included
case_ "allow: everything listed passes" 0 "deps: ok" $'e allow p\ne allow q\ne allow r workspace'
case_ "allow: --list prints allow rules" 0 "e allow p (every feature set)" 'e allow p' --list
case_ "allow: unknown feature set" 1 "unknown feature set 'nodefault'" 'e allow p nodefault'
case_ "allow: an unlisted direct dependency fails" 1 "e links p (not in the allow list of e; feature set: no-default)" $'e allow q\ne allow r'
case_ "allow: an unlisted dev-dependency fails" 1 "e links q (not in the allow list of e; feature set: no-default)" $'e allow p\ne allow r'
case_ "allow: an unlisted package behind an allowed one fails" 1 "e links r (not in the allow list of e; feature set: workspace)" $'e allow p\ne allow q'
case_ "allow: an allow rule holds only in its set" 1 "e links r (not in the allow list of e; feature set: workspace)" $'e allow p\ne allow q\ne allow r default'
case_ "allow: deny rules still hold next to an allow list" 1 "e links q (rule: e deny q; feature set: no-default)" $'e allow p\ne allow q\ne allow r\ne deny q'

# deny-src (review of PR #104, N6): checks non-test, non-comment Rust sources under src/
cat >"$fx/q/src/lib.rs" <<'RS'
// std::net::TcpStream in a line comment does not count
/* std::fs::read in a block comment does not count */
pub fn ok() -> &'static str { "https://example.invalid" }

#[cfg(test)]
mod tests {
    #[test]
    fn uses_fs_in_tests_only() {
        let _ = std::fs::read("ignored");
    }
}
RS
case_ "deny-src: comments and #[cfg(test)] mod tests pass" 0 "deps: ok" $'q deny-src std::net\nq deny-src std::fs'
case_ "deny-src: --list prints source rules" 0 "q deny-src std::net (source)" 'q deny-src std::net' --list
case_ "deny-src: feature set is rejected" 1 "takes no feature set" 'q deny-src std::net default'
cat >"$fx/r/src/lib.rs" <<'RS'
pub fn leak() {
    let _ = std::net::TcpStream::connect("127.0.0.1:80");
}
RS
case_ "deny-src: planted std::net fails with named rule" 1 "r source r/src/lib.rs:2 uses std::net (rule: r deny-src std::net)" 'r deny-src std::net'
cat >"$fx/r/src/lib.rs" <<'RS'
pub fn leak() {
    let _ = std::fs::read("/etc/passwd");
}
RS
case_ "deny-src: planted std::fs fails with named rule" 1 "r source r/src/lib.rs:2 uses std::fs (rule: r deny-src std::fs)" 'r deny-src std::fs'
# code after the test module is scanned (review of block 10b-1, N2); braces in strings and chars of the module do not end it
cat >"$fx/r/src/lib.rs" <<'RS'
pub fn ok() {}

#[cfg(test)]
mod tests {
    #[test]
    fn braces_in_literals() {
        let _ = ("}", '}', r#"}"#, "{ \" }");
        let _ = std::fs::read("ignored");
    }
}

pub fn leak() {
    let _ = std::fs::read("/etc/passwd");
}
RS
case_ "deny-src: planted std::fs after the test module fails" 1 "r source r/src/lib.rs:13 uses std::fs (rule: r deny-src std::fs)" 'r deny-src std::fs'
# a test module in a file of its own (`#[cfg(test)] mod tests;`, as `dictate-palette` has): the file is not scanned, the code
# after the declaration is, and a `tests.rs` that nothing declares as a test module is scanned like any other file
cat >"$fx/r/src/lib.rs" <<'RS'
pub fn ok() {}

#[cfg(test)]
mod tests;

pub fn fine() {}
RS
cat >"$fx/r/src/tests.rs" <<'RS'
#[test]
fn uses_fs_in_tests_only() {
    let _ = std::fs::read("ignored");
}
RS
case_ "deny-src: a test module in a file of its own passes" 0 "deps: ok" 'r deny-src std::fs'
cat >"$fx/r/src/lib.rs" <<'RS'
pub fn ok() {}

#[cfg(test)]
mod tests;

pub fn leak() {
    let _ = std::fs::read("/etc/passwd");
}
RS
case_ "deny-src: code after mod tests; is scanned" 1 "r source r/src/lib.rs:7 uses std::fs (rule: r deny-src std::fs)" 'r deny-src std::fs'
cat >"$fx/r/src/lib.rs" <<'RS'
pub fn ok() {}

mod tests;
RS
case_ "deny-src: a tests.rs that is no test module is scanned" 1 "r source r/src/tests.rs:3 uses std::fs (rule: r deny-src std::fs)" 'r deny-src std::fs'
rm -f "$fx/r/src/tests.rs"
: >"$fx/r/src/lib.rs"

[[ $failed -eq 0 ]] || { echo "FAILED: tests/deps/run.sh" >&2; exit 1; }
echo "deps tests: ok"
