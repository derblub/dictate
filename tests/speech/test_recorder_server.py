#!/usr/bin/env python3
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests of tests/speech/recorder_server.py against a temporary kit with generated test tones.

Run: python3 -I tests/speech/test_recorder_server.py (scripts/check.sh --only recorder). No real recordings, no
network: the receiver listens on a Unix socket in a temporary folder. start/stop run against fake tailscale, sudo,
systemd-run and systemctl programs written into a temporary folder; the real ones are never called.
"""

import http.client
import importlib.util
import io
import json
import math
import os
import socket
import stat
import struct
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
USER = {"Tailscale-User-Login": LOGIN}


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
        self.server = rs.RecorderServer(self.socket_path, self.kit, LOGIN, log=self.log)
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
        self.assertEqual(self.request("GET", "/api/sentences", headers={"Tailscale-User-Login": "other@example.com"})[0], 403)
        self.assertEqual(self.request("GET", "/api/sentences", headers={"Tailscale-User-Login": LOGIN.upper()})[0], 403)
        self.assertEqual(self.put("01", tone(), headers={})[0], 403)
        self.assertEqual(self.put("01", tone(), headers={"Tailscale-User-Login": "  "})[0], 403)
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
        two_hosts = b"GET /api/sentences HTTP/1.1\r\nHost: localhost\r\nHost: evil.example\r\nTailscale-User-Login: " + LOGIN.encode() + b"\r\n\r\n"
        self.assertTrue(self.raw(two_hosts).startswith(b"HTTP/1.0 403"))
        self.assertFalse((self.kit / "aufnahmen" / "01.wav").exists())

    def test_two_login_headers_are_refused(self):
        request = (b"GET /api/sentences HTTP/1.1\r\nHost: localhost\r\nTailscale-User-Login: " + LOGIN.encode()
                   + b"\r\nTailscale-User-Login: " + LOGIN.encode() + b"\r\n\r\n")
        self.assertTrue(self.raw(request).startswith(b"HTTP/1.0 403"))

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
        for forbidden in ["Testsatz", LOGIN, "secret-path", "saetze", str(self.kit), "RIFF", "\x1b", "foo"]:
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

    def test_unsafe_folders_and_logins_are_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            kit = root / "kit"
            kit.mkdir()
            (kit / "saetze.tsv").write_text(TSV, encoding="utf-8")
            (root / "elsewhere").mkdir()
            (root / "link").symlink_to(root / "elsewhere")
            with self.assertRaises(rs.KitError):  # socket folder is a symbolic link
                rs.RecorderServer(root / "link" / "s.sock", kit, LOGIN, log=io.StringIO())
            for login in ["", "a b", "x\n", "é@example.com"]:
                with self.subTest(login=login), self.assertRaises(rs.KitError):
                    rs.RecorderServer(root / "run" / "s.sock", kit, login, log=io.StringIO())
            (kit / "aufnahmen").symlink_to(root / "elsewhere")
            with self.assertRaises(rs.KitError):  # recordings folder is a symbolic link
                rs.RecorderServer(root / "run" / "s.sock", kit, LOGIN, log=io.StringIO())


FAKE_TAILSCALE = r'''#!/usr/bin/env python3
import json, sys
state_file = sys.argv[0] + ".json"
state = json.load(open(state_file))
args = sys.argv[1:]
state["calls"].append(["tailscale", *args])
def save():
    json.dump(state, open(state_file, "w"))
host = "node.example.ts.net"
if args == ["serve", "status", "--json"]:
    save(); print(json.dumps(state["config"])); sys.exit(0)
if args == ["serve", "status"]:
    save(); print("\n".join(sorted(state["config"].get("TCP", {})))); sys.exit(0)
if len(args) == 5 and args[:3] == ["serve", "--bg", "--yes"] and args[3].startswith("--https="):
    if state.get("fail_publish"):
        save(); sys.exit(1)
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

FAKE_SUDO = r'''#!/usr/bin/env python3
import os, sys
if sys.argv[1] != "-n":
    sys.exit(3)
os.execv(sys.argv[2], sys.argv[2:])
'''

# systemd-run: starts the command in the background and notes its pid; systemctl: is-active and stop by that pid.
FAKE_SYSTEMD_RUN = r'''#!/usr/bin/env python3
import json, subprocess, sys
state_file = sys.argv[0].rsplit("/", 1)[0] + "/tailscale.json"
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
import json, os, signal, sys, time
state_file = sys.argv[0].rsplit("/", 1)[0] + "/tailscale.json"
state = json.load(open(state_file))
args = sys.argv[1:]
state["calls"].append(["systemctl", *args])
pid = state.get("unit_pid")
def alive():
    if not pid:
        return False
    try:
        done, _ = os.waitpid(pid, os.WNOHANG)
    except ChildProcessError:
        done = 0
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

OTHER_ENTRIES = {
    "TCP": {"443": {"HTTPS": True}, "8443": {"HTTPS": True}, "8445": {"HTTPS": True}},
    "Web": {
        "node.example.ts.net:443": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:3005"}}},
        "node.example.ts.net:8443": {"Handlers": {"/": {"Path": "/srv/share"}}},
        "node.example.ts.net:8445": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:18371"}}},
    },
}


class StartStopTest(unittest.TestCase):
    """start/stop against fakes: only the :8447 entry changes, the unit comes and goes, failures are undone."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        for name, text in {"tailscale": FAKE_TAILSCALE, "sudo": FAKE_SUDO, "systemd-run": FAKE_SYSTEMD_RUN,
                           "systemctl": FAKE_SYSTEMCTL}.items():
            (self.bin / name).write_text(text)
            (self.bin / name).chmod(0o700)
        self.state_file = self.bin / "tailscale.json"
        self.write_state({"config": json.loads(json.dumps(OTHER_ENTRIES)), "calls": []})
        self.kit = self.root / "kit"
        self.kit.mkdir()
        (self.kit / "saetze.tsv").write_text(TSV, encoding="utf-8")
        self.socket_path = self.root / "run" / "recorder.sock"
        patches = {"TAILSCALE": str(self.bin / "tailscale"), "SUDO": [str(self.bin / "sudo"), "-n"],
                   "SYSTEMD_RUN": str(self.bin / "systemd-run"), "SYSTEMCTL": str(self.bin / "systemctl")}
        for name, value in patches.items():
            patcher = mock.patch.object(rs, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)
        self.out = io.StringIO()
        for stream in ("stdout", "stderr"):
            patcher = mock.patch.object(sys, stream, self.out)
            patcher.start()
            self.addCleanup(patcher.stop)

    def tearDown(self):
        pid = self.state().get("unit_pid")
        if pid:
            try:
                os.kill(pid, 9)
                os.waitpid(pid, 0)
            except (ProcessLookupError, ChildProcessError):
                pass
        self.tmp.cleanup()

    def state(self):
        return json.loads(self.state_file.read_text())

    def write_state(self, state):
        self.state_file.write_text(json.dumps(state))

    def calls(self, program):
        return [c[1:] for c in self.state()["calls"] if c[0] == program]

    def get_sentences(self):
        conn = UnixConnection(self.socket_path)
        try:
            conn.request("GET", "/api/sentences", headers=USER)
            return conn.getresponse().status
        finally:
            conn.close()

    def test_start_adds_only_the_8447_entry_and_stop_removes_exactly_it(self):
        self.assertEqual(rs.command_start(self.kit, LOGIN, self.socket_path), 0, self.out.getvalue())
        config = self.state()["config"]
        self.assertEqual(sorted(config["TCP"]), ["443", "8443", "8445", "8447"])
        for key in OTHER_ENTRIES["Web"]:
            self.assertEqual(config["Web"][key], OTHER_ENTRIES["Web"][key])
        self.assertEqual(config["Web"]["node.example.ts.net:8447"], {"Handlers": {"/": {"Proxy": f"unix:{self.socket_path}"}}})
        changing = [c for c in self.calls("tailscale") if c[:2] != ["serve", "status"]]
        self.assertEqual(changing, [["serve", "--bg", "--yes", "--https=8447", f"unix:{self.socket_path}"]])
        run = self.calls("systemd-run")[0]
        self.assertEqual(run[:5], ["--user", "--unit=dictate-recorder", "--collect", "--quiet", "--property=NoNewPrivileges=yes"])
        self.assertEqual(run[-4:], ["--login", LOGIN, "--socket", str(self.socket_path)])
        self.assertEqual(self.get_sentences(), 200)
        self.assertEqual(stat.S_IMODE(self.socket_path.parent.stat().st_mode), 0o700)

        self.assertEqual(rs.command_stop(), 0, self.out.getvalue())
        self.assertEqual(self.state()["config"], OTHER_ENTRIES)
        changing = [c for c in self.calls("tailscale") if c[:2] != ["serve", "status"]]
        self.assertEqual(changing[-1], ["serve", "--yes", "--https=8447", "off"])
        self.assertEqual(rs.unit_active(), False)
        self.assertFalse(self.socket_path.exists())

    def test_start_refuses_when_8447_is_taken(self):
        state = self.state()
        state["config"]["TCP"]["8447"] = {"HTTPS": True}
        self.write_state(state)
        self.assertEqual(rs.command_start(self.kit, LOGIN, self.socket_path), 1)
        self.assertEqual(self.calls("systemd-run"), [])

    def test_a_failed_publish_is_undone(self):
        state = self.state()
        state["fail_publish"] = True
        self.write_state(state)
        self.assertEqual(rs.command_start(self.kit, LOGIN, self.socket_path), 1)
        self.assertEqual(self.state()["config"], OTHER_ENTRIES)
        self.assertFalse(rs.unit_active())
        self.assertIn(["serve", "--yes", "--https=8447", "off"], self.calls("tailscale"))

    def test_a_receiver_that_never_comes_up_is_stopped(self):
        (self.kit / "saetze.tsv").write_text(TSV, encoding="utf-8")
        with mock.patch.object(rs, "socket_answers", return_value=False):
            self.assertEqual(rs.command_start(self.kit, LOGIN, self.socket_path, wait_seconds=1), 1)
        self.assertFalse(rs.unit_active())
        self.assertEqual(self.state()["config"], OTHER_ENTRIES)
        self.assertNotIn(["serve", "--bg"], [c[:2] for c in self.calls("tailscale")])

    def test_stop_without_entry_or_unit_changes_nothing(self):
        self.assertEqual(rs.command_stop(), 0)
        self.assertEqual(self.state()["config"], OTHER_ENTRIES)
        self.assertEqual([c for c in self.calls("tailscale") if c[:2] != ["serve", "status"]], [])


if __name__ == "__main__":
    unittest.main(verbosity=1)
