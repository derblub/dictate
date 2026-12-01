#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Abnahme von CLI und Daemon für den ONNX-Build ohne CUDA/NVIDIA-Treiber (E3a, PLAN-features.md).
# Prüft `readelf -d` und `ldd` für `dictate`, `dictate-ui` und `dictate-settings`, startet `dictate transcribe`
# (Batch und `--stream`) sowie `dictate daemon` gegen eine virtuelle Pulse-Nullsenke und prüft die Erkennung
# über das eingebaute Vorgabemodell (Parakeet int8 + Silero-VAD).
#
# Aufruf: scripts/verify-no-cuda.sh [--bin-dir DIR] [--parakeet-dir DIR] [--vad FILE] [--wav FILE] [--expect REGEX]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN_DIR="$ROOT/target/release"
TEST_ROOT="${DICTATE_TEST_ROOT:-}"
PARAKEET_SRC="${DICTATE_PARAKEET_MODEL:-${TEST_ROOT:+$TEST_ROOT/models/parakeet-tdt-0.6b-v3-onnx}}"
VAD_SRC="${DICTATE_VAD_MODEL:-$HOME/.local/share/dictate/models/ggml-silero-v5.1.2.bin}"
WAV="${DICTATE_VERIFY_WAV:-${TEST_ROOT:+$TEST_ROOT/audio/testset/t01.wav}}"
EXPECT="${DICTATE_VERIFY_EXPECT:-test.*(1|eins).*(2|zwei).*(3|drei)}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --bin-dir) BIN_DIR=$2; shift 2 ;;
    --parakeet-dir) PARAKEET_SRC=$2; shift 2 ;;
    --vad) VAD_SRC=$2; shift 2 ;;
    --wav) WAV=$2; shift 2 ;;
    --expect) EXPECT=$2; shift 2 ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
done

for cmd in readelf ldd python3 pactl paplay; do
  command -v "$cmd" >/dev/null || { echo "FAILED: missing $cmd" >&2; exit 1; }
done
for bin in dictate dictate-ui dictate-settings; do
  [[ -x $BIN_DIR/$bin ]] || { echo "FAILED: $BIN_DIR/$bin is not executable" >&2; exit 1; }
done
[[ -d $PARAKEET_SRC ]] || { echo "FAILED: Parakeet model directory missing: $PARAKEET_SRC" >&2; exit 1; }
[[ -f $VAD_SRC ]] || { echo "FAILED: Silero VAD model missing: $VAD_SRC" >&2; exit 1; }
[[ -f $WAV ]] || { echo "FAILED: test audio missing: $WAV" >&2; exit 1; }

echo "==> checking dynamic libraries in $BIN_DIR"
readelf -d "$BIN_DIR/dictate" | grep -F 'libonnxruntime.so.1'
if find "$BIN_DIR" -maxdepth 2 -name 'libonnxruntime*' | grep .; then
  echo "FAILED: bundled libonnxruntime found in $BIN_DIR" >&2
  exit 1
fi
CUDA_LIB_RE='(^|[[:space:]/[])(lib(cuda|cudart|cublas|cudnn|nvrtc)|nvidia)'
for bin in dictate dictate-ui dictate-settings; do
  if readelf -d "$BIN_DIR/$bin" | grep -Ei "$CUDA_LIB_RE"; then
    echo "FAILED: $bin has CUDA/NVIDIA NEEDED entry" >&2
    exit 1
  fi
  ldd_out=$(ldd "$BIN_DIR/$bin")
  if echo "$ldd_out" | grep -Ei "$CUDA_LIB_RE"; then
    echo "FAILED: ldd of $bin references CUDA/NVIDIA" >&2
    exit 1
  fi
  if echo "$ldd_out" | grep -F 'not found'; then
    echo "FAILED: ldd of $bin has missing libraries" >&2
    exit 1
  fi
  echo "ok   $bin: no CUDA/NVIDIA libraries, all shared deps resolved"
done

TMP="$(mktemp -d)"
DAEMON_PID=""
PULSE_MOD=""
STARTED_PULSE=0
cleanup() {
  local rc=$?
  trap - EXIT INT TERM
  if [[ -n $DAEMON_PID ]] && kill -0 "$DAEMON_PID" 2>/dev/null; then
    kill -TERM "$DAEMON_PID" 2>/dev/null || true
    wait "$DAEMON_PID" 2>/dev/null || true
  fi
  if [[ -n $PULSE_MOD ]]; then
    pactl unload-module "$PULSE_MOD" >/dev/null 2>&1 || true
  fi
  if [[ $STARTED_PULSE -eq 1 ]]; then
    pulseaudio --kill >/dev/null 2>&1 || true
  fi
  rm -rf "$TMP"
  exit "$rc"
}
trap cleanup EXIT INT TERM

mkdir -p "$TMP/data/dictate/models/parakeet-tdt-0.6b-v3-int8" "$TMP/config/dictate" "$TMP/state" "$TMP/cache" "$TMP/run/dictate"
chmod 700 "$TMP/run" "$TMP/run/dictate"
for f in nemo128.onnx encoder-model.int8.onnx decoder_joint-model.int8.onnx vocab.txt; do
  [[ -f $PARAKEET_SRC/$f ]] || { echo "FAILED: missing $PARAKEET_SRC/$f" >&2; exit 1; }
  ln -s "$PARAKEET_SRC/$f" "$TMP/data/dictate/models/parakeet-tdt-0.6b-v3-int8/$f"
done
ln -s "$VAD_SRC" "$TMP/data/dictate/models/ggml-silero-v5.1.2.bin"

export XDG_DATA_HOME="$TMP/data"
export XDG_CONFIG_HOME="$TMP/config"
export XDG_STATE_HOME="$TMP/state"
export XDG_CACHE_HOME="$TMP/cache"
export XDG_RUNTIME_DIR="$TMP/run"
export DICTATE_SOCKET="$TMP/run/dictate/control.sock"

EMPTY_CFG="$TMP/empty.toml"
: >"$EMPTY_CFG"

echo "==> verifying missing-model guidance without models"
missing_out=$(XDG_DATA_HOME="$TMP/empty-data" "$BIN_DIR/dictate" --config "$EMPTY_CFG" transcribe "$WAV" 2>&1 || true)
echo "$missing_out" | grep -q 'Parakeet model folder not found' || { echo "FAILED: missing-model message unexpected: $missing_out" >&2; exit 1; }
echo "ok   missing default model prints guided hint"

echo "==> verifying CLI batch transcribe (default Parakeet int8)"
batch_out=$("$BIN_DIR/dictate" --config "$EMPTY_CFG" transcribe "$WAV")
echo "batch: $batch_out"
echo "$batch_out" | grep -Eiq "$EXPECT" || { echo "FAILED: batch transcript '$batch_out' did not match /$EXPECT/i" >&2; exit 1; }
echo "ok   CLI batch transcribe recognized expected sentence"

echo "==> verifying CLI --stream transcribe (default Parakeet int8)"
stream_out=$("$BIN_DIR/dictate" --config "$EMPTY_CFG" transcribe --stream "$WAV")
stream_final=$(printf '%s\n' "$stream_out" | python3 -c '
import json, sys
texts = [json.loads(line).get("text", "") for line in sys.stdin if line.strip().startswith("{") and json.loads(line).get("event") == "final"]
print(texts[-1] if texts else "")
')
echo "stream final: $stream_final"
echo "$stream_final" | grep -Eiq "$EXPECT" || { echo "FAILED: stream transcript '$stream_final' did not match /$EXPECT/i" >&2; exit 1; }
echo "ok   CLI --stream transcribe recognized expected sentence"

if ! pactl info >/dev/null 2>&1; then
  pulseaudio --daemonize=yes --exit-idle-time=-1 --disallow-exit >/dev/null 2>&1
  STARTED_PULSE=1
  for _ in $(seq 1 30); do
    pactl info >/dev/null 2>&1 && break
    sleep 0.1
  done
fi

SINK="dictate_nocuda_$$"
PULSE_MOD=$(pactl load-module module-null-sink "sink_name=$SINK" sink_properties=device.description=dictate-nocuda)

DAEMON_CFG="$TMP/daemon.toml"
printf 'source = "%s.monitor"\nidle_unload_s = 0\n' "$SINK" >"$DAEMON_CFG"

echo "==> verifying daemon startup and live dictation over virtual Pulse sink"
"$BIN_DIR/dictate" --config "$DAEMON_CFG" daemon >"$TMP/daemon.log" 2>&1 &
DAEMON_PID=$!

python3 - "$DICTATE_SOCKET" "$WAV" "$SINK" "$EXPECT" <<'PY'
import json, re, socket, subprocess, sys, time

sock_path, wav_path, sink, expect = sys.argv[1:5]
deadline = time.monotonic() + 20.0
while time.monotonic() < deadline:
    try:
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(2.0)
            s.connect(sock_path)
            s.sendall(b'{"cmd":"status"}\n')
            r = json.loads(s.makefile().readline())
            if r.get("ok") and r.get("state") == "idle":
                break
    except OSError:
        pass
    time.sleep(0.1)
else:
    raise SystemExit("daemon did not reach idle state within 20s")

def req(obj):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(5.0)
        s.connect(sock_path)
        s.sendall((json.dumps(obj) + "\n").encode())
        return json.loads(s.makefile().readline())

cfg = req({"cmd": "get_config"})
assert cfg.get("ok") and cfg.get("model_ready") is True, cfg

sub = socket.socket(socket.AF_UNIX)
sub.settimeout(30.0)
sub.connect(sock_path)
sub.sendall(b'{"cmd":"subscribe"}\n')
f = sub.makefile()
init_ev = json.loads(f.readline())
assert init_ev.get("event") == "state", f"subscribe failed: {init_ev}"

r = req({"cmd": "start"})
assert r.get("ok"), r

while True:
    ev = json.loads(f.readline())
    if ev.get("event") == "state" and ev.get("state") == "listening":
        break

subprocess.run(["paplay", f"--device={sink}", wav_path], check=True)
time.sleep(0.3)
r = req({"cmd": "stop"})
assert r.get("ok"), r

final_text = None
while True:
    ev = json.loads(f.readline())
    if ev.get("event") == "final":
        final_text = ev.get("text", "")
        break

print(f"daemon final: {final_text!r}")
if not re.search(expect, final_text or "", re.IGNORECASE):
    raise SystemExit(f"daemon final {final_text!r} did not match /{expect}/i")

r = req({"cmd": "shutdown"})
assert r.get("ok"), r
sub.close()
PY

wait "$DAEMON_PID"
DAEMON_PID=""
echo "ok   daemon loaded Parakeet without NVIDIA/CUDA and recognized sentence"
