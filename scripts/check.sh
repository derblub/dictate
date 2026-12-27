#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Alle Prüfungen von dictate in einem Befehl, billige zuerst; Abbruch beim ersten Fehler. Einzige Prüfquelle für den
# User, für Agenten (nur die betroffenen Schritte mit --only) und für eine spätere CI.
#
# Aufruf: scripts/check.sh              alles
#         scripts/check.sh --list       Schritte zeigen
#         scripts/check.sh --only a,b   nur diese Schritte (in der Reihenfolge der Liste)
#
# Schritte:
#   fmt     cargo fmt --all --check (rustfmt.toml)
#   xref    scripts/module-xref.py --check: no cycle between the modules of src/, no palette <-> diagnose or
#           tool -> daemon path, no &Config and no env::var in the core modules (phase 1 plan, block 2); under 1 s
#   deps    tests/deps/run.sh (tests of the check itself), then scripts/check-deps.sh: no workspace crate links a
#           package that scripts/deps-policy.txt forbids for it (cargo tree, offline, no build; phase 1 plan, section
#           2.2); a few seconds
#   recorder Unit-Tests des Empfängers für Testdiktate vom Handy (tests/speech/test_recorder_server.py: Ids, Format,
#           Größe, Header, Herkunft der Anfrage, Pfade, Dateirechte, Log, start/stop/check gegen Fakes); nur Python, etwa 16 s. Die App unter android/testrecorder baut
#           Gradle, nicht dieses Skript (android/testrecorder/README.md)
#   licenses cargo deny --workspace check licenses (alle Mitglieder; Erlaubnisliste in deny.toml) und THIRD-PARTY-LICENSES.txt passend zu
#           Cargo.lock und Toolchain (scripts/third-party-licenses.py --check); offline, ohne Build, unter 2 s
#   clippy  cargo clippy --release --all-targets, Warnungen sind Fehler (alle Mitglieder des Workspace, `default-members`)
#   unit    cargo test --release (Mock-Tests, ohne ignorierte; alle Mitglieder des Workspace)
#   startup Real services and settings windows one at a time, then dictation and overlay alone in nested niri
#   wayland dictate-ui im verschachtelten niri (kopfloses sway, pixman) gegen einen Mock-Daemon: Overlay ohne Fokus und
#           klick-durch, Kürzel aus niri/dictate-binds.kdl, Halten/Loslassen, Rückfall Umschalten, Abbruch; Textausgabe
#           über Eingabemethode, virtuelle Tastatur und Zwischenablage in GTK, Alacritty und xterm (XWayland);
#           Textaktionen (PRIMARY, Panel, Strom, Copy, Replace, Schließen, Maus) und Sperre über ein falsches logind
#           auf einem privaten System-Bus (tests/wayland/run.sh, output.sh, actions.sh, lock.sh; Harness
#           tests/wayland/nested/harness.sh, Laufzeitordner unter $DICTATE_TEST_ROOT/wl-run)
#   gui     Einstellungsfenster im verschachtelten niri gegen den Mock, jede Seite schwebend in voller Größe
#           (tests/gui/smoke.sh), dazu die Fenster der Werkzeuge und der Weg dorthin (tests/gui/ai.sh,
#           text.sh, actions.sh, palette.sh, diagnose.sh), das Aufteilen von config.toml auf der Seite General (tests/gui/split.sh), die Seite History mit Suche, Löschen und Aufbewahrung (tests/gui/history.sh), den Schalter für Medien (tests/gui/media.sh), den Schalter für Zahlen (tests/gui/numbers.sh), die Liste „Download“ der Seite Model (tests/gui/model.sh), den Schalter für den Vorlauf-Puffer (tests/gui/preroll.sh) und das Thema aus der Noctalia-Palette, dunkel und hell (tests/gui/theme.sh;
#           gemeinsame Teile tests/gui/lib.sh, Harness wie bei wayland)
#   speech  Vorlese-Testsatz über eine virtuelle Pulse-Quelle mit echtem Modell (tests/speech_testset.rs,
#           Schwellen und Mehrheitsregel in tests/speech/thresholds.tsv); ohne Aufnahmen übersprungen (Aufnahmen unter
#           $DICTATE_TEST_ROOT/audio/testset, übersteuert von DICTATE_TESTSET_DIR).
#           DICTATE_SPEECH_RUNS=1 scripts/check.sh --only speech: ein Lauf je Satz statt Mehrheit aus drei (schneller)
#           DICTATE_SPEECH_REGION=AT scripts/check.sh --only speech: dieselben Sätze mit der Stufe der Region AT (Standard DE)
#           DICTATE_SPEECH_PROMPT='…' scripts/check.sh --only speech: Whisper bekommt diesen Prompt (nur zum Messen, Standard leer = aus)
#           Beide Tests melden neben der CER eine zahlenblinde (Zahlen als Platzhalter, G7); die Schwellen gelten für die einfache CER
#           Danach, wenn $DICTATE_TEST_ROOT/audio/german/index.tsv da ist (scripts/synth-german-testset.py), der synthetische
#           deutsche Satz (tests/speech_german.rs: marks und start je Zeile, bekannte Fehlschläge in
#           tests/speech/german-known-misses.tsv); Ergebnis speech-german.tsv
#   gpu     übrige GPU-/Pulse-Tests (engine_real, stream_real ohne bench_*, daemon_pulse_real, daemon_audio_real,
#           audio::tests::list_sources_real); Testaudio unter $DICTATE_TEST_ROOT/audio (nicht im Repo, fehlt es,
#           scheitert der Schritt)
#
# Testordner DICTATE_TEST_ROOT (scripts/test-root.sh, Vorgabe ${XDG_CACHE_HOME:-$HOME/.cache}/dictate-test, auf
# blub /home/data/stt-test): Logs, Sperre, Laufzeitordner des verschachtelten niri, Testaudio; das Skript legt ihn an
# und nennt ihn zu Beginn. Die Sperre liegt im Ordner: zwei Läufe mit verschiedenen Ordnern sperren sich nicht.
# Logs je Lauf unter $DICTATE_TEST_ROOT/logs/check/<zeit>/<schritt>.log (latest zeigt auf den letzten Lauf); im
# Terminal stehen nur Schritt, Ergebnis und Zeit, bei Fehlern das Ende des Logs. Builds mit CARGO_BUILD_JOBS=4 (Hitze),
# nie zwei Läufe gleichzeitig (Sperrdatei). Echte Sitzung (niri), dictate.service und die Standard-Quelle/-Senke
# bleiben unberührt; verschachteltes niri, Mocks, Test-Daemons und eigene Pulse-Module werden auch bei Abbruch beendet.
#
# Gemeinsame Sperre des Rechners (blub): Alles Schwere (ab clippy: Builds, Tests, verschachteltes niri, GPU) läuft unter
# ~/.cache/blub-heavy.lock (`flock`, übersteuerbar mit BLUB_HEAVY_LOCK) und mit `nice -n 10`, damit nie zwei schwere Läufe
# verschiedener Projekte zugleich laufen (Hitze, Last). Das Skript WARTET auf die Sperre (Hinweis auf stderr), bricht
# nicht ab. Genommen wird sie einmal je Lauf, erst vor dem ersten schweren Schritt: --list, fmt und licenses (unter 2 s)
# brauchen sie nicht. Wiedereintritt: ist BLUB_HEAVY_HELD gesetzt (ein Aufrufer hält die Sperre schon), wird sie nicht
# noch einmal genommen; nach dem Nehmen setzt das Skript BLUB_HEAVY_HELD=1 für alle Kindprozesse. Aus: SKIP_FLOCK=1,
# CI=true oder kein `flock` (CI, andere Rechner). Die Sperre unter $DICTATE_TEST_ROOT (oben) bleibt zusätzlich: sie
# schützt die Testordner dieses Projekts, die gemeinsame Sperre die Maschine. CARGO_BUILD_JOBS ist 4, wenn nicht gesetzt.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT=$PWD
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" CARGO_TERM_COLOR=never
# GUI-Programme nie auf dem echten Desktop öffnen: die Schritte startup, wayland und gui starten sie nur im verschachtelten
# niri (tests/wayland/nested/harness.sh). Die echte Sitzung darum hier schon entfernen; ein Programm ohne eigenes
# Display findet so keins statt das echte (am 20.11. öffnete der damalige Schritt xephyr dictate-settings auf dem
# echten Desktop)
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET NIRI_SOCKET SWAYSOCK

# shellcheck source=test-root.sh
source "$ROOT/scripts/test-root.sh"
SKIP=77

need() { command -v "$1" >/dev/null || { echo "FAILED: $1 is not installed (needed by this step)." >&2; return 1; }; }
# The nested session and the input injector (separate workspace).
need_session() {
  need sway && need niri && need xkbcli && need python3 || return 1
  cargo build --locked --manifest-path tests/wayland/nested/Cargo.toml &&
    cargo test --locked --manifest-path tests/wayland/nested/Cargo.toml # Wächter (src/guard.rs)
}

need_nested() {
  need grim || return 1
  python3 -c 'import PIL' || { echo "FAILED: python-pillow is needed (screenshots)"; return 1; }
  need_session
}

step_fmt() { cargo fmt --all --check -- --color never; }
step_xref() { python3 scripts/module-xref.py --check; }
# A bytecode folder per run: CPython trusts a .pyc by the whole second of the source's mtime and its size, so a probe that is
# written, imported and reverted within one second would leave a cache that the next run uses for the reverted source
# (review of 10a, re-check R2). `-I` ignores PYTHONPYCACHEPREFIX, `-X pycache_prefix` still works.
step_recorder() { python3 -I -X pycache_prefix="$RUN/pycache" tests/speech/test_recorder_server.py; }
step_deps() { tests/deps/run.sh && scripts/check-deps.sh; }
step_licenses() {
  need cargo-deny || return 1
  cargo deny --offline --color never --workspace check licenses && python3 scripts/third-party-licenses.py --check
}
step_clippy() { cargo clippy --release --all-targets -- -D warnings; }
# Socket paths of dictate-text, dictate-actions, dictate-palette and dictate-diagnose that do not exist: no test daemon reaches the programs of the session, whose units may be
# installed on this machine (review of block 8, N7); tests that need the program start their own on a socket of their own
step_unit() { DICTATE_TEXT_SOCKET="$RUN/no-dictate-text.sock" DICTATE_ACTIONS_SOCKET="$RUN/no-dictate-actions.sock" DICTATE_PALETTE_SOCKET="$RUN/no-dictate-palette.sock" DICTATE_DIAGNOSE_SOCKET="$RUN/no-dictate-diagnose.sock" cargo test --release; }
step_startup() {
  python3 -c 'from gi.repository import Gio, GLib' || { echo "FAILED: python-gobject is needed (fake logind)"; return 1; }
  need_session || return 1
  cargo build --release --bin dictate --bin dictate-ui --bin dictate-text --bin dictate-text-settings \
    --bin dictate-actions --bin dictate-actions-settings --bin dictate-palette --bin dictate-palette-settings \
    --bin dictate-diagnose --bin dictate-diagnose-settings &&
    tests/wayland/startup.sh
}
step_wayland() {
  need_nested || return 1
  python3 -c 'import gi; gi.require_version("Gtk", "4.0"); from gi.repository import Gtk' ||
    { echo "FAILED: python-gobject with GTK 4 is needed (test window)"; return 1; }
  cargo build --release --bin dictate-ui --bin dictate-hotkey --bin dictate-actions --bin dictate-actions-panel --bin dictate-palette --bin dictate-palette-panel --bin dictate-diagnose --bin dictate-diagnose-panel &&
    DICTATE_TEST_LOGS="$RUN/wayland" tests/wayland/run.sh
}
step_gui() {
  need_nested && cargo build --release --bin dictate --bin dictate-settings --bin dictate-text --bin dictate-text-settings --bin dictate-actions --bin dictate-actions-settings --bin dictate-palette --bin dictate-palette-settings --bin dictate-diagnose --bin dictate-diagnose-settings &&
    LOGS="$RUN/gui" tests/gui/smoke.sh "$ROOT/target/release/dictate-settings" &&
    LOGS="$RUN/gui" tests/gui/history.sh "$ROOT/target/release/dictate-settings" &&
    LOGS="$RUN/gui" tests/gui/media.sh "$ROOT/target/release/dictate-settings" &&
    LOGS="$RUN/gui" tests/gui/numbers.sh "$ROOT/target/release/dictate-settings" &&
    LOGS="$RUN/gui" tests/gui/model.sh "$ROOT/target/release/dictate-settings" &&
    LOGS="$RUN/gui" tests/gui/preroll.sh "$ROOT/target/release/dictate-settings" &&
    LOGS="$RUN/gui" tests/gui/profiles.sh "$ROOT/target/release/dictate-settings" &&
    LOGS="$RUN/gui" tests/gui/theme.sh "$ROOT/target/release/dictate-settings" &&
    LOGS="$RUN/gui" tests/gui/ai.sh "$ROOT/target/release/dictate-settings" &&
    LOGS="$RUN/gui" tests/gui/split.sh "$ROOT/target/release/dictate-settings" &&
    LOGS="$RUN/gui" tests/gui/small.sh "$ROOT/target/release/dictate-settings" &&
    LOGS="$RUN/gui" tests/gui/text.sh "$ROOT/target/release/dictate-text" &&
    LOGS="$RUN/gui" tests/gui/actions.sh "$ROOT/target/release/dictate-actions" &&
    LOGS="$RUN/gui" tests/gui/palette.sh "$ROOT/target/release/dictate-palette" &&
    LOGS="$RUN/gui" tests/gui/diagnose.sh "$ROOT/target/release/dictate-diagnose"
}
step_speech() {
  if ! compgen -G "$TESTSET_AUDIO/t*.wav" >/dev/null; then
    echo "SKIPPED: no recordings in $TESTSET_AUDIO (test folder DICTATE_TEST_ROOT=$DICTATE_TEST_ROOT; record them with scripts/record-testset.sh)"
    return $SKIP
  fi
  need pactl && need paplay &&
    DICTATE_NO_FALLBACK=1 DICTATE_SPEECH_OUT="$RUN/speech.tsv" cargo test --release --test speech_testset testset_over_pulse -- --ignored --nocapture --test-threads=1 &&
    step_speech_german
}
# Synthetic German set (tests/speech_german.rs, scripts/synth-german-testset.py): runs only when its audio exists
step_speech_german() {
  if [[ ! -f "$GERMAN_AUDIO/index.tsv" ]]; then
    echo "no synthetic German set in $GERMAN_AUDIO, skipped (scripts/synth-german-testset.py)"
    return 0
  fi
  DICTATE_NO_FALLBACK=1 DICTATE_SPEECH_OUT="$RUN/speech-german.tsv" cargo test --release --test speech_german german_set_over_pulse -- --ignored --nocapture --test-threads=1
}
step_gpu() {
  need pactl && need paplay && need sox && need pipewire && need wireplumber && need pipewire-pulse && need pw-cli || return 1
  # Eigene Nullsenke als Quelle für daemon_audio_real (wird nach dem Schritt sicher wieder entladen)
  local sink="dictate_check_$$"
  pactl load-module module-null-sink "sink_name=$sink" sink_properties=device.description=dictate-check >/dev/null
  DICTATE_NO_FALLBACK=1 DICTATE_TEST_SOURCE="$sink.monitor" cargo test --release --test engine_real --test stream_real --test daemon_pulse_real --test daemon_audio_real --test daemon_preroll_pulse \
    -- --ignored --nocapture --test-threads=1 --skip bench_ &&
    DICTATE_NO_FALLBACK=1 cargo test --release --lib audio::tests::list_sources_real -- --ignored --exact
}

# name, in der Reihenfolge, in der sie laufen (billig zuerst)
steps=(fmt xref deps recorder licenses clippy unit startup wayland gui speech gpu)
# Schritte ohne gemeinsame Sperre (je unter etwa 2 s, kein Build)
cheap_steps=" fmt xref deps recorder licenses "

# Gemeinsame Sperre des Rechners nehmen (siehe Kopf): einmal je Lauf, wartend; Deskriptor 8 bleibt offen, die Kinder
# erben ihn, die Sperre fällt mit dem letzten Prozess. Danach läuft dieser Prozess und jedes Kind mit `nice -n 10`.
host_lock_held=0
host_lock_take() {
  [[ "$host_lock_held" -eq 0 && -z "${BLUB_HEAVY_HELD:-}" ]] || return 0
  [[ "${SKIP_FLOCK:-0}" != 1 && "${CI:-}" != true ]] && command -v flock >/dev/null 2>&1 || return 0
  local file="${BLUB_HEAVY_LOCK:-$HOME/.cache/blub-heavy.lock}"
  mkdir -p "$(dirname "$file")"
  exec 8>>"$file"
  if ! flock -n 8; then
    echo "heavy: waiting for the host lock ($file), a heavy run of another project is on ..." >&2
    flock 8
  fi
  host_lock_held=1
  export BLUB_HEAVY_HELD=1
  renice -n 10 -p $$ >/dev/null 2>&1 || true
}

only=""
case "${1:-}" in
  "")
    [[ $# -eq 0 ]] || { echo "Empty argument (see the header of this script)" >&2; exit 2; }
    ;;
  --list)
    [[ $# -eq 1 ]] || { echo "--list takes no argument" >&2; exit 2; }
    printf '%s\n' "${steps[@]}"
    exit 0
    ;;
  --only)
    [[ $# -eq 2 && -n "${2//[, ]/}" ]] || { echo "--only needs one comma separated list of steps (see --list)" >&2; exit 2; }
    only="$2"
    IFS=, read -ra wanted <<<"$only"
    for w in "${wanted[@]}"; do
      [[ " ${steps[*]} " == *" $w "* ]] || { echo "Unknown step: $w (see --list)" >&2; exit 2; }
    done
    ;;
  *)
    echo "Unknown option: $1 (see the header of this script)" >&2
    exit 2
    ;;
esac

# Testordner erst nach den Argumenten auflösen (--list braucht ihn nicht); exportiert für Testskripte und cargo test
dictate_test_root || exit 2
LOGROOT=$DICTATE_TEST_ROOT/logs/check
TESTSET_AUDIO=${DICTATE_TESTSET_DIR:-$DICTATE_TEST_ROOT/audio/testset}
GERMAN_AUDIO=${DICTATE_GERMAN_DIR:-$DICTATE_TEST_ROOT/audio/german}
mkdir -p "$LOGROOT"
exec 9>"$LOGROOT/.lock"
flock -n 9 || { echo "FAILED: another scripts/check.sh is running (lock $LOGROOT/.lock)" >&2; exit 1; }
# The logs of speech and gpu (speech.log, speech.tsv, gpu.log) hold the text the recognizer heard in the recordings of the
# test set: test recordings, not user dictation. They stay local. $DICTATE_TEST_ROOT lies outside the repository, .gitignore
# also covers logs/check/ in case someone points it into the tree, and CI runs only fmt, licenses, clippy and unit and
# uploads no artifacts. Do not attach these files to an issue or a pull request.
RUN="$LOGROOT/$(date +%Y%m%d-%H%M%S)"
mkdir -p "$RUN"
ln -sfn "$RUN" "$LOGROOT/latest"
echo "test folder: $DICTATE_TEST_ROOT (DICTATE_TEST_ROOT), logs: $RUN"
# Nur die letzten 20 Läufe behalten
ls -1dt "$LOGROOT"/2*/ 2>/dev/null | tail -n +21 | xargs -r rm -rf --

# Eigene Pulse-Module (Nullsenken der Tests und dieses Skripts), die vor dem Lauf schon da waren, gehören jemand
# anderem und bleiben.
# Ohne Pulse-Server (oder ohne pactl, etwa in der CI) gibt es keine eigenen Module; das darf unter pipefail nichts abbrechen
our_modules() { { pactl list short modules 2>/dev/null || true; } | awk '/sink_name=dictate_(e2e|check)_/ {print $1}'; }
modules_before=" $(our_modules | tr '\n' ' ') "

step_pid=""
cleanup() {
  local status=$?
  trap - EXIT INT TERM
  if [[ -n "$step_pid" ]] && kill -0 "$step_pid" 2>/dev/null; then
    # Der Schritt läuft in einer eigenen Prozessgruppe (set -m): alles darin beenden
    kill -TERM -- "-$step_pid" 2>/dev/null || true
    # Zeit zum Aufräumen geben (die Schritte wayland und gui bauen ihr verschachteltes niri selbst ab, dessen
    # Clients in eigenen Prozessgruppen laufen), höchstens 10 s
    local i
    for i in $(seq 100); do
      # die ganze Gruppe, nicht nur die Subshell: die stirbt sofort, ihr Testskript räumt dann noch auf
      kill -0 -- "-$step_pid" 2>/dev/null || break
      sleep 0.1
    done
    kill -KILL -- "-$step_pid" 2>/dev/null || true
  fi
  local m
  for m in $(our_modules); do
    [[ "$modules_before" == *" $m "* ]] || { pactl unload-module "$m" && echo "cleanup: unloaded pulse module $m"; }
  done
  exit "$status"
}
trap cleanup EXIT
trap 'echo; echo "interrupted"; exit 130' INT TERM

set -m
started=$SECONDS
ran=0
summary=()
for name in "${steps[@]}"; do
  if [[ -n "$only" && ",$only," != *",$name,"* ]]; then
    continue
  fi
  [[ "$cheap_steps" == *" $name "* ]] || host_lock_take
  log="$RUN/$name.log"
  printf '==> %-8s ' "$name"
  t0=$SECONDS
  # Eigene Prozessgruppe und Subshell mit eigenem `set -e`: ein Schritt, der halb scheitert, hält dort an
  ( set -e; "step_$name" ) >"$log" 2>&1 </dev/null &
  step_pid=$!
  set +e
  wait "$step_pid"
  status=$?
  set -e
  step_pid=""
  # Nach jedem Schritt: übrig gebliebene eigene Pulse-Module entladen (Tests, die abstürzen, kommen nicht mehr dazu)
  for m in $(our_modules); do
    [[ "$modules_before" == *" $m "* ]] || { pactl unload-module "$m"; echo "cleanup: unloaded pulse module $m" >>"$log"; }
  done
  secs=$((SECONDS - t0))
  if [[ "$status" -eq $SKIP ]]; then
    echo "skipped ($secs s): $(tail -1 "$log")"
    summary+=("$(printf '%-8s skipped %5d s' "$name" "$secs")")
    continue
  fi
  if [[ "$status" -ne 0 ]]; then
    echo "FAILED ($secs s), log: $log"
    tail -n 30 "$log" | sed 's/^/    /'
    summary+=("$(printf '%-8s FAILED  %5d s' "$name" "$secs")")
    printf '%s\n' "${summary[@]}"
    exit 1
  fi
  extra=""
  [[ "$name" == speech ]] && extra=" — $(grep -m1 '^total CER' "$log" || true)"
  echo "ok ($secs s)$extra"
  summary+=("$(printf '%-8s ok      %5d s' "$name" "$secs")")
  ran=$((ran + 1))
done
if [[ "$ran" -eq 0 && ${#summary[@]} -eq 0 ]]; then
  echo "FAILED: no step was run." >&2
  exit 1
fi
echo "---"
printf '%s\n' "${summary[@]}"
echo "All checks passed ($ran ok, $((${#summary[@]} - ran)) skipped, $((SECONDS - started)) s). Logs: $RUN"
