#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# dictate-settings in its smallest window, 820 x 560, dark and light, in the nested niri against the mock (tests/gui/lib.sh):
#  1. The sidebar scrolls with the wheel to its last page and back; the line with the state of the daemon stays.
#  2. The Tab key goes through the sidebar and into the page, and what has the focus is in view.
#  3. A refused save goes back to the page of the field and scrolls to it.
# Usage: small.sh BINARY        Environment: LOGS (screenshots and logs)
set -u
BIN=$1
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
gui_up || exit 1

check() { if eval "$2"; then echo "PASS  $1"; else echo "FAIL  $1"; fail=$((fail + 1)); fi; }
focus() { awk '$1 == "dictate-settings:" && $2 == "focus" { f = $3 } END { print f }' "$GUI_LOG"; }
seen() { gui_waitfor "[[ \$(gui_spot '$1') == *visible ]]" 3; }
nav_wheel() { # NOTCHES down (negative: up), with the pointer over the sidebar
    local xy px py
    xy=$(gui_abs 120 300)
    px=$(python3 -c "print(round(${xy% *} * $NESTED_SCALE))") py=$(python3 -c "print(round(${xy#* } * $NESTED_SCALE))")
    nkeys "move:$px,$py" sleep:50 f24 sleep:50 "scroll:$1" sleep:50 f24 sleep:50 f24
    sleep 0.7
}

for GUI_PALETTE in dark light; do
    export GUI_PALETTE
    gui_fixtures || exit 1
    GUI_W=1180 GUI_H=860
    if gui_start -- "$BIN" --page general; then
        gui_resize 820 560
        gshot "$LOGS/small-$GUI_PALETTE-top.png"
        check "$GUI_PALETTE: the last page is below the edge" '[[ $(gui_spot nav:about) == *hidden ]]'
        nav_wheel 20
        check "$GUI_PALETTE: the wheel brings the last page into view" 'seen nav:about'
        gshot "$LOGS/small-$GUI_PALETTE-bottom.png"
        gclick_id nav:tools
        check "$GUI_PALETTE: a page from the lower end opens" 'seen actions.open'
        nav_wheel -20
        check "$GUI_PALETTE: and the first one is there again" 'seen nav:general'

        hidden=""
        for _ in {1..40}; do
            gkey tab
            f=$(focus)
            [[ -z $f || $f == - ]] || seen "$f" || hidden+=" $f"
            [[ $f == nav:about ]] && gshot "$LOGS/small-$GUI_PALETTE-focus-nav.png"
            [[ $f == list.add ]] && break
        done
        check "$GUI_PALETTE: Tab goes through the sidebar and down the page ($(focus))" '[[ $(focus) == list.add ]] && grep -q "focus nav:about" "$GUI_LOG"'
        check "$GUI_PALETTE: what has the focus is in view (hidden:${hidden:- none})" '[[ -z $hidden ]]'
        gshot "$LOGS/small-$GUI_PALETTE-focus-page.png"

        # an entry without a name at the end of the list; then the user looks at another page and clicks Apply there
        gkey space
        nav_wheel -20
        gclick_id nav:general
        check "$GUI_PALETTE: nothing is refused yet" '[[ $(gui_spot field.error) =~ ^(gone)?$ ]]'
        gclick_id apply
        check "$GUI_PALETTE: the refused save shows the field with its message" 'seen field.error && seen list.add'
        gshot "$LOGS/small-$GUI_PALETTE-refused.png"
    fi
    gui_stop
done

echo "== $fail check(s) failed, screenshots: $LOGS/small-*.png =="
[ "$fail" -eq 0 ]
