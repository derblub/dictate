#!/usr/bin/env python3
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests of tests/speech/recorder_server.py against a temporary kit with generated test tones.

Run: python3 -I tests/speech/test_recorder_server.py (scripts/check.sh --only recorder). No real recordings, no
network: the receiver listens on a Unix socket in a temporary folder. start/stop/check run against fake tailscale,
systemd-run and systemctl programs written into a temporary folder; the real ones are never called.
"""

import http.client
import importlib.util
import io
import json
import math
import os
import select
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import textwrap
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("recorder_server", HERE / "recorder_server.py")
rs = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(rs)

TSV = "id\tsprechtext\tsolltext\n01\tErster Testsatz Punkt\tErster Testsatz.\n02\tZweiter Testsatz Komma ja\tZweiter Testsatz, ja\n"
LOGIN = "tester@example.com"
# Invented tailnet: this machine, the phone (--peer) and another device of the same user.
OWN = ["100.64.0.1", "fd7a:115c:a1e0::1"]
PHONE = ["100.64.0.2", "fd7a:115c:a1e0::2"]
OTHER_DEVICE = ["100.64.0.3", "fd7a:115c:a1e0::3"]
PEER = "phone"
STATUS = {
    "Self": {"HostName": "devbox", "DNSName": "devbox.example.ts.net.", "TailscaleIPs": OWN},
    "Peer": {
        "nodekey:1": {"HostName": "phone", "DNSName": "phone.example.ts.net.", "TailscaleIPs": PHONE},
        "nodekey:2": {"HostName": "laptop", "DNSName": "laptop.example.ts.net.", "TailscaleIPs": OTHER_DEVICE},
    },
}
# `tailscale ip` and the status differ on purpose, so a test sees that the receiver refuses the addresses of both
IP_OUTPUT = [OWN[0], "100.64.0.9"]
# What tailscale serve sends along with a request from the phone
USER = {"Tailscale-User-Login": LOGIN, "X-Forwarded-For": PHONE[0]}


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


class UnixConnection(http.client.HTTPConnection):
    """http.client over a Unix socket; the Host header stays `localhost`, as tailscale serve sends it."""

    def __init__(self, path, timeout=10):
        super().__init__("localhost", timeout=timeout)
        self.unix_path = path

    def connect(self):
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.settimeout(self.timeout)
        sock.connect(str(self.unix_path))
        self.sock = sock


class ReceiverCase(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.kit = self.root / "kit"
        self.kit.mkdir()
        (self.kit / "saetze.tsv").write_text(TSV, encoding="utf-8")
        self.socket_path = self.root / "run" / "recorder.sock"
        self.log = io.StringIO()
        self.start_server()

    def start_server(self):
        self.server = rs.RecorderServer(self.socket_path, self.kit, LOGIN, PHONE, OWN, log=self.log)
        self.thread = threading.Thread(target=self.server.serve_forever, args=(0.05,), daemon=True)
        self.thread.start()

    def stop_server(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(5)

    def tearDown(self):
        self.stop_server()
        self.tmp.cleanup()

    def request(self, method, path, body=None, headers=None):
        conn = UnixConnection(self.socket_path)
        try:
            conn.request(method, path, body=body, headers=headers or {})
            response = conn.getresponse()
            return response.status, response.read()
        finally:
            conn.close()

    def raw(self, data: bytes, pause_after: float = 0) -> bytes:
        """Sends raw bytes and returns the whole answer."""
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(10)
            s.connect(str(self.socket_path))
            s.sendall(data)
            if pause_after:
                time.sleep(pause_after)
            answer = b""
            while chunk := s.recv(65536):
                answer += chunk
            return answer

    def put(self, sentence_id, data, content_type="audio/wav", headers=USER):
        return self.request("PUT", f"/api/recording/{sentence_id}", data, {**headers, "Content-Type": content_type})

    def files(self):
        return sorted(p.relative_to(self.kit).as_posix() for p in self.kit.rglob("*"))


class ReceiverTest(ReceiverCase):
    # --- socket and who may ask ---

    def test_the_socket_is_private(self):
        self.assertEqual(stat.S_IMODE(self.socket_path.stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(self.socket_path.parent.stat().st_mode), 0o700)
        self.assertTrue(stat.S_ISSOCK(self.socket_path.stat().st_mode))

    def test_requests_without_the_expected_login_are_refused(self):
        self.assertEqual(self.request("GET", "/api/sentences")[0], 403)
        for login in ["other@example.com", LOGIN.upper(), "  "]:
            with self.subTest(login=login):
                status, body = self.request("GET", "/api/sentences", headers={**USER, "Tailscale-User-Login": login})
                self.assertEqual(status, 403)
                self.assertNotIn("Testsatz".encode(), body)
                self.assertEqual(self.put("01", tone(), headers={**USER, "Tailscale-User-Login": login})[0], 403)
        self.assertEqual(self.put("01", tone(), headers={})[0], 403)
        self.assertEqual(self.put("01", tone(), headers={"X-Forwarded-For": PHONE[0]})[0], 403)
        self.assertEqual(self.request("GET", "/api/sentences", headers=USER)[0], 200)
        self.assertFalse((self.kit / "aufnahmen" / "01.wav").exists())

    def test_a_forged_host_is_refused(self):
        # tailscale serve sends `Host: localhost` to a unix: backend; anything else did not come through it
        for host in ["evil.example:1234", "evil.example", "127.0.0.1", "localhost.evil.example", ""]:
            with self.subTest(host=host):
                status, body = self.request("GET", "/api/sentences", headers={**USER, "Host": host})
                self.assertEqual(status, 403)
                self.assertNotIn("Testsatz".encode(), body)
        self.assertEqual(self.put("01", tone(), headers={**USER, "Host": "evil.example"})[0], 403)
        two_hosts = (b"GET /api/sentences HTTP/1.1\r\nHost: localhost\r\nHost: evil.example\r\nTailscale-User-Login: "
                     + LOGIN.encode() + b"\r\nX-Forwarded-For: " + PHONE[0].encode() + b"\r\n\r\n")
        self.assertTrue(self.raw(two_hosts).startswith(b"HTTP/1.0 403"))
        self.assertFalse((self.kit / "aufnahmen" / "01.wav").exists())

    def test_two_login_headers_are_refused(self):
        request = (b"GET /api/sentences HTTP/1.1\r\nHost: localhost\r\nTailscale-User-Login: " + LOGIN.encode()
                   + b"\r\nTailscale-User-Login: " + LOGIN.encode() + b"\r\nX-Forwarded-For: " + PHONE[0].encode()
                   + b"\r\n\r\n")
        self.assertTrue(self.raw(request).startswith(b"HTTP/1.0 403"))

    def source(self, value: str) -> int:
        return self.request("GET", "/api/sentences", headers={**USER, "X-Forwarded-For": value})[0]

    def test_only_requests_from_the_phone_get_through(self):
        # serve sets X-Forwarded-For to the address the connection came from; a local process going through serve
        # comes from this machine's own address, with the login of the machine's owner
        for source in [*OWN, "::ffff:100.64.0.1", *OTHER_DEVICE, "100.64.0.20", "phone", "", f"{PHONE[0]}:41641",
                       f"[{PHONE[1]}]", f"{PHONE[0]}, {PHONE[0]}", f"{OWN[0]}, {PHONE[0]}", f"{PHONE[1]}%tailscale0"]:
            with self.subTest(source=source):
                self.assertEqual(self.source(source), 403)
                self.assertEqual(self.put("01", tone(), headers={**USER, "X-Forwarded-For": source})[0], 403)
        self.assertEqual(self.request("GET", "/api/sentences", headers={"Tailscale-User-Login": LOGIN})[0], 403)
        self.assertEqual(self.files(), ["aufnahmen", "saetze.tsv"])
        # the phone over IPv4 or IPv6, in any spelling of its address
        for source in [*PHONE, "FD7A:115C:A1E0:0:0:0:0:2", "::ffff:100.64.0.2"]:
            with self.subTest(source=source):
                self.assertEqual(self.source(source), 200)

    def test_two_source_headers_are_refused(self):
        head = b"GET /api/sentences HTTP/1.1\r\nHost: localhost\r\nTailscale-User-Login: " + LOGIN.encode() + b"\r\n"
        for sources in [[PHONE[0], PHONE[0]], [PHONE[0], PHONE[1]], [OWN[0], PHONE[0]], [PHONE[0], OWN[0]]]:
            with self.subTest(sources=sources):
                lines = b"".join(b"X-Forwarded-For: " + s.encode() + b"\r\n" for s in sources)
                self.assertTrue(self.raw(head + lines + b"\r\n").startswith(b"HTTP/1.0 403"))

    def test_an_http_0_9_request_gets_a_plain_error(self):
        # no version, so no headers: answered with an error body (HTTP/0.9 has no status line), no exception
        answer = self.raw(b"GET /api/sentences\r\n")
        self.assertEqual(json.loads(answer), {"error": "HTTP/1.0 or newer required"})
        self.assertTrue(self.raw(b"PUT /api/recording/01\r\n").startswith(b"HTTP/1.0 400"))
        log = self.log.getvalue()
        self.assertIn("GET /api/sentences 400", log)
        self.assertNotIn("error", log)

    def test_this_machine_is_refused_even_if_listed_as_the_phone(self):
        self.server.peer_addresses = rs.address_set([*PHONE, *OWN])
        for source in OWN:
            with self.subTest(source=source):
                self.assertEqual(self.source(source), 403)
        self.assertEqual(self.source(PHONE[0]), 200)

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
        status, body = self.put("02", data)
        self.assertEqual(status, 201)
        self.assertEqual(json.loads(body), {"id": "02", "bytes": len(data)})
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

    def test_a_symlink_at_the_target_is_replaced_not_followed(self):
        outside = self.root / "outside.wav"
        outside.write_bytes(b"keep me")
        (self.kit / "aufnahmen" / "01.wav").symlink_to(outside)
        data = tone()
        self.assertEqual(self.put("01", data)[0], 201)
        target = self.kit / "aufnahmen" / "01.wav"
        self.assertFalse(target.is_symlink())
        self.assertEqual(target.read_bytes(), data)
        self.assertEqual(stat.S_IMODE(target.stat().st_mode), 0o600)
        self.assertEqual(outside.read_bytes(), b"keep me")

    def test_a_planted_link_at_the_temporary_name_is_never_written_through(self):
        outside = self.root / "outside.wav"
        outside.write_bytes(b"keep me")
        (self.kit / "aufnahmen" / ".01.0000000000000000.tmp").symlink_to(outside)
        with mock.patch.object(rs.secrets, "token_hex", return_value="0000000000000000"):
            self.assertEqual(self.put("01", tone())[0], 500)
        self.assertEqual(outside.read_bytes(), b"keep me")
        self.assertFalse((self.kit / "aufnahmen" / "01.wav").exists())

    def test_an_existing_recordings_folder_is_made_private(self):
        self.stop_server()
        os.chmod(self.kit / "aufnahmen", 0o755)
        self.start_server()
        self.assertEqual(stat.S_IMODE((self.kit / "aufnahmen").stat().st_mode), 0o700)

    # --- storing fails ---

    def test_a_failed_store_answers_500_leaves_no_temporary_file_and_logs_no_path(self):
        (self.kit / "aufnahmen" / "01.wav").mkdir()  # os.replace cannot put a file there
        status, body = self.put("01", tone())
        self.assertEqual(status, 500)
        self.assertNotIn(str(self.kit).encode(), body)
        self.assertEqual(self.files(), ["aufnahmen", "aufnahmen/01.wav", "saetze.tsv"])
        log = self.log.getvalue()
        self.assertIn("PUT /api/recording/01 store-error IsADirectoryError", log)
        self.assertNotIn(str(self.kit), log)
        self.assertNotIn("Traceback", log)

    def test_an_unexpected_error_logs_only_its_type(self):
        with mock.patch.object(rs, "recorded_ids", side_effect=PermissionError(13, "denied", str(self.kit))):
            with self.assertRaises((http.client.RemoteDisconnected, ConnectionError)):
                self.request("GET", "/api/sentences", headers=USER)
        log = self.log.getvalue()
        self.assertIn("error PermissionError", log)
        self.assertNotIn(str(self.kit), log)
        self.assertNotIn("Traceback", log)

    # --- ids and paths ---

    def test_unknown_ids_and_path_traversal_are_refused(self):
        for path in ["99", "1", "01.wav", "..%2Fsaetze.tsv", "../saetze.tsv", "..%2F..%2Fescape", "%30%31", "01/", "01/..",
                     "01?x=1", "", "01%00"]:
            with self.subTest(path=path):
                status, _ = self.put(path, tone())
                self.assertIn(status, (400, 404))
        self.assertEqual(self.files(), ["aufnahmen", "saetze.tsv"])
        self.assertFalse((self.root / "escape").exists())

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

    def test_a_refused_upload_is_read_first_so_the_sender_gets_the_answer(self):
        # Closing with an unread body would break the sender's write (and make a proxy answer 502 instead)
        big = tone(seconds=60)  # about 1.9 MB, more than the socket buffers hold
        self.assertEqual(self.put("01", big, content_type="audio/mpeg")[0], 415)
        self.assertEqual(self.put("99", big)[0], 404)
        self.assertEqual(self.put("01", big, headers={})[0], 403)
        self.assertEqual(self.files(), ["aufnahmen", "saetze.tsv"])

    def headers_only(self, extra: dict) -> bytes:
        head = {"Host": "localhost", **USER, "Content-Type": "audio/wav", **extra}
        return b"PUT /api/recording/01 HTTP/1.1\r\n" + b"".join(f"{k}: {v}\r\n".encode("latin-1") for k, v in head.items()) + b"\r\n"

    def test_uploads_over_15_mb_are_refused_before_reading(self):
        answer = self.raw(self.headers_only({"Content-Length": str(rs.MAX_BYTES + 1)}))
        self.assertTrue(answer.startswith(b"HTTP/1.0 413"))
        self.assertEqual(self.files(), ["aufnahmen", "saetze.tsv"])

    def test_a_recording_of_exactly_15_mb_is_accepted(self):
        header = 44
        samples = (rs.MAX_BYTES - header) // 2 * 2
        data = tone(seconds=0)[:header]
        data = b"RIFF" + struct.pack("<I", 36 + samples) + data[8:40] + struct.pack("<I", samples) + bytes(samples)
        self.assertLessEqual(len(data), rs.MAX_BYTES)
        self.assertEqual(self.put("02", data)[0], 201)

    def test_bad_or_missing_content_length_is_refused(self):
        body = tone()
        cases = {
            "chunked only": ({"Transfer-Encoding": "chunked"}, b"0\r\n\r\n"),
            # both: a proxy and this server could disagree about where the body ends (request smuggling)
            "chunked and length": ({"Transfer-Encoding": "chunked", "Content-Length": str(len(body))}, body),
            "no length": ({}, body),
            "superscript two": ({"Content-Length": "²"}, body),
            "sign": ({"Content-Length": "+5"}, body),
            "too many digits": ({"Content-Length": "0000000001"}, body),
            "two lengths": ({"Content-Length": f"{len(body)}\r\nContent-Length: {len(body)}"}, body),
        }
        for name, (extra, data) in cases.items():
            with self.subTest(case=name):
                answer = self.raw(self.headers_only(extra) + data)
                self.assertTrue(answer.startswith(b"HTTP/1.0 411"), answer[:40])
        self.assertEqual(self.files(), ["aufnahmen", "saetze.tsv"])
        self.assertNotIn("Traceback", self.log.getvalue())

    def test_a_slow_upload_is_cut_off_and_stores_nothing(self):
        self.server.upload_seconds = 0.5
        data = tone()
        head = self.headers_only({"Content-Length": str(len(data))})
        answer = self.raw(head + data[:100], pause_after=1.0)
        self.assertTrue(answer.startswith(b"HTTP/1.0 408"), answer[:40])
        self.assertEqual(self.files(), ["aufnahmen", "saetze.tsv"])

    def upload_trickle(self, pause: float, stop_after: float) -> tuple[bytes, float]:
        """Sends the head of a PUT, then one body byte every `pause` s (none if pause is 0) until the receiver answers
        or `stop_after` s passed; returns the answer and the seconds until it came."""
        data = tone()
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(30)
            s.connect(str(self.socket_path))
            start = time.monotonic()
            s.sendall(self.headers_only({"Content-Length": str(len(data))}) + data[:44])
            sent = 44
            while time.monotonic() - start < stop_after:
                if select.select([s], [], [], pause or 0.1)[0]:
                    break
                if pause:
                    try:
                        s.sendall(data[sent : sent + 1])
                        sent += 1
                    except OSError:
                        break
            select.select([s], [], [], 30)
            elapsed = time.monotonic() - start
            answer = b""
            try:
                while chunk := s.recv(65536):
                    answer += chunk
            except ConnectionResetError:
                pass  # the receiver closed with a byte of ours unread; the answer may be lost, the log has it
        return answer, elapsed

    def test_an_upload_that_keeps_trickling_is_cut_off_at_its_deadline(self):
        # every single read returns in time, only the deadline for the whole body stops it
        self.server.upload_seconds = 1
        answer, elapsed = self.upload_trickle(pause=0.2, stop_after=6)
        self.assertIn("PUT /api/recording/01 408", self.log.getvalue())
        self.assertTrue(answer == b"" or answer.startswith(b"HTTP/1.0 408"), answer[:40])
        self.assertLess(elapsed, 3)
        self.assertEqual(self.files(), ["aufnahmen", "saetze.tsv"])

    def test_a_stalled_upload_is_cut_off_at_its_deadline_not_the_read_timeout(self):
        self.server.upload_seconds = 1
        answer, elapsed = self.upload_trickle(pause=0, stop_after=6)
        self.assertTrue(answer.startswith(b"HTTP/1.0 408"), answer[:40])
        self.assertLess(elapsed, 3)  # the timeout of a single read is 15 s
        self.assertEqual(self.files(), ["aufnahmen", "saetze.tsv"])

    def test_an_upload_past_its_deadline_gets_408_not_an_error(self):
        self.server.upload_seconds = -1  # the deadline has passed before the first read
        # The body is far larger than the buffer of the socket, so the receiver answers 408 while we are still sending.
        # It must read and drop the rest for a moment before it closes (`linger`); otherwise the strict helper sees a
        # broken pipe every time, not one run in many.
        self.assertEqual(self.put("01", bytes(4 << 20))[0], 408)
        self.assertNotIn("error", self.log.getvalue())
        self.assertEqual(self.files(), ["aufnahmen", "saetze.tsv"])

    def test_more_than_four_uploads_at_a_time_are_refused(self):
        for _ in range(rs.PUT_SLOTS):
            self.server.put_slots.acquire()
        try:
            self.assertEqual(self.put("01", tone())[0], 503)
        finally:
            for _ in range(rs.PUT_SLOTS):
                self.server.put_slots.release()
        self.assertEqual(self.put("01", tone())[0], 201)

    # --- log ---

    def test_the_log_holds_no_text_header_value_or_path(self):
        self.request("GET", "/api/sentences", headers=USER)
        self.put("01", tone())
        self.put("..%2Fsecret-path", tone())
        self.request("GET", "/saetze.tsv")
        self.raw(b"X\x1b[31mfoo /api/sentences HTTP/1.1\r\nHost: localhost\r\n\r\n")
        log = self.log.getvalue()
        self.assertIn("PUT /api/recording/01 201", log)
        self.assertIn("- - 501", log)
        for forbidden in ["Testsatz", LOGIN, "secret-path", "saetze", str(self.kit), "RIFF", "\x1b", "foo", "100.64.",
                          "fd7a"]:
            self.assertNotIn(forbidden, log)


class SocketDirTest(unittest.TestCase):
    def test_a_socket_folder_of_another_owner_is_refused_and_left_alone(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            kit = root / "kit"
            kit.mkdir()
            (kit / "saetze.tsv").write_text(TSV, encoding="utf-8")
            folder = root / "run"
            folder.mkdir(mode=0o755)
            folder.chmod(0o755)
            # the folder belongs to this user; pretend to be someone else instead of using a folder of root
            with mock.patch.object(rs.os, "getuid", return_value=os.getuid() + 1):
                with self.assertRaises(rs.KitError):
                    rs.prepare_socket_dir(folder)
                with self.assertRaises(rs.KitError):
                    rs.RecorderServer(folder / "s.sock", kit, LOGIN, PHONE, OWN, log=io.StringIO())
            self.assertEqual(stat.S_IMODE(folder.stat().st_mode), 0o755)
            self.assertEqual(list(folder.iterdir()), [])
            self.assertFalse((kit / "aufnahmen").exists())
            (root / "file").write_text("")
            with self.assertRaises(rs.KitError):
                rs.prepare_socket_dir(root / "file")
            rs.prepare_socket_dir(folder)
            self.assertEqual(stat.S_IMODE(folder.stat().st_mode), 0o700)


class StartFileTest(unittest.TestCase):
    def test_only_a_private_regular_file_of_this_user_is_read_and_it_is_removed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / "start.json"
            settings = {"kit": "/k", "login": LOGIN, "peer": PHONE, "own": OWN}
            rs.write_start_file(path, settings)
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
            self.assertEqual(rs.take_start_file(path), {**settings, "peer": rs.address_set(PHONE),
                                                        "own": rs.address_set(OWN)})
            self.assertFalse(path.exists())
            with self.assertRaises(rs.KitError):  # already taken
                rs.take_start_file(path)
            rs.write_start_file(path, settings)
            path.chmod(0o640)
            with self.assertRaises(rs.KitError):
                rs.take_start_file(path)
            path.chmod(0o600)
            with mock.patch.object(rs.os, "getuid", return_value=os.getuid() + 1), self.assertRaises(rs.KitError):
                rs.take_start_file(path)  # another user's file
            (root / "link.json").symlink_to(path)
            path.chmod(0o600)
            with self.assertRaises(rs.KitError):
                rs.take_start_file(root / "link.json")
            for text in ["[]", json.dumps({**settings, "peer": "phone"}), json.dumps({**settings, "own": ["x"]}),
                         json.dumps({"kit": "/k", "login": LOGIN})]:
                with self.subTest(text=text):
                    path.write_text(text)
                    path.chmod(0o600)
                    with self.assertRaises(rs.KitError):
                        rs.take_start_file(path)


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

    def test_unsafe_folders_and_logins_are_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            kit = root / "kit"
            kit.mkdir()
            (kit / "saetze.tsv").write_text(TSV, encoding="utf-8")
            (root / "elsewhere").mkdir()
            (root / "link").symlink_to(root / "elsewhere")
            with self.assertRaises(rs.KitError):  # socket folder is a symbolic link
                rs.RecorderServer(root / "link" / "s.sock", kit, LOGIN, PHONE, OWN, log=io.StringIO())
            for login in ["", "a b", "x\n", "é@example.com"]:
                with self.subTest(login=login), self.assertRaises(rs.KitError):
                    rs.RecorderServer(root / "run" / "s.sock", kit, login, PHONE, OWN, log=io.StringIO())
            for phone, own in [([], OWN), (PHONE, []), ([*PHONE, OWN[0]], OWN), (["phone"], OWN)]:
                with self.subTest(phone=phone, own=own), self.assertRaises(rs.KitError):
                    rs.RecorderServer(root / "run" / "s.sock", kit, LOGIN, phone, own, log=io.StringIO())
            (kit / "aufnahmen").symlink_to(root / "elsewhere")
            with self.assertRaises(rs.KitError):  # recordings folder is a symbolic link
                rs.RecorderServer(root / "run" / "s.sock", kit, LOGIN, PHONE, OWN, log=io.StringIO())


# The fakes share one state file (serve config, calls, unit pid); each holds a lock on it for its whole run, so a
# simulated person changing the config cannot race the script reading it.
FAKE_TAILSCALE = r'''#!/usr/bin/env python3
import fcntl, json, sys
state_file = sys.argv[0] + ".json"
lock = open(state_file + ".lock", "w")
fcntl.flock(lock, fcntl.LOCK_EX)
state = json.load(open(state_file))
args = sys.argv[1:]
state["calls"].append(["tailscale", *args])
def save():
    json.dump(state, open(state_file, "w"))
host = "devbox.example.ts.net"
if args == ["status", "--json"]:
    save(); print(json.dumps(state["status"])); sys.exit(0)
if args == ["ip"]:
    save(); print("\n".join(state["ip"])); sys.exit(0)
if args == ["serve", "status", "--json"]:
    save()
    if state.get("fail_status"):
        print("permission denied", file=sys.stderr); sys.exit(1)
    print(json.dumps(state["config"])); sys.exit(0)
if len(args) == 5 and args[:3] == ["serve", "--bg", "--yes"] and args[3].startswith("--https="):
    port = args[3].split("=", 1)[1]
    state["config"].setdefault("TCP", {})[port] = {"HTTPS": True}
    state["config"].setdefault("Web", {})[f"{host}:{port}"] = {"Handlers": {"/": {"Proxy": args[4]}}}
    save(); sys.exit(0)
if len(args) == 4 and args[:2] == ["serve", "--yes"] and args[2].startswith("--https=") and args[3] == "off":
    port = args[2].split("=", 1)[1]
    state["config"].get("TCP", {}).pop(port, None)
    state["config"].get("Web", {}).pop(f"{host}:{port}", None)
    save(); sys.exit(0)
save(); sys.exit(2)
'''

# systemd-run: starts the command in the background and notes its pid; systemctl: is-active and stop by that pid.
FAKE_SYSTEMD_RUN = r'''#!/usr/bin/env python3
import fcntl, json, subprocess, sys
state_file = sys.argv[0].rsplit("/", 1)[0] + "/tailscale.json"
lock = open(state_file + ".lock", "w")
fcntl.flock(lock, fcntl.LOCK_EX)
state = json.load(open(state_file))
args = sys.argv[1:]
state["calls"].append(["systemd-run", *args])
command = [a for a in args if not a.startswith("--")]
command = args[args.index(command[0]):]
log = open(sys.argv[0] + ".log", "w")
process = subprocess.Popen(command, stdout=log, stderr=log, start_new_session=True)
state["unit_pid"] = process.pid
json.dump(state, open(state_file, "w"))
'''

FAKE_SYSTEMCTL = r'''#!/usr/bin/env python3
import fcntl, json, os, signal, sys, time
state_file = sys.argv[0].rsplit("/", 1)[0] + "/tailscale.json"
lock = open(state_file + ".lock", "w")
fcntl.flock(lock, fcntl.LOCK_EX)
state = json.load(open(state_file))
args = sys.argv[1:]
state["calls"].append(["systemctl", *args])
pid = state.get("unit_pid")
def alive():
    if not pid:
        return False
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    with open(f"/proc/{pid}/stat") as f:
        return f.read().split(") ", 1)[1][0] != "Z"
json.dump(state, open(state_file, "w"))
if args[-2:] == ["is-active", "dictate-recorder.service"]:
    sys.exit(0 if alive() else 3)
if args == ["--user", "stop", "dictate-recorder.service"]:
    if alive():
        os.kill(pid, signal.SIGTERM)
        for _ in range(100):
            if not alive():
                break
            time.sleep(0.05)
    sys.exit(0)
sys.exit(2)
'''

# Other entries that must stay as they are; invented, not the layout of any real machine.
OTHER_ENTRIES = {
    "TCP": {"9001": {"HTTPS": True}, "9002": {"TCPForward": "127.0.0.1:9100"}},
    "Web": {
        "devbox.example.ts.net:9001": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:9000"},
                                                     "/files/": {"Path": "/srv/example"}}},
    },
}


class Terminal(io.StringIO):
    '''What the script prints, and whether it has said that it waits for the person.'''

    def __init__(self):
        super().__init__()
        self.waiting = threading.Event()

    def write(self, text):
        n = super().write(text)
        if "Waiting up to" in text:
            self.waiting.set()
        return n


class StartStopTest(unittest.TestCase):
    '''start/stop/check against fakes. The script itself only reads the serve config and never calls sudo; a thread
    plays the person who runs the printed command, as soon as the script waits for it.'''

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        for name, text in {"tailscale": FAKE_TAILSCALE, "systemd-run": FAKE_SYSTEMD_RUN,
                           "systemctl": FAKE_SYSTEMCTL}.items():
            (self.bin / name).write_text(text)
            (self.bin / name).chmod(0o700)
        self.state_file = self.bin / "tailscale.json"
        self.write_state({"config": json.loads(json.dumps(OTHER_ENTRIES)), "status": STATUS, "ip": IP_OUTPUT, "calls": []})
        self.kit = self.root / "kit"
        self.kit.mkdir()
        (self.kit / "saetze.tsv").write_text(TSV, encoding="utf-8")
        self.socket_path = self.root / "run" / "recorder.sock"
        patches = {"TAILSCALE": str(self.bin / "tailscale"), "SYSTEMD_RUN": str(self.bin / "systemd-run"),
                   "SYSTEMCTL": str(self.bin / "systemctl"), "POLL_SECONDS": 0.1}
        for name, value in patches.items():
            patcher = mock.patch.object(rs, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)
        self.out = Terminal()
        for stream in ("stdout", "stderr"):
            patcher = mock.patch.object(sys, stream, self.out)
            patcher.start()
            self.addCleanup(patcher.stop)
        self.people = []

    def tearDown(self):
        self.out.waiting.set()  # nobody waits for a script that has ended
        for person in self.people:
            person.join(20)
        pid = self.state().get("unit_pid")
        if pid:
            try:
                os.kill(pid, 9)
            except ProcessLookupError:
                pass
        self.tmp.cleanup()

    def state(self):
        return json.loads(self.state_file.read_text())

    def write_state(self, state):
        self.state_file.write_text(json.dumps(state))

    def calls(self, program):
        return [c[1:] for c in self.state()["calls"] if c[0] == program]

    def changing_calls(self):
        reading = [["serve", "status", "--json"], ["status", "--json"], ["ip"]]
        return [c for c in self.calls("tailscale") if c not in reading]

    def person_runs(self, *commands):
        '''The person at the terminal runs the commands one after the other (without sudo: the fake needs no root), once the
        script has printed that it waits: not after some time, which a slow machine may need to get that far.'''
        self.out.waiting.clear()

        def act():
            self.out.waiting.wait()
            for args in commands:
                subprocess.run([str(self.bin / "tailscale"), *args], check=True)

        person = threading.Thread(target=act, daemon=True)
        self.people.append(person)
        person.start()

    def publish_command(self, target=None):
        return ["serve", "--bg", "--yes", "--https=8447", target or f"unix:{self.socket_path}"]

    def get_sentences(self):
        conn = UnixConnection(self.socket_path)
        try:
            conn.request("GET", "/api/sentences", headers=USER)
            return conn.getresponse().status
        finally:
            conn.close()

    def start_and_publish(self):
        self.person_runs(self.publish_command())
        self.assertEqual(rs.command_start(self.kit, LOGIN, PEER, self.socket_path, wait_seconds=10), 0, self.out.getvalue())

    def test_the_script_never_calls_sudo_or_changes_the_serve_config(self):
        self.assertFalse(hasattr(rs, "SUDO"))
        source = (HERE / "recorder_server.py").read_text()
        self.assertNotIn('"sudo"', source)
        self.assertNotIn("/usr/bin/sudo", source)

    def test_start_prints_the_command_waits_for_the_entry_and_checks_it(self):
        self.start_and_publish()
        out = self.out.getvalue()
        self.assertIn(f"    sudo tailscale serve --bg --yes --https=8447 unix:{self.socket_path}\n", out)
        self.assertIn("ok: :8447 proxies to the receiver's socket.", out)
        self.assertIn("ok: every other serve entry is unchanged.", out)
        # the only change to the config is the one the person made
        self.assertEqual(self.changing_calls(), [["serve", "--bg", "--yes", "--https=8447", f"unix:{self.socket_path}"]])
        config = self.state()["config"]
        for key in OTHER_ENTRIES["Web"]:
            self.assertEqual(config["Web"][key], OTHER_ENTRIES["Web"][key])
        run = self.calls("systemd-run")[0]
        self.assertEqual(run[:4], ["--user", "--unit=dictate-recorder", "--collect", "--quiet"])
        self.assertIn("--property=NoNewPrivileges=yes", run)
        start_file = self.socket_path.parent / "start.json"
        self.assertEqual(run[-5:], ["serve", "--start-file", str(start_file), "--socket", str(self.socket_path)])
        self.assertEqual(self.get_sentences(), 200)
        # the script prints nothing of the other entries
        for detail in ["127.0.0.1:9000", "/srv/example", "9100", ":9001", ":9002", "devbox"]:
            self.assertNotIn(detail, out)

    def test_kit_and_login_reach_the_unit_outside_its_command_line_and_description(self):
        # journald stores a unit's command line (_CMDLINE) and description with every line it logs
        self.start_and_publish()
        run = self.calls("systemd-run")[0]
        self.assertIn("--description=dictate test recorder", run)
        for private in [str(self.kit), str(self.kit.resolve()), self.kit.name + "/", LOGIN, LOGIN.split("@")[0], PEER,
                        "100.64.", "fd7a"]:
            for arg in run:
                self.assertNotIn(private, arg)
        # the unit read the file and removed it; only the socket is left in the private folder
        self.assertEqual(sorted(p.name for p in self.socket_path.parent.iterdir()), ["recorder.sock"])

    def test_a_receiver_that_fails_at_start_logs_only_the_type_of_the_error(self):
        if os.getuid() == 0:
            self.skipTest("root may write into a 0500 folder")
        self.kit.chmod(0o500)  # the recordings folder cannot be created
        try:
            self.assertEqual(rs.command_start(self.kit, LOGIN, PEER, self.socket_path, wait_seconds=0.3), 1)
            self.assertFalse(rs.unit_active())
            journal = (self.bin / "systemd-run.log").read_text()
            self.assertEqual(journal.strip(), "error: PermissionError")
            self.assertFalse((self.socket_path.parent / "start.json").exists())
            # the same in the foreground
            self.out.seek(0)
            self.out.truncate(0)
            argv = ["serve", str(self.kit), "--login", LOGIN, "--peer", PEER, "--socket", str(self.socket_path)]
            self.assertEqual(rs.main(argv), 2)
            self.assertEqual(self.out.getvalue().strip(), "error: PermissionError")
        finally:
            self.kit.chmod(0o700)

    def test_the_peer_is_found_by_ip_or_name_with_all_its_addresses(self):
        phone, own = rs.address_set(PHONE), rs.address_set([*OWN, *IP_OUTPUT])
        for peer in ["phone", "PHONE", "phone.example.ts.net", "phone.example.ts.net.", *PHONE, "100.64.0.2 "]:
            with self.subTest(peer=peer):
                self.assertEqual(rs.resolve_peer(peer), (phone, own))
        self.assertEqual(rs.resolve_peer("laptop"), (rs.address_set(OTHER_DEVICE), own))

    def test_this_machine_an_unknown_or_an_ambiguous_peer_is_refused(self):
        for peer in ["devbox", *OWN, *IP_OUTPUT, "nobody", "100.64.0.99", "", "phone.other.ts.net", "example"]:
            with self.subTest(peer=peer), self.assertRaises(rs.KitError) as caught:
                rs.resolve_peer(peer)
            for detail in ["100.64.", "fd7a", "laptop", "devbox."]:
                self.assertNotIn(detail, str(caught.exception))
        state = self.state()
        state["status"]["Peer"]["nodekey:3"] = {"HostName": "phone", "DNSName": "phone-1.example.ts.net.",
                                                 "TailscaleIPs": ["100.64.0.4"]}
        self.write_state(state)
        with self.assertRaises(rs.KitError):
            rs.resolve_peer("phone")
        # a device that also claims one of this machine's addresses
        state["status"]["Peer"]["nodekey:3"] = {"HostName": "odd", "TailscaleIPs": ["100.64.0.5", OWN[0]]}
        self.write_state(state)
        with self.assertRaises(rs.KitError):
            rs.resolve_peer("odd")

    def test_start_refuses_an_unknown_peer_before_starting_anything(self):
        with self.assertRaises(rs.KitError):
            rs.command_start(self.kit, LOGIN, "nobody", self.socket_path, wait_seconds=0.3)
        self.assertEqual(self.calls("systemd-run"), [])
        self.assertEqual(self.changing_calls(), [])

    def test_the_started_receiver_takes_only_the_phone(self):
        self.start_and_publish()
        conn = UnixConnection(self.socket_path)
        try:
            conn.request("GET", "/api/sentences", headers={**USER, "X-Forwarded-For": OWN[0]})
            self.assertEqual(conn.getresponse().status, 403)
        finally:
            conn.close()
        self.assertEqual(self.get_sentences(), 200)

    def test_check_reports_a_running_and_published_receiver(self):
        self.start_and_publish()
        self.out.truncate(0)
        self.assertEqual(rs.command_check(self.socket_path), 0, self.out.getvalue())
        self.assertIn("ok: dictate-recorder.service is running", self.out.getvalue())

    def test_check_names_the_command_when_not_published(self):
        self.assertEqual(rs.command_start(self.kit, LOGIN, PEER, self.socket_path, wait_seconds=0.3), 1)
        self.out.truncate(0)
        self.assertEqual(rs.command_check(self.socket_path), 1)
        self.assertIn(f"sudo tailscale serve --bg --yes --https=8447 unix:{self.socket_path}", self.out.getvalue())

    def test_start_without_the_entry_keeps_the_receiver_and_says_what_to_do(self):
        self.assertEqual(rs.command_start(self.kit, LOGIN, PEER, self.socket_path, wait_seconds=0.3), 1)
        self.assertTrue(rs.unit_active())
        self.assertIn("recorder_server.py check", self.out.getvalue())
        self.assertEqual(self.changing_calls(), [])

    def test_an_entry_to_another_backend_is_reported(self):
        self.person_runs(self.publish_command("http://127.0.0.1:9999"))
        self.assertEqual(rs.command_start(self.kit, LOGIN, PEER, self.socket_path, wait_seconds=10), 1)
        self.assertIn("wrong: :8447 does not proxy", self.out.getvalue())

    def test_a_change_to_another_entry_while_waiting_is_reported(self):
        # a slow machine: the start takes longer than any time a test could guess
        resolve = rs.resolve_peer
        slow = mock.patch.object(rs, "resolve_peer", side_effect=lambda peer: (time.sleep(0.8), resolve(peer))[1])
        slow.start()
        self.addCleanup(slow.stop)
        self.person_runs(["serve", "--yes", "--https=9001", "off"], self.publish_command())
        self.assertEqual(rs.command_start(self.kit, LOGIN, PEER, self.socket_path, wait_seconds=10), 1)
        self.assertIn("warning: the serve config changed beyond :8447", self.out.getvalue())

    def test_start_refuses_when_8447_is_taken(self):
        state = self.state()
        state["config"]["TCP"]["8447"] = {"HTTPS": True}
        self.write_state(state)
        self.assertEqual(rs.command_start(self.kit, LOGIN, PEER, self.socket_path, wait_seconds=0.3), 1)
        self.assertEqual(self.calls("systemd-run"), [])

    def test_an_unreadable_serve_config_starts_nothing_and_says_how_to_check(self):
        state = self.state()
        state["fail_status"] = True
        self.write_state(state)
        self.assertEqual(rs.command_start(self.kit, LOGIN, PEER, self.socket_path, wait_seconds=0.3), 1)
        self.assertEqual(self.calls("systemd-run"), [])
        self.assertIn("sudo tailscale serve status", self.out.getvalue())

    def test_a_receiver_that_never_comes_up_is_stopped(self):
        with mock.patch.object(rs, "socket_answers", return_value=False):
            self.assertEqual(rs.command_start(self.kit, LOGIN, PEER, self.socket_path, wait_seconds=0.3, unit_seconds=1), 1)
        self.assertFalse(rs.unit_active())
        self.assertNotIn("sudo tailscale serve --bg", self.out.getvalue())

    def test_stop_stops_the_unit_prints_the_command_and_waits_until_the_entry_is_gone(self):
        self.start_and_publish()
        self.out.truncate(0)
        self.person_runs(["serve", "--yes", "--https=8447", "off"])
        self.assertEqual(rs.command_stop(self.socket_path, wait_seconds=10), 0, self.out.getvalue())
        out = self.out.getvalue()
        self.assertIn("    sudo tailscale serve --yes --https=8447 off\n", out)
        self.assertIn("ok: :8447 is gone.", out)
        self.assertIn("ok: every other serve entry is unchanged.", out)
        self.assertEqual(self.state()["config"], OTHER_ENTRIES)
        self.assertFalse(rs.unit_active())
        self.assertFalse(self.socket_path.exists())
        self.assertEqual(self.changing_calls()[-1], ["serve", "--yes", "--https=8447", "off"])

    def test_stop_when_the_entry_stays_says_so(self):
        self.start_and_publish()
        self.assertEqual(rs.command_stop(self.socket_path, wait_seconds=0.3), 1)
        self.assertFalse(rs.unit_active())
        self.assertIn("still there", self.out.getvalue())

    def test_stop_without_entry_or_unit_changes_nothing(self):
        self.assertEqual(rs.command_stop(self.socket_path, wait_seconds=0.3), 0)
        self.assertEqual(self.state()["config"], OTHER_ENTRIES)
        self.assertEqual(self.changing_calls(), [])


if __name__ == "__main__":
    unittest.main(verbosity=1)
