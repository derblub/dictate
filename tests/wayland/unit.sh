# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# dictate-ui as the unit of the repository, systemd/dictate-ui.service with nothing but the start line changed, in a user manager of
# its own whose runtime directory is the one of the nested session: never the manager or the bus of the real one. Sourced by
# tests/wayland/run.sh before the sections; actions.sh (the crash, with DICTATE_UI_UNDER_UNIT=1) and scope.sh use it. A signal to
# UI_PID reaches dictate-ui itself here, while with `start_ui` under the unit it is the program that started it.

SCOPE_UNITS=$D/units
MANAGER_PID=""
SCOPE_BUS=unix:path=$NESTED_RT/bus
gone() { ! kill -0 "$1" 2>/dev/null; }
write_unit() {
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
}
user_ctl() { DBUS_SESSION_BUS_ADDRESS="$SCOPE_BUS" /usr/bin/systemctl --user "$@"; }
scope_ui_pid() { user_ctl show -P MainPID dictate-ui.service; }
connections() { grep -c 'connected to the daemon' "$UI_LOG"; }
more_connections() { (($(connections) > $1)); }
# Starts the manager and the unit; UI_PID is dictate-ui itself. The log goes on in $UI_LOG
start_unit() {
    write_unit
    : >"$UI_LOG"
    nested_spawn manager env HOME="$D/home" SYSTEMD_UNIT_PATH="$SCOPE_UNITS:/usr/lib/systemd/user" python3 "$ROOT/tests/systemd/under-unit.py" \
        --plain --add Delegate=yes --add KillMode=control-group dictate-ui -- /usr/lib/systemd/systemd --user --unit=default.target
    MANAGER_PID=$NESTED_LAST_PID
    nested_wait 15 test -S "$NESTED_RT/systemd/private" || return 1
    [[ $(user_ctl show -P UnitPath) == "$SCOPE_UNITS "* ]] || { echo "FAILED: unit.sh: this is not the private user manager"; exit 1; }
    user_ctl start dbus.socket graphical-session.target dictate-ui.service && nested_wait 20 more_connections 0 || return 1
    UI_PID=$(scope_ui_pid)
    ((UI_PID > 0))
}
# Ends the manager and everything in it
stop_unit() {
    UI_PID=""
    kill -TERM "$MANAGER_PID"
    nested_wait 15 gone "$MANAGER_PID" || return 1
    rm -f "$NESTED_RT/bus" "$NESTED_RT/systemd/private"
}
