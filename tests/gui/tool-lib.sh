# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# What the window tests of the tools share (actions.sh, palette.sh, diagnose.sh): source it instead of lib.sh, after setting TOOL (`actions`),
# WINDOW (the program of the window), GUI_APP, GUI_W and GUI_H. It starts the nested niri and sets CONF, FILE and KEY.
# shellcheck source=lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
gui_up || exit 1

check() { if eval "$2"; then echo "PASS  $1"; else echo "FAIL  $1"; fail=$((fail + 1)); fi; }
CONF=$XDG_CONFIG_HOME/dictate
FILE=$CONF/$TOOL.toml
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

# Tab from the first field to the button Revert, always in view, in the order of IDS. `at_focus ID` of the caller acts on the way
# and has to change something: only then the buttons take the focus.
tab_through() { # IDS...
    local f n id last=0 sorted=1 hidden=""
    # one key at a time: the window scrolls with the frame after the one that moved the focus
    for _ in {1..60}; do
        gkey tab
        f=$(focus)
        [[ $f == - ]] || gui_waitfor 'in_view "$f"' 3 || hidden+=" $f"
        at_focus "$f"
        [[ $f == revert ]] && break
    done
    awk '$2 == "focus" && $3 != "-" { print $3 }' "$GUI_LOG" >"$NESTED_DIR/focus.txt"
    for id in "$@"; do
        n=$(grep -nxF -- "$id" "$NESTED_DIR/focus.txt" | head -1 | cut -d: -f1)
        [[ -n $n && $n -gt $last ]] || { sorted=0; echo "      $id comes at ${n:-no place}, after $last"; }
        last=${n:-$last}
    done
    check "Tab goes through the page from top to bottom and ends at the buttons" '((sorted))'
    check "the element with the focus is in view (hidden: ${hidden:-none})" '[[ -z $hidden ]]'
}

narrow() { # the page at 420 and 620 px, PARTS screenshots each
    local size part wide
    for size in "420 640" "620 860"; do
        # shellcheck disable=SC2086
        gui_resize $size
        gscroll -100
        for ((part = 1; part <= $1; part++)); do
            gshot "$LOGS/$TOOL-narrow-${size% *}-$part.png"
            gscroll 13
        done
        wide=$(awk -v w="$GUI_W" '$2 == "layout" && $4 != "gone" { x[$3] = $4 + $6 } $4 == "gone" { delete x[$3] } END { for (i in x) if (x[i] > w) print i }' "$GUI_LOG")
        check "at ${size/ /x} nothing sticks out (${wide:-none})" '[[ -z $wide ]]'
    done
}

no_key_leaks() {
    check "no key in the log or in a new file" '! grep -rq PRIVATE "$GUI_LOG" "$NESTED_DIR"/*.log* && [[ $(grep -rl PRIVATE "$CONF") == "$CONF/config.toml" ]]'
    check "the old file stays as it is" 'cmp -s "$CONF/config.toml" "$NESTED_DIR/old.toml"'
}

# The button of the page Tools of dictate-settings (running) opens the window for the files that dictation reads
opens_from_tools() {
    local pid
    check "nothing is missing" '[[ -z $(gui_spot "$TOOL.open.problem") ]]'
    gclick_id "$TOOL.open"
    gui_waitfor '[[ -n $(window) ]]' 15
    pid=$(window)
    check "the button opens the window of dictate-$TOOL" '[[ $pid =~ ^[0-9]+$ ]]'
    check "it edits the files that dictation reads" '[[ $(tr "\0" " " <"/proc/$pid/cmdline") == *"--config $CONF/config.toml " ]]'
    [[ $pid =~ ^[0-9]+$ ]] && kill -TERM "$pid"
    gui_waitfor '[[ -z $(window) ]]' 5
}
