#!/usr/bin/env python3
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""Receiver for test dictations recorded on a phone (android/testrecorder).

The kit folder holds saetze.tsv (columns id, sprechtext, solltext). Recordings land in <kit>/aufnahmen/<id>.wav
(16 kHz mono 16-bit PCM), the same name and format scripts outside the repository use; a new recording replaces the
old one. Files are 0600, the folder 0700.

The server binds to 127.0.0.1 only and is meant to sit behind `tailscale serve`, which adds the
Tailscale-User-Login header; requests without it are refused. It serves no files:

    GET /api/sentences          {"sentences": [{"id", "text"}], "recorded": [ids]}
    PUT /api/recording/<id>     one WAV, Content-Type audio/wav, at most 15 MB

The log names only method, route, id, status and size: never a request body, a sentence, a header value or the kit
path.

Usage:
    recorder_server.py serve KIT [--port N]   run in the foreground (port 0: any free port, printed at start)
    recorder_server.py start KIT              transient user unit dictate-recorder plus `tailscale serve` on :8447
    recorder_server.py stop                   remove exactly that serve entry and the unit

`start` and `stop` change only the :8447 entry of the serve config, through `sudo -n tailscale serve` (on blub the
config holds a path handler, and then only root may change it); every other entry stays as it is.
"""

import argparse
import json
import os
import re
import secrets
import socket
import stat
import struct
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit

MAX_BYTES = 15 * 1024 * 1024
SAMPLE_RATE = 16000
ID_PATTERN = re.compile(r"^[A-Za-z0-9_-]{1,32}$")
RECORDINGS = "aufnahmen"
SENTENCES = "saetze.tsv"
USER_HEADER = "Tailscale-User-Login"
UNIT = "dictate-recorder"
SERVE_PORT = 8447
SYSTEMCTL = "/usr/bin/systemctl"
SYSTEMD_RUN = "/usr/bin/systemd-run"
TAILSCALE = "tailscale"
# Changing the serve config needs root on blub once the config holds a path handler (the APK share on :8443), so the
# two changing calls go through `sudo -n` (never asks for a password; fails instead). Status reads need no root.
SUDO = ["/usr/bin/sudo", "-n"]


class KitError(Exception):
    """The kit folder or its sentence table cannot be used."""


class WavError(Exception):
    """The upload is not a 16 kHz mono 16-bit PCM WAV."""


def load_sentences(kit: Path) -> list[tuple[str, str]]:
    """Reads (id, spoken text) from <kit>/saetze.tsv; the expected text stays on this machine."""
    table = kit / SENTENCES
    try:
        lines = table.read_text(encoding="utf-8").splitlines()
    except OSError as e:
        raise KitError(f"cannot read {SENTENCES} in the kit folder: {e.strerror}") from None
    if not lines:
        raise KitError(f"{SENTENCES} is empty")
    header = lines[0].split("\t")
    if "id" not in header or "sprechtext" not in header:
        raise KitError(f"{SENTENCES} needs the columns id and sprechtext")
    id_col, text_col = header.index("id"), header.index("sprechtext")
    sentences: list[tuple[str, str]] = []
    seen: set[str] = set()
    for number, line in enumerate(lines[1:], start=2):
        if not line.strip():
            continue
        cells = line.split("\t")
        if len(cells) <= max(id_col, text_col):
            raise KitError(f"{SENTENCES} line {number}: too few columns")
        sentence_id = cells[id_col]
        if not ID_PATTERN.match(sentence_id):
            raise KitError(f"{SENTENCES} line {number}: id must match {ID_PATTERN.pattern}")
        if sentence_id in seen:
            raise KitError(f"{SENTENCES} line {number}: duplicate id")
        seen.add(sentence_id)
        sentences.append((sentence_id, cells[text_col]))
    if not sentences:
        raise KitError(f"{SENTENCES} has no sentences")
    return sentences


def check_wav(data: bytes) -> None:
    """Accepts exactly one RIFF/WAVE file with a PCM fmt chunk (16 kHz, mono, 16 bit) and a non-empty data chunk."""
    if len(data) < 12 or data[0:4] != b"RIFF" or data[8:12] != b"WAVE":
        raise WavError("not a RIFF/WAVE file")
    (riff_size,) = struct.unpack_from("<I", data, 4)
    if riff_size + 8 != len(data):
        raise WavError("RIFF size does not match the upload")
    pos = 12
    fmt_seen = data_seen = False
    while pos < len(data):
        if pos + 8 > len(data):
            raise WavError("truncated chunk header")
        chunk_id = data[pos : pos + 4]
        (size,) = struct.unpack_from("<I", data, pos + 4)
        body = pos + 8
        end = body + size
        if end > len(data):
            raise WavError("chunk runs past the end")
        if chunk_id == b"fmt ":
            if fmt_seen or size < 16:
                raise WavError("bad fmt chunk")
            audio_format, channels, rate, byte_rate, block_align, bits = struct.unpack_from("<HHIIHH", data, body)
            if audio_format != 1:
                raise WavError("not plain PCM")
            if channels != 1:
                raise WavError("not mono")
            if rate != SAMPLE_RATE:
                raise WavError("not 16 kHz")
            if bits != 16 or block_align != 2 or byte_rate != SAMPLE_RATE * 2:
                raise WavError("not 16-bit")
            fmt_seen = True
        elif chunk_id == b"data":
            if not fmt_seen or data_seen:
                raise WavError("data chunk before fmt or twice")
            if size == 0 or size % 2:
                raise WavError("empty or odd data chunk")
            data_seen = True
        pos = end + (size & 1)
    if not data_seen:
        raise WavError("no data chunk")


def prepare_recordings_dir(kit: Path) -> Path:
    """Creates <kit>/aufnahmen if needed and makes it 0700; refuses a symbolic link or a non-directory."""
    folder = kit / RECORDINGS
    try:
        folder.mkdir(mode=0o700)
    except FileExistsError:
        pass
    info = os.lstat(folder)
    if not stat.S_ISDIR(info.st_mode):
        raise KitError(f"{RECORDINGS} in the kit folder is not a directory")
    os.chmod(folder, 0o700)
    return folder


def save_recording(folder: Path, sentence_id: str, data: bytes) -> None:
    """Writes <folder>/<id>.wav (0600) through a temporary file and an atomic rename; replaces an older recording."""
    temp = folder / f".{sentence_id}.{secrets.token_hex(8)}.tmp"
    fd = os.open(temp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    try:
        os.fchmod(fd, 0o600)
        view = memoryview(data)
        while view:
            written = os.write(fd, view)
            view = view[written:]
        os.fsync(fd)
    except BaseException:
        os.close(fd)
        temp.unlink(missing_ok=True)
        raise
    os.close(fd)
    os.replace(temp, folder / f"{sentence_id}.wav")


def recorded_ids(folder: Path, ids: list[str]) -> list[str]:
    done = []
    for sentence_id in ids:
        try:
            info = os.lstat(folder / f"{sentence_id}.wav")
        except FileNotFoundError:
            continue
        if stat.S_ISREG(info.st_mode) and info.st_size > 44:
            done.append(sentence_id)
    return done


class RecorderServer(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, address, kit: Path, log=None):
        self.kit = kit
        self.sentences = load_sentences(kit)
        self.ids = [sentence_id for sentence_id, _ in self.sentences]
        self.id_set = frozenset(self.ids)
        self.folder = prepare_recordings_dir(kit)
        self.write_lock = threading.Lock()
        self.log = log if log is not None else sys.stderr
        super().__init__(address, Handler)


class Handler(BaseHTTPRequestHandler):
    server: RecorderServer
    server_version = "dictate-recorder"
    sys_version = ""
    timeout = 60
    route = "-"

    # Logging: only method, route, id, status and size. The base class would log the request line and error texts.
    def log_request(self, code="-", size="-"):
        status = code.value if hasattr(code, "value") else code
        print(f"{self.command or '-'} {self.route} {status}", file=self.server.log, flush=True)

    def log_error(self, *args):
        pass

    def log_message(self, *args):
        pass

    def reply(self, status: int, payload: dict) -> None:
        body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Connection", "close")
        self.end_headers()
        self.close_connection = True
        if self.command != "HEAD":
            self.wfile.write(body)

    def refuse(self, status: int, reason: str) -> None:
        self.reply(status, {"error": reason})

    def authorised(self) -> bool:
        if (self.headers.get(USER_HEADER) or "").strip():
            return True
        self.refuse(403, "only through tailscale serve")
        return False

    def target(self) -> tuple[str, str] | None:
        """Splits the request path into a route and an id; the raw path segment must equal a known id exactly."""
        parts = urlsplit(self.path)
        if parts.query or parts.fragment:
            return None
        if parts.path == "/api/sentences":
            return ("sentences", "")
        prefix = "/api/recording/"
        if parts.path.startswith(prefix):
            sentence_id = parts.path[len(prefix) :]
            if sentence_id in self.server.id_set:
                return ("recording", sentence_id)
        return None

    def do_GET(self):
        target = self.target()
        self.route = "/api/sentences" if target and target[0] == "sentences" else "other"
        if not self.authorised():
            return
        if not target or target[0] != "sentences":
            self.refuse(404, "not found")
            return
        server = self.server
        self.reply(
            200,
            {
                "sentences": [{"id": i, "text": text} for i, text in server.sentences],
                "recorded": recorded_ids(server.folder, server.ids),
            },
        )

    def do_PUT(self):
        target = self.target()
        if target and target[0] == "recording":
            self.route = f"/api/recording/{target[1]}"
        else:
            self.route = "other"
        if not self.authorised():
            return
        if not target or target[0] != "recording":
            self.refuse(404, "unknown sentence")
            return
        content_type = (self.headers.get("Content-Type") or "").split(";")[0].strip().lower()
        if content_type != "audio/wav":
            self.refuse(415, "Content-Type must be audio/wav")
            return
        if self.headers.get("Transfer-Encoding"):
            self.refuse(411, "Content-Length required")
            return
        length_text = self.headers.get("Content-Length")
        if length_text is None or not length_text.isdigit():
            self.refuse(411, "Content-Length required")
            return
        length = int(length_text)
        if length > MAX_BYTES:
            self.refuse(413, "larger than 15 MB")
            return
        data = self.rfile.read(length)
        if len(data) != length:
            self.refuse(400, "upload ended early")
            return
        try:
            check_wav(data)
        except WavError as e:
            self.refuse(422, f"need a 16 kHz mono 16-bit PCM WAV: {e}")
            return
        with self.server.write_lock:
            save_recording(self.server.folder, target[1], data)
        self.reply(201, {"id": target[1], "bytes": length})

    def refuse_method(self):
        self.route = "other"
        self.refuse(405, "method not allowed")

    do_POST = do_DELETE = do_PATCH = do_HEAD = do_OPTIONS = refuse_method


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def run(args: list[str], check: bool = True) -> subprocess.CompletedProcess:
    return subprocess.run(args, check=check, text=True)


def serve_status(label: str) -> set[str]:
    """Prints `tailscale serve status` and returns the served TCP ports (from the JSON form)."""
    out = subprocess.run([TAILSCALE, "serve", "status"], capture_output=True, text=True)
    text = out.stdout.strip() or "(no serve config)"
    print(f"--- tailscale serve status {label} ---\n{text}\n", flush=True)
    raw = subprocess.run([TAILSCALE, "serve", "status", "--json"], capture_output=True, text=True, check=True).stdout
    config = json.loads(raw) if raw.strip() else {}
    return set((config.get("TCP") or {}).keys())


def unit_active() -> bool:
    return subprocess.run([SYSTEMCTL, "--user", "--quiet", "is-active", f"{UNIT}.service"]).returncode == 0


def command_start(kit: Path) -> int:
    kit = kit.resolve()
    load_sentences(kit)  # refuse a broken kit before anything starts
    before = serve_status("before")
    if str(SERVE_PORT) in before:
        print(f"Port {SERVE_PORT} is already in the serve config; run `stop` first.", file=sys.stderr)
        return 1
    if unit_active():
        print(f"{UNIT}.service is already running; run `stop` first.", file=sys.stderr)
        return 1
    port = free_port()
    run(
        [
            SYSTEMD_RUN,
            "--user",
            f"--unit={UNIT}",
            "--collect",
            "--quiet",
            "--property=NoNewPrivileges=yes",
            "--property=UMask=0077",
            sys.executable,
            "-I",
            str(Path(__file__).resolve()),
            "serve",
            str(kit),
            "--port",
            str(port),
        ]
    )
    deadline = time.monotonic() + 10
    while True:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=1):
                break
        except OSError:
            if time.monotonic() > deadline or not unit_active():
                print(f"{UNIT}.service did not come up; see `journalctl --user -u {UNIT}`.", file=sys.stderr)
                run([SYSTEMCTL, "--user", "stop", f"{UNIT}.service"], check=False)
                return 1
            time.sleep(0.2)
    published = run([*SUDO, TAILSCALE, "serve", "--bg", "--yes", f"--https={SERVE_PORT}", f"http://127.0.0.1:{port}"],
                    check=False)
    if published.returncode != 0:
        print(f"tailscale serve failed; stopping {UNIT}.service again.", file=sys.stderr)
        run([SYSTEMCTL, "--user", "stop", f"{UNIT}.service"], check=False)
        serve_status("after")
        return 1
    after = serve_status("after")
    if after != before | {str(SERVE_PORT)}:
        print(f"warning: served ports changed from {sorted(before)} to {sorted(after)}", file=sys.stderr)
    print(f"{UNIT}.service listens on 127.0.0.1:{port}, published on :{SERVE_PORT}. Stop: {Path(__file__).name} stop")
    return 0


def command_stop() -> int:
    before = serve_status("before")
    status = 0
    if str(SERVE_PORT) in before:
        status |= run([*SUDO, TAILSCALE, "serve", "--yes", f"--https={SERVE_PORT}", "off"], check=False).returncode
    else:
        print(f"No serve entry on :{SERVE_PORT}.")
    if unit_active():
        status |= run([SYSTEMCTL, "--user", "stop", f"{UNIT}.service"], check=False).returncode
    else:
        print(f"{UNIT}.service is not running.")
    after = serve_status("after")
    if after != before - {str(SERVE_PORT)}:
        print(f"warning: served ports changed from {sorted(before)} to {sorted(after)}", file=sys.stderr)
        status = 1
    return 1 if status else 0


def command_serve(kit: Path, port: int) -> int:
    server = RecorderServer(("127.0.0.1", port), kit.resolve())
    print(f"recorder listening on 127.0.0.1:{server.server_address[1]}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    serve = sub.add_parser("serve", help="run the receiver in the foreground")
    serve.add_argument("kit", type=Path, help="kit folder with saetze.tsv")
    serve.add_argument("--port", type=int, default=0, help="port on 127.0.0.1 (0: any free port)")
    start = sub.add_parser("start", help=f"start the user unit {UNIT} and `tailscale serve` on :{SERVE_PORT}")
    start.add_argument("kit", type=Path, help="kit folder with saetze.tsv")
    sub.add_parser("stop", help=f"remove the :{SERVE_PORT} serve entry and stop the unit")
    args = parser.parse_args(argv)
    try:
        if args.command == "serve":
            return command_serve(args.kit, args.port)
        if args.command == "start":
            return command_start(args.kit)
        return command_stop()
    except KitError as e:
        print(f"error: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
