# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Medien pausieren, solange aufgenommen wird (F2, PLAN-features.md), eingebunden von tests/wayland/run.sh nach lock.sh (nutzt
# dessen Helfer). Gegen Fake-Player (tests/wayland/fake-mpris) auf einem eigenen privaten Session-Bus (nie der echte Bus,
# nie ein Player des Users; Wächter unten): spielend -> pausiert beim Halten, fortgesetzt nach dem Loslassen; ein schon
# pausierter Player bleibt unberührt; vom Nutzer selbst gestartet -> nicht noch einmal gestartet; verschwindet mitten
# in der Aufnahme; Abbruch; Folgediktat in der Frist; SIGTERM während der Aufnahme; Funktion abgeschaltet; kein Bus; ein
# hängender Player (SIGSTOP) und einer, der Pause nie beantwortet: Halten und Loslassen bleiben so schnell wie sonst.
# Nie Namen, Titel oder Zustände im Log; nie Metadaten gelesen.

[[ ${DBUS_SYSTEM_BUS_ADDRESS:-} == "unix:path=$NESTED_RT/"* ]] || { echo "FAILED: media.sh: not on the private test bus"; exit 1; }
nested_private_bus mprisbus || { echo "FAILED: private session bus"; exit 1; }
SESSBUS=$NESTED_PRIVATE_BUS_ADDR
# Wächter: nur der private Bus im eigenen Laufzeitordner (kein Player des Users kann hier erreicht werden)
[[ $SESSBUS == "unix:path=$NESTED_RT/"* && $SESSBUS != "${DBUS_SESSION_BUS_ADDRESS:-x}" ]] || { echo "FAILED: media.sh: session bus is not the private one"; exit 1; }
FM_LOG=$D/fake-mpris.log
: >"$FM_LOG"
declare -A FM_PID
fm_start() { # NAME STATUS [ENV...]
    local n=$1 st=$2
    shift 2
    nested_spawn "fm-$n" env DBUS_SESSION_BUS_ADDRESS="$SESSBUS" FAKE_MPRIS_LOG="$FM_LOG" "$@" python3 "$HERE/fake-mpris" "$n" "$st"
    FM_PID[$n]=$NESTED_LAST_PID
    nested_wait 5 grep -q "^$n ready\$" "$FM_LOG"
}
fm_stop() { kill -CONT "${FM_PID[$1]}" 2>/dev/null; kill -TERM "${FM_PID[$1]}" 2>/dev/null; }
fm_n() { grep -c "^$1 $2\$" "$FM_LOG"; }  # NAME ZEILE: wie oft
fm_at_least() { (($(fm_n "$1" "$2") >= $3)); }  # NAME ZEILE N
fm_ctl() { # NAME METHODE ARG...
    gdbus call --address "$SESSBUS" -d "org.dictate.FakeMpris.$1" -o /org/mpris/MediaPlayer2 -m "org.dictate.FakeMpris.$2" "${@:3}" >/dev/null
}
hold_down() { echo 1 >"$KEYS"; press alt+e; }
hold_up() { echo 0 >"$KEYS"; }
ui_alive() { kill -0 "$UI_PID" 2>/dev/null; }
# nach jedem Diktat warten, bis der Mock ruhig ist und die Frist des Fortsetzens sicher vorbei ist
settle_media() { sleep 1.2; }

UI_SESSBUS=$SESSBUS restart_ui media || bad "media: restart dictate-ui with the private session bus"
check "media: dictate-ui answers on the private session bus setup" ui_alive

fm_start qqalpha Playing
fm_start qqbeta Paused
check "media: fake players are on the bus" bash -c "grep -c ready '$FM_LOG' | grep -qx 2"

# --- M1. Kurzes Antippen pausiert nichts (Aufnahme unter der Haltefrist von 300 ms) -----------------------------------
s0=$(count toggle)
"$UI" toggle >/dev/null 2>&1
"$UI" cancel >/dev/null 2>&1
check "media M1: tap started a recording" nested_wait 3 at_least toggle $((s0 + 1))
sleep 1.0
check "media M1: a short tap leaves the player alone (no pause, bus not even asked)" test "$(fm_n qqalpha Pause)" -eq 0 -a "$(fm_n qqalpha 'get PlaybackStatus')" -eq 0
sleep 0.4

# --- M2. Halten: nur der spielende Player pausiert, nach dem Loslassen fortgesetzt; Zeiten für Zero Friction ---------------
st0=$(count start)
t_press=$(now_ns)
hold_down
check "media M2: recording started" nested_wait 3 at_least start $((st0 + 1))
dt_start_ok=$((($(last_ns start) - t_press) / 1000000))
check "media M2: the playing player is paused" nested_wait 4 fm_at_least qqalpha Pause 1
sleep 0.3
check "media M2: the paused player is not touched (no pause, no play)" test "$(fm_n qqbeta Pause)" -eq 0 -a "$(fm_n qqbeta Play)" -eq 0
check "media M2: it is not resumed while recording" test "$(fm_n qqalpha Play)" -eq 0
sp0=$(count stop)
t_rel=$(now_ns)
hold_up
nested_wait 3 at_least stop $((sp0 + 1))
dt_stop_ok=$((($(last_ns stop) - t_rel) / 1000000))
check "media M2: the player is resumed after the release" nested_wait 4 fm_at_least qqalpha Play 1
check "media M2: the player that was paused before stays paused" test "$(fm_n qqbeta Play)" -eq 0
check "media M2: dictate-ui logs only a count" nested_wait 3 grep -q 'media: paused 1 player(s)' "$UI_LOG"
check "media: only PlaybackStatus is read (never metadata)" bash -c "! grep -q ' get Metadata\$' '$FM_LOG' && ! grep ' get ' '$FM_LOG' | grep -qv 'get PlaybackStatus\$'"
settle_media

# --- M3. Der Nutzer startet den Player zwischendurch selbst: nicht noch einmal gestartet -----------------------------------
play0=$(fm_n qqalpha Play)
hold_down
nested_wait 4 fm_at_least qqalpha Pause 2
fm_ctl qqalpha SetStatus Playing
hold_up
sleep 1.5
check "media M3: a player the user restarted is not started again" test "$(fm_n qqalpha Play)" -eq "$play0"
settle_media

# --- M4. Der Player verschwindet mitten in der Aufnahme: kein Absturz, nichts hängt ---------------------------------------
fm_start qqgamma Playing
hold_down
nested_wait 4 fm_at_least qqgamma Pause 1
fm_ctl qqgamma Vanish
sleep 0.3
hold_up
sleep 1.5
check "media M4: dictate-ui survives a player that vanished" ui_alive
settle_media

# --- M5. Abbruch (Mod+Ctrl+E): der Player läuft weiter ---------------------------------------------------------------------
fm_ctl qqalpha SetStatus Playing
play0=$(fm_n qqalpha Play)
pause0=$(fm_n qqalpha Pause)
hold_down
nested_wait 4 fm_at_least qqalpha Pause $((pause0 + 1))
press ctrl+alt+e
hold_up
check "media M5: cancel resumes the player" nested_wait 4 fm_at_least qqalpha Play $((play0 + 1))
settle_media

# --- M6. Folgediktat innerhalb der Frist: die Musik startet dazwischen nicht ---------------------------------------------
fm_ctl qqalpha SetStatus Playing
play0=$(fm_n qqalpha Play)
pause0=$(fm_n qqalpha Pause)
hold_down
nested_wait 4 fm_at_least qqalpha Pause $((pause0 + 1))
hold_up
sleep 0.25
"$UI" toggle >/dev/null 2>&1
sleep 1.0
check "media M6: a quick follow-up keeps the player paused in between" test "$(fm_n qqalpha Play)" -eq "$play0"
"$UI" toggle >/dev/null 2>&1
check "media M6: the player is resumed after the last recording" nested_wait 4 fm_at_least qqalpha Play $((play0 + 1))
settle_media

# --- M7. Hängende Player: Halten und Loslassen bleiben so schnell wie sonst ----------------------------------------------
# Eine Messung (Drücken bis `start`, Loslassen bis `stop` am Daemon) mit den Werten in dt_start/dt_stop; Kontrolle ohne Hänger
# unmittelbar davor, damit nur der Hänger den Unterschied macht (Zustand der Oberfläche und Last gleich)
measure_hold() {
    local st0 sp0 t
    st0=$(count start)
    t=$(now_ns)
    hold_down
    nested_wait 3 at_least start $((st0 + 1)) || return 1
    dt_start=$((($(last_ns start) - t) / 1000000))
    sleep 1.0
    sp0=$(count stop)
    t=$(now_ns)
    hold_up
    nested_wait 3 at_least stop $((sp0 + 1)) || return 1
    dt_stop=$((($(last_ns stop) - t) / 1000000))
    sleep 0.4
}
measure_hold || bad "media M7: control recording"
dt_start_ctl=$dt_start dt_stop_ctl=$dt_stop
settle_media
kill -STOP "${FM_PID[qqalpha]}"
measure_hold || bad "media M7: recording with a hung player"
dt_start_hung=$dt_start dt_stop_hung=$dt_stop
check "media M7: start with a hung player is as fast as without ($dt_start_hung ms against $dt_start_ctl ms)" test "$dt_start_hung" -lt $((dt_start_ctl + 250))
check "media M7: stop with a hung player is as fast as without ($dt_stop_hung ms against $dt_stop_ctl ms)" test "$dt_stop_hung" -lt $((dt_stop_ctl + 250))
check "media M7: dictate-ui is alive" ui_alive
kill -CONT "${FM_PID[qqalpha]}"
settle_media
fm_stop qqalpha
sleep 0.3
# ein Player, der Pause nie beantwortet
fm_start qqdelta Playing FAKE_MPRIS_HANG=pause
measure_hold || bad "media M7: recording with a player that never answers Pause"
dt_start_hang=$dt_start dt_stop_hang=$dt_stop
check "media M7: a player that never answers Pause costs nothing ($dt_start_hang ms start, $dt_stop_hang ms stop, control $dt_start_ctl/$dt_stop_ctl)" test "$dt_start_hang" -lt $((dt_start_ctl + 250)) -a "$dt_stop_hang" -lt $((dt_stop_ctl + 250))
check "media M7: it was asked to pause" test "$(fm_n qqdelta Pause)" -ge 1
settle_media
st0=$(count start)
hold_down
check "media M7: a recording right after still works" nested_wait 3 at_least start $((st0 + 1))
sp0=$(count stop)
hold_up
check "media M7: the recording stops before M8" nested_wait 3 at_least stop $((sp0 + 1))
check "media M7: overlay hidden before M8" nested_wait 5 overlay_down
fm_stop qqdelta

# --- M8. Beenden (SIGTERM) während der Aufnahme setzt fort -----------------------------------------------------------------
check "media M8: player ready" fm_start qqepsilon Playing FAKE_MPRIS_HANG=reply
cancel0=$(count cancel)
hold_down
# Signal after the player has paused, without waiting for the UI to finish its bus job.
check "media M8: player paused with the reply outstanding" nested_wait 4 fm_at_least qqepsilon 'paused without reply' 1
check "media M8: send SIGTERM" kill -TERM "$UI_PID"
check "media M8: SIGTERM during a recording resumes the player" nested_wait 4 fm_at_least qqepsilon Play 1
ui_exited() { ! ui_alive; }
nested_wait 5 ui_exited || { echo "FAILED: media M8: UI did not exit"; exit 1; }
check "media M8: UI exits cleanly" wait "$UI_PID"
UI_PID=""
check "media M8: control socket removed" test ! -e "$NESTED_RT/dictate/ui.sock"
check "media M8: recording cancelled" at_least cancel $((cancel0 + 1))
check "media M8: resumed exactly once" test "$(fm_n qqepsilon Play)" -eq 1
hold_up
cp "$UI_LOG" "$D/ui-media-sigterm.log"
fm_stop qqepsilon

# --- M9. Funktion abgeschaltet (features.pause_media = false) --------------------------------------------------------------
cp "$D/config.json" "$D/config.json.media"
echo '{"typing": {"output": "type"}, "features": {"pause_media": false}}' >"$D/config.json"
fm_start qqzeta Playing
UI_SESSBUS=$SESSBUS start_ui || bad "media: restart dictate-ui (disabled)"
nested_wait 15 grep -q 'connected to the daemon' "$UI_LOG"
hold_down
sleep 1.2
hold_up
sleep 1.0
check "media M9: switched off, the bus is not even asked" test "$(fm_n qqzeta Pause)" -eq 0 -a "$(fm_n qqzeta 'get PlaybackStatus')" -eq 0
cp "$D/config.json.media" "$D/config.json"
fm_stop qqzeta
cp "$UI_LOG" "$D/ui-media-off.log"

# --- M10. Kein Session-Bus: Diktat läuft wie immer, ein fester Hinweis im Debug-Log -------------------------------------------
kill -TERM "$UI_PID"
nested_wait 5 bash -c "! kill -0 $UI_PID 2>/dev/null"
start_ui || bad "media: restart dictate-ui (no session bus)"
nested_wait 15 grep -q 'connected to the daemon' "$UI_LOG"
st0=$(count start)
hold_down
check "media M10: no session bus, the recording starts" nested_wait 3 at_least start $((st0 + 1))
sleep 0.6
sp0=$(count stop)
hold_up
check "media M10: no session bus, the recording stops" nested_wait 3 at_least stop $((sp0 + 1))
check "media M10: a fixed note in the log" nested_wait 3 grep -q 'media: session bus not reachable' "$UI_LOG"
cp "$UI_LOG" "$D/ui-media-nobus.log"

# --- M11. Nie Namen, Titel oder Zustände im Log ----------------------------------------------------------------------------
check "media M11: no player name, title or state in any dictate-ui log of this section" bash -c "! cat '$D'/ui-media*.log '$UI_LOG' | grep -qE 'qq[a-z]+|org.mpris|Playing|Paused|qq-secret-title'"

fm_stop qqbeta
# Oberfläche wieder wie die übrigen Abschnitte sie erwarten
restart_ui media-end || bad "media: restart dictate-ui"
echo "media timing (ms): start $dt_start_ok (M2) / control $dt_start_ctl / hung $dt_start_hung / pause hangs $dt_start_hang; stop $dt_stop_ok (M2) / $dt_stop_ctl / $dt_stop_hung / $dt_stop_hang"
