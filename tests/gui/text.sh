#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# The window of `dictate-text settings` in the nested niri: it opens without changes, saves to ai.toml and never to the old
# file, follows a change on disk without taking what is being typed, waits with a conflict for the user, can be used with
# the keyboard alone and in a narrow window, and shows no API key. Dictation and dictate-text are the mock.
#
# Usage: tests/gui/text.sh DICTATE_TEXT   (dictate-text-settings next to it; called by step gui of scripts/check.sh)
set -u
BIN=$1
GUI_APP=dictate-text-settings GUI_W=860 GUI_H=860
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
gui_up || exit 1

check() { if eval "$2"; then echo "PASS  $1"; else echo "FAIL  $1"; fail=$((fail + 1)); fi; }
CONF=$XDG_CONFIG_HOME/dictate
AI=$CONF/ai.toml
KEY=sk-ant-PRIVATE-0123456789abcdef
mkdir -p "$CONF"
[[ $CONF == "$NESTED_DIR"/* ]] || { echo "FAIL  configuration outside the harness"; exit 1; }
focus() { awk '$2 == "focus" { f = $3 } END { print f }' "$GUI_LOG"; }
# as an editor or another window does it: a new file under the name
replace() { printf 'schema_version = 2\n%s\n' "$1" >"$AI.new" && mv "$AI.new" "$AI"; sleep 0.6; }
open_window() { gui_start -- "$BIN" settings; }
# what the nested session holds in PRIMARY and in the clipboard, one line each
selections() {
    local which
    for which in --primary --no-newline; do WAYLAND_DISPLAY=$NESTED_NIRI_WL timeout 3 wl-paste --no-newline "$which" 2>/dev/null; echo; done
}

nested_spawn text-mock python3 "$GUI_HERE/mock_daemon.py" "$NESTED_RT/dictate-text.sock" "$NESTED_DIR/text-mock.jsonl" 18766
nested_wait 5 test -S "$NESTED_RT/dictate-text.sock" || { echo "FAIL  mock of dictate-text did not start"; exit 1; }

# 1. The first save of somebody who has only the old file
printf '# mine\n[ai]\npreset = "anthropic"\nprovider = "anthropic"\napi_key_file = "~/no-such-key"\n' >"$CONF/config.toml"
cp "$CONF/config.toml" "$NESTED_DIR/old.toml"
if open_window; then
    gshot "$LOGS/text-dark.png"
    gclick_id apply
    check "opens without changes, Apply does nothing" '[[ ! -e $AI ]]'
    asked() { grep -c '"ai_models"' "$NESTED_DIR/text-mock.jsonl" 2>/dev/null; }
    check "opening the window does not ask for the models" '[[ $(asked) != [1-9]* ]]'
    gclick_id ai.model.list
    sleep 0.5
    gshot "$LOGS/text-models-off.png"
    check "with AI off, opening the list does not ask a provider in the cloud" '[[ $(asked) != [1-9]* ]]'
    gkey escape
    gclick_id ai.model
    gtype claude-sonnet-5-5
    gkey ctrl+s
    gui_waitfor '[[ -s $AI ]]' 5
    check "Ctrl+S saves the model to ai.toml" 'grep -q "^model = \"claude-sonnet-5-5\"" "$AI" && grep -q "no-such-key" "$AI"'
    check "ai.toml is private" '[[ $(stat -c %a "$AI") == 600 ]]'
    check "the old file stays as it is" 'cmp -s "$CONF/config.toml" "$NESTED_DIR/old.toml"'
    gui_waitfor 'grep -q "\"reload\"" "$MOCK_LOG"' 5
    check "dictation is told to read again" 'grep -q "\"reload\"" "$MOCK_LOG"'

    # 2. A change on disk while the user types: another setting first, then the same one
    gclick_id ai.model
    gtype -a
    replace $'preset = "anthropic"\nprovider = "anthropic"\napi_key_file = "~/no-such-key"\nmodel = "claude-sonnet-5-5"\nformality = "formal"'
    gtype b
    check "the field keeps the focus" '[[ $(focus) == ai.model ]]'
    gkey ctrl+s
    sleep 0.5
    check "what was typed and what changed on disk are both saved" 'grep -q "sonnet-5-5-ab\"" "$AI" && grep -q "formality = \"formal\"" "$AI"'
    gtype c
    replace $'preset = "anthropic"\nprovider = "anthropic"\nmodel = "claude-haiku-5-5"\nformality = "formal"'
    gtype d
    check "the same setting changed on disk is shown as a conflict" '[[ $(gui_spot conflict.0.mine) == *visible ]]'
    check "the field keeps the focus in a conflict" '[[ $(focus) == ai.model ]]'
    gshot "$LOGS/text-conflict.png"
    gkey ctrl+s
    gclick_id apply
    check "nothing is saved while a conflict is open" 'grep -q "claude-haiku-5-5" "$AI"'
    gclick_id conflict.0.mine
    gclick_id apply
    sleep 0.5
    check "Keep mine, then Apply saves what was typed" 'grep -q "sonnet-5-5-abcd\"" "$AI"'
    gclick_id ai.model
    gtype x
    replace $'preset = "anthropic"\nprovider = "anthropic"\nmodel = "claude-haiku-5-5"'
    gclick_id conflict.0.disk
    gclick_id apply
    check "Take the one on disk leaves nothing to save" '[[ $(gui_spot conflict.0.disk) == gone ]] && grep -q "claude-haiku-5-5" "$AI"'

    # the file disappears: a notice, nothing on the page is emptied, and Apply writes it again
    rm "$AI"
    gui_waitfor '[[ $(gui_spot notice) == *visible ]]' 5
    check "a deleted ai.toml is reported" '[[ $(gui_spot notice) == *visible && ! -e $AI ]]'
    gshot "$LOGS/text-lost.png"
    gclick_id apply
    gui_waitfor '[[ -s $AI && $(gui_spot notice) == gone ]]' 5
    check "Apply writes the shown settings again" 'grep -q "claude-haiku-5-5" "$AI" && [[ $(gui_spot notice) == gone ]]'

    # 3a. A server on this machine is asked when the list is opened, not before
    replace $'preset = "ollama"\nprovider = "ollama"'
    check "a new server alone does not ask for the models" '[[ $(asked) != [1-9]* ]]'
    gui_reveal ai.model.list && gclick_id ai.model.list
    gui_waitfor '[[ $(asked) == 1 ]]' 5
    sleep 0.5
    gshot "$LOGS/text-models.png"
    check "opening the list asks once" '[[ $(asked) == 1 ]]'
    gkey escape

    # 3. The test runs through dictate-text, which is told the configuration; with AI off nothing is sent
    gui_reveal test.input && gclick_id test.input && gtype hello && gui_reveal test
    check "with AI off, the page says so before the button is pressed" 'grep -q "layout test\.off " "$GUI_LOG" && ! grep -q "layout test\.on " "$GUI_LOG"'
    gclick_id test
    sleep 0.8
    gshot "$LOGS/text-test-off.png"
    check "with AI off, the test sends nothing" '! grep -q "\"ai_test\"" "$NESTED_DIR/text-mock.jsonl"'
    printf '\n[features]\nai = true\n' >>"$CONF/config.toml"
    sleep 0.6
    check "with AI on, the page says where the text goes" 'grep -q "layout test\.on " "$GUI_LOG"'
    gui_reveal test && gclick_id test
    gui_waitfor 'grep -q "\"ai_test\"" "$NESTED_DIR/text-mock.jsonl"' 5
    check "the test goes to dictate-text with the configuration" 'grep "\"ai_test\"" "$NESTED_DIR/text-mock.jsonl" | grep -q "$CONF/config.toml"'
    sleep 0.8
    gshot "$LOGS/text-test.png"
fi
gui_stop

# 4. Keyboard: from the first field to the buttons, always in view; then the same page in a narrow window, light
export GUI_PALETTE=light
gui_fixtures
replace $'preset = "openai"\nprovider = "openai"\nmodel = "m"\nmodes = { mine = "Do it." }'
printf 'schema_version = 2\n[ai]\nmodel = "claude-haiku-5-5"\n' >"$CONF/diagnose.toml"
if open_window; then
    gshot "$LOGS/text-light.png"
    gclick_id ai.model
    gtype 2
    for _ in {1..20}; do
        gkey tab
        [[ $(focus) == mode.0.open ]] && break
    done
    gshot "$LOGS/text-focus.png"
    gkey space
    check "a prompt opens with the keyboard" '[[ -n $(gui_spot mode.0.prompt) && $(focus) == mode.0.open ]]'
    # one key at a time: the window scrolls with the frame after the one that moved the focus
    hidden=""
    for _ in {1..60}; do
        gkey tab
        f=$(focus)
        [[ $f == - ]] || gui_waitfor '[[ $(gui_spot "$f") == *visible ]]' 3 || hidden+=" $f"
        [[ $f == revert ]] && break
    done
    awk '$2 == "focus" && $3 != "-" { print $3 }' "$GUI_LOG" >"$NESTED_DIR/focus.txt"
    order() { grep -nx "$1" "$NESTED_DIR/focus.txt" | head -1 | cut -d: -f1; }
    last=0 sorted=1
    for id in ai.model own.model mode.0.name mode.0.open mode.0.remove mode.0.prompt test.input apply revert; do
        n=$(order "$id")
        [[ -n $n && $n -gt $last ]] || { sorted=0; echo "      $id comes at ${n:-no place}, after $last"; }
        last=${n:-$last}
    done
    check "Tab goes through the page from top to bottom and ends at the buttons" '((sorted))'
    check "the element with the focus is in view (hidden: ${hidden:-none})" '[[ -z $hidden ]]'
    for size in "420 640" "620 860"; do
        # shellcheck disable=SC2086
        gui_resize $size
        wide=$(awk -v w="$GUI_W" '$2 == "layout" && $4 != "gone" { x[$3] = $4 + $6 } $4 == "gone" { delete x[$3] } END { for (i in x) if (x[i] > w) print i }' "$GUI_LOG")
        check "at ${size/ /x} nothing sticks out (${wide:-none})" '[[ -z $wide ]]'
        gscroll -100
        gshot "$LOGS/text-narrow-${size% *}.png"
        gscroll 18
        gshot "$LOGS/text-narrow-${size% *}-2.png"
    done
fi
gui_stop
GUI_W=860 GUI_H=860

# 5. A key where its path belongs: not shown, not logged, and not saved anywhere
rm -f "$AI" "$AI.lock" "$CONF/diagnose.toml"
printf '[ai]\npreset = "anthropic"\nprovider = "anthropic"\napi_key_file = "%s"\n' "$KEY" >"$CONF/config.toml"
if open_window; then
    gshot "$LOGS/text-key.png"
    gclick_id ai.model
    gtype claude-opus-5-5
    gkey ctrl+s
    sleep 0.5
    check "a key in place of a path stops the save" '[[ ! -e $AI && $(gui_spot status.error) == *visible ]]'
    gshot "$LOGS/text-key-refused.png"
    check "no key in the log or in a new file" '! grep -rq PRIVATE "$GUI_LOG" "$NESTED_DIR"/*.log* "$NESTED_DIR/text-mock.jsonl" && [[ $(grep -rl PRIVATE "$CONF") == "$CONF/config.toml" ]]'
fi
gui_stop

# 6. The key typed into the field, with a file that names another one: dots at once, and gone after the refused save
rm -f "$AI" "$AI.lock"
printf '[ai]\npreset = "anthropic"\nprovider = "anthropic"\napi_key_file = "~/no-such-key"\n' >"$CONF/config.toml"
if open_window; then
    check "no core dump of the window" '[[ $(awk "/^Max core file size/ { print \$5, \$6 }" "/proc/$GUI_PID/limits") == "0 0" ]]'
    gclick_id ai.api_key_file
    gkey ctrl+a
    gtype sk-ant-typedmark-0123456789 # nkeys has no capital letters
    gshot "$LOGS/text-key-typed.png"
    # cut and undo gave the key to PRIMARY, from which the text actions read; undo goes back to what stood for a second
    gkey ctrl+a
    sleep 1.3
    for key in ctrl+c ctrl+x ctrl+z; do gkey "$key"; done
    check "cut, copy and undo give a typed key to no selection" '! selections | grep -q typedmark'
    gkey ctrl+a
    gtype sk-ant-typedmark-0123456789
    sleep 1.3
    gkey ctrl+s
    sleep 0.5
    check "a typed key stops the save" '[[ ! -e $AI && $(gui_spot status.error) == *visible ]]'
    gshot "$LOGS/text-key-typed-refused.png"
    for key in ctrl+z ctrl+a ctrl+c; do gkey "$key"; done
    check "after the refused save only the saved path can be copied" '[[ $(selections) == $'"'"'~/no-such-key\n~/no-such-key'"'"' ]]'
    check "a typed key is in no log and in no file" '! grep -rq typedmark "$GUI_LOG" "$NESTED_DIR"/*.log* "$CONF"'
fi
gui_stop

# 7. The key pasted behind the path that stands there, and one in the field of the model: neither shown in the first case nor saved
rm -f "$AI" "$AI.lock"
printf '[ai]\npreset = "openai"\nprovider = "openai"\nmodel = "m"\napi_key_file = "/run/openai"\n' >"$CONF/config.toml"
if open_window; then
    gclick_id ai.api_key_file
    gkey end
    printf %s "$KEY" | WAYLAND_DISPLAY=$NESTED_NIRI_WL wl-copy
    gkey ctrl+v
    gshot "$LOGS/text-key-behind-path.png"
    for which in "" --primary; do printf neutral | WAYLAND_DISPLAY=$NESTED_NIRI_WL wl-copy $which; done
    gkey ctrl+a
    sleep 1.3
    for key in ctrl+c ctrl+x ctrl+z; do gkey "$key"; done
    check "a key behind a path goes to no selection" '[[ $(selections) == $'"'"'neutral\nneutral'"'"' ]]'
    printf %s "/run/openai$KEY" | WAYLAND_DISPLAY=$NESTED_NIRI_WL wl-copy
    gkey ctrl+a
    gkey ctrl+v
    gkey ctrl+s
    sleep 0.5
    check "a key behind a path stops the save" '[[ ! -e $AI && $(gui_spot status.error) == *visible ]]'
    gshot "$LOGS/text-key-behind-path-refused.png"
    gclick_id ai.model
    gkey ctrl+a
    printf %s "$KEY" | WAYLAND_DISPLAY=$NESTED_NIRI_WL wl-copy
    gkey ctrl+v
    gkey ctrl+s
    sleep 0.5
    check "a key in the field of the model stops the save" '[[ ! -e $AI && $(gui_spot status.error) == *visible ]]'
    gshot "$LOGS/text-key-model.png"
    check "neither key is in a log or a file" '! grep -rq PRIVATE "$GUI_LOG" "$NESTED_DIR"/*.log* "$NESTED_DIR/text-mock.jsonl" "$CONF"'
fi
gui_stop
echo "== $fail check(s) failed, screenshots: $LOGS/text-*.png =="
[ "$fail" -eq 0 ]
