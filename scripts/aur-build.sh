#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds one recipe under packaging/aur/ as makepkg does for a user, from the committed state of this repository, and checks the
# packages. Runs as root in a fresh container archlinux:latest (CI: job `packages`), never on a machine that is in use: it installs
# packages. Publishes nothing.
#
#     scripts/aur-build.sh [--nocheck] [--released] [--out DIR] dictate|dictate-cpu|dictate-tools
#
# --nocheck   leave out check() of the recipe (the unit tests)
# --released  build the source that the recipe pins instead of this repository
# --out DIR   copy the packages and the log there
#
# Locally, with DIR for the results (the log shows no contents of the machine):
#     docker run --rm --cpus=4 -v "$PWD":/repo:ro -v DIR:/out archlinux:latest /repo/scripts/aur-build.sh --out /out dictate-tools
# In a git worktree, clone it first (git clone --local . DIR2) and mount the clone. CMAKE_CUDA_ARCHITECTURES (docker run -e) and
# MAKEFLAGS reach the build.
set -euo pipefail

usage() { sed -n '/^#     scripts/,/^# --out/s/^# \{0,5\}//p' "$0" >&2; exit 2; }
check=() released=0 out=
while [[ $# -gt 0 ]]; do
    case $1 in
        --nocheck) check=(--nocheck) ;;
        --released) released=1 ;;
        --out) out=${2:?--out needs a folder}; shift ;;
        dictate | dictate-cpu | dictate-tools) break ;;
        *) usage ;;
    esac
    shift
done
[[ $# -eq 1 ]] || usage
recipe=$1

fail() { echo "FAILED: $*" >&2; exit 1; }
[[ -f /etc/arch-release ]] || fail "not an Arch Linux container"
[[ -f /.dockerenv || -f /run/.containerenv ]] || fail "not a container"
[[ $(id -u) -eq 0 ]] || fail "needs root (container only)"
repo=$(cd "$(dirname "$0")/.." && pwd)
case $recipe in
    dictate) files=$repo/packaging/aur names=(dictate) ;;
    dictate-cpu) files=$repo/packaging/aur/dictate-cpu names=(dictate-cpu) ;;
    dictate-tools) files=$repo/packaging/aur/dictate-tools names=(dictate-text dictate-actions dictate-palette dictate-diagnose) ;;
esac

step() { printf '\n== %s (%s s)\n' "$*" "$SECONDS"; }

step "packages for the build"
pacman -Syu --noconfirm --needed base-devel git namcap sudo desktop-file-utils >/dev/null
id builder &>/dev/null || useradd -m builder
echo "builder ALL=(ALL) NOPASSWD: ALL" >/etc/sudoers.d/builder

# The repository may belong to another user, as in CI
export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=safe.directory GIT_CONFIG_VALUE_0="$repo"
build=/build/$recipe
rm -rf "$build"
mkdir -p "$build"
find "$files" -maxdepth 1 -type f -exec cp -t "$build" {} +
if ((!released)); then
    # makepkg takes a source file that is there instead of loading it; only the checksum differs from the recipe
    "$repo/scripts/release-source.sh" /build/source
    cp /build/source/*.tar.gz "$build/"
    sum=$(cut -d' ' -f1 "/build/source/$recipe.sha256")
    sed -i "s/^sha256sums=.*/sha256sums=('$sum')/" "$build/PKGBUILD"
    diff "$files/PKGBUILD" "$build/PKGBUILD" || true
fi
chown -R builder: /build
cd "$build"

step ".SRCINFO"
sums() { sed -nE "s/^[[:space:]]*sha256sums ?= ?\(?'?([0-9a-f]{64}|SKIP).*/\1/p" "$1"; }
[[ $(sums "$files/PKGBUILD") == "$(sums "$files/.SRCINFO")" ]] || fail ".SRCINFO has another checksum than PKGBUILD"
sudo -u builder makepkg --printsrcinfo >/tmp/srcinfo
diff <(grep -v sha256sums "$files/.SRCINFO") <(grep -v sha256sums /tmp/srcinfo) || fail ".SRCINFO is not the output of makepkg --printsrcinfo"

step "makepkg"
log=/build/$recipe.log
rc=0
sudo -u builder --preserve-env=CMAKE_CUDA_ARCHITECTURES,MAKEFLAGS,CARGO_BUILD_JOBS makepkg -s --noconfirm "${check[@]}" &>"$log" || rc=$?
[[ -z $out ]] || cp "$log" "$out/"
((rc == 0)) || { tail -n 60 "$log"; fail "makepkg ended with $rc"; }
grep -E '^(test result|warning: excluded|==> WARNING)' "$log" | sort | uniq -c | sort -rn | head -n 20 || true

mapfile -t packages < <(sudo -u builder makepkg --packagelist | grep -v -- '-debug-')
[[ ${#packages[@]} -eq ${#names[@]} ]] || fail "expected ${#names[@]} packages, got ${#packages[@]}"
[[ -z $out ]] || cp "${packages[@]}" "$out/"

declare -A owner=()
for i in "${!packages[@]}"; do
    pkg=${packages[$i]}
    name=$(pacman -Qqp "$pkg")
    step "$name"
    namcap "$pkg" || true
    mapfile -t list < <(bsdtar -tf "$pkg" | grep -v '/$' | grep -v '^\.')
    printf '%s\n' "${list[@]}" | grep -v '^usr/share/licenses/'
    for f in "${list[@]}"; do
        [[ -z ${owner[$f]:-} ]] || fail "$f is in ${owner[$f]} and in $name"
        owner[$f]=$name
    done
    if printf '%s\n' "${list[@]}" | grep -v '^usr/share/licenses/' | grep -iE 'cuda|nvidia|onnxruntime|ai\.toml'; then fail "$name has a file that it must not have"; fi
    for f in LICENSE NOTICE THIRD-PARTY-LICENSES.txt licenses/; do
        printf '%s\n' "${list[@]}" | grep -q "^usr/share/licenses/$name/$f" || fail "$name lacks $f"
    done
    dir=$(mktemp -d)
    bsdtar -xf "$pkg" -C "$dir"
    # A unit starts and pulls in only what the package itself has
    for unit in "$dir"/usr/lib/systemd/user/*; do
        while read -r word; do
            [[ -e $dir/usr/lib/systemd/user/$word ]] || fail "${unit##*/} of $name names $word, which is not in the package"
        done < <(sed -nE 's/^(Wants|Requires|BindsTo|Also)=//p' "$unit" | tr ' ' '\n' | grep '^dictate')
        while read -r program; do
            [[ -x $dir$program ]] || fail "${unit##*/} of $name starts $program, which is not in the package"
        done < <(sed -nE 's/^ExecStart=([^ ]+).*/\1/p' "$unit")
    done
    for f in "$dir"/usr/share/applications/*; do
        desktop-file-validate "$f"
        program=$(sed -nE 's/^Exec=([^ ]+).*/\1/p' "$f")
        [[ -x $dir/usr/bin/$program ]] || fail "${f##*/} starts $program, which is not in the package"
    done
    for f in "$dir"/usr/bin/*; do
        needed=$(readelf -d "$f" | sed -n 's/.*NEEDED.*\[\(.*\)\]/\1/p' | tr '\n' ' ')
        echo "${f##*/}: $needed"
        if [[ $recipe != dictate && $needed =~ (cuda|cublas|cudnn|nvidia) ]]; then fail "${f##*/} needs CUDA"; fi
        if [[ $recipe == dictate-tools && $needed =~ onnxruntime ]]; then fail "${f##*/} needs ONNX Runtime"; fi
        if grep -qa "/build/$recipe/src" "$f"; then fail "${f##*/} has the folder of the build in it"; fi
    done
    rm -rf "$dir"
done

# The tools need dictation, which this recipe does not build: leave the check of that one dependency out
step "installation"
assume=()
if [[ $recipe == dictate-tools ]]; then
    sudo -u builder makepkg --printsrcinfo | sed -nE 's/^\tdepends = ([a-z0-9-]+).*/\1/p' | sort -u | grep -v '^dictate' |
        xargs pacman -S --noconfirm --needed --asdeps >/dev/null
    assume=(--assume-installed "dictate=$(sed -n 's/^pkgver=//p' PKGBUILD)")
fi
pacman -U --noconfirm "${assume[@]}" "${packages[@]}"
for f in "${!owner[@]}"; do
    [[ $f == usr/bin/* ]] || continue
    if ldd "/$f" | grep 'not found'; then fail "/$f lacks a library"; fi
done
units=()
for f in "${!owner[@]}"; do [[ $f != usr/lib/systemd/user/* ]] || units+=("/$f"); done
# A container has no session, and verify asks for its runtime directory
said=$(XDG_RUNTIME_DIR=$(mktemp -d) systemd-analyze verify --user "${units[@]}" 2>&1) || fail "systemd-analyze verify: $said"
[[ -z $said ]] || fail "systemd-analyze verify: $said"
step "done"
