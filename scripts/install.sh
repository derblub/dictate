#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Installs the sixteen programs of dictate from this checkout with one feature set: dictate, dictate-ui, dictate-hotkey,
# dictate-settings, dictate-text, dictate-text-settings, dictate-actions, dictate-actions-settings, dictate-actions-panel, dictate-palette, dictate-palette-settings, dictate-palette-panel, dictate-diagnose, dictate-diagnose-settings, dictate-diagnose-panel and
# dictate-model-download, into ~/.cargo/bin (or the folder of CARGO_INSTALL_ROOT or --root).
#
#   scripts/install.sh [--cuda [--onnx] | --cpu] [--dry-run] [-- <more arguments for cargo install>]
#
#   --cuda     default: Whisper on the GPU (the default features of the packages)
#   --onnx     with --cuda: Parakeet as well (`--features onnx`, needs the system library ONNX Runtime)
#   --cpu      no CUDA, with the ONNX engine (Parakeet): `--no-default-features --features onnx`
#   --dry-run  print the sixteen commands and run nothing
#
# `dictate`, `dictate-settings` and `dictate-model-download` read the model catalogue of `dictate-models`, which the features
# `cuda` and `onnx` shape (the default model, the engines that count as available). They must get the same features, or the
# settings window and the daemon disagree about the default model and the availability of Parakeet, and the download of the
# fp32 encoder does not match the engine. This script is the one place that
# says so; `dictate-ui`, `dictate-hotkey`, `dictate-text`, `dictate-text-settings`, `dictate-actions`, `dictate-actions-settings`, `dictate-actions-panel`, `dictate-palette`, `dictate-palette-settings`, `dictate-palette-panel`, `dictate-diagnose`, `dictate-diagnose-settings` and `dictate-diagnose-panel` have no such features and always install
# as they are.
# Every package is installed with --locked. One `cargo install --path .` installs only `dictate`.

set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

variant=cuda
onnx=0
dry_run=0
while (($#)); do
    case $1 in
        --cuda) variant=cuda ;;
        --cpu) variant=cpu ;;
        --onnx) onnx=1 ;;
        --dry-run) dry_run=1 ;;
        --help | -h)
            sed -n '5,14p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        --)
            shift
            break
            ;;
        *)
            echo "install.sh: unknown argument '$1' (try --help)" >&2
            exit 2
            ;;
    esac
    shift
done
extra=("$@")

if [[ $variant == cpu && $onnx == 1 ]]; then
    echo "install.sh: --onnx is for --cuda; --cpu already has the ONNX engine" >&2
    exit 2
fi
features=()
if [[ $variant == cpu ]]; then
    features=(--no-default-features --features onnx)
elif ((onnx)); then
    features=(--features onnx)
fi

# Package directory, then whether it takes the feature set.
run() {
    local dir=$1 with_features=$2
    local cmd=(cargo install --path "$dir" --locked)
    if [[ $with_features == yes ]]; then
        cmd+=("${features[@]}")
    fi
    cmd+=("${extra[@]}")
    if ((dry_run)); then
        printf '%q ' "${cmd[@]}"
        printf '\n'
    else
        "${cmd[@]}"
    fi
}

run . yes
run crates/dictate-ui no
run crates/dictate-hotkey no
run crates/dictate-settings yes
run crates/dictate-text no
run crates/dictate-text-settings no
run crates/dictate-actions no
run crates/dictate-actions-settings no
run crates/dictate-actions-panel no
run crates/dictate-palette no
run crates/dictate-palette-settings no
run crates/dictate-palette-panel no
run crates/dictate-diagnose no
run crates/dictate-diagnose-settings no
run crates/dictate-diagnose-panel no
run crates/dictate-model-download yes

if ((!dry_run)); then
    cat <<'NOTICE'
install.sh: done.
After an update, restart dictate.service once before the first use of the new command palette: the daemon then moves the
counts of frequent picks to the palette's own folder (see CHANGELOG.md). Units of the programs are copied as the README says.
NOTICE
fi
