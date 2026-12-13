#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Profiles page in nested niri against the mock daemon (tests/gui/lib.sh), E5:
#  1. Sets a per-profile speech model path via layout-log target `profiles.model` and applies -> `profiles[0].model`
#     reaches `set_config` while `profiles[1].model` stays empty.
#  2. Clicks `profiles.model_clear` ("Use global") and applies -> `profiles[0].model` resets to `""`.
#  3. Switches to the second profile (`profiles.select.1`), sets a model path there, applies -> `profiles[1].model`
#     reaches `set_config`.
# Call: profiles.sh BINARY   Env: LOGS (screenshots and logs)
set -u
BIN=$1
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
gui_up || exit 1
check() { # name, got, expected
  if [ "$2" = "$3" ]; then echo "PASS  $1"; else echo "FAIL  $1 (got: $2, expected: $3)"; fail=$((fail + 1)); fi
}
mock() { python3 -c '
import json, os, sys
reqs = [json.loads(l) for l in open(sys.argv[1]) if l.strip()] if os.path.exists(sys.argv[1]) else []
print(json.dumps(eval(sys.argv[2], {"reqs": reqs}), sort_keys=True))' "$MOCK_LOG" "$1" 2>/dev/null; }
n_cmd() { local n; n=$(mock "len([r for r in reqs if r[\"cmd\"] == \"$1\"])" | tr -d '"'); echo "${n:-0}"; }
last_models() { mock '[[p["name"], p.get("model", "")] for p in [r["config"]["profiles"] for r in reqs if r["cmd"] == "set_config"][-1]]'; }

if gui_start -- "$BIN" --page profiles; then
  # 1. Set a model path on profile 0 ("terminal")
  gui_reveal profiles.model
  gclick_id profiles.model && sleep 0.2
  gtype ggml-small.bin
  gkey tab
  sleep 0.3
  gshot "$LOGS/profiles-model-set.png"
  gclick_id apply
  gui_waitfor "[ \$(n_cmd set_config) -ge 1 ]" 5
  check "set model on profile 0: Apply sends profiles[0].model" "$(last_models)" '[["terminal", "ggml-small.bin"], ["mail", ""]]'

  # 2. Reset profile 0 back to global model via "Use global"
  gui_reveal profiles.model_clear
  gclick_id profiles.model_clear && sleep 0.3
  gclick_id apply
  gui_waitfor "[ \$(n_cmd set_config) -ge 2 ]" 5
  check "clear model on profile 0: Apply resets profiles[0].model to empty" "$(last_models)" '[["terminal", ""], ["mail", ""]]'

  # 3. Switch to profile 1 ("mail") and set a model path there
  gui_reveal profiles.select.1
  gclick_id profiles.select.1 && sleep 0.3
  gui_reveal profiles.model
  gclick_id profiles.model && sleep 0.2
  gtype parakeet-cpu
  gkey tab
  sleep 0.3
  gshot "$LOGS/profiles-mail-model.png"
  gclick_id apply
  gui_waitfor "[ \$(n_cmd set_config) -ge 3 ]" 5
  check "set model on profile 1: Apply sends profiles[1].model" "$(last_models)" '[["terminal", ""], ["mail", "parakeet-cpu"]]'
fi
gui_stop

echo "== $fail check(s) failed, screenshots: $LOGS/profiles-*.png =="
[ "$fail" -eq 0 ]
