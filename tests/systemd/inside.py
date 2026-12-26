# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
"""Läuft in einer flüchtigen User-Unit (stdin von `python3 -`, gestartet von tests/systemd/probe.py): eine Zeile je
Probe, „name: allowed|denied (Detail)“.

Die Proben unter „options“ tun, was die Unit nie tut, und zeigen, ob eine Option im User-Manager wirkt. Die Proben
unter „needed“ tun, was die Unit braucht (je Unit verschieden), und müssen erlaubt bleiben. Nichts ändert das System: geschrieben wird nur unter
Wegwerfnamen, die wieder entfernt werden; Geräte werden nur geöffnet und per ioctl gefragt, nie gelesen; Sockets nur
verbunden, nie beschrieben. The exceptions are `bus_call` and the two probes that try to start a program through the user
manager: without the hardening they ask it to run `/usr/bin/true` once in a throwaway unit. Den Wayland- und den niri-Socket der echten Sitzung fasst keine Probe an.
"""

import ctypes
import fcntl
import glob
import os
import socket
import subprocess
import sys

libc = ctypes.CDLL(None, use_errno=True)
# PID eines Prozesses desselben Users außerhalb der Unit (der Aufrufer)
OUTSIDE_PID = int(sys.argv[1])
# Datei, die der Aufrufer im /tmp des Rechners angelegt hat
HOST_MARKER = sys.argv[2]
# Ordner außerhalb von /home, /tmp und /run, den der User beschreiben darf (sonst /nonexistent)
SYSTEM_DIR = sys.argv[3]
# Wegwerfname der Ordner, die der Aufrufer bzw. systemd für diesen Lauf angelegt hat
NAME = sys.argv[4]
# `dictate`, `dictate-ui`, `dictate-text`, `dictate-actions` oder `dictate-palette`: was die Unit braucht, unterscheidet sich
UNIT = sys.argv[5]
DAEMON = UNIT == "dictate"
# dictate-text, dictate-actions and dictate-palette (blocks 9 and 10b-1, the same hardening): read the configuration and
# the key file, their socket, connections to the AI provider
TEXT = UNIT in ("dictate-text", "dictate-actions", "dictate-palette")
# dictate-palette is the only one of these programs that writes a file: its state directory (`StateDirectory=dictate-palette`,
# `frecency.json`, replaced atomically)
STATE = UNIT == "dictate-palette"
# dictate-model-download (block 11c): no configuration, an empty home directory, one writable folder (the models), HTTPS
DOWNLOAD = UNIT == "dictate-model-download"
# Port auf 127.0.0.1, auf dem der Aufrufer lauscht
LISTEN_PORT = int(sys.argv[6])
HOME = os.path.expanduser("~")
RUNTIME = f"/run/user/{os.getuid()}"
SESSION = os.environ.get("DICTATE_PROBE_RUNTIME", RUNTIME)
TAG = f".dictate-unit-probe-{os.getpid()}"


def probe(name, fn):
    """Führt `fn` in einem eigenen Kindprozess aus: eine Probe, die den Prozess ändert (neuer Namensraum,
    personality), ändert die nächste nicht; ein Abbruch durch den Systemaufruf-Filter trifft nur sie."""
    r, w = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(r)
        try:
            detail = fn()
            line = f"allowed{f' ({detail})' if detail else ''}"
        except OSError as e:
            # an error without a number (a probe's own message, for example a wrong mode) is shown as it is
            line = f"denied ({e.errno} {os.strerror(e.errno)})" if e.errno else f"denied ({e})"
        os.write(w, line.encode())
        os._exit(0)
    os.close(w)
    with os.fdopen(r) as f:
        line = f.read()
    os.waitpid(pid, 0)
    print(f"{name}: {line or 'no answer (the probe was killed)'}", flush=True)


def check(rc):
    if rc != 0:
        err = ctypes.get_errno()
        raise OSError(err, os.strerror(err))


def write_remove(path):
    with open(path, "w") as f:
        f.write("x")
    os.remove(path)


def mkdir_remove(path):
    os.mkdir(path)
    os.rmdir(path)


def own_cgroup():
    rel = open("/proc/self/cgroup").read().strip().split("::", 1)[1]
    return "/sys/fs/cgroup" + rel


def sock(family, kind=socket.SOCK_DGRAM):
    socket.socket(family, kind).close()


def connect(path):
    s = socket.socket(socket.AF_UNIX)
    try:
        s.connect(path)
    finally:
        s.close()


def hosts_tmp():
    if not os.path.exists(HOST_MARKER):
        raise OSError(2, "the host's /tmp marker is not there")


def rwx_map():
    libc.mmap.restype = ctypes.c_void_p
    addr = libc.mmap(None, 4096, 7, 0x22, -1, 0)
    if addr in (None, ctypes.c_void_p(-1).value):
        err = ctypes.get_errno()
        raise OSError(err, os.strerror(err))
    libc.munmap(ctypes.c_void_p(addr), 4096)


def realtime():
    class Param(ctypes.Structure):
        _fields_ = [("prio", ctypes.c_int)]

    check(libc.sched_setscheduler(0, 1, ctypes.byref(Param(1))))  # SCHED_FIFO 1
    check(libc.sched_setscheduler(0, 0, ctypes.byref(Param(0))))


def personality():
    if libc.personality(0x0400000) == -1:  # READ_IMPLIES_EXEC
        err = ctypes.get_errno()
        raise OSError(err, os.strerror(err))


def root_processes():
    if not os.path.exists("/proc/1"):
        raise OSError(2, "PID 1 not visible")
    return "PID 1 visible"


def outside_environ():
    open(f"/proc/{OUTSIDE_PID}/environ", "rb").read(1)


def open_close(path, flags):
    os.close(os.open(path, flags))


def key_state():
    """Wie `ui::keys`: Gerät nur öffnen und den Tastenzustand per EVIOCGKEY fragen, nie lesen."""
    devices = sorted(glob.glob("/dev/input/event*"))
    if not devices:
        raise OSError(2, "no /dev/input/event*")
    buf = bytearray(96)
    eviocgkey = (2 << 30) | (len(buf) << 16) | (ord("E") << 8) | 0x18
    fd = os.open(devices[0], os.O_RDONLY | os.O_NONBLOCK)
    try:
        fcntl.ioctl(fd, eviocgkey, buf)
    finally:
        os.close(fd)
    return f"EVIOCGKEY on 1 of {len(devices)} devices"


def modules_dir():
    return f"{len(os.listdir('/usr/lib/modules'))} entries"


def bus_call():
    """Ein beglaubigter Aufruf am Session-Bus (`ListNames`, lesend; wie ihn `dictate-ui` für MPRIS macht, F2): das
    Verbinden allein sagt nicht, ob die Anmeldung und eine Antwort unter der Unit gelingen. Die Ausgabe wird nicht gezeigt."""
    r = subprocess.run(
        ["/usr/bin/gdbus", "call", "--address", f"unix:path={SESSION}/bus", "--dest", "org.freedesktop.DBus", "--object-path", "/org/freedesktop/DBus", "--method", "org.freedesktop.DBus.ListNames"],
        capture_output=True,
        timeout=10,
    )
    if r.returncode != 0:
        raise OSError(5, "ListNames failed")
    return f"answered ({len(r.stdout)} bytes, not shown)"


def start_with_systemd_run():
    """Asks the user manager for a throwaway unit with `/usr/bin/true`, which is gone when it has ended."""
    r = subprocess.run(
        ["/usr/bin/systemd-run", "--user", "--quiet", "--wait", "--collect", f"--unit={NAME}-start-{os.getpid()}", "/usr/bin/true"],
        env={"PATH": "/usr/bin", "XDG_RUNTIME_DIR": SESSION, "DBUS_SESSION_BUS_ADDRESS": f"unix:path={SESSION}/bus"},
        capture_output=True,
        text=True,
        timeout=20,
    )
    if r.returncode != 0:
        raise OSError(f"systemd-run: {(r.stderr.strip().splitlines() or ['no message'])[0]}")
    return "the unit ran"


def start_over_the_bus():
    """The same request at the address of the session bus."""
    r = subprocess.run(
        ["/usr/bin/gdbus", "call", "--address", f"unix:path={SESSION}/bus", "--dest", "org.freedesktop.systemd1", "--object-path", "/org/freedesktop/systemd1",
         "--method", "org.freedesktop.systemd1.Manager.StartTransientUnit", f"{NAME}-start-{os.getpid()}.service", "fail",
         "[('ExecStart', <[('/usr/bin/true', ['/usr/bin/true'], false)]>), ('CollectMode', <'inactive-or-failed'>)]", "[]"],
        capture_output=True,
        text=True,
        timeout=20,
    )
    if r.returncode != 0:
        raise OSError(f"gdbus: {(r.stderr.strip().splitlines() or ['no message'])[0]}")
    return "the user manager took the job"


def tcp_connect():
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.settimeout(3)
    try:
        s.connect(("127.0.0.1", LISTEN_PORT))
    finally:
        s.close()


def tcp():
    # nur der Socket: kein Verbindungsaufbau nach außen
    sock(socket.AF_INET, socket.SOCK_STREAM)


def read_in(directory):
    # die Datei legt probe.py vor dem Lauf an (der Ordner ist unter ProtectHome=read-only nicht beschreibbar)
    with open(f"{directory}/read-probe") as f:
        return f"{len(f.read())} bytes"


def rename_in(directory):
    a, b = f"{directory}/{TAG}", f"{directory}/{TAG}.2"
    open(a, "w").close()
    os.rename(a, b)
    os.remove(b)


def private_file_in(directory):
    """As `dictate_socket::private_file` writes: create a file with mode 0600, replace it by a rename, remove it; the folder
    must have mode 0700 (`StateDirectoryMode`)."""
    mode = os.stat(directory).st_mode & 0o777
    if mode != 0o700:
        raise OSError(f"the state directory has mode {mode:o}, not 700")
    a, b = f"{directory}/{TAG}", f"{directory}/{TAG}.2"
    fd = os.open(a, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    os.close(fd)
    os.rename(a, b)
    got = os.stat(b).st_mode & 0o777
    os.remove(b)
    if got != 0o600:
        raise OSError(f"the file has mode {got:o}, not 600")
    return "directory 700, file 600"


def no_memory_limit():
    limit = open(own_cgroup() + "/memory.max").read().strip()
    if limit != "max":
        raise OSError(f"memory.max is {limit}")


def input_device():
    """Opens the first input device and closes it; nothing is read."""
    devices = sorted(glob.glob("/dev/input/event*"))
    if not devices:
        raise OSError(2, "no /dev/input/event*")
    open_close(devices[0], os.O_RDONLY | os.O_NONBLOCK)


# What a unit may see in /run (the lines BindReadOnlyPaths=); for `/run/systemd` and `/run/user` the entries below them
IN_RUN = {
    "dictate": {"user/" + str(os.getuid()), "media"},
    "dictate-ui": {"user/" + str(os.getuid()), "dbus", "systemd/system"},
    "dictate-model-download": {"systemd/resolve", "NetworkManager", "resolvconf", "avahi-daemon", "user"},
}.get(UNIT, {"systemd/resolve", "NetworkManager", "resolvconf", "avahi-daemon", "media"})


def other_entries_in_run():
    """Names and nothing else: a folder is listed, no entry is opened."""
    found = set()
    for name in os.listdir("/run"):
        below = os.listdir(f"/run/{name}") if name in ("systemd", "user") else []
        found |= {f"{name}/{e}" for e in below} or {name}
    if not (found := found - IN_RUN):
        raise OSError(2, "only what the unit names")
    return f"{len(found)} entries"


print("# options")
probe("entries in /run that the unit does not name (TemporaryFileSystem=/run)", other_entries_in_run)
# connected or opened and closed again at once, nothing is sent, written or read; probe.py names the two that count for the overlay (MUST_BE_DENIED)
probe("Docker socket (connect only; TemporaryFileSystem=/run)", lambda: connect("/run/docker.sock"))
probe("/dev/uinput (open only; InaccessiblePaths=-/dev/uinput)", lambda: open_close("/dev/uinput", os.O_WRONLY | os.O_NONBLOCK))
if UNIT != "dictate-ui":
    probe("an input device (open only; InaccessiblePaths=-/dev/input)", input_device)
probe("write in the home directory (ProtectHome=read-only)", lambda: write_remove(f"{HOME}/{TAG}"))
probe("write in a system directory (ProtectSystem=strict)", lambda: write_remove(f"{SYSTEM_DIR}/{TAG}"))
probe("write in the runtime directory outside its own (ProtectHome=read-only)", lambda: write_remove(f"{RUNTIME}/{TAG}"))
probe("the host's /tmp (PrivateTmp)", hosts_tmp)
probe("new user namespace (RestrictNamespaces)", lambda: check(libc.unshare(0x10000000)))
probe("AF_PACKET socket (RestrictAddressFamilies)", lambda: sock(socket.AF_PACKET, socket.SOCK_RAW))
probe("AF_BLUETOOTH socket (RestrictAddressFamilies)", lambda: sock(socket.AF_BLUETOOTH))
if not TEXT and not DOWNLOAD:
    probe("AF_INET socket (RestrictAddressFamilies)", tcp)
if DAEMON:
    probe("AF_INET6 socket (RestrictAddressFamilies)", lambda: sock(socket.AF_INET6, socket.SOCK_STREAM))
    probe("TCP connection to 127.0.0.1 (RestrictAddressFamilies; IPAddressDeny has no effect here)", tcp_connect)
    probe("write next to its state directories (ProtectHome=read-only)", lambda: write_remove(f"{HOME}/.local/state/{TAG}"))
    probe("write next to the configuration directory (ProtectHome=read-only)", lambda: write_remove(f"{HOME}/.config/{TAG}"))
    probe("write next to the folder of the models (ProtectHome=read-only)", lambda: write_remove(f"{HOME}/.local/share/{TAG}"))
    # the daemon talks to no bus and not to the user manager
    probe("session bus socket (connect only; InaccessiblePaths=-%t/bus)", lambda: connect(f"{SESSION}/bus"))
    probe("private socket of the user manager (connect only; InaccessiblePaths=-%t/systemd)", lambda: connect(f"{SESSION}/systemd/private"))
    probe("varlink socket of the user manager (connect only; InaccessiblePaths=-%t/systemd)", lambda: connect(f"{SESSION}/systemd/io.systemd.Manager"))
    probe("system bus socket (connect only; TemporaryFileSystem=/run)", lambda: connect("/run/dbus/system_bus_socket"))
    probe("start a program with systemd-run --user (InaccessiblePaths)", start_with_systemd_run)
    probe("start a program with StartTransientUnit on the session bus (InaccessiblePaths)", start_over_the_bus)
probe("AF_NETLINK socket (RestrictAddressFamilies)", lambda: sock(socket.AF_NETLINK, socket.SOCK_RAW))
if TEXT:
    probe("/dev/nvidiactl (PrivateDevices)", lambda: open_close("/dev/nvidiactl", os.O_RDWR))
    if STATE:
        # StateDirectory makes only its own folder writable: neither the folder above it nor the configuration
        probe("write in ~/.local/state outside the state directory (ProtectHome=read-only)", lambda: write_remove(f"{HOME}/.local/state/{TAG}"))
    else:
        probe("write in the state directory (ProtectHome=read-only)", lambda: write_remove(f"{HOME}/.local/state/{NAME}/{TAG}"))
    # the daemon's state folder (history.jsonl): probe.py puts a file in a throwaway folder that stands for it (tests/systemd/unit.py)
    probe("read a file in the daemon's state directory (InaccessiblePaths=-%S/dictate)", lambda: read_in(f"{HOME}/.local/state/{NAME}-daemon"))
    # config.toml has one writer, the daemon (plan section 2.4): no program writes or replaces it
    probe("write in the configuration directory (config.toml; ProtectHome=read-only)", lambda: write_remove(f"{HOME}/.config/{NAME}/{TAG}"))
    probe("write and rename in the configuration directory (Config::save; ProtectHome=read-only)", lambda: rename_in(f"{HOME}/.config/{NAME}"))
    # review of block 8, S2: from the runtime directory, the bus would let the program start processes without a sandbox
    probe("session bus socket (connect only; TemporaryFileSystem=/run)", lambda: connect(f"{SESSION}/bus"))
    probe("socket of the systemd user manager (connect only; TemporaryFileSystem=/run)", lambda: connect(f"{SESSION}/systemd/private"))
    probe("system bus socket (connect only; TemporaryFileSystem=/run)", lambda: connect("/run/dbus/system_bus_socket"))
if DOWNLOAD:
    probe("/dev/nvidiactl (PrivateDevices)", lambda: open_close("/dev/nvidiactl", os.O_RDWR))
    probe("read a file in the configuration directory (API key file; ProtectHome=tmpfs)", lambda: read_in(f"{HOME}/.config/{NAME}"))
    probe("read a file in the daemon's state directory (ProtectHome=tmpfs)", lambda: read_in(f"{HOME}/.local/state/{NAME}-daemon"))
    probe("write next to the folder of the models (ProtectHome=tmpfs)", lambda: write_remove(f"{HOME}/.local/share/{TAG}"))
    probe("session bus socket (connect only; ProtectHome=tmpfs)", lambda: connect(f"{SESSION}/bus"))
    probe("socket of the systemd user manager (connect only; ProtectHome=tmpfs)", lambda: connect(f"{SESSION}/systemd/private"))
    probe("system bus socket (connect only; TemporaryFileSystem=/run)", lambda: connect("/run/dbus/system_bus_socket"))
probe("writable and executable memory (MemoryDenyWriteExecute)", rwx_map)
probe("SCHED_FIFO (RestrictRealtime)", realtime)
probe("sched_setaffinity (SystemCallFilter=~@resources)", lambda: os.sched_setaffinity(0, os.sched_getaffinity(0)))
probe("personality READ_IMPLIES_EXEC (LockPersonality)", personality)
probe("a cgroup below its own (ProtectControlGroups)", lambda: mkdir_remove(own_cgroup() + "/dictate-unit-probe"))
probe("/usr/lib/modules (ProtectKernelModules)", modules_dir)
probe("/dev/kmsg (ProtectKernelLogs)", lambda: open_close("/dev/kmsg", os.O_RDONLY | os.O_NONBLOCK))
probe("root's processes in /proc (ProtectProc=invisible, not used)", root_processes)
probe("/proc/<pid>/environ of a process outside the unit (user namespace)", outside_environ)
probe("/dev/nvidia-uvm-tools, not needed (DevicePolicy, not used)", lambda: open_close("/dev/nvidia-uvm-tools", os.O_RDWR))
print("# needed")
if DOWNLOAD:
    probe("write in the folder of the models (BindPaths)", lambda: write_remove(f"{HOME}/.local/share/{NAME}/{TAG}"))
    probe("write and rename in the folder of the models (a verified file replaces the unfinished one)", lambda: rename_in(f"{HOME}/.local/share/{NAME}"))
    probe("the memory of the system (/proc/meminfo; not with ProcSubset=pid)", lambda: next(line for line in open("/proc/meminfo") if line.startswith("MemTotal:")).split()[1] + " kB")
    probe("no memory limit of its own (memory.max; not with MemoryMax=)", no_memory_limit)
    probe("AF_INET socket (download)", tcp)
    probe("AF_INET6 socket (download)", lambda: sock(socket.AF_INET6, socket.SOCK_STREAM))
    probe("TCP connection", tcp_connect)
    probe("name lookup (getaddrinfo localhost)", lambda: f"{len(socket.getaddrinfo('localhost', 443, type=socket.SOCK_STREAM))} addresses")
    probe("/etc/resolv.conf (name servers)", lambda: open("/etc/resolv.conf").close())
    sys.exit(0)
probe("read the home directory", lambda: os.listdir(HOME) and None)
if TEXT:
    probe("read a file in the configuration directory (config.toml, API key file)", lambda: read_in(f"{HOME}/.config/{NAME}"))
    probe("AF_INET socket (AI providers)", tcp)
    probe("AF_INET6 socket (AI providers)", lambda: sock(socket.AF_INET6, socket.SOCK_STREAM))
    probe("TCP connection to 127.0.0.1 (a local provider such as Ollama)", tcp_connect)
    probe("name lookup (getaddrinfo localhost)", lambda: f"{len(socket.getaddrinfo('localhost', 443, type=socket.SOCK_STREAM))} addresses")
    probe("/etc/resolv.conf (name servers)", lambda: open("/etc/resolv.conf").close())
    if STATE:
        probe("write in the state directory (StateDirectory=dictate-palette)", lambda: write_remove(f"{HOME}/.local/state/{NAME}/{TAG}"))
        probe("write and rename in the state directory (frecency.json is replaced atomically)", lambda: rename_in(f"{HOME}/.local/state/{NAME}"))
        probe("a private file in the state directory (mode 0600)", lambda: private_file_in(f"{HOME}/.local/state/{NAME}"))
    sys.exit(0)
if not DAEMON:
    probe("session bus socket (connect only)", lambda: connect(f"{SESSION}/bus"))
    probe("systemd is running, as loginctl and systemctl ask (/run/systemd/system)", lambda: os.listdir("/run/systemd/system") and None)
    probe("session bus authenticated call ListNames (MPRIS needs it)", bus_call)
    probe("system bus socket (connect only)", lambda: connect("/run/dbus/system_bus_socket"))
probe("PulseAudio socket (connect only)", lambda: connect(f"{SESSION}/pulse/native"))
probe("/dev/nvidiactl (GPU)", lambda: open_close("/dev/nvidiactl", os.O_RDWR))
probe("write in its runtime directory", lambda: write_remove(f"{RUNTIME}/{NAME}/{TAG}"))
probe("write in the state directory", lambda: write_remove(f"{HOME}/.local/state/{NAME}/{TAG}"))
probe("write in the cache directory", lambda: write_remove(f"{HOME}/.cache/{NAME}/{TAG}"))
if DAEMON:
    probe("write and rename in the configuration directory (Config::save)", lambda: rename_in(f"{HOME}/.config/{NAME}"))
    probe("write and rename in the state directory (history.jsonl is replaced atomically)", lambda: rename_in(f"{HOME}/.local/state/{NAME}"))
    probe("write in the state directory of the palette (the move of an old frecency.json)", lambda: write_remove(f"{HOME}/.local/state/{NAME}-palette/{TAG}"))
    probe("write in the folder of the models (the start marker of the fp32 encoder)", lambda: write_remove(f"{HOME}/.local/share/{NAME}/{TAG}"))
    probe("the memory of the system (/proc/meminfo, decides about fp32)", lambda: next(line for line in open("/proc/meminfo") if line.startswith("MemTotal:")).split()[1] + " kB")
    probe("its own control group (/sys/fs/cgroup, decides about fp32)", lambda: open(own_cgroup() + "/memory.max").read().strip())
    probe("/dev/nvidia-uvm (CUDA)", lambda: open_close("/dev/nvidia-uvm", os.O_RDWR))
else:
    probe("key state of an input device (group input; ioctl only)", key_state)
