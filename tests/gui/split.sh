#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Splitting config.toml on the page General of dictate-settings, in the nested niri against the mock (tests/gui/lib.sh):
#  1. A look writes nothing. The button writes the files of the preview, leaves config.toml alone and lets dictation read them.
#  2. An API key in an address stops it: nothing is written, the page names the line and the log does not have the key.
#  3. Light and in the smallest window the preview can be read to its end, and the button is reachable.
# Usage: split.sh BINARY        Environment: LOGS (screenshots and logs)
set -u
BIN=$1
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
gui_up || exit 1

check() { if eval "$2"; then echo "PASS  $1"; else echo "FAIL  $1"; fail=$((fail + 1)); fi; }
CONF=$XDG_CONFIG_HOME/dictate
[[ $CONF == "$NESTED_DIR"/* ]] || { echo "FAIL  configuration outside the harness"; exit 1; }
KEY=sk-ant-PRIVATE-$$-$RANDOM$RANDOM
printf '%s\n' "$KEY" >"$NESTED_DIR/key" # for grep -f, which does not name it in its own arguments
files() { (cd "$CONF" && printf '%s ' *.toml); }
fresh() { # ENDPOINT
    rm -rf "$CONF" && mkdir -p "$CONF"
    printf 'threads = 3\n# a note\n[features]\nai = true\n[ai]\nprovider = "openai"\nendpoint = "%s"\nmodel = "example-model"\n[palette]\nproject_depth = 2\n' "$1" >"$CONF/config.toml"
    cp "$CONF/config.toml" "$NESTED_DIR/old.toml"
}

fresh https://ai.example/v1
if gui_start -- "$BIN" --page general; then
    gui_reveal split.show
    gshot "$LOGS/split-offer.png"
    gclick_id split.show
    gui_waitfor '[[ -n $(gui_spot split.write) ]]' 5
    check "a look writes nothing" '[[ $(ls -A "$CONF") == config.toml ]]'
    gshot "$LOGS/split-preview.png"
    gui_reveal split.write 60
    gshot "$LOGS/split-preview-end.png"
    gclick_id split.write
    gui_waitfor '[[ -f $CONF/dictate.toml ]]' 5
    check "the button writes a file for each program ($(files))" '[[ $(files) == "actions.toml ai.toml config.toml diagnose.toml dictate.toml palette.toml " ]]'
    check "config.toml is unchanged" 'cmp -s "$CONF/config.toml" "$NESTED_DIR/old.toml"'
    check "nobody else can read what was written" '[[ -z $(find "$CONF" -type f ! -name config.toml ! -perm 600) ]]'
    gui_waitfor 'grep -q "\"reload\"" "$MOCK_LOG"' 5
    check "dictation reads its files again" 'grep -q "\"reload\"" "$MOCK_LOG"'
    gui_reveal split.done
    check "the page says what was written" '[[ $(gui_spot split.done) == *visible ]]'
    check "there is nothing left to split" '[[ $(gui_spot split.show) =~ ^(gone)?$ ]]'
    gshot "$LOGS/split-done.png"
fi
gui_stop

fresh "https://ai.example/v1?key=$KEY"
if gui_start -- "$BIN" --page general; then
    gui_reveal split.show
    gclick_id split.show
    gui_waitfor '[[ -n $(gui_spot split.refused) ]]' 5
    gui_reveal split.refused
    check "a key in an address is refused" '[[ $(gui_spot split.refused) == *visible ]]'
    check "nothing is written then" '[[ $(ls -A "$CONF") == config.toml ]]'
    check "the key is in no log" '! grep -qsFf "$NESTED_DIR/key" "$NESTED_DIR"/*.log*'
    gshot "$LOGS/split-refused.png"
fi
gui_stop

export GUI_PALETTE=light
gui_fixtures || exit 1
fresh https://ai.example/v1
if gui_start -- "$BIN" --page general; then
    gui_resize 820 560
    gui_reveal split.show 60
    gclick_id split.show
    gui_waitfor '[[ -n $(gui_spot split.write) ]]' 5
    gshot "$LOGS/split-small-light.png"
    gui_reveal split.write 80
    check "the button is reachable in the smallest window" '[[ $(gui_spot split.write) == *visible ]]'
    gshot "$LOGS/split-small-light-end.png"
fi
gui_stop

echo "== $fail problem(s), screenshots: $LOGS/split-*.png =="
[[ $fail -eq 0 ]]
