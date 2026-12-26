#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Writes what a GitHub release carries for the AUR recipes: the source of one commit as dictate-VERSION.tar.gz, and for each
# recipe under packaging/aur/ a list of checksums (dictate.sha256, dictate-cpu.sha256, dictate-tools.sha256; `sha256sum -c`
# reads them). VERSION is the one in Cargo.toml of that commit. The same commit gives the same bytes with the same versions of git
# and gzip. Used by .github/workflows/release.yml and by scripts/aur-build.sh, so CI runs it on every pull request.
#
#     scripts/release-source.sh OUTDIR [COMMIT] [EXPECTED_TAG]
#
# With EXPECTED_TAG (for example v0.4.0) it ends with 1 unless the tag belongs to VERSION.
set -euo pipefail

if [[ $# -lt 1 || $# -gt 3 || $1 == -* ]]; then
    sed -n 's/^#     //p' "$0" >&2
    exit 2
fi
mkdir -p "$1"
out=$(cd "$1" && pwd)
commit=${2:-HEAD}
tag=${3:-}
cd "$(dirname "$0")/.."

version=$(git show "$commit:Cargo.toml" | sed -n 's/^version = "\(.*\)"$/\1/p' | head -n 1)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "FAILED: no version in Cargo.toml of $commit" >&2; exit 1; }
if [[ -n $tag && $tag != "v$version" ]]; then
    echo "FAILED: the tag is $tag, but Cargo.toml says $version" >&2
    exit 1
fi

tarball=dictate-$version.tar.gz
git archive --format=tar --prefix="dictate-$version/" "$commit" | gzip -9n >"$out/$tarball"
for recipe in dictate dictate-cpu dictate-tools; do
    (cd "$out" && sha256sum "$tarball") >"$out/$recipe.sha256"
done
echo "$out/$tarball"
