#!/usr/bin/env python3
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""Receiver for test dictations recorded on a phone (android/testrecorder).

The kit folder holds saetze.tsv (columns id, sprechtext, solltext). Recordings land in <kit>/aufnahmen/<id>.wav
(16 kHz mono 16-bit PCM), the same name and format scripts outside the repository use; a new recording replaces the
old one. Files are 0600, the folder 0700.

The server listens on a Unix socket in a private 0700 directory (no TCP port), so only its own user and root reach
it directly; `tailscale serve` (tailscaled runs as root) proxies to it. What a request must carry, and what that
proves (ipn/ipnlocal/serve.go, v1.106):

- `Host: localhost`. For a `unix:` backend serve always sends this Host (the public name goes to X-Forwarded-Host).
  Anything else is refused.
- `X-Forwarded-For` naming exactly one address of the phone. Serve sets this header to the Tailscale address the
  connection came from, replacing whatever the sender put there. --peer names the phone by its Tailscale IP or device
  name; `serve` and `start` read its addresses once at start (`tailscale status --json`, no root), all of them, so the
  phone may come over IPv4 or IPv6. This is the check that keeps out the machine itself: serve also listens on this
  machine's own Tailscale addresses for local processes, and such a connection, from any user on this machine, comes
  from one of those addresses. A request from one of them (`tailscale ip`, read at start) is always refused.
- `Tailscale-User-Login` equal to --login. Serve deletes this header (and its `_` variants) from every incoming
  request and sets it from WhoIs for a device that is not tagged. On its own it would not be enough: for a local
  connection WhoIs names the owner of this machine, often the same person as the phone's user.

So through serve only the phone gets in, as long as no process on this machine can send from the phone's address
(that needs root). A process of the receiver's own user can still connect to the socket directly and set all three
headers itself; such a process can read the kit folder anyway. Other users of this machine cannot reach the socket.

It serves no files:

    GET /api/sentences          {"sentences": [{"id", "text"}], "recorded": [ids]}
    PUT /api/recording/<id>     one WAV, Content-Type audio/wav, at most 15 MB, at most four at a time

The log names only method, route, id, status and the type of an unexpected error: never a request body, a sentence,
a header value, the login, the phone or the kit path. An error that stops the script prints only its type or a fixed
text. `start` hands kit, login and the phone's addresses to the unit in a 0600 file next to the socket, which the unit
reads and removes, and gives the unit a fixed description: journald stores the command line and the description of a
unit with its log lines.

Usage:
    recorder_server.py serve KIT --login LOGIN --peer PHONE [--socket PATH]   run in the foreground
    recorder_server.py start KIT --login LOGIN --peer PHONE [--wait S]   start the user unit dictate-recorder, print
                                                 the command that publishes it on :8447, wait for that entry and
                                                 check it
    recorder_server.py stop [--wait S]           stop the unit, print the command that removes the :8447 entry,
                                                 wait until it is gone
    recorder_server.py check                     is the unit running and :8447 published to its socket?

LOGIN is the Tailscale login of the phone's user and PHONE the phone's Tailscale IP or device name (as `tailscale
status` shows them); both are arguments only, never part of the repository. The default socket is $XDG_RUNTIME_DIR/dictate-recorder/recorder.sock.

This script never changes the serve config and never calls sudo: changing it needs root (a config with a path handler
or a Unix-socket backend), so `start` and `stop` print the one `sudo tailscale serve` command for :8447 to run by hand.
They then read the config as the user (`tailscale serve status --json`, no root needed) until the entry is there or
gone, and check that every other entry stayed exactly as it was. They print only facts about :8447, never the rest of
the config.
"""

import argparse
import ipaddress
import json
import os
import re
import secrets
import signal
import socket
import socketserver
import stat
import struct
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler
from pathlib import Path
from urllib.parse import urlsplit

MAX_BYTES = 15 * 1024 * 1024
SAMPLE_RATE = 16000
ID_PATTERN = re.compile(r"^[A-Za-z0-9_-]{1,32}$")
LENGTH_PATTERN = re.compile(r"[0-9]{1,9}")
LOGIN_PATTERN = re.compile(r"[!-~]{1,256}")  # printable ASCII without spaces, as serve sends a login
PROXY_HOST = "localhost"
# Per upload: at most this many at a time, and the whole body within this many seconds (15 MB at 0.5 MB/s).
PUT_SLOTS = 4
UPLOAD_SECONDS = 30
LINGER_SECONDS = 2  # after a refusal with an unread body, how long the rest is read and dropped
LOGGED_METHODS = frozenset({"GET", "PUT", "POST", "DELETE", "PATCH", "HEAD", "OPTIONS"})
RECORDINGS = "aufnahmen"
SENTENCES = "saetze.tsv"
USER_HEADER = "Tailscale-User-Login"
SOURCE_HEADER = "X-Forwarded-For"
UNIT = "dictate-recorder"
SERVE_PORT = 8447
SOCKET_NAME = "recorder.sock"
# `start` hands kit and login to the unit in this file next to the socket (0600 in the 0700 folder), never in argv:
# journald stores the command line of a unit with each of its log lines.
START_FILE = "start.json"
START_FILE_MAX = 64 * 1024
DESCRIPTION = "dictate test recorder"
SYSTEMCTL = "/usr/bin/systemctl"
SYSTEMD_RUN = "/usr/bin/systemd-run"
TAILSCALE = "tailscale"
TAILSCALE_NAME = "tailscale"  # as printed in the commands for the person at the terminal
# Reading the serve config needs no root; changing it is left to the person at the terminal (see the module text).
POLL_SECONDS = 2
WAIT_SECONDS = 600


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
    """Writes <folder>/<id>.wav (0600) through a temporary file and an atomic rename; replaces an older recording.

    The temporary name is new (O_EXCL) and never followed (O_NOFOLLOW); the rename replaces a symbolic link at the
    target instead of writing through it. On any failure the temporary file is removed again.
    """
    temp = folder / f".{sentence_id}.{secrets.token_hex(8)}.tmp"
    fd = os.open(temp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    try:
        try:
            os.fchmod(fd, 0o600)
            view = memoryview(data)
            while view:
                written = os.write(fd, view)
                view = view[written:]
            os.fsync(fd)
        finally:
            os.close(fd)
        os.replace(temp, folder / f"{sentence_id}.wav")
    except BaseException:
        temp.unlink(missing_ok=True)
        raise


def prepare_socket_dir(folder: Path) -> None:
    """Creates the socket's directory 0700 if needed; refuses a symbolic link, a non-directory or another owner."""
    try:
        folder.mkdir(mode=0o700)
    except FileExistsError:
        pass
    info = os.lstat(folder)
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid():
        raise KitError("the socket directory must be a directory of this user")
    os.chmod(folder, 0o700)


def write_start_file(path: Path, settings: dict) -> None:
    """Writes `settings` as JSON to `path` (0600) through a new temporary file and an atomic rename."""
    temp = path.with_name(f".{path.name}.{secrets.token_hex(8)}.tmp")
    fd = os.open(temp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    try:
        try:
            os.fchmod(fd, 0o600)
            view = memoryview(json.dumps(settings).encode("utf-8"))
            while view:
                view = view[os.write(fd, view) :]
        finally:
            os.close(fd)
        os.replace(temp, path)
    except BaseException:
        temp.unlink(missing_ok=True)
        raise


def take_start_file(path: Path) -> dict:
    """Reads and removes the file `start` wrote: a regular file of this user that nobody else may read."""
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    except OSError as e:
        raise KitError(f"cannot open the start file: {e.strerror}") from None
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or stat.S_IMODE(info.st_mode) & 0o077:
            raise KitError("the start file must be a private file of this user")
        data = os.read(fd, START_FILE_MAX + 1)
    finally:
        os.close(fd)
    path.unlink(missing_ok=True)
    try:
        settings = json.loads(data) if len(data) <= START_FILE_MAX else None
    except ValueError:
        settings = None
    if (
        not isinstance(settings, dict)
        or not isinstance(settings.get("kit"), str)
        or not isinstance(settings.get("login"), str)
        or not isinstance(settings.get("peer"), list)
        or not isinstance(settings.get("own"), list)
    ):
        raise KitError("the start file is not one that `start` wrote")
    settings["peer"], settings["own"] = address_set(settings["peer"]), address_set(settings["own"])
    return settings


def tailnet_address(value: str) -> ipaddress.IPv4Address | ipaddress.IPv6Address | None:
    """One IP address (an IPv4-mapped IPv6 address counts as the IPv4 one), or None for anything else."""
    try:
        address = ipaddress.ip_address(value.strip())
    except ValueError:
        return None
    if address.version == 6:
        if address.scope_id:
            return None
        if address.ipv4_mapped:
            return address.ipv4_mapped
    return address


def address_set(values) -> frozenset:
    """Addresses as compared in requests; refuses anything that is not an IP address."""
    found = set()
    for value in values:
        known = isinstance(value, (str, ipaddress.IPv4Address, ipaddress.IPv6Address))
        address = tailnet_address(str(value)) if known else None
        if address is None:
            raise KitError("not a Tailscale address")
        found.add(address)
    return frozenset(found)


def read_tailscale(args: list[str]) -> str:
    """Runs a reading `tailscale` command as this user (no root) and returns what it printed."""
    try:
        out = subprocess.run([TAILSCALE, *args], capture_output=True, text=True, timeout=20)
    except (OSError, subprocess.TimeoutExpired) as e:
        raise KitError(f"cannot run `{TAILSCALE_NAME} {args[0]}` as this user ({type(e).__name__})") from None
    if out.returncode != 0:
        raise KitError(f"`{TAILSCALE_NAME} {args[0]}` failed as this user (exit status {out.returncode})")
    return out.stdout


def node_addresses(node: dict) -> set:
    values = node.get("TailscaleIPs") or []
    return {a for a in (tailnet_address(v) for v in values if isinstance(v, str)) if a is not None}


def node_names(node: dict) -> set[str]:
    """The names --peer may use for a device: its host name, its MagicDNS name and that name's first label."""
    names = set()
    host = node.get("HostName")
    if isinstance(host, str):
        names.add(host.lower())
    dns = node.get("DNSName")
    if isinstance(dns, str):
        full = dns.rstrip(".").lower()
        names.update({full, full.split(".")[0]})
    names.discard("")
    return names


def resolve_peer(peer: str) -> tuple[frozenset, frozenset]:
    """The Tailscale addresses of the device --peer names (its Tailscale IP or device name) and this machine's own.

    Read once at start with `tailscale status --json` and `tailscale ip`, both without root. An IP selects the device
    that has it, and all addresses of that device count, so the phone may come over IPv4 or IPv6. Anything but exactly
    one other device is refused; errors name neither devices nor addresses.
    """
    try:
        status = json.loads(read_tailscale(["status", "--json"]))
    except ValueError:
        raise KitError(f"`{TAILSCALE_NAME} status --json` did not print JSON") from None
    if not isinstance(status, dict):
        raise KitError(f"`{TAILSCALE_NAME} status --json` did not print an object")
    own = node_addresses(status.get("Self") if isinstance(status.get("Self"), dict) else {})
    own |= {a for a in (tailnet_address(v) for v in read_tailscale(["ip"]).split()) if a is not None}
    if not own:
        raise KitError("this machine has no Tailscale address; is Tailscale up?")
    wanted = tailnet_address(peer)
    name = peer.strip().rstrip(".").lower()
    matches = []
    peers = status.get("Peer") if isinstance(status.get("Peer"), dict) else {}
    for node in peers.values():
        if not isinstance(node, dict):
            continue
        addresses = node_addresses(node)
        if (wanted in addresses) if wanted is not None else (name in node_names(node)):
            matches.append(addresses)
    if len(matches) != 1 or not matches[0]:
        raise KitError("--peer must name exactly one other device of the tailnet, by its Tailscale IP or device name")
    if matches[0] & own:
        raise KitError("--peer must be another device than this machine")
    return frozenset(matches[0]), frozenset(own)


def default_socket() -> Path:
    runtime = os.environ.get("XDG_RUNTIME_DIR", "")
    if not runtime.startswith("/"):
        raise KitError("XDG_RUNTIME_DIR is not set; pass --socket")
    return Path(runtime) / UNIT / SOCKET_NAME


def check_login(login: str) -> str:
    if not LOGIN_PATTERN.fullmatch(login):
        raise KitError("--login must be the Tailscale login, printable ASCII without spaces")
    return login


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


class RecorderServer(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    """HTTP on a Unix socket in a private directory; the socket itself is 0600."""

    daemon_threads = True

    def __init__(self, socket_path: Path, kit: Path, login: str, peer_addresses, own_addresses, log=None):
        self.kit = kit
        self.login = check_login(login)
        self.peer_addresses = address_set(peer_addresses)
        self.own_addresses = address_set(own_addresses)
        if not self.peer_addresses or not self.own_addresses or self.peer_addresses & self.own_addresses:
            raise KitError("the phone needs Tailscale addresses of its own, none of this machine's")
        self.sentences = load_sentences(kit)
        self.ids = [sentence_id for sentence_id, _ in self.sentences]
        self.id_set = frozenset(self.ids)
        prepare_socket_dir(socket_path.parent)
        self.folder = prepare_recordings_dir(kit)
        self.write_lock = threading.Lock()
        self.put_slots = threading.BoundedSemaphore(PUT_SLOTS)
        self.upload_seconds = UPLOAD_SECONDS
        self.log = log if log is not None else sys.stderr
        self.socket_path = socket_path
        try:
            if stat.S_ISSOCK(os.lstat(socket_path).st_mode):
                socket_path.unlink()  # left over from a run that was killed
        except FileNotFoundError:
            pass
        old_umask = os.umask(0o177)
        try:
            super().__init__(str(socket_path), Handler)
        finally:
            os.umask(old_umask)
        os.chmod(socket_path, 0o600)
        # BaseHTTPRequestHandler reads these for the environment of CGI handlers; nothing here uses them.
        self.server_name = PROXY_HOST
        self.server_port = 0

    def handle_error(self, request, client_address):
        # The default prints a traceback with paths and values; name only the type of the error.
        error = sys.exc_info()[0]
        print(f"- - error {error.__name__ if error else '?'}", file=self.log, flush=True)

    def server_close(self):
        super().server_close()
        try:
            if stat.S_ISSOCK(os.lstat(self.socket_path).st_mode):
                self.socket_path.unlink()
        except FileNotFoundError:
            pass


class Handler(BaseHTTPRequestHandler):
    server: RecorderServer
    server_version = "dictate-recorder"
    sys_version = ""
    timeout = 15  # per socket operation; a whole upload has UPLOAD_SECONDS
    route = "-"
    body_read = False
    body_left = 0  # bytes of the announced body that have not been read (set by read_body)

    # Logging: only method, route, id and status. The base class would log the request line and error texts.
    def log_request(self, code="-", size="-"):
        status = code.value if hasattr(code, "value") else code
        method = self.command if self.command in LOGGED_METHODS else "-"
        print(f"{method} {self.route} {status}", file=self.server.log, flush=True)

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
        # Read and drop an announced body first: closing with unread data makes the sender's write fail, and a proxy
        # in front would then answer 502 instead of passing this refusal on. Only a valid length up to MAX_BYTES,
        # within the upload deadline; anything else is answered at once.
        if self.command == "PUT" and not self.body_read and self.headers.get("Transfer-Encoding") is None:
            lengths = self.headers.get_all("Content-Length") or []
            if len(lengths) == 1 and LENGTH_PATTERN.fullmatch(lengths[0]) and int(lengths[0]) <= MAX_BYTES:
                self.read_body(int(lengths[0]), keep=False)
        self.reply(status, {"error": reason})
        self.linger()

    def linger(self) -> None:
        """After an answer with an announced body still unread (the upload deadline passed): send the answer and the end
        of our side first, then read and drop what is still coming for a short grace, so that the close does not reset
        the connection under a proxy that is still sending (it would answer 502 and the phone would never see the
        refusal). Never more than the unread bytes, never longer than LINGER_SECONDS."""
        left = min(self.body_left, MAX_BYTES)
        if left <= 0:
            return
        try:
            self.wfile.flush()
            self.connection.shutdown(socket.SHUT_WR)
        except OSError:
            return
        deadline = time.monotonic() + LINGER_SECONDS
        while left > 0:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return
            self.connection.settimeout(remaining)
            try:
                chunk = self.rfile.read1(min(left, 65536))
            except (TimeoutError, OSError):
                return
            if not chunk:
                return
            left -= len(chunk)

    def authorised(self) -> bool:
        """Only requests that tailscale serve forwarded (Host: localhost) from the phone, for the expected user.

        The source must be exactly one address of the phone and never one of this machine's: a local process that
        goes through serve arrives from this machine's own Tailscale address with the login of its owner.
        """
        if not hasattr(self.headers, "get_all"):  # an HTTP/0.9 request line: the base class leaves a plain dict
            self.reply(400, {"error": "HTTP/1.0 or newer required"})
            return False
        hosts = self.headers.get_all("Host") or []
        logins = self.headers.get_all(USER_HEADER) or []
        sources = self.headers.get_all(SOURCE_HEADER) or []
        source = tailnet_address(sources[0]) if len(sources) == 1 else None
        if (
            len(hosts) == 1
            and hosts[0].strip().lower() == PROXY_HOST
            and logins == [self.server.login]
            and source is not None
            and source not in self.server.own_addresses
            and source in self.server.peer_addresses
        ):
            return True
        self.refuse(403, "only through tailscale serve, from the expected phone and user")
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
        if self.headers.get("Transfer-Encoding") is not None:
            self.refuse(411, "Content-Length required")
            return
        lengths = self.headers.get_all("Content-Length") or []
        if len(lengths) != 1 or not LENGTH_PATTERN.fullmatch(lengths[0]):
            self.refuse(411, "Content-Length required")
            return
        length = int(lengths[0])
        if length > MAX_BYTES:
            self.refuse(413, "larger than 15 MB")
            return
        if not self.server.put_slots.acquire(blocking=False):
            self.refuse(503, "busy, try again")
            return
        try:
            data = self.read_body(length)
            if data is None:
                self.refuse(408, "upload too slow or ended early")
                return
            try:
                check_wav(data)
            except WavError as e:
                self.refuse(422, f"need a 16 kHz mono 16-bit PCM WAV: {e}")
                return
            try:
                with self.server.write_lock:
                    save_recording(self.server.folder, target[1], data)
            except OSError as e:
                print(f"PUT {self.route} store-error {type(e).__name__}", file=self.server.log, flush=True)
                self.refuse(500, "could not store the recording")
                return
        finally:
            self.server.put_slots.release()
        self.reply(201, {"id": target[1], "bytes": length})

    def read_body(self, length: int, keep: bool = True) -> bytes | None:
        """Reads exactly `length` bytes within the upload deadline; None when the client is too slow or stops."""
        self.body_read = True
        self.body_left = length
        deadline = time.monotonic() + self.server.upload_seconds
        parts = []
        left = length
        while left:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return None
            self.connection.settimeout(min(self.timeout, remaining))
            try:
                chunk = self.rfile.read1(min(left, 65536))
            except (TimeoutError, OSError):
                return None
            if not chunk:
                return None
            if keep:
                parts.append(chunk)
            left -= len(chunk)
            self.body_left = left
        return b"".join(parts)

    def refuse_method(self):
        self.route = "other"
        self.refuse(405, "method not allowed")

    do_POST = do_DELETE = do_PATCH = do_HEAD = do_OPTIONS = refuse_method


def run(args: list[str], check: bool = True) -> subprocess.CompletedProcess:
    return subprocess.run(args, check=check, text=True)


def publish_command(socket_path: Path) -> str:
    return f"sudo {TAILSCALE_NAME} serve --bg --yes --https={SERVE_PORT} unix:{socket_path}"


def unpublish_command() -> str:
    return f"sudo {TAILSCALE_NAME} serve --yes --https={SERVE_PORT} off"


class StatusError(Exception):
    """The serve config cannot be read as this user."""


def serve_config() -> dict:
    """The serve config in its JSON form, read without root."""
    try:
        out = subprocess.run([TAILSCALE, "serve", "status", "--json"], capture_output=True, text=True, timeout=20)
    except (OSError, subprocess.TimeoutExpired) as e:
        raise StatusError(type(e).__name__) from None
    if out.returncode != 0:
        raise StatusError(f"exit status {out.returncode}")
    try:
        config = json.loads(out.stdout) if out.stdout.strip() else {}
    except json.JSONDecodeError:
        raise StatusError("not JSON") from None
    if not isinstance(config, dict):
        raise StatusError("not a JSON object")
    return config


MANUAL_CHECK = (
    f"Check by hand instead: `sudo {TAILSCALE_NAME} serve status` must list :{SERVE_PORT} with the receiver's socket "
    "(after start) or no longer list it (after stop), and every other entry as before."
)


def served_ports(config: dict) -> set[str]:
    return set((config.get("TCP") or {}).keys())


def our_targets(config: dict) -> list[str]:
    """The backends the :8447 entry proxies to (empty when there is no such entry)."""
    targets = []
    for name, site in (config.get("Web") or {}).items():
        if name.endswith(f":{SERVE_PORT}"):
            for handler in ((site or {}).get("Handlers") or {}).values():
                targets.append((handler or {}).get("Proxy") or (handler or {}).get("Path") or "?")
    return targets


def without_our_entry(config: dict) -> dict:
    """The config with the :8447 entry removed, to compare everything else byte for byte."""
    rest = json.loads(json.dumps(config))
    (rest.get("TCP") or {}).pop(str(SERVE_PORT), None)
    for name in [n for n in (rest.get("Web") or {}) if n.endswith(f":{SERVE_PORT}")]:
        del rest["Web"][name]
    return {k: v for k, v in rest.items() if v}


def published_to(config: dict, socket_path: Path) -> bool:
    return str(SERVE_PORT) in served_ports(config) and our_targets(config) == [f"unix:{socket_path}"]


def unit_active() -> bool:
    return subprocess.run([SYSTEMCTL, "--user", "--quiet", "is-active", f"{UNIT}.service"]).returncode == 0


def socket_answers(path: Path) -> bool:
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(1)
        try:
            s.connect(str(path))
            return True
        except OSError:
            return False


def stop_unit() -> int:
    return run([SYSTEMCTL, "--user", "stop", f"{UNIT}.service"], check=False).returncode


def wait_for(condition, seconds: float) -> dict | None:
    """Reads the serve config every POLL_SECONDS until condition(config) holds; None after `seconds`."""
    deadline = time.monotonic() + seconds
    while True:
        config = serve_config()
        if condition(config):
            return config
        if time.monotonic() >= deadline:
            return None
        time.sleep(min(POLL_SECONDS, max(0.0, deadline - time.monotonic())))


def command_start(kit: Path, login: str, peer: str, socket_path: Path, wait_seconds: float = WAIT_SECONDS,
                  unit_seconds: float = 10) -> int:
    kit = kit.resolve()
    check_login(login)
    load_sentences(kit)  # refuse a broken kit before anything starts
    peer_addresses, own_addresses = resolve_peer(peer)  # here, as the unit has no business calling tailscale
    try:
        before = serve_config()
    except StatusError as e:
        print(f"Cannot read the serve config as this user ({e}); nothing started. {MANUAL_CHECK}", file=sys.stderr)
        return 1
    if str(SERVE_PORT) in served_ports(before):
        print(f":{SERVE_PORT} is already in the serve config; run `stop` first.", file=sys.stderr)
        return 1
    if unit_active():
        print(f"{UNIT}.service is already running; run `stop` first.", file=sys.stderr)
        return 1
    prepare_socket_dir(socket_path.parent)
    start_file = socket_path.parent / START_FILE
    write_start_file(start_file, {"kit": str(kit), "login": login, "peer": sorted(map(str, peer_addresses)),
                                  "own": sorted(map(str, own_addresses))})
    # Only fixed words and the runtime paths go into argv and the description: journald keeps both.
    run(
        [
            SYSTEMD_RUN,
            "--user",
            f"--unit={UNIT}",
            "--collect",
            "--quiet",
            f"--description={DESCRIPTION}",
            "--property=NoNewPrivileges=yes",
            "--property=UMask=0077",
            sys.executable,
            "-I",
            str(Path(__file__).resolve()),
            "serve",
            "--start-file",
            str(start_file),
            "--socket",
            str(socket_path),
        ]
    )
    deadline = time.monotonic() + unit_seconds
    while not (unit_active() and socket_answers(socket_path)):
        if time.monotonic() > deadline or not unit_active():
            print(f"{UNIT}.service did not come up; see `journalctl --user -u {UNIT}`. Stopping it.", file=sys.stderr)
            stop_unit()
            start_file.unlink(missing_ok=True)
            return 1
        time.sleep(0.2)
    print(f"{UNIT}.service is running on {socket_path}.")
    print(f"Publish it on :{SERVE_PORT} (only this entry; the others stay) by running:\n\n    {publish_command(socket_path)}\n",
          flush=True)
    print(f"Waiting up to {int(wait_seconds)} s for the :{SERVE_PORT} entry ...", flush=True)
    try:
        after = wait_for(lambda c: str(SERVE_PORT) in served_ports(c), wait_seconds)
    except StatusError as e:
        print(f"Cannot read the serve config as this user ({e}). {MANUAL_CHECK}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print(f"\nStopped waiting; the receiver keeps running. Check later with `{Path(__file__).name} check`.")
        return 1
    if after is None:
        print(f"No :{SERVE_PORT} entry yet; the receiver keeps running. After publishing run "
              f"`{Path(__file__).name} check`, or `{Path(__file__).name} stop` to give up.", file=sys.stderr)
        return 1
    return report(after, before, socket_path)


def report(after: dict, before: dict | None, socket_path: Path) -> int:
    """Says whether :8447 points to the receiver and whether everything else is unchanged; 0 when both hold."""
    ok = True
    if published_to(after, socket_path):
        print(f"ok: :{SERVE_PORT} proxies to the receiver's socket.")
    else:
        print(f"wrong: :{SERVE_PORT} does not proxy (only) to unix:{socket_path}. Remove it with "
              f"`{unpublish_command()}` and publish again.", file=sys.stderr)
        ok = False
    if before is not None:
        if without_our_entry(after) == without_our_entry(before):
            print("ok: every other serve entry is unchanged.")
        else:
            print(f"warning: the serve config changed beyond :{SERVE_PORT} while waiting; check it by hand.",
                  file=sys.stderr)
            ok = False
    return 0 if ok else 1


def command_check(socket_path: Path) -> int:
    ok = True
    if unit_active() and socket_answers(socket_path):
        print(f"ok: {UNIT}.service is running and its socket answers.")
    else:
        print(f"not running: {UNIT}.service or its socket ({socket_path}).", file=sys.stderr)
        ok = False
    try:
        config = serve_config()
    except StatusError as e:
        print(f"Cannot read the serve config as this user ({e}). {MANUAL_CHECK}", file=sys.stderr)
        return 1
    if str(SERVE_PORT) not in served_ports(config):
        print(f"not published: no :{SERVE_PORT} entry. Run `{publish_command(socket_path)}`.", file=sys.stderr)
        return 1
    return report(config, None, socket_path) if ok else 1


def command_stop(socket_path: Path, wait_seconds: float = WAIT_SECONDS) -> int:
    try:
        before = serve_config()
    except StatusError as e:
        before = None
        print(f"Cannot read the serve config as this user ({e}).", file=sys.stderr)
    status = 0
    if unit_active():
        status |= stop_unit()
        print(f"{UNIT}.service stopped.")
    else:
        print(f"{UNIT}.service is not running.")
    (socket_path.parent / START_FILE).unlink(missing_ok=True)  # left over when the unit never read it
    if before is None:
        print(f"Remove the :{SERVE_PORT} entry by running `{unpublish_command()}`. {MANUAL_CHECK}")
        return 1
    if str(SERVE_PORT) not in served_ports(before):
        print(f"No :{SERVE_PORT} entry in the serve config; nothing to remove.")
        return 1 if status else 0
    if not published_to(before, socket_path):
        print(f"note: :{SERVE_PORT} does not proxy (only) to this receiver's socket; it is still the entry this tool "
              "uses, and only that one is removed.")
    print(f"Remove the :{SERVE_PORT} entry (only this one; the others stay) by running:\n\n    {unpublish_command()}\n",
          flush=True)
    print(f"Waiting up to {int(wait_seconds)} s until it is gone ...", flush=True)
    try:
        after = wait_for(lambda c: str(SERVE_PORT) not in served_ports(c), wait_seconds)
    except StatusError as e:
        print(f"Cannot read the serve config as this user ({e}). {MANUAL_CHECK}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("\nStopped waiting.")
        return 1
    if after is None:
        print(f"The :{SERVE_PORT} entry is still there; run `{unpublish_command()}`.", file=sys.stderr)
        return 1
    print(f"ok: :{SERVE_PORT} is gone.")
    if without_our_entry(after) != without_our_entry(before):
        print(f"warning: the serve config changed beyond :{SERVE_PORT} while waiting; check it by hand.",
              file=sys.stderr)
        return 1
    print("ok: every other serve entry is unchanged.")
    return 1 if status else 0


def command_serve(kit: Path, login: str, peer_addresses, own_addresses, socket_path: Path) -> int:
    server = RecorderServer(socket_path, kit.resolve(), login, peer_addresses, own_addresses)

    def terminate(signum, frame):
        raise SystemExit(0)

    signal.signal(signal.SIGTERM, terminate)
    print("recorder listening on its socket", flush=True)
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
    serve.add_argument("kit", type=Path, nargs="?", help="kit folder with saetze.tsv")
    serve.add_argument("--login", help="Tailscale login of the phone's user")
    serve.add_argument("--peer", help="the phone: its Tailscale IP or device name")
    serve.add_argument("--start-file", type=Path, help=argparse.SUPPRESS)  # written by `start`, removed on reading
    serve.add_argument("--socket", type=Path, help="socket path (default under $XDG_RUNTIME_DIR)")
    start = sub.add_parser("start", help=f"start the user unit {UNIT}, print the command for :{SERVE_PORT}, wait")
    start.add_argument("kit", type=Path, help="kit folder with saetze.tsv")
    start.add_argument("--login", required=True, help="Tailscale login of the phone's user")
    start.add_argument("--peer", required=True, help="the phone: its Tailscale IP or device name")
    start.add_argument("--wait", type=float, default=WAIT_SECONDS, help="seconds to wait for the serve entry")
    stop = sub.add_parser("stop", help=f"stop the unit, print the command that removes :{SERVE_PORT}, wait")
    stop.add_argument("--wait", type=float, default=WAIT_SECONDS, help="seconds to wait until the entry is gone")
    sub.add_parser("check", help=f"is the unit running and :{SERVE_PORT} published to its socket?")
    args = parser.parse_args(argv)
    if args.command == "serve":
        given = [args.kit, args.login, args.peer]
        from_start = args.start_file is not None and given == [None, None, None]
        if not from_start and (args.start_file is not None or None in given):
            parser.error("serve needs KIT, --login and --peer")
    # Errors name only their type (or a text of this script): a traceback would put paths and values into the journal.
    try:
        if args.command == "serve":
            if args.start_file is not None:
                settings = take_start_file(args.start_file)
                return command_serve(Path(settings["kit"]), settings["login"], settings["peer"], settings["own"],
                                     args.socket or default_socket())
            peer_addresses, own_addresses = resolve_peer(args.peer)
            return command_serve(args.kit, args.login, peer_addresses, own_addresses, args.socket or default_socket())
        if args.command == "start":
            return command_start(args.kit, args.login, args.peer, default_socket(), args.wait)
        if args.command == "check":
            return command_check(default_socket())
        return command_stop(default_socket(), args.wait)
    except KitError as e:
        print(f"error: {e}", file=sys.stderr)
        return 2
    except Exception as e:
        print(f"error: {type(e).__name__}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
