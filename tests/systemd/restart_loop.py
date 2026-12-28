#!/usr/bin/env python3
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""What the units next to dictate.service do while it crashes in a loop, stops or restarts, and that it waits for none of
them (block 11c).

    tests/systemd/restart_loop.py [--without-direct]

Starts a user manager of its own (`systemd --user` in a delegated transient unit of the session's manager, with its own
runtime directory, bus address and unit path) and puts the unit files of the repository into it. Only `ExecStart` and the
directory directives are replaced: placeholder programs, nothing of dictate runs and no unit of the session is touched.
Expected: the diagnosis keeps its process through the crash loop, and ends when dictate.service is stopped or restarted.
The model download is a placeholder that never ends, one that fails and a missing unit: dictation is active each time.
`--without-direct` leaves out `RestartMode=direct`: then the first check has to fail (it proves that the test sees it).
"""

import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import unit  # noqa: E402

NAME = f"dictate-restart-loop-{os.getpid()}"


HANGS, FAILS = "/usr/bin/sleep 600", "/usr/bin/false"


def write_units(folder, crash, direct, download=HANGS):
    programs = {
        "dictate": f"/bin/sh -c 'test ! -e {crash} || {{ sleep 0.2; exit 1; }}; exec sleep 600'",
        "dictate-diagnose": "/usr/bin/sleep 600",
        "dictate-model-download": download,
    }
    for name, argv in programs.items():
        (folder / f"{name}.service").unlink(missing_ok=True)
        if argv is None:
            continue
        lines = []
        for line in (unit.ROOT / "systemd" / f"{name}.service").read_text().splitlines():
            if line.startswith("ExecStart="):
                line = f"ExecStart={argv}"
            if line.startswith(("BindPaths=", "ReadWritePaths=")):
                continue  # the real models take no part
            if re.match(r"(State|Runtime|Cache|Configuration)Directory", line) or (line.startswith("RestartMode=") and not direct):
                continue
            lines.append(line)
        (folder / f"{name}.service").write_text("\n".join(lines) + "\n")
    shutil.copy(unit.ROOT / "systemd" / "dictate-diagnose.socket", folder)


def main():
    direct = sys.argv[1:] != ["--without-direct"]
    if sys.argv[1:] and direct:
        sys.exit(__doc__)
    failed = 0
    # not in /tmp: dictate.service has one of its own (PrivateTmp) and would not see the file that makes the placeholder crash
    with tempfile.TemporaryDirectory(prefix="dictate-restart-", dir=pathlib.Path.home() / ".cache") as tmp:
        root = pathlib.Path(tmp)
        runtime, units, home, crash = root / "run", root / "units", root / "home", root / "crash"
        for d in (runtime, units, home):
            d.mkdir(mode=0o700)
        write_units(units, crash, direct)
        (units / "default.target").write_text("[Unit]\nDescription=empty\n")
        env = {
            "PATH": "/usr/bin",
            "HOME": str(home),
            "XDG_RUNTIME_DIR": str(runtime),
            "XDG_CONFIG_HOME": str(home / "config"),
            "SYSTEMD_UNIT_PATH": f"{units}:/usr/lib/systemd/user",
        }
        manager = unit.transient(NAME, ["Delegate=yes", "KillMode=control-group"], ["/usr/lib/systemd/systemd", "--user", "--unit=default.target"], env,
                                 stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

        def ctl(*args):
            return subprocess.run(["/usr/bin/systemctl", "--user", *args], env=env, capture_output=True, text=True)

        def show(name, key):
            return ctl("show", "-P", key, name).stdout.strip()

        def check(what, good, detail):
            nonlocal failed
            print(f"{'ok  ' if good else 'FAIL'} {what} ({detail})")
            failed += not good

        try:
            until = time.monotonic() + 15
            while ctl("show", "-P", "Version").returncode != 0:
                if time.monotonic() > until or manager.poll() is not None:
                    sys.exit("FAILED: the private user manager did not start")
                time.sleep(0.1)
            crash.touch()
            ctl("start", "dictate.service")
            started = ctl("start", "dictate-diagnose.service")
            if started.returncode != 0:
                sys.exit(f"FAILED: placeholder of the diagnosis: {started.stderr.strip()}")
            pids, downloads = set(), set()
            for _ in range(20):
                pids.add(show("dictate-diagnose.service", "MainPID"))
                downloads.add(show("dictate-model-download.service", "MainPID"))
                time.sleep(0.5)
            restarts = int(show("dictate.service", "NRestarts") or 0)
            check("dictate.service restarts in a loop", restarts >= 3, f"{restarts} restarts in 10 s")
            check("the diagnosis keeps its process", len(pids) == 1 and pids != {"0"}, f"{len(pids)} process ids")
            check("a running download keeps its process", len(downloads) == 1 and downloads != {"0"}, f"{len(downloads)} process ids")
            crash.unlink()
            until = time.monotonic() + 10
            while (show("dictate.service", "ActiveState"), show("dictate.service", "SubState")) != ("active", "running") or show("dictate.service", "NRestarts") == "0":
                if time.monotonic() > until:
                    break
                time.sleep(0.2)
            time.sleep(1)
            for verb in ("restart", "stop"):
                ctl("start", "dictate.service", "dictate-diagnose.service")
                before = show("dictate-diagnose.service", "MainPID")
                ctl(verb, "dictate.service")
                after = show("dictate-diagnose.service", "MainPID")
                check(f"{verb} of dictate.service ends the diagnosis", before not in ("", "0") and after != before, "process replaced or gone" if after != before else "same process")
            for what, download, state in (("never ends", HANGS, "activating"), ("fails", FAILS, "failed"), ("is not installed", None, "inactive")):
                ctl("stop", "dictate.service")
                write_units(units, crash, direct, download)
                ctl("daemon-reload")
                ctl("reset-failed")
                begin = time.monotonic()
                ctl("start", "dictate.service")
                took = time.monotonic() - begin
                time.sleep(0.5)
                got = show("dictate.service", "ActiveState"), show("dictate-model-download.service", "ActiveState")
                check(f"dictation starts at once while the download {what}", got == ("active", state) and took < 2, f"{took:.1f} s, dictation {got[0]}, download {got[1]}")
                if download == HANGS:
                    ctl("stop", "dictate.service")
                    left = show("dictate-model-download.service", "ActiveState")
                    check("stopping dictation ends the download", left in ("inactive", "failed"), left)
            check("its socket stays", show("dictate-diagnose.socket", "ActiveState") == "active", show("dictate-diagnose.socket", "ActiveState"))
        finally:
            unit.systemctl("stop", NAME, capture_output=True)
            manager.wait(timeout=30)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
