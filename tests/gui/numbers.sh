#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Switch "Write spoken numbers as digits" on the page Voice commands in the nested niri against the mock (tests/gui/lib.sh),
# review S9 of PR #81 (its own switch, also with voice commands off):
#  1. gui_reveal scrolls to the switch.
#  2. Click, Apply -> `features.format_numbers = false` arrives in set_config, `voice_commands` unchanged.
#  3. Second click, Apply -> `true` again.
# Click target from the window's layout log (lib.sh, src/gui/layout_log.rs). Tears down niri, mock and window also on abort.
# Usage: numbers.sh BINARY        Environment: LOGS (screenshots and logs)
set -u
BIN=$1
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
gui_up || exit 1
check() { # name, actual, expected
  if [ "$2" = "$3" ]; then echo "PASS  $1"; else echo "FAIL  $1 (got: $2, expected: $3)"; fail=$((fail + 1)); fi
}
mock() { python3 -c '
import json, sys
reqs = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
print(json.dumps(eval(sys.argv[2], {"reqs": reqs}), sort_keys=True))' "$MOCK_LOG" "$1" 2>/dev/null; }
n_cmd() { mock "len([r for r in reqs if r[\"cmd\"] == \"$1\"])" | tr -d '"'; }
last_feature() { mock "[r[\"config\"][\"features\"].get(\"$1\") for r in reqs if r[\"cmd\"] == \"set_config\"][-1]"; }

if gui_start -- "$BIN" --page voice; then
  gui_reveal commands.format_numbers
  gclick_id commands.format_numbers && sleep 0.4
  gshot "$LOGS/numbers-off.png"
  gclick_id apply
  gui_waitfor "[ \$(n_cmd set_config) -ge 1 ]" 5
  check "off: Apply sends features.format_numbers = false" "$(last_feature format_numbers)" false
  check "off: voice commands stay on" "$(last_feature voice_commands)" true
  gui_reveal commands.format_numbers
  gclick_id commands.format_numbers && sleep 0.4
  gclick_id apply
  gui_waitfor "[ \$(n_cmd set_config) -ge 2 ]" 5
  check "on again: Apply sends features.format_numbers = true" "$(last_feature format_numbers)" true
fi
gui_stop

echo "== $fail check(s) failed, screenshots: $LOGS/numbers-*.png =="
[ "$fail" -eq 0 ]
