#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Liste „Download“ der Seite Model im verschachtelten niri gegen den Mock (tests/gui/lib.sh), Fassung 0.3.2:
#  1. Eine Silero-VAD-Datei mit falscher Prüfsumme (richtige Größe, Nullen) steht nicht als „Installed“ da, sondern
#     mit „Failed verification“ und dem Knopf „Download again“ (Lage-Log-ID model.download.silero-v5.1.2). Es wird nichts
#     gelöscht: die Datei ist nach dem Lauf unverändert da. Der Knopf wird nicht geklickt (das ginge ins Netz; der Ersatz
#     einer solchen Datei nach bestandener Prüfung prüft ein Unit-Test in src/gui/downloads.rs).
#  2. Ein Parakeet-Ordner in richtiger Größe steht in einer Fassung ohne ONNX (`--features onnx` fehlt) als „Not available“
#     mit dem Grund da, nicht als „Installed“, und hat weder Download- noch Use-Knopf. Mit ONNX entfällt diese Prüfung.
# Fixtures liegen im Datenordner des Harness (XDG_DATA_HOME zeigt in den Laufzeitordner), nie in Daniels Modellordner.
# Aufruf: model.sh BINARY [onnx|no-onnx]   (Vorgabe no-onnx = die Standardfassung)   Umgebung: LOGS (Screenshots und Logs)
set -u
BIN=$1
BUILD=${2:-no-onnx}
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
gui_up || exit 1
check() { # name, ist, soll
  if [ "$2" = "$3" ]; then echo "PASS  $1"; else echo "FAIL  $1 (got: $2, expected: $3)"; fail=$((fail + 1)); fi
}

models=$XDG_DATA_HOME/dictate/models
[[ $models == "$NESTED_DIR"/* ]] || { echo "FAIL  models dir outside the harness"; exit 1; }
python3 - "$models" "$GUI_ROOT/crates/dictate-models/src/lib.rs" <<'PY' || { echo "FAIL  fixtures"; exit 1; }
import os, re, sys
models, src = sys.argv[1], open(sys.argv[2]).read()
os.makedirs(os.path.join(models, "parakeet-tdt-0.6b-v3-int8"), exist_ok=True)
# Silero-VAD: richtige Größe, falscher Inhalt
vad = os.path.join(models, "ggml-silero-v5.1.2.bin")
with open(vad, "wb") as f:
    f.write(bytes(885098))
# Parakeet: dünn besetzte Dateien in den Größen des Katalogs (PARAKEET_FILES)
block = src[src.index("PARAKEET_FILES"):]
files = re.findall(r'name: "([^"]+)",.*?size: ([\d_]+),', block, re.S)[:4]
assert len(files) == 4, files
for name, size in files:
    with open(os.path.join(models, "parakeet-tdt-0.6b-v3-int8", name), "wb") as f:
        f.truncate(int(size.replace("_", "")))
PY
vad_before=$(sha256sum "$models/ggml-silero-v5.1.2.bin" | cut -d' ' -f1)

# Existing config without a download preference. Only the marker in this private model folder counts.
mkdir -p "$XDG_CONFIG_HOME/dictate"
printf 'language = "en"\n' > "$XDG_CONFIG_HOME/dictate/config.toml"
consent=$models/.allow-automatic-parakeet-fp32-download
if gui_start -- "$BIN" --page model; then
  gui_reveal model.automatic
  gscroll 5
  gshot "$LOGS/model-off.png"
  gclick_id model.automatic
  gui_waitfor '[[ -f $consent ]]' 3
  check "first click opts in" "$(cat "$consent")" yes
fi
gui_stop

if gui_start MOCK_MODELS_REAL=1 -- "$BIN" --page model; then
  gui_reveal model.automatic
  gscroll 5
  gshot "$LOGS/model-on.png"
  gclick_id model.automatic
  gui_waitfor '[[ ! -e $consent ]]' 3
  check "reopening reads the opt-in and a click turns it off" "$([[ ! -e $consent ]] && echo off)" off
  mkdir "$consent" || exit 1
  gclick_id model.automatic
  gui_target field.error
  rmdir "$consent" || exit 1
  gclick_id model.automatic
  gui_waitfor '[[ -f $consent ]]' 3
  check "a failed write left the switch off" "$(cat "$consent")" yes
  # Die Selbstprüfung (Silero sofort, Parakeet 670 MB aus Nullen) braucht einen Moment
  gui_waitfor '[[ -n $(gui_spot model.download.silero-v5.1.2) ]]' 15
  gui_reveal model.download.silero-v5.1.2
  sleep 1
  gshot "$LOGS/model-vad-mismatch.png"
  check "VAD with a wrong checksum offers Download again" "$([[ -n $(gui_spot model.download.silero-v5.1.2) ]] && echo yes || echo no)" yes
  gscroll 15
  gshot "$LOGS/model-bottom.png"
  if [ "$BUILD" = no-onnx ]; then
    check "Parakeet without ONNX has no download button" "$([[ -z $(gui_spot model.download.parakeet-tdt-0.6b-v3-int8) ]] && echo none || echo button)" none
  fi
  check "VAD file is untouched" "$(sha256sum "$models/ggml-silero-v5.1.2.bin" | cut -d' ' -f1)" "$vad_before"
fi
gui_stop

if [ "$BUILD" = onnx ]; then
  for state in auto cuda fallback; do
    if gui_start MOCK_PARAKEET="$state" -- "$BIN" --page model; then
      gui_reveal model.device.cuda
      gshot "$LOGS/model-parakeet-$state.png"
      if [ "$state" = auto ]; then
        gclick_id model.device.cuda
        gclick_id apply
        gui_waitfor 'grep -q parakeet_device "$MOCK_LOG"' 5
        check "Apply sends the NVIDIA preference" "$(python3 -c 'import json, sys
print(next((req["config"].get("parakeet_device") for req in map(json.loads, open(sys.argv[1])) if req["cmd"] == "set_config"), ""))' "$MOCK_LOG")" cuda
      fi
    fi
    gui_stop
  done
fi

echo "== $fail check(s) failed, screenshots: $LOGS/model-*.png =="
[ "$fail" -eq 0 ]
