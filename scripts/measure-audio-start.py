#!/usr/bin/env python3
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""Measure Pulse stream startup, writing CSV timings and levels to stdout.

Run with timeout(1) to bound blocking libpulse calls. Redirect stdout to
DICTATE_TEST_ROOT. For acoustic measurements, supply a steady external signal
throughout the run, pass its frequency with --tone-hz and choose a threshold
above the room noise in that frequency bin.
"""

import argparse
import csv
import ctypes as c
import math
import struct
import subprocess
import sys
import time
from contextlib import contextmanager


class SampleSpec(c.Structure):
    _fields_ = [("format", c.c_int), ("rate", c.c_uint32), ("channels", c.c_uint8)]


class BufferAttr(c.Structure):
    _fields_ = [(name, c.c_uint32) for name in ("maxlength", "tlength", "prebuf", "minreq", "fragsize")]


def source_state(source):
    sources = subprocess.check_output(["pactl", "list", "short", "sources"], text=True)
    for row in sources.splitlines():
        fields = row.split("\t")
        if fields[1] == source:
            return fields[-1]
    raise RuntimeError("Source disappeared")


def wait_for_suspend(source):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if source_state(source) == "SUSPENDED":
            return "SUSPENDED"
        time.sleep(0.1)
    raise RuntimeError("Source did not suspend within 30 seconds")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", help="Exact Pulse source name")
    parser.add_argument("--trials", type=int, default=5)
    parser.add_argument("--threshold-dbfs", type=float, required=True, help="Sample or tone amplitude threshold")
    parser.add_argument("--tone-hz", type=int, help="Detect a steady test tone (a multiple of 50 Hz)")
    args = parser.parse_args()
    if args.trials < 5 or not math.isfinite(args.threshold_dbfs) or args.threshold_dbfs >= 0:
        parser.error("Use at least five trials and a finite negative dBFS threshold")
    if args.tone_hz is not None and (not 0 < args.tone_hz < 8000 or args.tone_hz % 50):
        parser.error("The tone must be a positive multiple of 50 Hz below 8 kHz")

    pulse = c.CDLL("libpulse-simple.so.0")
    pulse.pa_simple_new.argtypes = [
        c.c_char_p, c.c_char_p, c.c_int, c.c_char_p, c.c_char_p,
        c.POINTER(SampleSpec), c.c_void_p, c.POINTER(BufferAttr), c.POINTER(c.c_int),
    ]
    pulse.pa_simple_new.restype = c.c_void_p
    pulse.pa_simple_read.argtypes = [c.c_void_p, c.c_void_p, c.c_size_t, c.POINTER(c.c_int)]
    pulse.pa_simple_free.argtypes = [c.c_void_p]
    pulse.pa_simple_free.restype = None

    # Match the original F5 baseline: PA_SAMPLE_FLOAT32LE, 16 kHz mono, 20 ms reads.
    spec = SampleSpec(5, 16000, 1)
    block = c.create_string_buffer(320 * 4)
    attr = BufferAttr(-1, -1, -1, -1, len(block))
    threshold = 10 ** (args.threshold_dbfs / 20)
    source = args.source.encode()
    error = c.c_int()
    phases = []
    if args.tone_hz is not None:
        for i in range(320):
            angle = math.tau * args.tone_hz * i / 16000
            phases.append((math.cos(angle), math.sin(angle)))

    @contextmanager
    def open_stream():
        start = time.monotonic_ns()
        stream = pulse.pa_simple_new(
            None, b"dictate-f5-measure", 2, source, b"measurement", c.byref(spec), None,
            c.byref(attr), c.byref(error),
        )
        if not stream:
            raise RuntimeError(f"Cannot open Pulse stream (error {error.value})")
        try:
            yield stream, start
        finally:
            pulse.pa_simple_free(stream)

    def read(stream, start):
        if pulse.pa_simple_read(stream, block, len(block), c.byref(error)) < 0:
            raise RuntimeError(f"Cannot read Pulse stream (error {error.value})")
        return (time.monotonic_ns() - start) / 1e6

    writer = csv.writer(sys.stdout)
    writer.writerow(("condition", "trial", "state", "first_read_ms", "first_nonzero_ms",
                     "first_signal_ms", "peak_dbfs", "detector_dbfs", "threshold_dbfs", "tone_hz"))

    def measure(condition, trial, state):
        with open_stream() as (stream, start):
            first_read = first_nonzero = first_signal = None
            peak = detector_peak = 0.0
            while True:
                elapsed = read(stream, start)
                if first_read is None:
                    first_read = elapsed
                samples = struct.unpack("<320f", block)
                block_peak = max(map(abs, samples))
                level = block_peak
                if phases:
                    real = sum(sample * cosine for sample, (cosine, _) in zip(samples, phases))
                    imag = sum(sample * sine for sample, (_, sine) in zip(samples, phases))
                    level = 2 * math.hypot(real, imag) / len(samples)
                peak = max(peak, block_peak)
                detector_peak = max(detector_peak, level)
                if first_nonzero is None and block_peak > 0:
                    first_nonzero = elapsed
                if level >= threshold:
                    first_signal = elapsed
                    break
                if elapsed >= 1000:
                    break
        writer.writerow((condition, trial, state, first_read, first_nonzero, first_signal,
                         20 * math.log10(peak) if peak else "-inf",
                         20 * math.log10(detector_peak) if detector_peak else "-inf",
                         args.threshold_dbfs, args.tone_hz))
        sys.stdout.flush()

    for trial in range(1, args.trials + 1):
        measure("cold", trial, wait_for_suspend(args.source))
        with open_stream() as (stream, start):
            read(stream, start)
        state = source_state(args.source)
        if state not in ("IDLE", "RUNNING"):
            raise RuntimeError(f"Source did not stay warm ({state})")
        measure("warm", trial, state)
    wait_for_suspend(args.source)


if __name__ == "__main__":
    main()
