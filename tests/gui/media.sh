#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Schalter „Pause media while you dictate“ auf der Seite General im verschachtelten niri gegen den Mock (tests/gui/lib.sh), F2:
#  1. Der Schalter liegt unter der Sichtgrenze der Seite (gui_reveal scrollt hin).
#  2. Klick auf den Schalter, Apply -> `features.pause_media = false` kommt im set_config an.
#  3. Zweiter Klick, Apply -> wieder `true`.
# Klickziel aus dem Lage-Log des Fensters (lib.sh, src/gui/layout_log.rs). Baut niri, Mock und Fenster auch bei Abbruch ab.
# Aufruf: media.sh BINARY        Umgebung: LOGS (Screenshots und Logs)
set -u
BIN=$1
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
gui_up || exit 1
check() { # name, ist, soll
  if [ "$2" = "$3" ]; then echo "PASS  $1"; else echo "FAIL  $1 (got: $2, expected: $3)"; fail=$((fail + 1)); fi
}
mock() { python3 -c '
import json, sys
reqs = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
print(json.dumps(eval(sys.argv[2], {"reqs": reqs}), sort_keys=True))' "$MOCK_LOG" "$1" 2>/dev/null; }
n_cmd() { mock "len([r for r in reqs if r[\"cmd\"] == \"$1\"])" | tr -d '"'; }
last_pause() { mock '[r["config"]["features"].get("pause_media") for r in reqs if r["cmd"] == "set_config"][-1]'; }

if gui_start -- "$BIN" --page general; then
  gui_reveal general.pause_media
  gclick_id general.pause_media && sleep 0.4
  gshot "$LOGS/media-off.png"
  gclick_id apply
  gui_waitfor "[ \$(n_cmd set_config) -ge 1 ]" 5
  check "off: Apply sends features.pause_media = false" "$(last_pause)" false
  gui_reveal general.pause_media
  gclick_id general.pause_media && sleep 0.4
  gclick_id apply
  gui_waitfor "[ \$(n_cmd set_config) -ge 2 ]" 5
  check "on again: Apply sends features.pause_media = true" "$(last_pause)" true
fi
gui_stop

echo "== $fail check(s) failed, screenshots: $LOGS/media-*.png =="
[ "$fail" -eq 0 ]
