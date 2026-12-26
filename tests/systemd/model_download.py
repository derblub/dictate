#!/usr/bin/env python3
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""dictate-model-download.service exactly as it is in the repository, with the real program, without a network (block 11c).

    cargo build -p dictate-model-download --no-default-features --features onnx
    tests/systemd/model_download.py [PROGRAM]        (default: target/debug/dictate-model-download)

Starts a user manager of its own like `restart_loop.py`, with a home directory of its own: no unit of the session, no real model
and no real folder takes part. The unit file is copied unchanged, so `%D`, `%h` and the options are the ones users get; a
drop-in takes the network away, and nothing is downloaded. The int8 model is a set of empty files of the right sizes.
Expected: the unit sees the folder of the models, waits 16 minutes after a try that transferred nothing, keeps to the 15 minutes
of the program's own rule, and never holds dictation up, neither its start nor its stop. About 25 seconds; the system needs
the memory for fp32 (16 GiB).
"""

import json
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

NAME = f"dictate-model-download-test-{os.getpid()}"
UNIT = "dictate-model-download.service"
MODEL = "parakeet-tdt-0.6b-v3-int8"


def int8_files():
    """Names and sizes of the int8 model from the catalogue."""
    text = (unit.ROOT / "crates/dictate-models/src/lib.rs").read_text()
    text = text[text.index("const PARAKEET_FILES"):]
    found = re.findall(r'name: "([^"]+)".*?size: ([\d_]+)', text[: text.index("];")], re.S)
    assert found, "catalogue not understood"
    return [(name, int(size.replace("_", ""))) for name, size in found]


def main():
    if len(sys.argv) > 2 or sys.argv[1:2] in (["-h"], ["--help"]):
        sys.exit(__doc__)
    program = pathlib.Path(sys.argv[1] if sys.argv[1:] else unit.ROOT / "target/debug/dictate-model-download")
    if not program.exists():
        sys.exit(f"FAILED: {program} is not built (see the head of this file)")
    failed = 0
    with tempfile.TemporaryDirectory(prefix="dictate-model-download-") as tmp:
        root = pathlib.Path(tmp)
        runtime, units, home = root / "run", root / "units", root / "home"
        for d in (runtime, units, home):
            d.mkdir(mode=0o700)
        (home / ".cargo/bin").mkdir(parents=True)
        shutil.copy(program, home / ".cargo/bin/dictate-model-download")
        model = home / ".local/share/dictate/models" / MODEL
        model.mkdir(parents=True)
        for name, size in int8_files():
            with open(model / name, "wb") as f:
                f.truncate(size)
        original = (unit.ROOT / "systemd" / UNIT).read_text()
        (units / UNIT).write_text(original)
        dictation = (unit.ROOT / "systemd/dictate.service").read_text()
        dictation = re.sub(r"(?m)^(Runtime|State|Cache)Directory.*\n", "", dictation)
        (units / "dictate.service").write_text(re.sub(r"(?m)^ExecStart=.*", "ExecStart=/usr/bin/sleep 600", dictation))
        (units / "default.target").write_text("[Unit]\nDescription=empty\n")
        drop_in = units / f"{UNIT}.d"
        drop_in.mkdir()
        (drop_in / "offline.conf").write_text("[Service]\nPrivateNetwork=yes\n")
        env = {
            "PATH": "/usr/bin",
            "HOME": str(home),
            "XDG_RUNTIME_DIR": str(runtime),
            "XDG_CONFIG_HOME": str(home / "config"),
            "SYSTEMD_UNIT_PATH": f"{units}:/usr/lib/systemd/user",
        }
        manager = unit.transient(NAME, ["Delegate=yes", "KillMode=control-group"], ["/usr/lib/systemd/systemd", "--user", "--unit=default.target"], env,
                                 workdir="/", stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

        def ctl(*args):
            return subprocess.run(["/usr/bin/systemctl", "--user", *args], env=env, capture_output=True, text=True)

        def show(name, key):
            return ctl("show", "-P", key, name).stdout.strip()

        def wait(what, seconds=10):
            until = time.monotonic() + seconds
            while not what():
                if time.monotonic() > until:
                    return False
                time.sleep(0.1)
            return True

        def check(what, good, detail):
            nonlocal failed
            print(f"{'ok  ' if good else 'FAIL'} {what} ({detail})")
            failed += not good

        def state():
            try:
                return json.loads((model / ".dictate-fp32-status.json").read_text())["state"]
            except (OSError, ValueError, KeyError):
                return None

        def waits():
            return show(UNIT, "SubState") == "auto-restart"

        def seen():
            return f"{show(UNIT, 'ActiveState')}/{show(UNIT, 'SubState')}, exit {show(UNIT, 'ExecMainStatus')}, {state()}"

        def active():
            return show("dictate.service", "ActiveState") == "active"

        def timed(*args):
            begin = time.monotonic()
            ctl(*args)
            return time.monotonic() - begin

        marker = model / ".dictate-fp32-retry"
        try:
            if not wait(lambda: ctl("show", "-P", "Version").returncode == 0 or manager.poll() is not None, 15) or manager.poll() is not None:
                sys.exit("FAILED: the private user manager did not start")
            off = ctl("start", UNIT)
            check("without opt-in the helper exits before checking or downloading", off.returncode == 0 and state() is None, seen())
            (model.parent / ".allow-automatic-parakeet-fp32-download").write_bytes(b"yes\n")
            took = timed("start", "dictate.service")
            wait(waits)
            if state() is None and show(UNIT, "ExecMainStatus") == "0":
                sys.exit("FAILED: the program found nothing to do: built without onnx, or less than 16 GiB of memory")
            check("the unchanged unit finds the model and waits after a try without a network", waits() and state() == "retrying", seen())
            check("the wait is longer than the 15 minutes of the program", show(UNIT, "RestartUSec") == "16min", show(UNIT, "RestartUSec"))
            check("dictation is active meanwhile", active() and took < 2, f"started in {took:.1f} s")
            took = timed("restart", "dictate.service")
            wait(lambda: state() == "deferred" and waits())
            check("a restart of dictation within the 15 minutes keeps to them and waits again", waits() and state() == "deferred", seen())
            check("dictation restarted at once", active() and took < 2, f"{took:.1f} s")
            took = timed("stop", "dictate.service")
            check("a stop of dictation ends the wait", took < 2 and show(UNIT, "ActiveState") in ("inactive", "failed"), f"{took:.1f} s, {seen()}")
            check("dictation stays stopped", not active(), show("dictate.service", "ActiveState"))

            (drop_in / "soon.conf").write_text("[Service]\nRestartSec=1\n")
            ctl("daemon-reload")
            ctl("start", "dictate.service")
            pid = show("dictate.service", "MainPID")
            wait(lambda: int(show(UNIT, "NRestarts") or 0) >= 2)
            check("the unit tries again by itself", int(show(UNIT, "NRestarts") or 0) >= 2 and state() == "deferred", f"{show(UNIT, 'NRestarts')} restarts, {state()}")
            old = time.time() - 20 * 60
            os.utime(marker, (old, old))
            again = wait(lambda: marker.exists() and marker.stat().st_mtime > old + 60)
            check("once the 15 minutes are over, such a try goes to the network", again, "new failure noted" if again else "no new try")
            check("dictation kept its process", pid == show("dictate.service", "MainPID") != "0", f"pid unchanged: {pid == show('dictate.service', 'MainPID')}")
            ctl("stop", "dictate.service")

            # systemd before 256 ignores a line with a specifier it does not know: %x stands for %D here
            (units / UNIT).write_text(original.replace("BindPaths=-%D/", "BindPaths=-%x/"))
            (model / ".dictate-fp32-status.json").unlink()
            ctl("daemon-reload")
            ctl("start", "dictate.service")
            wait(lambda: state() is not None)
            check("without %D (systemd before 256) the unit finds the model as well", state() in ("deferred", "retrying"), seen())
            ctl("stop", "dictate.service")
            left = sorted(p.name for p in model.iterdir() if ".part" in p.name)
            check("nothing unfinished is left", not left, f"{len(left)} files")
        finally:
            unit.systemctl("stop", NAME, capture_output=True)
            manager.wait(timeout=30)
    print("---")
    print(f"model_download: {'all as expected' if not failed else f'{failed} failed'}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
