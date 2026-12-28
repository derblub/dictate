# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# The scope of its own that every panel gets (crates/dictate-ui/src/bin/dictate-ui/scopes.rs), sourced by tests/wayland/run.sh after
# lock.sh (uses its helpers and those of actions.sh). dictate-ui runs here as the unit of the repository in a user manager of its own
# (unit.sh). Checked: a panel with the text of a running Replace outlives a crash of
# the overlay, keeps the sandbox of the unit, and ends with the lock, with the next shortcut and at logout, although the overlay
# that started again has no session with it. A scope that only has such a name is not touched. A text that was copied out of such a panel stays in the clipboard.

panel_scopes() { user_ctl list-units --plain --no-legend --all 'dictate-panel-*.scope' | grep -c .; }
no_scope() { (($(panel_scopes) == 0)); }
panel_count() { nmsg -j windows | python3 -c 'import json,sys; print(sum(w.get("app_id") == "dictate-panel" for w in json.load(sys.stdin)))'; }
control_group() { sed 's|.*/||' "/proc/$1/cgroup"; }
in_own_scope() { [[ $(control_group "$1") =~ ^dictate-panel-$1-[0-9a-f]{8}\.scope$ ]]; }
# what the sandbox of the unit leaves on a process, and its view of the files
sandbox() { grep -E '^(NoNewPrivs|Seccomp|CapBnd|CapEff|CapPrm):' "/proc/$1/status" && readlink "/proc/$1/ns/mnt" "/proc/$1/ns/user"; }
# A panel with a result, whose overlay takes the Replace and then crashes. systemd starts the overlay again (Restart=on-failure)
panel_left_behind() { # APP; WHILE_GONE: a command while no overlay runs
    local r0 l0 lost0 c0
    open_panel "$1" || return 1
    settle
    r0=$(runs) l0=$(copies)
    key r
    result_shown "$r0" "$l0" || return 1
    settle
    LEFT_PID=$(panel_field 'w["pid"]')
    in_own_scope "$LEFT_PID" || echo "info the panel is in $(control_group "$LEFT_PID")"
    lost0=$(replaces_lost) c0=$(connections)
    UI_PID=$(scope_ui_pid)
    kill -STOP "$UI_PID"
    key return
    sleep 0.5
    kill -KILL "$UI_PID"
    ${WHILE_GONE:-true}
    nested_wait 5 lost_after "$lost0" && nested_wait 15 more_connections "$c0" && UI_PID=$(scope_ui_pid) && ((UI_PID > 0)) && settle
}

kill -TERM "$UI_PID"
nested_wait 5 gone "$UI_PID"
UI_PID=""
cp "$UI_LOG" "$D/ui-before-scope.log"

# --- S1. A session bus without a user manager: the panel opens all the same ----------------------------------------------
nested_spawn scope python3 "$HERE/target.py" text dictate-test-scope "$OLD"
nested_wait 10 has_win dictate-test-scope || bad "scope: window"
nested_wait 5 grep -q '^selected' "$NESTED_DIR/scope.log"
nested_private_bus session-scope || bad "scope: private bus"
# Run directly, so the PID we signal is the parent itself and no unit ends its children.
start_direct() { local -a UI_UNDER=(); start_ui; }
UI_SESSBUS=$NESTED_PRIVATE_BUS_ADDR start_direct && nested_wait 15 grep -q 'connected to the daemon' "$UI_LOG" || bad "scope: start dictate-ui without a user manager"
check "scope: without a user manager the panel opens" open_panel dictate-test-scope
check "scope: and the log says what that means" nested_wait 3 grep -q 'has no scope of its own' "$UI_LOG"
settle
r0=$(runs) l0=$(copies)
key r
check "scope (direct): result" result_shown "$r0" "$l0"
settle
direct_pid=$(panel_field 'w["pid"]')
kill -STOP "$UI_PID"
key return
sleep 0.5
check "scope (direct): the panel is waiting" panel_up
kill -KILL "$UI_PID"
nested_wait 5 gone "$UI_PID"
check "scope (direct): the panel ends with its parent" nested_wait 5 panel_down
gone "$direct_pid" || kill -KILL "$direct_pid"
UI_PID=""
cp "$UI_LOG" "$D/ui-scope-none.log"

# --- S2. The unit in a user manager of its own: each panel in a scope, with the sandbox of the unit ------------------------
check "scope: dictate-ui runs as the unit of the repository" start_unit
check "scope: panel" open_panel dictate-test-scope
p1=$(panel_field 'w["pid"]')
check "scope: the panel has a scope of its own" nested_wait 3 in_own_scope "$p1"
check "scope: the sandbox of the unit stays on it" test -n "$(sandbox "$UI_PID")" -a "$(sandbox "$UI_PID")" = "$(sandbox "$p1")"
sandbox "$p1" | tr '\n' ' ' | sed 's/^/info sandbox of the panel: /'
echo
key escape
check "scope: Esc closes the panel" nested_wait 5 panel_down
check "scope: nothing of the scope is left" nested_wait 5 no_scope

# Block the atomic write. The panel still offers the result for Copy.
mkdir "$NESTED_RT/dictate/ui.panels.new" || bad "scope: block writing the record"
check "scope (record): panel" open_panel dictate-test-scope
settle
r0=$(runs) l0=$(copies)
key r
check "scope (record): result" result_shown "$r0" "$l0"
settle
key return
check "scope (record): Replace refused" nested_wait 5 grep -q 'replace: Refused' "$UI_LOG"
check "scope (record): result still visible" panel_up
check "scope (record): target unchanged" text_is scope "$OLD"
settle
key return
check "scope (record): Copy closes the panel" nested_wait 5 panel_down
check "scope (record): result copied" clip_is_replaced
rmdir "$NESTED_RT/dictate/ui.panels.new" || bad "scope: unblock writing the record"

# Processes that are no panels, in scopes with names of the same form that somebody else made. The second one is noted as well, but
# with the ID of another start: a name that was taken again
FOREIGN=()
foreign_scope() { # NAME
    nested_spawn "foreign-${#FOREIGN[@]}" env DBUS_SESSION_BUS_ADDRESS="$SCOPE_BUS" /usr/bin/systemd-run --user --quiet --scope --unit="$1" /usr/bin/sleep 600
    FOREIGN+=("$NESTED_LAST_PID")
    nested_wait 5 user_ctl is-active --quiet "$1"
}
foreign_alive() {
    local p
    for p in "${FOREIGN[@]}"; do [[ $(control_group "$p") == dictate-panel-* ]] || return 1; done
}
foreign_scope dictate-panel-7-01234567.scope && foreign_scope dictate-panel-8-01234567.scope || bad "scope: foreign scopes"
NOTES=$NESTED_RT/dictate/ui.panels
(umask 077 && echo "dictate-panel-8-01234567.scope 00112233445566778899aabbccddeeff" >>"$NOTES")
noted() { grep -q "^dictate-panel-$1-" "$NOTES"; }
check "scope: the foreign scopes run" foreign_alive

# --- S3. A crash during a Replace, then the lock -------------------------------------------------------------------------
check "scope: a panel outlives a crash of the overlay" panel_left_behind dictate-test-scope
check "scope: the panel was noted" noted "$LEFT_PID"
check "scope: it still shows the text" test "$(panel_field 'w["pid"]')" = "$LEFT_PID"
l0=$(locks)
logind_test Lock _32
check "scope (lock): the new overlay sees the lock" nested_wait 5 more_locks "$l0"
check "scope (lock): the panel of the earlier overlay closes" nested_wait 5 panel_down
check "scope (lock): its process ends" nested_wait 3 gone "$LEFT_PID"
check "scope (lock): foreign scopes with such a name are left alone" foreign_alive
# after a failure above, the next section starts without it
gone "$LEFT_PID" || { kill -KILL "$LEFT_PID"; nested_wait 5 panel_down; }

# the same while no overlay runs: the next one finds the session locked when it starts
lock_hint() { logind_test SetLockedHint _32 true; }
WHILE_GONE=lock_hint panel_left_behind dictate-test-scope
check "scope (locked before the restart): the new overlay ends the panel" nested_wait 5 gone "$LEFT_PID"
check "scope (locked before the restart): it saw the lock at its start" grep -q 'session locked (locked at start)' "$UI_LOG"
logind_test SetLockedHint _32 false
gone "$LEFT_PID" || { kill -KILL "$LEFT_PID"; nested_wait 5 panel_down; }
sleep 0.3

# --- S4. A crash during a Replace, then a shortcut: one panel at a time -----------------------------------------------------
check "scope: a panel is left behind again" panel_left_behind dictate-test-scope
focus dictate-test-scope
n0=$(grep -c 'panel: layout' "$UI_LOG")
key alt+i
check "scope (shortcut): the panel of the earlier overlay ends" nested_wait 5 gone "$LEFT_PID"
check "scope (shortcut): a new one opens" nested_wait 5 bash -c "(( \$(grep -c 'panel: layout' '$UI_LOG') > $n0 ))"
sleep 0.5
check "scope (shortcut): there is one panel" test "$(panel_count)" -eq 1
p2=$(panel_field 'w["pid"]')
check "scope (shortcut): foreign scopes with such a name are left alone" foreign_alive
check "scope (shortcut): a note without its scope is taken out" bash -c "! grep -q '^dictate-panel-8-' '$NOTES'"
check "scope (shortcut): it belongs to the new overlay" test "$p2" != "$LEFT_PID"
gone "$LEFT_PID" || kill -KILL "$LEFT_PID"
settle
key escape
nested_wait 5 panel_down

# --- S5. A text copied without the overlay stays in the clipboard: the process that offers it has no window any more -----------
check "scope: a panel is left behind for Copy" panel_left_behind dictate-test-scope
key return
check "scope (copy): the window closes" nested_wait 5 panel_down
check "scope (copy): CLIPBOARD holds the text" clip_is_replaced
check "scope (copy): another panel opens" open_panel dictate-test-scope
settle
key escape
nested_wait 5 panel_down
l0=$(locks)
logind_test Lock _32
nested_wait 5 more_locks "$l0"
sleep 0.5
check "scope (copy): CLIPBOARD still holds it after a shortcut and the lock" clip_is_replaced

for p in "${FOREIGN[@]}"; do kill -TERM "$p"; done
nested_wait 3 bash -c "! kill -0 ${FOREIGN[0]} 2>/dev/null && ! kill -0 ${FOREIGN[1]} 2>/dev/null"

# --- S6. Logout: the end of the graphical session ends every panel -----------------------------------------------------------
check "scope: a panel is left behind for the logout" panel_left_behind dictate-test-scope
user_ctl stop graphical-session.target
check "scope (logout): the panel ends with the session" nested_wait 5 gone "$LEFT_PID"
check "scope (logout): no scope is left" nested_wait 5 no_scope
stop_unit || bad "scope: the private user manager ends"
cp "$UI_LOG" "$D/ui-scope.log"
start_ui && nested_wait 15 grep -q 'connected to the daemon' "$UI_LOG" || bad "scope: restart dictate-ui"
