# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Order of a text with line breaks (block 11c), sourced by tests/wayland/run.sh after output.sh, whose functions it uses.
# niri answers late or not at all (tests/wayland/niri_proxy.py) and the field is busy (TARGET_SLOW_FILE of target.py): a line
# break must never land behind the line that follows it. A text that cannot be finished stops with a notice; what is in the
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
nested_wait 10 has_win "$ORDAPP" || bad "order: text window"

# NAME NIRI_DELAY FIELD_MS TEXT: the text arrives complete and in order
order_case() {
    local name=$1 niri=$2 field=$3 text=$4 before d0 i good=0 rounds=${ORDER_ROUNDS:-1}
    for ((i = 0; i < rounds; i++)); do
        rm -f "$NIRI_DELAY" "$SLOW"
        focus "$ORDAPP" || bad "order: focus ($name)"
        before=$(text_of ord)
        [[ -n $niri ]] && echo "$niri" >"$NIRI_DELAY"
        [[ -n $field ]] && echo "$field" >"$SLOW"
        d0=$(done_count)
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
echo 1500 >"$SLOW"
d0=$(done_count)
send_final $'ij\nkl'
send_final "mn"
wait_done $((d0 + 1)) 30
check "order: a second output does not overtake the first" nested_wait 12 text_is ord "$before"$'ij\nklmn'
rm -f "$SLOW"
# niri falls silent in the middle: nothing after the point where the focus could not be checked, and a notice that says so
echo '{"typing": {"output": "type", "delay_ms": 40}, "actions": {"terminal_classes": ["Alacritty", "XTerm", "xterm"]}}' >"$D/config.json"
n=$(grep -c 'output: paste false' "$UI_LOG")
mock_cmd '{"cmd":"test_terminals"}'
nested_wait 3 bash -c "(( \$(grep -c 'output: paste false' '$UI_LOG') > $n ))" || bad "order: config reload (type)"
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
