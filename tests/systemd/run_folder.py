#!/usr/bin/env python3
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""What the units reach in /run while other programs come and go there.

    tests/systemd/run_folder.py [--drop KEY]

Starts a user manager of its own like `restart_loop.py`, but with a /run of its own (`unshare`, a new tmpfs), so that the test can
make and replace sockets there. The [Service] lines are those of the repository; a placeholder that sleeps is the program, and the
directory directives and the folders of the models are left out. For each unit: a socket that is there before the start, the same one made
anew, and one that comes later stay out of reach, while what the unit names stays in reach, also when its owner makes it anew. `--drop
TemporaryFileSystem` has to fail. No unit and no socket of the session takes part. About 2 seconds.
"""

import os
import pathlib
import re
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import unit  # noqa: E402

NAME = f"dictate-run-folder-{os.getpid()}"
UID = os.getuid()
RUNTIME = f"/run/user/{UID}"
# makes each socket named on the command line anew and listens until it is killed
LISTEN = """
import os, socket, sys, time
socks = []
for path in sys.argv[1:]:
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if os.path.lexists(path):
        os.unlink(path)
    s = socket.socket(socket.AF_UNIX); s.bind(path); s.listen(64); socks.append(s)
print("ready", flush=True)
time.sleep(600)
"""
CONNECT = """
import socket, sys
for path in sys.argv[1:]:
    s = socket.socket(socket.AF_UNIX)
    try:
        s.connect(path); print("reached")
    except OSError as e:
        print("denied")
    s.close()
"""
OTHER, LATER = "/run/docker.sock", "/run/later/service.sock"
RESOLVER = "/run/systemd/resolve/io.systemd.Resolve"
REACHED = {
    "dictate": [f"{RUNTIME}/pulse/native", f"{RUNTIME}/dictate-text.sock"],
    "dictate-ui": [f"{RUNTIME}/pulse/native", f"{RUNTIME}/wayland-9", f"{RUNTIME}/bus", "/run/dbus/system_bus_socket"],
    "dictate-text": [RESOLVER],
    "dictate-actions": [RESOLVER],
    "dictate-palette": [RESOLVER],
    "dictate-model-download": [RESOLVER],
}
ALL = sorted({path for paths in REACHED.values() for path in paths})


def unit_text(name, drop):
    lines = ["[Service]", "ExecStart=/usr/bin/sleep 600"]
    for key, value in unit.service_lines(name):
        if key in unit.NOT_HARDENING or key in drop or re.match(r"(State|Runtime|Cache|Configuration)Directory", key):
            continue
        if key == "ReadWritePaths" or "/dictate/models" in value or ".cargo/bin" in value:
            continue
        lines.append(f"{key}={value}")
    return "\n".join(lines) + "\n"


def main():
    if sys.argv[1:] and (len(sys.argv) != 3 or sys.argv[1] != "--drop"):
        sys.exit(__doc__)
    drop = sys.argv[2:]
    failed = 0
    with tempfile.TemporaryDirectory(prefix="dictate-run-folder-", dir=pathlib.Path.home() / ".cache") as tmp:
        root = pathlib.Path(tmp)
        units, home = root / "units", root / "home"
        for d in (units, home):
            d.mkdir(mode=0o700)
        (units / "default.target").write_text("[Unit]\nDescription=empty\n")
        for name in REACHED:
            (units / f"{name}.service").write_text(unit_text(name, drop))
        env = {
            "PATH": "/usr/bin",
            "HOME": str(home),
            "XDG_RUNTIME_DIR": RUNTIME,
            "XDG_CONFIG_HOME": str(home / "config"),
            "SYSTEMD_UNIT_PATH": f"{units}:/usr/lib/systemd/user",
        }
        folders = f"{RUNTIME}/pulse /run/dbus /run/systemd/system /run/systemd/resolve"
        start = f"mount -t tmpfs -o mode=755 tmpfs /run && mkdir -p {folders} && chmod 700 {RUNTIME} && exec /usr/lib/systemd/systemd --user --unit=default.target"
        manager = unit.transient(NAME, ["Delegate=yes", "KillMode=control-group"],
                                 ["/usr/bin/unshare", "--user", "--mount", "--map-current-user", "--keep-caps", "/usr/bin/sh", "-c", start], env,
                                 stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        listeners = []

        def inside(pid, argv, **kw):
            """Runs `argv` in the namespaces of the process `pid`."""
            return ["/usr/bin/nsenter", f"--target={pid}", "--user", "--mount", "--preserve-credentials", *argv], {"env": env, "text": True, **kw}

        def run(pid, *argv):
            cmd, kw = inside(pid, argv, capture_output=True)
            return subprocess.run(cmd, **kw)

        def listen(*paths):
            cmd, kw = inside(host, ["/usr/bin/python3", "-I", "-c", LISTEN, *paths], stdout=subprocess.PIPE)
            child = subprocess.Popen(cmd, **kw)
            listeners.append(child)
            if child.stdout.readline().strip() != "ready":
                sys.exit(f"FAILED: no listener on {paths}")

        def check(what, pid, paths, want):
            nonlocal failed
            r = run(pid, "/usr/bin/python3", "-I", "-c", CONNECT, *paths)
            good = r.stdout.split() == [want] * len(paths)
            failed += not good
            print(f"{'ok  ' if good else 'FAIL'} {what}: {' '.join(r.stdout.split()) or r.stderr.strip()[:200]}")

        try:
            host = 0
            until = time.monotonic() + 15
            while True:
                pid = unit.systemctl("show", "-P", "MainPID", NAME, capture_output=True, text=True).stdout.strip()
                if pid not in ("", "0") and run(pid, "/usr/bin/systemctl", "--user", "show", "-P", "Version").returncode == 0:
                    host = pid
                    break
                if time.monotonic() > until or manager.poll() is not None:
                    sys.exit("FAILED: the private user manager did not start")
                time.sleep(0.1)
            if os.path.exists(f"/proc/{host}/root/run/utmp"):
                sys.exit("FAILED: this is the /run of the system")
            listen(OTHER, *ALL)
            check("the test reaches every socket itself", host, [OTHER, *ALL], "reached")
            pids = {}
            for name in REACHED:
                r = run(host, "/usr/bin/systemctl", "--user", "start", f"{name}.service")
                pids[name] = run(host, "/usr/bin/systemctl", "--user", "show", "-P", "MainPID", f"{name}.service").stdout.strip()
                if r.returncode or pids[name] in ("", "0"):
                    sys.exit(f"FAILED: {name}.service did not start: {r.stderr.strip()}")
            time.sleep(0.5)
            for name in REACHED:
                if name != "dictate-ui":
                    check(f"{name}: the buses", pids[name], [f"{RUNTIME}/bus", "/run/dbus/system_bus_socket"], "denied")
            for step in ("at the start", "after both were made anew"):
                if step != "at the start":
                    listen(OTHER, LATER, *ALL)
                    check("the test reaches the new ones too", host, [OTHER, LATER, *ALL], "reached")
                for name, reached in REACHED.items():
                    check(f"{name}: a service that it does not name, {step}", pids[name], [OTHER] if step == "at the start" else [OTHER, LATER], "denied")
                    check(f"{name}: what it needs, {step}", pids[name], reached, "reached")
        finally:
            for child in listeners:
                child.kill()
                child.wait()
            unit.systemctl("stop", NAME, capture_output=True)
            manager.wait(timeout=30)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
