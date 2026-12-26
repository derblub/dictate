# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# The scope of its own that every panel gets (crates/dictate-ui/src/bin/dictate-ui/scopes.rs), sourced by tests/wayland/run.sh after
# lock.sh (uses its helpers and those of actions.sh). dictate-ui runs here as the unit of the repository, systemd/dictate-ui.service
# with nothing but the start line changed, in a user manager of its own whose runtime directory is the one of the nested
# session: never the manager or the bus of the real one. Checked: a panel with the text of a running Replace outlives a crash of
# the overlay, keeps the sandbox of the unit, and ends with the lock, with the next shortcut and at logout, although the overlay
# that started again has no session with it. A text that was copied out of such a panel stays in the clipboard.

SCOPE_UNITS=$D/units
SCOPE_BUS=unix:path=$NESTED_RT/bus
mkdir -p "$SCOPE_UNITS/dictate-ui.service.d" "$D/home"
cp "$ROOT/systemd/dictate-ui.service" "$SCOPE_UNITS/"
printf '[Unit]\nDescription=nested session\n' | tee "$SCOPE_UNITS/graphical-session.target" >"$SCOPE_UNITS/default.target"
cat >"$SCOPE_UNITS/dictate-ui.service.d/test.conf" <<CONF
[Service]
ExecStart=
ExecStart=$UI run --fake-keys $KEYS --fake-programs $FAKES
Environment=DICTATE_LOG=dictate_ui=debug,dictate_actions_panel=debug,dictate_gtk_panel=debug,info NIRI_SOCKET=$NESTED_NIRI_SOCKET XDG_SESSION_ID=2 DBUS_SESSION_BUS_ADDRESS=$SCOPE_BUS TMPDIR=/tmp
StandardOutput=append:$UI_LOG
StandardError=append:$UI_LOG
CONF
user_ctl() { DBUS_SESSION_BUS_ADDRESS="$SCOPE_BUS" /usr/bin/systemctl --user "$@"; }
scope_ui_pid() { user_ctl show -P MainPID dictate-ui.service; }
connections() { grep -c 'connected to the daemon' "$UI_LOG"; }
more_connections() { (($(connections) > $1)); }
panel_scopes() { user_ctl list-units --plain --no-legend --all 'dictate-panel-*.scope' | grep -c .; }
no_scope() { (($(panel_scopes) == 0)); }
gone() { ! kill -0 "$1" 2>/dev/null; }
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
UI_SESSBUS=$NESTED_PRIVATE_BUS_ADDR start_ui && nested_wait 15 grep -q 'connected to the daemon' "$UI_LOG" || bad "scope: start dictate-ui without a user manager"
check "scope: without a user manager the panel opens" open_panel dictate-test-scope
check "scope: and the log says what that means" nested_wait 3 grep -q 'has no scope of its own' "$UI_LOG"
key escape
nested_wait 5 panel_down
kill -TERM "$UI_PID"
nested_wait 5 gone "$UI_PID"
UI_PID=""
cp "$UI_LOG" "$D/ui-scope-none.log"

# --- S2. The unit in a user manager of its own: each panel in a scope, with the sandbox of the unit ------------------------
: >"$UI_LOG"
nested_spawn manager env HOME="$D/home" SYSTEMD_UNIT_PATH="$SCOPE_UNITS:/usr/lib/systemd/user" python3 "$ROOT/tests/systemd/under-unit.py" \
    --plain --add Delegate=yes --add KillMode=control-group dictate-ui -- /usr/lib/systemd/systemd --user --unit=default.target
MANAGER_PID=$NESTED_LAST_PID
nested_wait 15 test -S "$NESTED_RT/systemd/private" || bad "scope: the private user manager starts"
[[ $(user_ctl show -P UnitPath) == "$SCOPE_UNITS "* ]] || { echo "FAILED: scope.sh: this is not the private user manager"; exit 1; }
user_ctl start dbus.socket graphical-session.target dictate-ui.service || bad "scope: start of the unit"
check "scope: dictate-ui runs as the unit of the repository" nested_wait 20 more_connections 0
UI_PID=$(scope_ui_pid)
check "scope: panel" open_panel dictate-test-scope
p1=$(panel_field 'w["pid"]')
check "scope: the panel has a scope of its own" nested_wait 3 in_own_scope "$p1"
check "scope: the sandbox of the unit stays on it" test -n "$(sandbox "$UI_PID")" -a "$(sandbox "$UI_PID")" = "$(sandbox "$p1")"
sandbox "$p1" | tr '\n' ' ' | sed 's/^/info sandbox of the panel: /'
echo
key escape
check "scope: Esc closes the panel" nested_wait 5 panel_down
check "scope: nothing of the scope is left" nested_wait 5 no_scope

# --- S3. A crash during a Replace, then the lock -------------------------------------------------------------------------
check "scope: a panel outlives a crash of the overlay" panel_left_behind dictate-test-scope
check "scope: it still shows the text" test "$(panel_field 'w["pid"]')" = "$LEFT_PID"
l0=$(locks)
logind_test Lock _32
check "scope (lock): the new overlay sees the lock" nested_wait 5 more_locks "$l0"
check "scope (lock): the panel of the earlier overlay closes" nested_wait 5 panel_down
check "scope (lock): its process ends" nested_wait 3 gone "$LEFT_PID"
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

# --- S6. Logout: the end of the graphical session ends every panel -----------------------------------------------------------
check "scope: a panel is left behind for the logout" panel_left_behind dictate-test-scope
user_ctl stop graphical-session.target
check "scope (logout): the panel ends with the session" nested_wait 5 gone "$LEFT_PID"
check "scope (logout): no scope is left" nested_wait 5 no_scope
UI_PID=""
kill -TERM "$MANAGER_PID"
nested_wait 10 gone "$MANAGER_PID" || bad "scope: the private user manager ends"
cp "$UI_LOG" "$D/ui-scope.log"
start_ui && nested_wait 15 grep -q 'connected to the daemon' "$UI_LOG" || bad "scope: restart dictate-ui"
