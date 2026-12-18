#!/usr/bin/env python3
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests of tests/speech/recorder_server.py against a temporary kit with generated test tones.

Run: python3 -I tests/speech/test_recorder_server.py (scripts/check.sh --only recorder). No real recordings, no
network beyond 127.0.0.1, no tailscale.
"""

import http.client
import importlib.util
import io
import json
import math
import os
import stat
import struct
import sys
import tempfile
import threading
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("recorder_server", HERE / "recorder_server.py")
rs = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(rs)

TSV = "id\tsprechtext\tsolltext\n01\tErster Testsatz Punkt\tErster Testsatz.\n02\tZweiter Testsatz Komma ja\tZweiter Testsatz, ja\n"
USER = {"Tailscale-User-Login": "tester@example.com"}


def tone(rate=16000, channels=1, bits=16, seconds=0.25, audio_format=1) -> bytes:
    """A 440 Hz sine as a canonical RIFF/WAVE file."""
    frames = int(rate * seconds)
    width = bits // 8
    samples = bytearray()
    for n in range(frames):
        value = math.sin(2 * math.pi * 440 * n / rate)
        for _ in range(channels):
            if bits == 16:
                samples += struct.pack("<h", int(value * 8000))
            else:
                samples += struct.pack("<B", int(128 + value * 60))
    fmt = struct.pack("<HHIIHH", audio_format, channels, rate, rate * channels * width, channels * width, bits)
    body = b"WAVE" + b"fmt " + struct.pack("<I", len(fmt)) + fmt + b"data" + struct.pack("<I", len(samples)) + samples
    return b"RIFF" + struct.pack("<I", len(body)) + body


class ReceiverTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.kit = Path(self.tmp.name) / "kit"
        self.kit.mkdir()
        (self.kit / "saetze.tsv").write_text(TSV, encoding="utf-8")
        self.log = io.StringIO()
        self.server = rs.RecorderServer(("127.0.0.1", 0), self.kit, log=self.log)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, args=(0.05,), daemon=True)
        self.thread.start()

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(5)
        self.tmp.cleanup()

    def request(self, method, path, body=None, headers=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        try:
            conn.request(method, path, body=body, headers=headers or {})
            response = conn.getresponse()
            return response.status, response.read()
        finally:
            conn.close()

    def put(self, sentence_id, data, content_type="audio/wav", headers=USER):
        return self.request("PUT", f"/api/recording/{sentence_id}", data, {**headers, "Content-Type": content_type})

    def files(self):
        return sorted(p.relative_to(self.kit).as_posix() for p in self.kit.rglob("*"))

    # --- header ---

    def test_requests_without_the_tailscale_header_are_refused(self):
        self.assertEqual(self.request("GET", "/api/sentences")[0], 403)
        self.assertEqual(self.put("01", tone(), headers={})[0], 403)
        self.assertEqual(self.put("01", tone(), headers={"Tailscale-User-Login": "  "})[0], 403)
        self.assertFalse((self.kit / "aufnahmen" / "01.wav").exists())

    # --- sentences ---

    def test_sentences_list_ids_and_spoken_text_but_not_the_expected_text(self):
        status, body = self.request("GET", "/api/sentences", headers=USER)
        self.assertEqual(status, 200)
        payload = json.loads(body)
        self.assertEqual(payload["sentences"], [
            {"id": "01", "text": "Erster Testsatz Punkt"},
            {"id": "02", "text": "Zweiter Testsatz Komma ja"},
        ])
        self.assertEqual(payload["recorded"], [])
        self.assertNotIn(b"Erster Testsatz.", body)

    # --- upload ---

    def test_a_valid_recording_lands_with_the_right_name_and_mode(self):
        data = tone()
        status, _ = self.put("02", data)
        self.assertEqual(status, 201)
        target = self.kit / "aufnahmen" / "02.wav"
        self.assertEqual(target.read_bytes(), data)
        self.assertEqual(stat.S_IMODE(target.stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE((self.kit / "aufnahmen").stat().st_mode), 0o700)
        self.assertEqual(self.files(), ["aufnahmen", "aufnahmen/02.wav", "saetze.tsv"])
        payload = json.loads(self.request("GET", "/api/sentences", headers=USER)[1])
        self.assertEqual(payload["recorded"], ["02"])

    def test_a_new_recording_replaces_the_old_one(self):
        self.assertEqual(self.put("01", tone(seconds=0.5))[0], 201)
        second = tone(seconds=0.2)
        self.assertEqual(self.put("01", second)[0], 201)
        self.assertEqual((self.kit / "aufnahmen" / "01.wav").read_bytes(), second)
        self.assertEqual(self.files(), ["aufnahmen", "aufnahmen/01.wav", "saetze.tsv"])

    def test_an_existing_recordings_folder_is_made_private(self):
        self.server.shutdown()
        self.server.server_close()
        os.chmod(self.kit / "aufnahmen", 0o755)
        self.server = rs.RecorderServer(("127.0.0.1", 0), self.kit, log=self.log)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, args=(0.05,), daemon=True)
        self.thread.start()
        self.assertEqual(stat.S_IMODE((self.kit / "aufnahmen").stat().st_mode), 0o700)

    # --- ids and paths ---

    def test_unknown_ids_and_path_traversal_are_refused(self):
        for path in ["99", "1", "01.wav", "..%2Fsaetze.tsv", "../saetze.tsv", "..%2F..%2Fescape", "%30%31", "01/", "01/..",
                     "01?x=1", "", "01%00"]:
            with self.subTest(path=path):
                status, _ = self.put(path, tone())
                self.assertIn(status, (400, 404))
        self.assertEqual(self.files(), ["aufnahmen", "saetze.tsv"])
        self.assertFalse((Path(self.tmp.name) / "escape").exists())

    def test_no_files_are_served(self):
        self.put("01", tone())
        for path in ["/", "/saetze.tsv", "/aufnahmen/01.wav", "/api/recording/01", "/api/sentences/../saetze.tsv",
                     "/api/sentences?x"]:
            with self.subTest(path=path):
                status, body = self.request("GET", path, headers=USER)
                self.assertEqual(status, 404)
                self.assertNotIn(b"RIFF", body)
        for method in ["POST", "DELETE", "HEAD", "OPTIONS"]:
            with self.subTest(method=method):
                self.assertEqual(self.request(method, "/api/recording/01", headers=USER)[0], 405)

    # --- format and size ---

    def test_wrong_formats_are_refused(self):
        cases = {
            "44.1 kHz": tone(rate=44100),
            "stereo": tone(channels=2),
            "8 bit": tone(bits=8),
            "float": tone(audio_format=3),
            "garbage": b"not a wav file at all",
            "empty data": tone(seconds=0),
            "truncated": tone()[:-10],
            "trailing bytes": tone() + b"\0\0",
        }
        for name, data in cases.items():
            with self.subTest(case=name):
                self.assertEqual(self.put("01", data)[0], 422)
        self.assertEqual(self.files(), ["aufnahmen", "saetze.tsv"])

    def test_other_content_types_are_refused(self):
        for content_type in ["audio/x-wav", "application/octet-stream", "audio/mpeg", ""]:
            with self.subTest(content_type=content_type):
                self.assertEqual(self.put("01", tone(), content_type=content_type)[0], 415)
        self.assertEqual(self.files(), ["aufnahmen", "saetze.tsv"])

    def test_uploads_over_15_mb_are_refused_before_reading(self):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        try:
            conn.putrequest("PUT", "/api/recording/01")
            for key, value in {**USER, "Content-Type": "audio/wav", "Content-Length": str(rs.MAX_BYTES + 1)}.items():
                conn.putheader(key, value)
            conn.endheaders()
            self.assertEqual(conn.getresponse().status, 413)
        finally:
            conn.close()
        self.assertEqual(self.files(), ["aufnahmen", "saetze.tsv"])

    def test_a_recording_of_exactly_15_mb_is_accepted(self):
        header = 44
        samples = (rs.MAX_BYTES - header) // 2 * 2
        data = tone(seconds=0)[:header]
        data = b"RIFF" + struct.pack("<I", 36 + samples) + data[8:40] + struct.pack("<I", samples) + bytes(samples)
        self.assertLessEqual(len(data), rs.MAX_BYTES)
        self.assertEqual(self.put("02", data)[0], 201)

    def test_missing_content_length_is_refused(self):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        try:
            conn.putrequest("PUT", "/api/recording/01")
            for key, value in {**USER, "Content-Type": "audio/wav", "Transfer-Encoding": "chunked"}.items():
                conn.putheader(key, value)
            conn.endheaders()
            conn.send(b"0\r\n\r\n")
            self.assertEqual(conn.getresponse().status, 411)
        finally:
            conn.close()

    # --- log ---

    def test_the_log_holds_no_text_header_value_or_path(self):
        self.request("GET", "/api/sentences", headers=USER)
        self.put("01", tone())
        self.put("..%2Fsecret-path", tone())
        self.request("GET", "/saetze.tsv")
        log = self.log.getvalue()
        self.assertIn("PUT /api/recording/01 201", log)
        for forbidden in ["Testsatz", "tester@example.com", "secret-path", "saetze", str(self.kit), "RIFF"]:
            self.assertNotIn(forbidden, log)


class KitTest(unittest.TestCase):
    def test_broken_tables_are_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            kit = Path(tmp)
            for name, text in {
                "missing": None,
                "no id column": "nr\tsprechtext\n01\tx\n",
                "bad id": "id\tsprechtext\n../x\tx\n",
                "duplicate": "id\tsprechtext\n01\ta\n01\tb\n",
                "no rows": "id\tsprechtext\n",
            }.items():
                with self.subTest(case=name):
                    table = kit / "saetze.tsv"
                    table.unlink(missing_ok=True)
                    if text is not None:
                        table.write_text(text, encoding="utf-8")
                    with self.assertRaises(rs.KitError):
                        rs.load_sentences(kit)

    def test_a_symlinked_recordings_folder_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            kit = Path(tmp) / "kit"
            kit.mkdir()
            (kit / "saetze.tsv").write_text(TSV, encoding="utf-8")
            (Path(tmp) / "elsewhere").mkdir()
            (kit / "aufnahmen").symlink_to(Path(tmp) / "elsewhere")
            with self.assertRaises(rs.KitError):
                rs.RecorderServer(("127.0.0.1", 0), kit, log=io.StringIO())


if __name__ == "__main__":
    unittest.main(verbosity=1)
