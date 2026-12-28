#!/usr/bin/env python3
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""A slow niri for tests/wayland/order.sh: passes one request per connection to the nested niri and returns its answer.

    niri_proxy.py LISTEN_SOCKET NIRI_SOCKET DELAY_FILE

While DELAY_FILE exists, the answer to `FocusedWindow` is held back for the milliseconds it contains; `never` keeps the
connection open without an answer. Only sockets of the nested session, never the real niri.
"""

import os
import socket
import sys
import threading
import time


def delay(path):
    try:
        with open(path, encoding="ascii") as f:
            return f.read().strip()
    except OSError:
        return ""


def serve(client, niri, delay_file):
    with client:
        try:
            line = client.makefile("rb").readline()
            if not line:
                return
            with socket.socket(socket.AF_UNIX) as upstream:
                upstream.connect(niri)
                upstream.sendall(line)
                answer = upstream.makefile("rb").readline()
            wait = delay(delay_file) if b"FocusedWindow" in line else ""
            if wait == "never":
                client.recv(1)
                return
            if wait:
                time.sleep(int(wait) / 1000)
            client.sendall(answer)
        except OSError:
            pass  # the client gave up waiting


def main():
    listen, niri, delay_file = sys.argv[1:]
    runtime = os.environ["XDG_RUNTIME_DIR"] + "/"
    if not (listen.startswith(runtime) and niri.startswith(runtime)):
        sys.exit("niri_proxy.py: only sockets of the nested session")
    server = socket.socket(socket.AF_UNIX)
    server.bind(listen)
    server.listen(16)
    while True:
        client, _ = server.accept()
        threading.Thread(target=serve, args=(client, niri, delay_file), daemon=True).start()


if __name__ == "__main__":
    main()
