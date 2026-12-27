#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# The page AI of dictate-settings in the nested niri: the switch of dictation, and the button that opens the window of
# dictate-text for the same files. It shows what that window has saved, says what is missing when the program is not installed,
# sends no AI setting to dictation, can be used with the keyboard alone and shows no API key. The daemon is the mock.
#
# Usage: tests/gui/ai.sh DICTATE_SETTINGS   (dictate-text and dictate-text-settings next to it; called by step gui of
# scripts/check.sh)
set -u
BIN=$1
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
gui_up || exit 1

check() { if eval "$2"; then echo "PASS  $1"; else echo "FAIL  $1"; fail=$((fail + 1)); fi; }
CONF=$XDG_CONFIG_HOME/dictate
KEY=sk-ant-PRIVATE-$$-$RANDOM$RANDOM
OTHER=dictate-text-settings
mkdir -p "$CONF"
printf "%s\n" "$KEY" >"$NESTED_DIR/key" # for grep -f, which does not name it in its own arguments
[[ $CONF == "$NESTED_DIR"/* ]] || { echo "FAIL  configuration outside the harness"; exit 1; }
focus() { awk '$1 == "dictate-settings:" && $2 == "focus" { f = $3 } END { print f }' "$GUI_LOG"; }
other() { nmsg -j windows | python3 -c 'import json, sys
print(*[w["pid"] for w in json.load(sys.stdin) if w.get("app_id") == sys.argv[1]])' "$OTHER"; }
old_file() { printf '[features]\nai = false\n[ai]\npreset = "%s"\nprovider = "%s"\napi_key_file = "%s"\n' "$1" "$1" "$KEY" >"$CONF/config.toml"; }

# 1. The switch, and the way to the other window
old_file ollama
cp "$CONF/config.toml" "$NESTED_DIR/old.toml"
if gui_start -- "$BIN" --page ai; then
    gshot "$LOGS/ai-dark.png"
    check "nothing is missing" '[[ -z $(gui_spot ai.open.problem) ]]'
    gclick_id feature_switch
    gclick_id apply
    gui_waitfor 'grep -q "\"set_config\"" "$MOCK_LOG"' 5
    check "Apply sends the switch and no AI setting" \
        '[[ $(python3 -c "import json, sys; print(*[sorted(r[\"config\"]) for r in map(json.loads, open(sys.argv[1])) if r[\"cmd\"] == \"set_config\"])" "$MOCK_LOG") == "['"'features'"']" ]]'
    gclick_id ai.open
    gui_waitfor '[[ -n $(other) ]]' 15
    pid=$(other)
    check "the button opens the window of dictate-text" '[[ $pid =~ ^[0-9]+$ ]]'
    check "it edits the files that dictation reads" '[[ $(tr "\0" " " <"/proc/$pid/cmdline") == *"--config $CONF/config.toml " ]]'
    check "no key in the list of processes" '! ps -eo args | grep -qFf "$NESTED_DIR/key"'
    sleep 1
    gshot "$LOGS/ai-two-windows.png"
    kill -TERM "$pid"
    gui_waitfor '[[ -z $(other) ]]' 5
    sleep 0.5
    check "an end with an error is reported" '[[ $(gui_spot ai.open.problem) == *visible ]]'

    # without the daemon the window reads the files itself: what the other window has saved appears when that one closes
    kill -TERM -- "-$GUI_MOCK_PID"
    sleep 3
    check "a local server has no notice about a provider" '[[ $(gui_spot ai.cloud) =~ ^(gone)?$ ]]'
    gclick_id ai.open
    gui_waitfor '[[ -n $(other) ]]' 15
    printf 'schema_version = 2\npreset = "anthropic"\nprovider = "anthropic"\n' >"$CONF/ai.toml"
    pid=$(other)
    [[ -n $pid ]] && kill -TERM "$pid"
    gui_waitfor '[[ $(gui_spot ai.cloud) == *visible ]]' 5
    check "the provider that was saved there is shown" '[[ $(gui_spot ai.cloud) == *visible ]]'
    gshot "$LOGS/ai-cloud-offline.png"
    check "the old file is unchanged" 'cmp -s "$CONF/config.toml" "$NESTED_DIR/old.toml"'
fi
gui_stop
gui_waitfor '[[ -z $(other) ]]' 5
rm -f "$CONF/ai.toml"

# 2. Keyboard, light, and the smallest window
export GUI_PALETTE=light
gui_fixtures
if gui_start MOCK_CLOUD=1 -- "$BIN" --page ai; then
    gshot "$LOGS/ai-light.png"
    gclick_id nav:about
    gclick_id nav:ai
    for _ in {1..17}; do gkey tab; done # 14 pages in the sidebar, then the page
    awk '$1 == "dictate-settings:" && $2 == "focus" && $3 != "-" && $3 !~ /^nav:/ { print $3 }' "$GUI_LOG" >"$NESTED_DIR/focus.txt"
    check "after the sidebar Tab goes to the switch, then to the button ($(tr '\n' ' ' <"$NESTED_DIR/focus.txt"))" \
        '[[ $(head -2 "$NESTED_DIR/focus.txt" | tr "\n" " ") == "feature_switch ai.open " ]]'
    for _ in {1..20}; do
        [[ $(focus) == ai.open ]] && break
        gkey tab
    done
    gshot "$LOGS/ai-focus.png"
    gkey space
    gui_waitfor '[[ -n $(other) ]]' 15
    check "the space key opens the window" '[[ -n $(other) ]]'
    pid=$(other)
    [[ -n $pid ]] && kill -TERM "$pid"
    gui_waitfor '[[ -z $(other) ]]' 5
    gui_resize 820 560
    gshot "$LOGS/ai-small.png"
    # 48 px margin on the right
    check "the text of the page ends inside the smallest window" '[[ $(gui_spot ai.cloud | awk "{ print (\$1 + \$3 <= 773) }") == 1 ]]'
    gui_reveal ai.open
    check "the button is reachable in the smallest window" '[[ $(gui_spot ai.open) == *visible ]]'
    gshot "$LOGS/ai-small-2.png"
fi
gui_stop
GUI_W=1180 GUI_H=860

# 3. Without the program: a copy of the window in a folder of its own, and nothing but fontconfig in PATH
bare=$NESTED_DIR/bare
mkdir -p "$bare"
cp "$BIN" "$bare/dictate-settings"
cp "$(dirname "$BIN")/dictate" "$bare/dictate"
ln -s "$(command -v fc-match)" "$bare/fc-match"
if gui_start -- /usr/bin/env PATH="$bare" "$bare/dictate-settings" --page ai; then
    check "the page says that the program is missing" '[[ $(gui_spot ai.open.problem) == *visible ]]'
    gclick_id ai.open
    sleep 0.5
    check "and the button opens nothing" '[[ -z $(other) && $(gui_spot ai.open.problem) == *visible ]]'
    gshot "$LOGS/ai-missing.png"
    # installed meanwhile
    cp "$(dirname "$BIN")/dictate-text" "$(dirname "$BIN")/$OTHER" "$bare/"
    gclick_id ai.open
    gui_waitfor '[[ -n $(other) ]]' 15
    check "it opens after the program has been installed" '[[ -n $(other) ]]'
fi
gui_stop
gui_waitfor '[[ -z $(other) ]]' 5

check "no key in a log" '! grep -qsFf "$NESTED_DIR/key" "$NESTED_DIR"/*.log*'
echo "== $fail check(s) failed, screenshots: $LOGS/ai-*.png =="
[ "$fail" -eq 0 ]
