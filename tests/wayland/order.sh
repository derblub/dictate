# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Order of a text with line breaks (block 11c), sourced by tests/wayland/run.sh after output.sh, whose functions it uses.
# niri answers late or not at all (tests/wayland/niri_proxy.py) and the field is busy before the output starts (SIGUSR1 and
# TARGET_SLOW_FILE of target.py): a line break must never land behind the line that follows it. A text that cannot be finished stops with a notice; what is in the
# field by then is a beginning of the text. ORDER_ROUNDS=N repeats every case (default 1). Test texts only.

ORDAPP=dictate-test-order
NIRI_DELAY=$D/niri-delay
SLOW=$D/order-slow
cp "$UI_LOG" "$D/ui-output.log"
echo '{"typing": {"output": "paste"}, "actions": {"terminal_classes": ["Alacritty", "XTerm", "xterm"]}}' >"$D/config.json"
nested_spawn nproxy python3 "$HERE/niri_proxy.py" "$NESTED_RT/niri-late.sock" "$NESTED_NIRI_SOCKET" "$NIRI_DELAY"
NPROXY_PID=$NESTED_LAST_PID
nested_wait 5 test -S "$NESTED_RT/niri-late.sock" || bad "order: proxy in front of niri"
UI_NIRI_SOCKET="$NESTED_RT/niri-late.sock"
start_ui || bad "order: start dictate-ui"
unset UI_NIRI_SOCKET
nested_wait 5 grep -q 'connected to the daemon' "$UI_LOG" || bad "order: ui connects to the daemon"
nested_wait 5 grep -q 'text output ready' "$UI_LOG"
TARGET_SLOW_FILE="$SLOW" nested_spawn ord python3 "$HERE/target.py" text "$ORDAPP"
ORD_PID=$NESTED_LAST_PID
nested_wait 10 has_win "$ORDAPP" || bad "order: text window"
blocks() { grep -c '^block$' "$NESTED_DIR/$1.log"; }
unblocks() { grep -c '^unblock$' "$NESTED_DIR/$1.log"; }
more_blocks() { (($(blocks "$1") > $2)); }
all_unblocked() { (($(unblocks "$1") == $(blocks "$1"))); }
# LOG PID MS: the window is busy for MS from now on (returns once it is)
block() {
    local n
    n=$(blocks "$1")
    echo "$3" >"$SLOW"
    kill -USR1 "$2"
    nested_wait 5 more_blocks "$1" "$n"
}

OLDCLIP=ALTER-INHALT
mkdir -p "$D/order-clip"
echo "text/plain;charset=utf-8" >"$D/order-clip/types.txt"
printf '%s' "$OLDCLIP" >"$D/order-clip/0.bin"
mkfifo "$D/oldclip.in"
exec {OLDFD}<>"$D/oldclip.in"
old_clipboard() { # the clipboard as another program leaves it
    nested_spawn oldclip "$CLIP" offer "$D/order-clip" <"$D/oldclip.in"
    nested_wait 5 grep -q 'offering 1 types' "$NESTED_DIR/oldclip.log" || bad "paste: old clipboard offered"
}
# output.sh leaves a password in the clipboard, over which nothing is ever pasted: such a text would be typed here
old_clipboard

# NAME NIRI_DELAY FIELD_MS TEXT: the text arrives complete and in order
order_case() {
    local name=$1 niri=$2 field=$3 text=$4 before d0 i good=0 rounds=${ORDER_ROUNDS:-1}
    for ((i = 0; i < rounds; i++)); do
        rm -f "$NIRI_DELAY" "$SLOW"
        focus "$ORDAPP" || bad "order: focus ($name)"
        before=$(text_of ord)
        [[ -n $niri ]] && echo "$niri" >"$NIRI_DELAY"
        d0=$(done_count)
        if [[ -n $field ]]; then block ord "$ORD_PID" "$field" || bad "order: the field is busy ($name)"; fi
        send_final "$text"
        wait_done "$d0" 20
        if nested_wait 12 text_is ord "$before$text"; then good=$((good + 1)); fi
    done
    rm -f "$NIRI_DELAY" "$SLOW"
    check "order: $name ($good of $rounds)" test "$good" -eq "$rounds"
}
order_case "niri answers after 1.8 s" 1800 "" $'ab\ncd'
order_case "niri answers after 1.8 s, the field is busy" 1800 1500 $'ab\ncd'
order_case "niri never answers, the field is busy" never 1500 $'ab\ncd'
order_case "niri answers in time, the field is busy" "" 1500 $'ab\ncd'
order_case "the first line is what the field ends with already" "" 1500 $'cd\nef\n\ngh'
# Two outputs right behind each other: the second one does not overtake the keys of the first
focus "$ORDAPP" || bad "order: focus (two outputs)"
before=$(text_of ord)
d0=$(done_count)
block ord "$ORD_PID" 1500 || bad "order: the field is busy (two outputs)"
send_final $'ij\nkl'
send_final "mn"
wait_done $((d0 + 1)) 30
check "order: a second output does not overtake the first" nested_wait 12 text_is ord "$before"$'ij\nklmn'
rm -f "$SLOW"
check "order: no text with line breaks sent a Return key" bash -c "! grep -qE '^key .*(Return|Enter)' '$NESTED_DIR/ord.log'"

# --- Pasting (fields without an input method, here an exception in the settings): what was in the clipboard before never
# lands in the field, however long the field is busy and whoever else reads the clipboard, and it comes back afterwards
clip_now() { WAYLAND_DISPLAY="$NESTED_NIRI_WL" timeout 3 "$CLIP" get "text/plain;charset=utf-8" 2>/dev/null; }
clip_is() { [[ $(clip_now) == "$1" ]]; }
last_result() { grep -E 'output job [0-9]+: [0-9]+ chars, [0-9]+ keys: ' "$UI_LOG" | tail -n 1 | sed 's/.*keys: //'; }
# NAME FIELD_MS RESULT TEXT: RESULT is what dictate-ui says about it
paste_case() {
    local name=$1 field=$2 want=$3 text=$4 before after d0
    old_clipboard
    focus "$ORDAPP" || bad "paste: focus ($name)"
    before=$(text_of ord)
    d0=$(done_count)
    if ((field)); then block ord "$ORD_PID" "$field" || bad "paste: the field is busy ($name)"; fi
    send_final "$text"
    wait_done "$d0" 15
    check "paste: $name: reported as $want" test "$(last_result)" == "$want"
    nested_wait 12 all_unblocked ord
    check "paste: $name: the field has the text" nested_wait 3 text_is ord "$before$text"
    after=$(text_of ord)
    check "paste: $name: nothing of the old clipboard in the field" bash -c '[[ $1 != *"$2"* ]]' _ "${after#"$before"}" "$OLDCLIP"
    check "paste: $name: the old clipboard is back" nested_wait 10 clip_restored
}
# back means: offered by dictate-ui again, so not before it has taken the text out (reading must not be what brings it back)
clip_restored() { grep -E 'clipboard: (restored|offering the text|saved)' "$UI_LOG" | tail -n 1 | grep -q 'restored' && clip_is "$OLDCLIP"; }
set_config "{\"typing\": {\"output\": \"paste\", \"keyboard_only_app_ids\": [\"$ORDAPP\"]}, \"actions\": {\"terminal_classes\": [\"Alacritty\", \"XTerm\", \"xterm\"]}}" || bad "paste: config reload"
paste_case "the field is idle" 0 Written $'pa\nqa'
paste_case "the field is busy for 1.5 s" 1500 Written $'pb\nqb'
paste_case "the field hangs for 7 s" 7000 Unconfirmed $'pc\nqc'
CLIP_DELAY_MS=150 nested_spawn again "$CLIP" watch again </dev/null
AGAIN_PID=$NESTED_LAST_PID
paste_case "a history reads twice, the field is idle" 0 Written $'pd\nqd'
paste_case "a history reads twice, the field is busy for 1.5 s" 1500 Written $'pe\nqe'
kill -TERM "$AGAIN_PID" 2>/dev/null
# A window without a text field never fetches: the text stays in the clipboard, the notice says so, the next output does not
# wait for it and is typed, and after a paste by hand the old content is back
old_clipboard
focus dictate-test-target || bad "paste: focus (no text field)"
d0=$(done_count)
send_final $'pf\nqf'
wait_done "$d0" 15
check "paste: no text field: reported as Unconfirmed" test "$(last_result)" == Unconfirmed
focus "$ORDAPP" || bad "paste: focus (after no text field)"
before=$(text_of ord)
d0=$(done_count)
send_final "rf"
wait_done "$d0"
check "paste: no text field: the next output is typed" nested_wait 5 text_is ord "${before}rf"
check "paste: no text field: the text is in the clipboard" clip_is $'pf\nqf'
check "paste: no text field: the old clipboard is back after that" nested_wait 5 clip_restored
# Firefox (its name is enough): text with line breaks is pasted although the field has an input method, one line is not
nested_spawn ffx python3 "$HERE/target.py" text firefox
nested_wait 10 has_win firefox || bad "paste: window named firefox"
sleep 0.5
focus firefox || bad "paste: focus (firefox)"
n=$(routes paste)
d0=$(done_count)
send_final $'pg\nqg'
wait_done "$d0"
check "firefox: a text with a line break is pasted" test "$(routes paste)" -eq $((n + 1))
n=$(routes input-method)
d0=$(done_count)
send_final "rg"
wait_done "$d0"
check "firefox: one line right behind it goes through the input method" test "$(routes input-method)" -eq $((n + 1))
check "firefox: both arrive in order" nested_wait 5 text_is ffx $'pg\nqgrg'
# ... unless the text was typed (here: a password in the clipboard, never pasted over): then the line is typed as well
printf '%s\n' "text/plain;charset=utf-8" "x-kde-passwordManagerHint" >"$D/order-clip/types.txt"
printf 'secret' >"$D/order-clip/1.bin"
nested_spawn oldclip "$CLIP" offer "$D/order-clip" <"$D/oldclip.in"
nested_wait 5 grep -q 'offering 2 types' "$NESTED_DIR/oldclip.log" || bad "firefox: password offered"
n=$(routes keyboard)
d0=$(done_count)
send_final $'ph\nqh'
wait_done "$d0"
send_final "rh"
wait_done $((d0 + 1))
check "firefox: typed instead of pasted: the next line does not overtake it" test "$(routes keyboard)" -eq $((n + 1))
check "firefox: typed instead of pasted: both arrive in order" nested_wait 5 text_is ffx $'pg\nqgrgph\nqhrh'
exec {OLDFD}>&-
# niri falls silent in the middle: nothing after the point where the focus could not be checked, and a notice that says so
echo "{\"typing\": {\"output\": \"type\", \"delay_ms\": 40, \"keyboard_only_app_ids\": [\"$ORDAPP\"]}, \"actions\": {\"terminal_classes\": [\"Alacritty\", \"XTerm\", \"xterm\"]}}" >"$D/config.json"
n=$(grep -c 'output: paste false' "$UI_LOG")
mock_cmd '{"cmd":"test_terminals"}'
nested_wait 3 bash -c "(( \$(grep -c 'output: paste false' '$UI_LOG') > $n ))" || bad "order: config reload (type)"
focus "$ORDAPP" || bad "order: focus (niri falls silent)"
before=$(text_of ord)
d0=$(done_count)
send_final $'opqrstuvwxyzopqrstuvwxyz\nAB'
nested_wait 8 bash -c "tail -n 1 '$NESTED_DIR/ord.log' | grep -q 'opqr'"
echo never >"$NIRI_DELAY"
wait_done "$d0" 20
rm -f "$NIRI_DELAY"
sleep 0.5
check "order: niri silent before the line break: stopped there" text_is ord "${before}opqrstuvwxyzopqrstuvwxyz"
check "order: niri silent: the notice names the reason" grep -q 'niri does not answer, so the focused window is unknown, output stopped' "$UI_LOG"
kill -TERM "$UI_PID"
nested_wait 5 bash -c "! kill -0 $UI_PID 2>/dev/null" || bad "order: dictate-ui ends"
UI_PID=""
kill -TERM "$NPROXY_PID" 2>/dev/null
cp "$UI_LOG" "$D/ui-order.log"
