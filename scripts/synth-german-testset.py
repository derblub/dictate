#!/usr/bin/env python3
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthesises the spoken rows of the German test set (PLAN-german-commands.md, 6.3) with local voices.

Usage: python3 -I scripts/synth-german-testset.py --out DIR --piper-dir DIR --apptor-dir DIR [--set FILE]
                                                  [--per-class 4] [--numbers 12]

Run it with a Python that has `onnxruntime`, `numpy` and `num2words` (only the Austrian voice needs them; the Piper
voices are called through the `piper` program). Nothing is written into the repository: `--out` is
`$DICTATE_TEST_ROOT/audio/german` (`tests/speech_german.rs` reads it there).

Rows: only inputs that are a spoken form (no digit and no written mark, not the class `recognizer`), no undo and no
empty expectation. Per class the first, last and evenly spaced rows between them, per class and region group
(`--per-class`, `--numbers` for the class `number`; AT and CH take half), so the pick covers each class without a
hand-made list; the same set file and the same options give the same pick.

Voices (names and licences are in PLAN-german-commands.md, M7): rows of region DE (and `*`) are read by Piper
`de_DE-thorsten-medium` (data CC0, trained from a CC0 base voice), rows of region CH by Piper `de_DE-kerstin-medium` (data
CC0, trained from the CC BY 4.0 Hi-Fi TTS voice 92), because no Swiss German voice with a licence for this use exists; rows
of region AT by `apptor-tiny-tts-at` (Apache-2.0, voice M2, accent 1.0).

Output per row: `<id>.wav` (16 kHz, mono, 16 bit, peak -3 dBFS, 0.3 s of silence before and 0.5 s after, like the
recordings of `tests/speech/testset.tsv`) and one line in `index.tsv` (id, region, voice, spoken text).
"""
import argparse
import re
import subprocess
import sys
import tempfile
import wave
from pathlib import Path

WRITTEN = re.compile(r"[0-9,.;:?!()\[\]„“”«»…]")


def read_set(path):
    rows = []
    for line in Path(path).read_text(encoding="utf-8").splitlines():
        if not line or line.startswith("#") or line.startswith("id\t"):
            continue
        c = line.split("\t")
        rows.append({"id": c[0], "region": c[1], "class": c[2], "input": c[3], "expected": c[4]})
    return rows


def eligible(r):
    # The class `recognizer` holds what a recognizer wrote (block G6), never a spoken form
    return r["class"] != "recognizer" and r["expected"] not in ("", "<undo>") and not WRITTEN.search(r["input"])


def pick(rows, n):
    """First, last and evenly spaced rows in between."""
    if len(rows) <= n:
        return rows
    idx = sorted({round(i * (len(rows) - 1) / (n - 1)) for i in range(n)})
    return [rows[i] for i in idx]


def select(rows, per_class, numbers):
    """Per class and region group (DE with `*`, AT, CH): `per_class` rows (`numbers` for the class `number`); the groups
    of AT and CH take half of it (at least 2), because they hold fewer rows."""
    groups = {}
    for r in rows:
        if eligible(r):
            groups.setdefault((r["class"], row_region(r)), []).append(r)
    out = []
    for (cls, region), items in sorted(groups.items()):
        n = numbers if cls == "number" else per_class
        out += pick(items, n if region == "DE" else max(2, n // 2))
    return out


def row_region(r):
    first = r["region"].split(",")[0]
    return "DE" if first == "*" else first


def sox(src, dst):
    subprocess.run(["sox", str(src), "-r", "16000", "-c", "1", "-b", "16", str(dst), "gain", "-n", "-3", "pad", "0.3", "0.5"], check=True)


def write_float_wav(path, audio, rate):
    import numpy as np

    pcm = (np.clip(audio, -1.0, 1.0) * 32767).astype("<i2")
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(pcm.tobytes())


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--set", default=str(Path(__file__).resolve().parent.parent / "crates/dictate-finish/tests/german/set.tsv"))
    ap.add_argument("--out", required=True)
    ap.add_argument("--piper", default="piper", help="the piper program")
    ap.add_argument("--piper-dir", required=True, help="folder with de_DE-thorsten-medium.onnx and de_DE-kerstin-medium.onnx")
    ap.add_argument("--apptor-dir", required=True, help="folder of apptor-tiny-tts-at (speak.py, the models)")
    ap.add_argument("--per-class", type=int, default=3)
    ap.add_argument("--numbers", type=int, default=10)
    a = ap.parse_args()

    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    rows = select(read_set(a.set), a.per_class, a.numbers)
    sys.path.insert(0, a.apptor_dir)
    speaker = None
    index = []
    with tempfile.TemporaryDirectory() as tmp:
        for r in rows:
            region, tmpwav = row_region(r), Path(tmp) / "raw.wav"
            if region == "AT":
                if speaker is None:
                    from speak import Speaker

                    speaker = Speaker()
                voice = "apptor-tiny-tts-at-M2-accent1.0"
                write_float_wav(tmpwav, speaker.speak(r["input"], voice="M2", accent=1.0), 24000)
            else:
                voice = "de_DE-thorsten-medium" if region == "DE" else "de_DE-kerstin-medium"
                subprocess.run([a.piper, "-m", str(Path(a.piper_dir) / f"{voice}.onnx"), "-f", str(tmpwav)], input=r["input"].encode(), check=True, stderr=subprocess.DEVNULL)
            sox(tmpwav, out / f"{r['id']}.wav")
            index.append(f"{r['id']}\t{region}\t{voice}\t{r['input']}")
            print(r["id"], region, voice)
    (out / "index.tsv").write_text("id\tregion\tvoice\tspoken\n" + "\n".join(index) + "\n", encoding="utf-8")
    print(f"{len(rows)} rows in {out}")


if __name__ == "__main__":
    main()
