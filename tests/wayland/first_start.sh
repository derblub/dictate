# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Geführter Erststart (E3a): fehlendes Modell/Silero-VAD im Overlay (einmalig anklickbar) sowie Mod+E und Mod+Shift+E.
# Wird von tests/wayland/run.sh vor logout.sh eingebunden.

settings_calls() { grep -c '^dictate-settings \[--page\] \[model\]$' "$FAKE_LOG" 2>/dev/null || echo 0; }
more_settings() { (($(settings_calls) > $1)); }

touch "$D/model_missing"
restart_ui first-start || bad "first start: restart dictate-ui"
focus dictate-test-target

check "first start: overlay shows missing-model hint" nested_wait 5 grep -q 'model hint: shown' "$UI_LOG"
check "first start: overlay visible" nested_wait 3 overlay_up
check "first start: overlay takes clicks" nested_wait 3 grep -q 'overlay: input region whole surface' "$UI_LOG"

c0=$(clicks)
sc0=$(settings_calls)
nclick "$OX" "$OY"
check "first start: click opens dictate-settings --page model" nested_wait 5 more_settings "$sc0"
check "first start: click logged" grep -q 'model hint: clicked' "$UI_LOG"
sleep 0.3
check "first start: click did not reach window below" test "$(clicks)" -eq "$c0"
nested_wait 5 overlay_down
check "first start: input region empty again" grep -q 'overlay: input region empty' "$UI_LOG"

sc1=$(settings_calls)
echo 1 >"$KEYS"
press alt+e
check "first start: Mod+E opens dictate-settings --page model" nested_wait 5 more_settings "$sc1"
echo 0 >"$KEYS"
nested_wait 5 overlay_down

sc2=$(settings_calls)
press shift+alt+e
check "first start: Mod+Shift+E opens dictate-settings --page model" nested_wait 5 more_settings "$sc2"
nested_wait 5 overlay_down

rm -f "$D/model_missing"
restart_ui first-start-done || bad "first start: restore dictate-ui"
