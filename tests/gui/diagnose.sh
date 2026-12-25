#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# The window of `dictate-diagnose settings` in the nested niri: it shows what the old file says, also while the diagnosis is off,
# saves to diagnose.toml alone, names a wrong ping target, shows a conflict instead of overwriting, can be used with the
# keyboard alone and in a narrow window, and shows no API key. Then its button on the page Tools of dictate-settings.
# What is the same in every window of a tool (a lost file, the AI settings) is tested in text.sh.
#
# Usage: tests/gui/diagnose.sh DICTATE_DIAGNOSE   (dictate-diagnose-settings and dictate-settings next to it; called by step gui
# of scripts/check.sh)
set -u
BIN=$1
SETTINGS=$(dirname "$BIN")/dictate-settings
TOOL=diagnose
WINDOW=dictate-diagnose-settings
GUI_APP=$WINDOW GUI_W=860 GUI_H=860
# shellcheck source=tool-lib.sh
source "$(dirname "$0")/tool-lib.sh"
old_file() { # API_KEY_FILE
    printf '# mine\nlanguage = "de"\n[ai]\npreset = "anthropic"\nprovider = "anthropic"\nmodel = "claude-haiku-5-5"\napi_key_file = "%s"\n[diagnose]\nrounds = 2\ntemp_log_dir = "/srv/logs"\n[[diagnose.ping_targets]]\nname = "gateway"\naddress = "192.0.2.1"\n' \
        "$1" >"$CONF/config.toml"
    cp "$CONF/config.toml" "$NESTED_DIR/old.toml"
}

# 1. The first save of somebody who has only the old file: the diagnosis is off, its fields can be used all the same
old_file "~/no-such-key"
if gui_start -- "$BIN" settings; then
    gshot "$LOGS/diagnose-dark.png"
    gclick_id apply
    check "opens without changes, Apply does nothing" '[[ ! -e $FILE ]]'
    gclick_id feature_switch
    gkey ctrl+s
    gui_waitfor '[[ -s $FILE ]]' 5
    check "the switch is saved" 'grep -q "^enabled = true" "$FILE"'
    check "the settings of the old file come along" 'grep -q "^rounds = 2" "$FILE" && grep -q "192.0.2.1" "$FILE"'
    check "nothing that is not a setting of the diagnosis" '! grep -qE "provider|api_key|language" "$FILE"'
    gui_waitfor 'grep -q "\"reload\"" "$MOCK_LOG"' 5
    check "dictation is told to read again" 'grep -q "\"reload\"" "$MOCK_LOG"'
    check "diagnose.toml is private" '[[ $(stat -c %a "$FILE") == 600 ]]'
    check "no other file is written" 'cmp -s "$CONF/config.toml" "$NESTED_DIR/old.toml" && [[ ! -e $CONF/ai.toml && ! -e $CONF/dictate.toml ]]'
    gui_reveal own.model
    check "a provider in the cloud is named" '[[ $(gui_spot own.cloud) == *visible ]]'
    gshot "$LOGS/diagnose-ai.png"
    gclick_id own.model
    gtype claude-opus-5-5
    gkey ctrl+s
    gui_waitfor 'grep -q claude-opus "$FILE"' 5
    check "the model is saved as the own one of the diagnosis" 'grep -q "^model = \"claude-opus-5-5\"" "$FILE" && [[ ! -e $CONF/ai.toml ]]'

    # 2. The ping targets
    gui_reveal ping_targets.add && gclick_id ping_targets.add
    gui_reveal "ping_targets[1].name" && gclick_id "ping_targets[1].name"
    gtype -bad
    gkey tab
    gtype nas.example.org
    gkey ctrl+s
    sleep 0.5
    check "a target with a wrong name is not saved" '! grep -q nas.example "$FILE"'
    gshot "$LOGS/diagnose-refused.png"
    gscroll -100
    check "the refused field is out of sight" '[[ $(gui_spot "ping_targets[1].name") == *hidden ]]'
    gkey ctrl+s
    gui_waitfor '[[ $(gui_spot "ping_targets[1].name") == *visible ]]' 3
    check "a refused save scrolls to the field" '[[ $(gui_spot "ping_targets[1].name") == *visible && $(gui_spot field.error) == *visible ]]'
    gclick_id "ping_targets[1].name"
    gkey ctrl+a
    gtype nas
    gkey ctrl+s
    gui_waitfor 'grep -q nas.example "$FILE"' 5
    check "a new target is saved" 'grep -q "\"nas\"" "$FILE" && grep -q nas.example.org "$FILE"'
    gclick_id "ping_targets[0].remove"
    gkey ctrl+s
    gui_waitfor '! grep -q gateway "$FILE"' 5
    check "Remove takes out the target of that row" '! grep -q gateway "$FILE" && grep -q nas.example.org "$FILE"'

    # 3. The same setting changed on disk while the user edits it
    gui_reveal temp_log_dir && gclick_id temp_log_dir
    gkey ctrl+a
    gkey right
    gtype -mine
    replace $'enabled = true\ntemp_log_dir = "/srv/theirs"'
    check "the same setting changed on disk is shown as a conflict" '[[ $(gui_spot conflict.0.mine) == *visible ]]'
    gshot "$LOGS/diagnose-conflict.png"
    gkey ctrl+s
    check "nothing is saved while a conflict is open" 'grep -q /srv/theirs "$FILE"'
    gclick_id conflict.0.mine
    gclick_id apply
    gui_waitfor 'grep -q /srv/logs-mine "$FILE"' 5
    check "Keep mine, then Apply saves what was typed" 'grep -q /srv/logs-mine "$FILE"'
fi
gui_stop

# 4. Keyboard: from the first field to the buttons, always in view; then the same page in a narrow window, light
export GUI_PALETTE=light
gui_fixtures
replace $'pseudonymize = false\nping_targets = [{name = "nas", address = "nas.example.org"}]\n[ai]\nmodel = "m"'
if gui_start -- "$BIN" settings; then
    gshot "$LOGS/diagnose-light.png"
    at_focus() {
        [[ $1 == own.model ]] && gtype 2 # something to apply and to revert
        [[ $1 == "ping_targets[0].name" ]] && gshot "$LOGS/diagnose-focus.png"
    }
    tab_through tab.own tab.ai feature_switch own.open_ai own.model timeout_ms report_kib rounds.1 temp_log_dir "ping_targets[0].name" \
        "ping_targets[0].address" "ping_targets[0].remove" ping_targets.add pseudonymize boot_hint apply revert
    narrow 9
fi
gui_stop
GUI_W=860 GUI_H=860

# 5. A key where its path belongs: not shown, not logged, and in no new file. The diagnosis can be saved all the same
rm -f "$FILE" "$FILE.lock"
old_file "$KEY"
if gui_start -- "$BIN" settings; then
    gclick_id feature_switch
    gclick_id apply
    gui_waitfor 'grep -qs "^enabled = true" "$FILE"' 5
    gshot "$LOGS/diagnose-key.png"
    check "the diagnosis is saved next to a key in the wrong place" 'grep -qs "^enabled = true" "$FILE"'
    no_key_leaks
fi
gui_stop

# 6. The page Tools of dictate-settings: `--page diagnose` still leads there, and its button opens this window
GUI_APP=dictate-settings GUI_W=1180 GUI_H=860
rm -f "$FILE" "$FILE.lock"
old_file "~/no-such-key"
if gui_start -- "$SETTINGS" --page diagnose; then
    gshot "$LOGS/tools-diagnose.png"
    opens_from_tools
fi
gui_stop
echo "== $fail check(s) failed, screenshots: $LOGS/diagnose-*.png, tools-diagnose.png =="
[ "$fail" -eq 0 ]
