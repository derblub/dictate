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

for cmd in cp readelf ldd python3 pactl paplay; do
  command -v "$cmd" >/dev/null || { echo "FAILED: missing $cmd" >&2; exit 1; }
done
for bin in dictate dictate-ui dictate-settings dictate-model-download; do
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
for bin in dictate dictate-ui dictate-settings dictate-model-download; do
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

MODEL_DIR="$TMP/data/dictate/models/parakeet-tdt-0.6b-v3-int8"
mkdir -p "$MODEL_DIR" "$TMP/config/dictate" "$TMP/state" "$TMP/cache" "$TMP/run/dictate"
chmod 700 "$TMP/run" "$TMP/run/dictate"
for f in nemo128.onnx encoder-model.int8.onnx decoder_joint-model.int8.onnx vocab.txt; do
  [[ -f $PARAKEET_SRC/$f ]] || { echo "FAILED: missing $PARAKEET_SRC/$f" >&2; exit 1; }
  cp --reflink=auto -- "$PARAKEET_SRC/$f" "$MODEL_DIR/$f"
  [[ -f $MODEL_DIR/$f && ! -L $MODEL_DIR/$f ]] || { echo "FAILED: expected a regular file for $f" >&2; exit 1; }
done
cp --reflink=auto -- "$VAD_SRC" "$TMP/data/dictate/models/ggml-silero-v5.1.2.bin"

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
echo "$missing_out" | grep -q 'Parakeet model folder not found' || { echo "FAILED: missing-model message unexpected" >&2; exit 1; }
echo "ok   missing default model prints guided hint"

echo "==> verifying CLI batch transcribe (default Parakeet int8)"
batch_out=$("$BIN_DIR/dictate" --config "$EMPTY_CFG" transcribe "$WAV")
echo "$batch_out" | grep -Eiq "$EXPECT" || { echo "FAILED: unexpected batch result" >&2; exit 1; }
echo "ok   CLI batch transcribe recognized expected sentence"

echo "==> verifying CLI --stream transcribe (default Parakeet int8)"
stream_out=$("$BIN_DIR/dictate" --config "$EMPTY_CFG" transcribe --stream "$WAV")
stream_final=$(printf '%s\n' "$stream_out" | python3 -c '
import json, sys
texts = [json.loads(line).get("text", "") for line in sys.stdin if line.strip().startswith("{") and json.loads(line).get("event") == "final"]
print(texts[-1] if texts else "")
')
echo "$stream_final" | grep -Eiq "$EXPECT" || { echo "FAILED: unexpected stream result" >&2; exit 1; }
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

# Keep the managed int8 fixture offline, including on hosts eligible for fp32.
: >"$MODEL_DIR/.dictate-fp32-retry"
# The unit of the daemon starts the download helper next to it; here it runs first, and the marker keeps it off the network.
"$BIN_DIR/dictate-model-download"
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
assert cfg.get("ok") and cfg.get("model_ready") is True, "default model not ready"
deadline = time.monotonic() + 20
while (cfg.get("parakeet_upgrade") or {}).get("running") or "Encoder: pending" in cfg["engine"]["reason"]:
    if time.monotonic() >= deadline:
        raise SystemExit("daemon did not finish selecting the offline encoder")
    time.sleep(0.1)
    cfg = req({"cmd": "get_config"})
reason = cfg["engine"]["reason"]
assert "Encoder: int8" in reason, "expected the default int8 encoder"
if "parakeet_upgrade" in cfg or "fp32 unavailable at startup" in reason:
    assert (cfg.get("parakeet_upgrade") or {}).get("deferred"), "expected a deferred offline upgrade"
    print("ok   background fp32 download deferred")

sub = socket.socket(socket.AF_UNIX)
sub.settimeout(30.0)
sub.connect(sock_path)
sub.sendall(b'{"cmd":"subscribe"}\n')
f = sub.makefile()
init_ev = json.loads(f.readline())
assert init_ev.get("event") == "state", "subscribe failed"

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

if not re.search(expect, final_text or "", re.IGNORECASE):
    raise SystemExit("unexpected live dictation result")

r = req({"cmd": "shutdown"})
assert r.get("ok"), r
sub.close()
PY

wait "$DAEMON_PID"
DAEMON_PID=""
echo "ok   daemon loaded Parakeet without NVIDIA/CUDA and recognized sentence"
