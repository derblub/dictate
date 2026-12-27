#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Phase 1, block 14. Start each real process separately. No audio, provider, probe or model is needed.
set -o pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd) || exit 1
bin=$(cd "$here/../../target/release" && pwd) || exit 1
# shellcheck source=nested/harness.sh
source "$here/nested/harness.sh"

fail() { echo "FAIL  startup: $*" >&2; exit 1; }
cleanup() {
    local rc=$?
    trap - EXIT INT TERM
    if [[ -n ${NESTED_RT:-} ]]; then nested_down || rc=1; fi
    if [[ -n ${session_home:-} ]]; then rm -rf -- "$session_home"; fi
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
unset DISPLAY WAYLAND_SOCKET WAYLAND_DISPLAY NIRI_SOCKET SWAYSOCK NESTED_KEEP NESTED_EXTRA_KDL NESTED_NIRI_ENV NESTED_ANIM
unset DICTATE_SETTINGS_LOCK DICTATE_PALETTE LISTEN_FDS LISTEN_PID LISTEN_FDNAMES
export NESTED_XWAYLAND=0 NESTED_MODE=2600x1950
[[ -n $WL_RUN_BASE ]] || fail "test root"
mkdir -p "$WL_RUN_BASE" || fail "test root"
session_home=$(mktemp -d "$WL_RUN_BASE/empty.XXXXXX") || fail "empty session home"
export HOME="$session_home"
nested_up || fail "nested niri"
[[ -n $WL_RUN_BASE && $XDG_RUNTIME_DIR == "$WL_RUN_BASE"/* && $DBUS_SYSTEM_BUS_ADDRESS == "unix:path=$NESTED_RT/"* ]] || fail "private session"
nested_private_bus session || fail "session bus"
export DBUS_SESSION_BUS_ADDRESS="$NESTED_PRIVATE_BUS_ADDR" NIRI_SOCKET="$NESTED_NIRI_SOCKET"
export PULSE_SERVER="unix:$NESTED_RT/no-pulse" XDG_SESSION_ID=2
export DICTATE_SOCKET="$NESTED_RT/control.sock" DICTATE_UI_SOCKET="$NESTED_RT/ui.sock"
export DICTATE_TEXT_SOCKET="$NESTED_RT/text.sock" DICTATE_ACTIONS_SOCKET="$NESTED_RT/actions.sock"
export DICTATE_PALETTE_SOCKET="$NESTED_RT/palette.sock" DICTATE_DIAGNOSE_SOCKET="$NESTED_RT/diagnose.sock"

fresh_home() {
    HOME=$(mktemp -d "$NESTED_DIR/home.XXXXXX") || fail "empty home"
    export HOME XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share" XDG_STATE_HOME="$HOME/.local/state" XDG_CACHE_HOME="$HOME/.cache"
    # An explicit --config must exist. Keep this empty file outside the home, also for the daemon.
    local dir
    dir=$(mktemp -d "$NESTED_DIR/config.XXXXXX") || fail "private configuration"
    config="$dir/config.toml"
    : >"$config" || fail "empty configuration"
}
fresh_home
nested_spawn logind env DBUS_SESSION_BUS_ADDRESS="$DBUS_SYSTEM_BUS_ADDRESS" FAKE_LOGIND_LOG="$NESTED_DIR/logind.calls" python3 "$here/fake-logind"
nested_wait 5 grep -q ready "$NESTED_DIR/logind.log" || fail "fake logind"

# Start clients by PID. No process group or session-wide signal. The harness covers early exits.
start() {
    local name=$1
    shift
    WAYLAND_DISPLAY="$NESTED_NIRI_WL" "$@" >"$NESTED_DIR/$name.log" 2>&1 &
    pid=$!
    NESTED_PIDS+=("$pid")
}
stop_last() {
    kill -TERM "$pid" || fail "$1 exited early"
    nested_wait 5 gone "$pid" || fail "$1 did not stop"
    wait "$pid" 2>/dev/null
    unset 'NESTED_PIDS[-1]'
}
gone() { ! kill -0 "$1" 2>/dev/null; }
window() {
    nmsg -j windows | python3 -c 'import json,sys
sys.exit(0 if any(w.get("app_id")==sys.argv[1] and w.get("pid")==int(sys.argv[2]) for w in json.load(sys.stdin)) else 1)' "$1" "$pid"
}
# The same harmless unsupported command has a defined answer on all four sockets.
answers() {
    python3 - "$1" "$2" <<'PY'
import json, socket, sys
with socket.socket(socket.AF_UNIX) as s:
    s.settimeout(1)
    s.connect(sys.argv[1])
    s.sendall(json.dumps({"cmd": sys.argv[2]}).encode() + b"\n")
    reply = json.loads(s.makefile("rb").readline(65536))
    if sys.argv[2] == "status":
        sys.exit(0 if reply.get("ok") is True else 1)
    sys.exit(0 if reply.get("ok") is False and reply.get("error") == "unknown request" else 1)
PY
}

for tool in text actions palette diagnose; do
    fresh_home
    socket="$NESTED_RT/$tool.sock"
    start "$tool" "$bin/dictate-$tool" serve --config "$config" --socket "$socket"
    nested_wait 10 answers "$socket" nothing || fail "$tool did not answer"
    stop_last "$tool"
    rm -f -- "$socket" || fail "remove private socket"
    fresh_home
    start "$tool-settings" "$bin/dictate-$tool" settings --config "$config"
    nested_wait 15 window "dictate-$tool-settings" || fail "$tool settings did not open alone"
    stop_last "$tool settings"
    for other in "$DICTATE_SOCKET" "$DICTATE_UI_SOCKET" "$DICTATE_TEXT_SOCKET" "$DICTATE_ACTIONS_SOCKET" "$DICTATE_PALETTE_SOCKET" "$DICTATE_DIAGNOSE_SOCKET"; do
        [[ ! -e $other ]] || fail "$tool started another service"
    done
    echo "ok    dictate-$tool and its window each start alone"
done

fresh_home
mkdir "$NESTED_DIR/fakes" || fail "empty programs directory"
start daemon "$bin/dictate" --config "$config" daemon
daemon=$pid
nested_wait 15 answers "$DICTATE_SOCKET" status || fail "dictation did not answer"
start overlay env DICTATE_LOG=info "$bin/dictate-ui" run --fake-keys "$NESTED_DIR/keys" --fake-programs "$NESTED_DIR/fakes"
nested_wait 15 test -S "$DICTATE_UI_SOCKET" || fail "overlay control socket"
nested_wait 15 grep -q 'connected to the daemon' "$NESTED_DIR/overlay.log" || fail "overlay did not connect"
nested_wait 5 answers "$DICTATE_SOCKET" status || fail "dictation with overlay"
for socket in "$DICTATE_TEXT_SOCKET" "$DICTATE_ACTIONS_SOCKET" "$DICTATE_PALETTE_SOCKET" "$DICTATE_DIAGNOSE_SOCKET"; do
    [[ ! -e $socket ]] || fail "tool socket appeared"
done
stop_last overlay
pid=$daemon
stop_last daemon
echo "ok    dictate and its overlay start without tool services"
