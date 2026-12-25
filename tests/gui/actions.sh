#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# The window of `dictate-actions settings` in the nested niri: it shows what the old file says, saves to actions.toml alone,
# leaves the terminals of dictation where they are, shows a conflict instead of overwriting, can be used with the keyboard
# alone and in a narrow window, and shows no API key. Then the page Tools of dictate-settings, which opens it. What is the
# same in every window of a tool (a lost file, the AI settings) is tested in text.sh.
#
# Usage: tests/gui/actions.sh DICTATE_ACTIONS   (dictate-actions-settings and dictate-settings next to it; called by step gui
# of scripts/check.sh)
set -u
BIN=$1
SETTINGS=$(dirname "$BIN")/dictate-settings
WINDOW=dictate-actions-settings
GUI_APP=$WINDOW GUI_W=860 GUI_H=860
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
gui_up || exit 1

check() { if eval "$2"; then echo "PASS  $1"; else echo "FAIL  $1"; fail=$((fail + 1)); fi; }
CONF=$XDG_CONFIG_HOME/dictate
FILE=$CONF/actions.toml
KEY=sk-ant-PRIVATE-0123456789abcdef
mkdir -p "$CONF"
[[ $CONF == "$NESTED_DIR"/* ]] || { echo "FAIL  configuration outside the harness"; exit 1; }
focus() { awk '$2 == "focus" { f = $3 } END { print f }' "$GUI_LOG"; }
# in view; of a prompt that is higher than the page its beginning
in_view() { gui_spot "$1" | awk -v h="$GUI_H" '{ exit !($5 == "visible" || $4 > h - 150 && $2 >= 0 && $2 < h / 3) }'; }
# as an editor or another window does it: a new file under the name
replace() { printf 'schema_version = 2\n%s\n' "$1" >"$FILE.new" && mv "$FILE.new" "$FILE"; sleep 0.6; }
window() { nmsg -j windows | python3 -c 'import json, sys
print(*[w["pid"] for w in json.load(sys.stdin) if w.get("app_id") == sys.argv[1]])' "$WINDOW"; }
old_file() { # API_KEY_FILE
    printf '# mine\nlanguage = "de"\n[features]\nactions = true\n[ai]\npreset = "anthropic"\nprovider = "anthropic"\nmodel = "claude-haiku-5-5"\napi_key_file = "%s"\n[actions]\nmax_chars = 5000\nterminal_classes = ["foot", "mine"]\n' \
        "$1" >"$CONF/config.toml"
    cp "$CONF/config.toml" "$NESTED_DIR/old.toml"
}

# 1. The first save of somebody who has only the old file
old_file "~/no-such-key"
if gui_start -- "$BIN" settings; then
    gshot "$LOGS/actions-dark.png"
    gclick_id apply
    check "opens without changes, Apply does nothing" '[[ ! -e $FILE ]]'
    check "a provider in the cloud is named" '[[ $(gui_spot own.cloud) == *visible ]]'
    gclick_id own.model
    gtype claude-sonnet-5-5
    gkey ctrl+s
    gui_waitfor '[[ -s $FILE ]]' 5
    check "Ctrl+S saves the model as the own one of the actions" 'grep -q "^model = \"claude-sonnet-5-5\"" "$FILE"'
    check "the settings of the old file come along" 'grep -q "^enabled = true" "$FILE" && grep -q "^max_chars = 5000" "$FILE"'
    check "nothing that is not an action setting" '! grep -qE "terminal|provider|api_key|language" "$FILE"'
    check "actions.toml is private" '[[ $(stat -c %a "$FILE") == 600 ]]'
    check "no other file is written" 'cmp -s "$CONF/config.toml" "$NESTED_DIR/old.toml" && [[ ! -e $CONF/ai.toml && ! -e $CONF/dictate.toml ]]'

    # 2. The switch; then a change on disk while the user types, once of another setting and once of the same one
    gclick_id feature_switch
    gclick_id apply
    gui_waitfor 'grep -q "^enabled = false" "$FILE"' 5
    check "the switch is saved" 'grep -q "^enabled = false" "$FILE"'
    gclick_id own.model
    gtype -a
    replace $'enabled = true\nmax_chars = 700\n[ai]\nmodel = "claude-sonnet-5-5"'
    gtype b
    check "the field keeps the focus" '[[ $(focus) == own.model ]]'
    gkey ctrl+s
    sleep 0.5
    check "what was typed and what changed on disk are both saved" \
        'grep -q "sonnet-5-5-ab\"" "$FILE" && grep -q "^max_chars = 700" "$FILE" && grep -q "^enabled = true" "$FILE"'
    gclick_id feature_switch
    replace $'enabled = true\nmax_chars = 800'
    gclick_id apply
    sleep 0.5
    check "a switch and another setting on disk do not get in each other's way" 'grep -q "^enabled = false" "$FILE" && grep -q "^max_chars = 800" "$FILE"'
    gui_reveal prompts.explain && gclick_id prompts.explain
    gkey ctrl+a
    gtype mine
    replace $'enabled = false\nmax_chars = 800\n[prompts]\nexplain = "Theirs."'
    check "the same prompt changed on disk is shown as a conflict" '[[ $(gui_spot conflict.0.mine) == *visible ]]'
    gshot "$LOGS/actions-conflict.png"
    gkey ctrl+s
    check "nothing is saved while a conflict is open" 'grep -q "Theirs" "$FILE"'
    gclick_id conflict.0.mine
    gclick_id apply
    sleep 0.5
    check "Keep mine, then Apply saves what was typed" 'grep -q "^explain = \"mine\"" "$FILE"'
    gui_reveal prompts.explain.reset && gclick_id prompts.explain.reset
    gclick_id apply
    sleep 0.5
    check "a prompt back at its default leaves the file" '! grep -q explain "$FILE"'
    gscroll -100
    gclick_id own.open_ai
    sleep 0.5
    check "the way to the AI settings" '[[ $(gui_spot ai.model) == *visible ]]'
    gshot "$LOGS/actions-ai.png"
fi
gui_stop

# 3. Keyboard: from the first field to the buttons, always in view; then the same page in a narrow window, light
export GUI_PALETTE=light
gui_fixtures
replace $'enabled = true\n[ai]\nmodel = "m"\n[prompts]\nexplain = "Mine."'
if gui_start -- "$BIN" settings; then
    gshot "$LOGS/actions-light.png"
    # one key at a time: the window scrolls with the frame after the one that moved the focus
    hidden=""
    for _ in {1..40}; do
        gkey tab
        f=$(focus)
        [[ $f == - ]] || gui_waitfor 'in_view "$f"' 3 || hidden+=" $f"
        [[ $f == own.model ]] && gtype 2 # something to apply and to revert
        [[ $f == max_chars ]] && gshot "$LOGS/actions-focus.png"
        [[ $f == revert ]] && break
    done
    awk '$2 == "focus" && $3 != "-" { print $3 }' "$GUI_LOG" >"$NESTED_DIR/focus.txt"
    order() { grep -nx "$1" "$NESTED_DIR/focus.txt" | head -1 | cut -d: -f1; }
    last=0 sorted=1
    for id in tab.own tab.ai feature_switch own.open_ai own.model timeout_ms max_chars include_ai_modes prompts.explain prompts.explain.reset apply revert; do
        n=$(order "$id")
        [[ -n $n && $n -gt $last ]] || { sorted=0; echo "      $id comes at ${n:-no place}, after $last"; }
        last=${n:-$last}
    done
    check "Tab goes through the page from top to bottom and ends at the buttons" '((sorted))'
    check "the element with the focus is in view (hidden: ${hidden:-none})" '[[ -z $hidden ]]'
    for size in "420 640" "620 860"; do
        # shellcheck disable=SC2086
        gui_resize $size
        gscroll -100
        for part in 1 2 3 4 5 6; do
            gshot "$LOGS/actions-narrow-${size% *}-$part.png"
            gscroll 13
        done
        wide=$(awk -v w="$GUI_W" '$2 == "layout" && $4 != "gone" { x[$3] = $4 + $6 } $4 == "gone" { delete x[$3] } END { for (i in x) if (x[i] > w) print i }' "$GUI_LOG")
        check "at ${size/ /x} nothing sticks out (${wide:-none})" '[[ -z $wide ]]'
    done
fi
gui_stop
GUI_W=860 GUI_H=860

# 4. A key where its path belongs: not shown, not logged, and in no new file. The actions can be saved all the same
rm -f "$FILE" "$FILE.lock"
old_file "$KEY"
if gui_start -- "$BIN" settings; then
    gshot "$LOGS/actions-key.png"
    gclick_id feature_switch
    gclick_id apply
    gui_waitfor 'grep -qs "^enabled = false" "$FILE"' 5
    gshot "$LOGS/actions-key-applied.png"
    check "the actions are saved next to a key in the wrong place" 'grep -qs "^enabled = false" "$FILE"'
    check "no key in the log or in a new file" '! grep -rq PRIVATE "$GUI_LOG" "$NESTED_DIR"/*.log* && [[ $(grep -rl PRIVATE "$CONF") == "$CONF/config.toml" ]]'
    check "the old file stays as it is" 'cmp -s "$CONF/config.toml" "$NESTED_DIR/old.toml"'
fi
gui_stop

# 4b. A key in the place of both old models, then the file of the actions is gone: the narrow window has room for what it says
rm -f "$FILE" "$FILE.lock"
old_file "~/no-such-key"
sed -i "s|^model = .*|model = \"$KEY\"|; s|^max_chars|model = \"$KEY\"\n&|" "$CONF/config.toml"
cp "$CONF/config.toml" "$NESTED_DIR/old.toml"
said() { for size in "420 640" "860 860"; do
    # shellcheck disable=SC2086
    gui_resize $size
    gshot "$LOGS/actions-$1-$GUI_PALETTE-${size% *}.png"
    check "$1, $GUI_PALETTE, ${size/ /x}: the window says so, next to the page and Apply" \
        '[[ $(gui_spot notice) == *visible && $(gui_spot apply) == *visible && $(gui_spot tab.own) == *visible ]] && gui_spot notice | awk -v h="$GUI_H" "{ exit !(\$2 > h / 2) }"'
done; }
for palette in light dark; do
    export GUI_PALETTE=$palette
    gui_fixtures
    rm -f "$FILE" "$FILE.lock" "$CONF"/ai.toml*
    if gui_start -- "$BIN" settings; then
        said old-key
        gclick_id apply
        gui_waitfor '[[ -s $FILE && -s $CONF/ai.toml ]]' 5
        sleep 0.5
        check "Apply writes both files without the key" '[[ -s $FILE && -s $CONF/ai.toml && $(grep -rl PRIVATE "$CONF") == "$CONF/config.toml" ]]'
        check "nothing is left to say" '[[ -z $(gui_spot notice) || $(gui_spot notice) == *gone* ]]'
        check "no key in the log" '! grep -rq PRIVATE "$GUI_LOG" "$NESTED_DIR"/*.log*'
        rm -f "$FILE"
        sleep 0.6
        said lost
        gclick_id apply
        gui_waitfor '[[ -s $FILE ]]' 5
        check "Apply writes the lost file again" 'grep -q "^max_chars = 5000" "$FILE"'
        check "the old file stays as it is" 'cmp -s "$CONF/config.toml" "$NESTED_DIR/old.toml"'
    fi
    gui_stop
    GUI_W=860 GUI_H=860
done
# 4c. An old address that may hold a key: the actions can be saved, the AI settings only with another address
for palette in light dark; do
    export GUI_PALETTE=$palette
    gui_fixtures
    rm -f "$FILE" "$FILE.lock" "$CONF"/ai.toml*
    old_file "~/no-such-key"
    sed -i "s|^preset = .*|preset = \"custom\"|; s|^provider = .*|&\nendpoint = \"https://ai.example/v1?key=$KEY\"|" "$CONF/config.toml"
    cp "$CONF/config.toml" "$NESTED_DIR/old.toml"
    if gui_start -- "$BIN" settings; then
        said old-address
        gclick_id feature_switch
        gclick_id apply
        gui_waitfor '[[ -s $FILE ]]' 5
        check "the actions are saved, no ai.toml is made" 'grep -q "^enabled = false" "$FILE" && [[ ! -e $CONF/ai.toml ]]'
        gui_resize 420 640
        gclick_id tab.ai
        gclick_id apply
        sleep 0.5
        gshot "$LOGS/actions-old-address-ai-$palette.png"
        check "Apply without another address says what is missing" '[[ $(gui_spot status.error) == *visible && ! -e $CONF/ai.toml ]]'
        gui_resize 420 860 # the wheel turns in the middle of the window, which has to be on the page
        gui_reveal ai.endpoint
        gshot "$LOGS/actions-old-address-field-$palette.png"
        check "the field of the address is in view" '[[ $(gui_spot ai.endpoint) == *visible ]]'
        gclick_id ai.endpoint
        gtype https
        gkey "shift+;"
        gtype //new.example/v1
        gkey ctrl+s
        gui_waitfor '[[ -s $CONF/ai.toml ]]' 5
        gshot "$LOGS/actions-old-address-saved-$palette.png"
        check "the address that was entered is saved" 'grep -q "^endpoint = \"https://new.example/v1\"" "$CONF/ai.toml"'
        check "no key in the log or in a new file" '! grep -rq PRIVATE "$GUI_LOG" "$NESTED_DIR"/*.log* && [[ $(grep -rl PRIVATE "$CONF") == "$CONF/config.toml" ]]'
        check "the old file stays as it is" 'cmp -s "$CONF/config.toml" "$NESTED_DIR/old.toml"'
    fi
    gui_stop
    GUI_W=860 GUI_H=860
done
export GUI_PALETTE=light
gui_fixtures
rm -f "$CONF"/ai.toml*

# 5. The page Tools of dictate-settings: `--page actions` still leads there, and its button opens this window for the same files
GUI_APP=dictate-settings GUI_W=1180 GUI_H=860
rm -f "$FILE" "$FILE.lock"
old_file "~/no-such-key"
if gui_start -- "$SETTINGS" --page actions; then
    gshot "$LOGS/tools-light.png"
    check "nothing is missing" '[[ -z $(gui_spot actions.open.problem) ]]'
    gclick_id actions.open
    gui_waitfor '[[ -n $(window) ]]' 15
    pid=$(window)
    check "the button opens the window of dictate-actions" '[[ $pid =~ ^[0-9]+$ ]]'
    check "it edits the files that dictation reads" '[[ $(tr "\0" " " <"/proc/$pid/cmdline") == *"--config $CONF/config.toml " ]]'
    [[ $pid =~ ^[0-9]+$ ]] && kill -TERM "$pid"
    gui_waitfor '[[ -z $(window) ]]' 5
    gui_resize 820 560
    gshot "$LOGS/tools-small.png"
fi
gui_stop
GUI_W=1180 GUI_H=860
bare=$NESTED_DIR/bare
mkdir -p "$bare"
cp "$SETTINGS" "$bare/dictate-settings"
ln -s "$(command -v fc-match)" "$bare/fc-match"
export GUI_PALETTE=dark
gui_fixtures
if gui_start -- /usr/bin/env PATH="$bare" "$bare/dictate-settings" --page tools; then
    check "the page names the program that is missing" '[[ $(gui_spot actions.open.problem) == *visible ]]'
    gclick_id actions.open
    sleep 0.5
    check "and the button opens nothing" '[[ -z $(window) && $(gui_spot actions.open.problem) == *visible ]]'
    gshot "$LOGS/tools-missing.png"
fi
gui_stop
echo "== $fail check(s) failed, screenshots: $LOGS/actions-*.png, tools-*.png =="
[ "$fail" -eq 0 ]
