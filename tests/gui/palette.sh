#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# The window of `dictate-palette settings` in the nested niri: it shows what the old file says, saves to palette.toml alone, shows a
# conflict instead of overwriting, asks dictate-palette (the mock) to read the apps again and to forget the picks, can be used
# with the keyboard alone and in a narrow window, and shows no API key. Then its button on the page Tools of dictate-settings.
# What is the same in every window of a tool (a lost file, the AI settings) is tested in text.sh.
#
# Usage: tests/gui/palette.sh DICTATE_PALETTE   (dictate-palette-settings and dictate-settings next to it; called by step gui
# of scripts/check.sh)
set -u
BIN=$1
SETTINGS=$(dirname "$BIN")/dictate-settings
TOOL=palette
WINDOW=dictate-palette-settings
GUI_APP=$WINDOW GUI_W=860 GUI_H=860
# shellcheck source=tool-lib.sh
source "$(dirname "$0")/tool-lib.sh"
old_file() { # API_KEY_FILE
    printf '# mine\nlanguage = "de"\n[ai]\npreset = "anthropic"\nprovider = "anthropic"\nmodel = "claude-haiku-5-5"\napi_key_file = "%s"\n[palette]\nproject_depth = 1\nproject_roots = ["/srv/git", "~/work"]\nterminal = ["foot", "-e"]\n' \
        "$1" >"$CONF/config.toml"
    cp "$CONF/config.toml" "$NESTED_DIR/old.toml"
}
PAL_LOG=$NESTED_DIR/palette-mock.jsonl
nested_spawn palette-mock python3 "$GUI_HERE/mock_daemon.py" "$NESTED_RT/dictate-palette.sock" "$PAL_LOG" 18766
nested_wait 5 test -S "$NESTED_RT/dictate-palette.sock" || { echo "FAIL  mock of dictate-palette did not start"; exit 1; }

# 1. The first save of somebody who has only the old file
old_file "~/no-such-key"
if gui_start -- "$BIN" settings; then
    gshot "$LOGS/palette-dark.png"
    gclick_id apply
    check "opens without changes, Apply does nothing" '[[ ! -e $FILE ]]'
    check "a provider in the cloud is named" '[[ $(gui_spot own.cloud) == *visible ]]'
    gclick_id own.model
    gtype claude-sonnet-5-5
    gkey ctrl+s
    gui_waitfor '[[ -s $FILE ]]' 5
    check "Ctrl+S saves the model as the own one of the palette" 'grep -q "^model = \"claude-sonnet-5-5\"" "$FILE"'
    check "the settings of the old file come along" 'grep -q "^project_depth = 1" "$FILE" && grep -q "/srv/git" "$FILE" && grep -q "foot" "$FILE"'
    check "nothing that is not a setting of the palette" '! grep -qE "provider|api_key|language" "$FILE"'
    gui_waitfor 'grep -q "\"reload\"" "$MOCK_LOG"' 5
    check "dictation is told to read again" 'grep -q "\"reload\"" "$MOCK_LOG"'
    check "palette.toml is private" '[[ $(stat -c %a "$FILE") == 600 ]]'
    check "no other file is written" 'cmp -s "$CONF/config.toml" "$NESTED_DIR/old.toml" && [[ ! -e $CONF/ai.toml && ! -e $CONF/dictate.toml ]]'

    # 2. A list: a wrong entry is refused by name, a good one is saved; the requests to the program
    gui_reveal project_roots.add && gclick_id project_roots.add
    gclick_id "project_roots[2]"
    gtype relative
    gkey ctrl+s
    sleep 0.5
    check "a folder that is no path is not saved" '! grep -q relative "$FILE"'
    gshot "$LOGS/palette-refused.png"
    # the injector has no key for a slash: the wrong entry goes, the first one gets another name
    gclick_id "project_roots[2].remove"
    gclick_id "project_roots[0]"
    gkey ctrl+a
    gkey right
    gtype -more
    gkey ctrl+s
    gui_waitfor 'grep -q /srv/git-more "$FILE"' 5
    check "another folder is saved" 'grep -q /srv/git-more "$FILE" && ! grep -q relative "$FILE"'
    gui_reveal rescan && gclick_id rescan
    gui_waitfor '[[ -n $(gui_spot pal_sources_refresh.done) ]]' 5
    check "Rescan reaches dictate-palette, which answers" 'grep -q pal_sources_refresh "$PAL_LOG" && [[ -n $(gui_spot pal_sources_refresh.done) ]]'
    gui_reveal clear && gclick_id clear
    sleep 0.5
    check "Clear history asks first" '! grep -q pal_frecency_clear "$PAL_LOG" && [[ $(gui_spot clear.yes) == *visible ]]'
    gclick_id clear.yes
    gui_waitfor '[[ -n $(gui_spot pal_frecency_clear.done) ]]' 5
    check "and then clears" 'grep -q pal_frecency_clear "$PAL_LOG" && [[ -n $(gui_spot pal_frecency_clear.done) ]]'
    gshot "$LOGS/palette-cleared.png"

    # 3. The same setting changed on disk while the user edits it
    gui_reveal web_search_url && gclick_id web_search_url
    gkey ctrl+a
    gkey right
    gtype -mine
    replace $'web_search_url = "https://theirs.example/?q={query}"'
    check "the same setting changed on disk is shown as a conflict" '[[ $(gui_spot conflict.0.mine) == *visible ]]'
    gshot "$LOGS/palette-conflict.png"
    gkey ctrl+s
    check "nothing is saved while a conflict is open" 'grep -q theirs.example "$FILE"'
    gclick_id conflict.0.mine
    gclick_id apply
    gui_waitfor 'grep -q "{query}-mine" "$FILE"' 5
    check "Keep mine, then Apply saves what was typed" 'grep -q "{query}-mine" "$FILE"'
    gscroll -200
    gclick_id feature_switch
    gclick_id apply
    gui_waitfor 'grep -q "^enabled = false" "$FILE"' 5
    check "the switch is saved" 'grep -q "^enabled = false" "$FILE"'
    gshot "$LOGS/palette-off.png"
fi
gui_stop

# 4. Keyboard: from the first field to the buttons, always in view; then the same page in a narrow window, light
export GUI_PALETTE=light
gui_fixtures
replace $'project_roots = ["/srv/git"]\nterminal = ["foot"]\n[ai]\nmodel = "m"'
if gui_start -- "$BIN" settings; then
    gshot "$LOGS/palette-light.png"
    at_focus() {
        [[ $1 == own.model ]] && gtype 2 # something to apply and to revert
        [[ $1 == rescan ]] && gshot "$LOGS/palette-focus.png"
    }
    tab_through tab.own tab.ai feature_switch own.open_ai own.model timeout_ms "project_roots[0]" "project_roots[0].remove" project_roots.add \
        project_depth.1 rescan "terminal[0]" terminal.add project_command.add clipboard_command.add emoji_command.add web_search_url frecency clear apply revert
    narrow 8
fi
gui_stop
GUI_W=860 GUI_H=860

# 5. A key where its path belongs: not shown, not logged, and in no new file. The palette can be saved all the same
rm -f "$FILE" "$FILE.lock"
old_file "$KEY"
if gui_start -- "$BIN" settings; then
    gshot "$LOGS/palette-key.png"
    gclick_id feature_switch
    gclick_id apply
    gui_waitfor 'grep -qs "^enabled = false" "$FILE"' 5
    check "the palette is saved next to a key in the wrong place" 'grep -qs "^enabled = false" "$FILE"'
    no_key_leaks
fi
gui_stop

# 6. The page Tools of dictate-settings: `--page palette` still leads there, and its button opens this window
GUI_APP=dictate-settings GUI_W=1180 GUI_H=860
rm -f "$FILE" "$FILE.lock"
old_file "~/no-such-key"
if gui_start -- "$SETTINGS" --page palette; then
    gshot "$LOGS/tools-palette.png"
    opens_from_tools
fi
gui_stop
echo "== $fail check(s) failed, screenshots: $LOGS/palette-*.png, tools-palette.png =="
[ "$fail" -eq 0 ]
