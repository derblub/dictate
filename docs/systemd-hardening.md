# Hardening of the systemd user units

`systemd/dictate.service` and `systemd/dictate-ui.service` carry systemd's sandboxing options as far as dictate still
works under them. This page says which options are in, which are out and why, and how each one was measured
(2026-11-25, systemd 262, Arch Linux, NVIDIA driver 620, niri).

| | Before | After |
|---|---|---|
| `dictate.service` (`systemd-analyze --user security --offline=yes`) | 9.2 UNSAFE | 5.9 MEDIUM, since phase 1, block 13a (2026-12-25) 1.2 OK |
| `dictate-ui.service` | 9.2 UNSAFE | 1.4 OK |
| `dictate-text.service` (new in phase 1, block 8, 2026-12-18) | – | 1.2 OK |
| `dictate-actions.service` (new in phase 1, block 9, 2026-12-19) | – | 1.2 OK |
| `dictate-palette.service` (new in phase 1, block 10b-1, 2026-12-21) | – | 1.2 OK |
| `dictate-diagnose.service` (new in phase 1, block 11a, 2026-12-23) | – | 5.9 MEDIUM |

The installed units before the change scored 9.4 when asked from the running user manager; the offline figure is the
one that can be repeated on the unit files alone.

## What the hardening is, and what it is not

It limits what a bug in dictate can reach: which kernel interfaces, and for the daemon and the overlay also which files. It is no
boundary against code running in dictate. The daemon has no network and writes only its own folders, but it reads the whole home
directory and keeps the sound server, the desktop session and the GPU. Every unit but the one of the diagnosis starts from an empty
`/run` and names what it needs there: [What a unit sees in /run](#what-a-unit-sees-in-run). Input devices that a program does not use are closed (`InaccessiblePaths=`). The overlay keeps the compositor's sockets (it types and pastes text), the session bus and
the key state of the input devices. The exposure level of `systemd-analyze` counts options, not this.

## The two units

Both units get the options that need no namespace:

`NoNewPrivileges`, `UMask=0077`, `LockPersonality`, `RestrictSUIDSGID`, `SystemCallArchitectures=native`,
`RestrictAddressFamilies`, `RestrictNamespaces`, `KeyringMode=private`, `RestrictRealtime` and a system call filter
(`@system-service` without `@privileged` and `@resources`, answering `EPERM`).

**`dictate.service`** adds `MemoryDenyWriteExecute=yes`, `LimitCORE=0` (no core dump, since block 11b: the memory holds audio and dictated
text; the program sets the same limit itself when it is started by hand) and, since block 13a, the file system and kernel options of
the overlay below and no network: [The daemon since block 13a](#the-daemon-since-block-13a).

**`dictate-ui.service`** also gets the file system and kernel options: `ProtectSystem=strict`,
`ProtectHome=read-only`, `PrivateTmp`, `PrivateUsers`, `ProtectKernelTunables`, `ProtectKernelModules`,
`ProtectKernelLogs`, `ProtectControlGroups`, `ProtectClock`, `ProtectHostname` and an empty `CapabilityBoundingSet`.
Address families: `AF_UNIX` only, the overlay has no network. It may write three directories that systemd creates:
its state directory (`~/.local/state/dictate`, where it watches the colors Noctalia writes), its cache directory
(`~/.cache/dictate`, which `XDG_CACHE_HOME` points the graphics driver, GTK and fontconfig to) and the runtime
directory `$XDG_RUNTIME_DIR/dictate` with its control socket. The runtime directory is shared with the daemon and the
settings window, so it is kept when the unit stops (`RuntimeDirectoryPreserve=yes`).
`LimitCORE=0` (not a sandbox option) keeps a crash of the overlay from writing a core dump that would contain the last
dictation, which `dictate-ui paste-last` holds in memory for 30 minutes.

**`dictate-text.service`** (with `dictate-text.socket`, which starts it on the first connection) runs the AI rewriting of
dictated text. It starts no other program and writes no file, so it gets every option of the overlay, and more:
`PrivateDevices`, `PrivateIPC`, `ProtectProc=invisible`, `ProcSubset=pid` and `MemoryDenyWriteExecute`. It reads the
configuration and the API key file (the home directory is read-only), answers on the socket systemd passes and connects
to the AI provider. Address families: `AF_UNIX AF_INET AF_INET6`. `AF_UNIX` would reach every socket of the session in
the runtime directory, so `/run` is empty for the program but for name lookups and mounted drives
([below](#what-a-unit-sees-in-run)); its own socket comes as descriptor 3. `TasksMax=128` and `MemoryMax=256M` bound it (at most 16 connections, each with
a thread, a watch thread during a call and one for the name lookup). `LimitCORE=0` keeps a crash from writing a core
dump with the text of a request or the key. Measured with `tests/systemd/probe.py dictate-text`: every needed probe
(reading a file in the configuration directory, TCP sockets, a connection to a provider on 127.0.0.1, name lookup)
stays allowed, and `/dev/nvidiactl`, `AF_NETLINK`, writing the state directory, the session bus, the socket of the
systemd user manager and the system bus are denied. The tests of the program pass under the unit
(`tests/systemd/under-unit.py dictate-text -- <test binary>`), and the host name of a provider (`api.anthropic.com`)
resolves there.
Two limits remain. The API key file must lie outside `/run` (but for `/run/media`), outside
`/tmp` (`PrivateTmp`) and outside `~/.local/state/dictate` (hidden by `InaccessiblePaths=-%S/dictate` since the review of block
10b-1, F3): a key that a secret manager places there (as some Home Manager modules do, also behind a symlink
from `~/.config`) is unreadable for the program, which then reports `AI error: cannot read the file named in
ai.api_key_file: No such file or directory`. For a key in `/run/secrets` a drop-in helps: [If your setup needs more](#if-your-setup-needs-more). And abstract Unix sockets stay reachable: they belong to the network namespace, not to a path, so
`InaccessiblePaths` does not cover them, and `PrivateNetwork` would take the provider away. Measured under the unit:
`@/tmp/.X11-unix/X0` of Xwayland (or xwayland-satellite) accepts the connection (re-check of block 8, R1; whether the X
server then accepts a client without a cookie was not tried against the real session). Using it needs code execution
in the program first. Closing it would take Landlock scoping (`LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET`, Landlock ABI 6,
Linux 6.12) in the program right after it takes its socket; that is open and needs its own test, it is not part of the
unit.
**`dictate-actions.service`** (with `dictate-actions.socket`, phase 1, block 9) runs the text actions on the selection
and the palette's questions. It needs exactly what `dictate-text` needs (the configuration and the API key file, its
socket, the provider), so it has the same options, limits and the same two remaining limits; only its names differ, and
its thread count adds a writer of the streamed lines per call and the thread that clears an expired selection, well
below `TasksMax=128`. Measured on 2026-12-19 with `tests/systemd/probe.py dictate-actions`: every needed probe stays
allowed and the same probes as for `dictate-text` are denied; `systemd-analyze --user security --offline=yes` gives 1.2.

**The daemon's state folder (review of block 10b-1, F3).** `ProtectHome=read-only` of the three programs without children keeps
them from writing in the home directory, not from reading it, and the palette needs wide read access (its project roots default
to `~`). None of them needs `~/.local/state/dictate`, where the daemon keeps the dictation history (`history.jsonl`) and the
boot hint, so all three carry `InaccessiblePaths=-%S/dictate`; `probe.py` has a probe that reading a file there is denied (in
a throwaway folder of its own, never the real one). Limit: with the leading `-` the folder is hidden only if it exists when
the service starts. The units are socket-activated and start on demand, in practice long after the daemon created the
folder, but a program that is already running when `history.jsonl` first appears (a fresh install, or `features.history`
turned on for the first time) can read it until its next start. Without the `-` a missing folder would keep the service from
starting at all.
A related change in the daemon: `history.jsonl` is opened with `O_NOFOLLOW` and its temporary file is created new, so a symlinked
`history.jsonl` (some dotfile managers make one) now stops the history with an error (`Too many levels of symbolic links`, logged
with the path only) instead of being followed; the history reads (`scan`, `entries`, `prune`) still follow it.

**`dictate-palette.service`** (with `dictate-palette.socket`, phase 1, block 10b-1) is the command palette. It has the
hardening of `dictate-actions.service` and one widening: its own state folder, `StateDirectory=dictate-palette` with
`StateDirectoryMode=0700`, because the palette remembers how often targets were chosen (`frecency.json`, replaced atomically
through a file next to it). The folder is deliberately not `~/.local/state/dictate`, which belongs to the daemon
(`history.jsonl`, `diagnose.json`) and the overlay: the daemon wrote there without a sandbox (until block 13a), so a network process that could
plant a symlink there would turn the daemon into a writer outside the sandbox (review of 10b-1, F1); and systemd applies
`StateDirectoryMode` at every start, so a folder shared by two units gets the mode of the one that started last (F4). The unit
also hides `~/.local/state/dictate` (`InaccessiblePaths=-%S/dictate`): the program has no business with the dictation history.
Measured on 2026-12-21 with `tests/systemd/probe.py dictate-palette`: every needed probe stays allowed, among them writing,
renaming and creating a mode 0600 file in the state folder; writing anywhere else below the home directory (`~/.local/state`
outside its own folder, `~/.config/dictate`, also by rename: `config.toml` has one writer, the daemon), reading a file in the
daemon's state folder, the session bus, the socket of the systemd user manager, the system bus, `/dev/nvidiactl`, `AF_NETLINK`
and writable and executable memory are denied. The probe uses a throwaway folder for the daemon's (`tests/systemd/unit.py`), so
it never reads the real history. Without `StateDirectory` the three state probes fail (`probe.py dictate-palette --drop
StateDirectory --drop StateDirectoryMode` ends with 1), without `InaccessiblePaths` the read probe is "allowed either way".
`systemd-analyze --user security --offline=yes` gives 1.2. Since block 10b-2 the real program runs under the unit's options
(`tests/systemd/under-unit.py dictate-palette --rw DIR -- dictate-palette serve --socket DIR/p.sock --config DIR/config.toml`, with
`STATE_DIRECTORY=DIR/state`): `pal_resolve`, `pal_chosen` (the file `frecency.json` appears with mode 0600 in the folder of mode 0700,
and nothing else), `pal_frecency_clear` and the refusal of another configuration file answer as without the unit, and the 9 tests
of the server (`server::`, the examples of `docs/interfaces/palette.jsonl` among them) pass in the unit. The unit starts no program: the window and the commands the palette
chooses run in the child of `dictate-ui.service` (`dictate-palette-panel`, since block 10c-2: `dictate-ui` launches it through `dictate-palette open --from-overlay`, which replaces itself with the panel, so the panel keeps the hardening of the overlay's unit and runs no short command or niri spawn the overlay did not run before). The panel runs the launch command of an application (`argv` of a desktop entry) that the palette names; it cannot check it (no file I/O in its sources), so **the palette is trusted for argv**: a compromised `dictate-palette` could name a shell as the program. The panel starts the program only through the session's search path, as separate arguments and never through a shell (`docs/interfaces/palette.md`); this is the residual risk that the security review of block 10c-2 looks at. The same two remaining limits as for
`dictate-text` apply (key file outside `%t` and `/tmp`, abstract sockets reachable). The unit files are in the repository; `scripts/install.sh` installs
the programs and no unit, the user copies the units from the repository as the README says; in the AUR each tool is a package with its
own units (block 13b). Nothing enables a unit by itself.

**`dictate-diagnose.service`** (with `dictate-diagnose.socket`, phase 1, block 11a) runs the Linux diagnosis. It is **not**
hardened like the three programs above, on purpose: its probes (`systemctl`, `journalctl`, `ss`, `findmnt`, `docker`, …) are its
children and must see the real system, and every option that needs a mount or user namespace makes some of them report the
sandbox instead ([Left out, and why](#left-out-and-why); measured on the daemon's unit, where the probes ran before). So it
carries the options that `dictate.service` had while the probes ran there, before block 13a (`LimitCORE=0` among them: the memory holds
reports and, during a call, the API key), and these lines of its own:

- `PartOf=dictate.service` (block 11b, review of PR 111): stopping or restarting dictation stops the program and with it a
  report in its memory. It does not start the program and does not tie it to a running dictation: the socket still starts it.
  An automatic restart after a crash would end it too, every two seconds in a crash loop. `RestartMode=direct` in
  `dictate.service` (block 11c, systemd 254 or newer) keeps such a restart from passing through "inactive", so the diagnosis
  survives it, and with it a report, which the panel and the overlay still delete. `tests/systemd/restart_loop.py` shows both
  in a user manager of its own.
- `StateDirectory=dictate-diagnose` with `StateDirectoryMode=0700`: the folder of `diagnose.json` (the id of the boot last
  checked for the hint). A folder of its own for the reasons given for the palette. The option changes no view of the system
  in a user manager; it only creates the folder.

`tests/systemd_units.rs` pins this list and that it has no option of the namespace kind. The program has no
right that the daemon of dictation did not have when it ran the probes. **It has, in one process, the network, the API key
file, a writable home directory, the session and system bus and, for a member of the group `docker`, the Docker socket (which
equals root).** The unit does not limit that; the limits are in the program: the socket serves only the owner's uid, a request names
only profiles and probes of the catalogue, one place starts processes from fixed argv templates without a shell, and only
`diag_send` of a preview that was shown calls the provider (`docs/interfaces/diagnose.md`). Compared with before, the
dictation daemon no longer runs probes, holds no report and reads no key. Since block 11b
the unit has `TasksMax=512` and `MemoryMax=1G`. They count the probes as well, and a `docker` or `journalctl` that hits a limit
would be reported as a failure of the system, so they are far above what was measured (2026-12-23, `memory.peak` and `pids.peak`
of a transient unit per program of the catalogue): at most 28 MiB (`nvidia-smi`) and 12 tasks (`docker`), one probe after the
other; the program itself serves 20 connections at most, each with a thread or two.

Measured on 2026-12-23 with `tests/systemd/programs.py`: every program of the catalogue answers under `dictate-diagnose.service` as
without a unit, and so it does under `dictate.service`, where the probes ran before. The daemon tests of the diagnosis (the
same test binary) pass under the options of both units (`tests/systemd/under-unit.py dictate -- <daemon_diagnose binary>` and
`under-unit.py dictate-diagnose -- …`).

**`dictate-model-download.service`** (phase 1, block 11c) completes an installed Parakeet model with the fp32 encoder and ends
(`Type=oneshot`). It has no socket and no `[Install]` section: `dictate.service` pulls it in (`Wants=`, without `After=`), and it
ends with it (`PartOf=`). The program checks for explicit consent in `.allow-automatic-parakeet-fp32-download` in the models folder
before starting work. It takes no argument and reads no TOML files or keys. Files, addresses and checksums are
compiled in. It has the options of `dictate-text`, with these differences:

- `ProtectHome=tmpfs` instead of `read-only`: the home directory and `/run/user` are empty, with the program itself
  (`BindReadOnlyPaths=`) and the folder of the models (`BindPaths=-%D/dictate/models`) put back. systemd before 256 does not
  know `%D` and ignores that line; a second one names the usual place (`-%h/.local/share/dictate/models`). That folder is the only place it
  can write to, and nothing else in the home directory can be read. This includes `%t` and the state folder of the daemon,
  so their `InaccessiblePaths=` lines are not needed, and `/run/media` is not there either.
- No `ProcSubset=pid` and no `MemoryMax=`. The program decides by the memory of the system and the limits of its control group
  whether fp32 is wanted, as the engine does; the first would hide `/proc/meminfo`, the second would count as the limit, and
  the download would never run. It holds one network buffer at a time.
- `TasksMax=32` (main thread, signals, name lookup).

A try that ends before anything was transferred exits with 75, and only then the unit starts the program again
(`RestartForceExitStatus=75`, `RestartSec=16min`, one minute more than the program's own rule after a failure). `Restart=on-failure`
would also repeat a download with a wrong checksum, 2.3 GiB every time. A crash loop of `dictate.service` starts the waiting
unit along with every restart and can run it into its start limit (`start-limit-hit`); nothing is transferred then, and the next
start of dictation brings it back. `tests/systemd/model_download.py` runs the unchanged unit
with the real program and without a network in a user manager of its own.

Dictation reads what the program reports from a file next to the model, `.dictate-fp32-status.json`
(`crates/dictate-models/src/upgrade_status.rs`): private (0600), opened without following links, refused if it belongs to
another user, is shared, has a second name or is longer than 256 bytes. It contributes one of eight states and a number that is
limited to the size of the encoder; every text is written by the daemon. The file never decides which encoder is loaded, only
the verification record does. Whether a download is running is told by a lock that ends with the program, so a killed one is
not shown as running. Measured on 2026-12-24 with `tests/systemd/probe.py dictate-model-download` (every needed probe stays
allowed, every other one is denied) and `tests/systemd/restart_loop.py` (dictation is active at once while the download never
ends, fails or is not installed).

## The daemon since block 13a

Until block 11a the programs of the Linux diagnosis ran as children of the daemon and had to see the real system, so its unit had no option that
needs a namespace. Since then the daemon starts no program, and since block 11c it links no network code in any build
(`scripts/deps-policy.txt`). **Who loads models, then?** The settings window (`dictate-settings`, started by niri, outside every unit) when the user
clicks Download, and `dictate-model-download.service` for the fp32 encoder of an installed Parakeet model. The daemon only reads them. AI requests go to the
programs of the tools over their sockets.

So the unit has `RestrictAddressFamilies=AF_UNIX` and every hardening option of `dictate-ui.service`; `AF_NETLINK` and the four system calls for the
probes (`capset`, `setuid`, `setpriority`, `ioprio_set`) are gone. `IPAddressDeny=any` is in the unit but has no effect in a user manager: without
`RestrictAddressFamilies` a connection to 127.0.0.1 still goes through (`probe.py dictate --drop RestrictAddressFamilies`), and systemd says so in the journal
once ("unit configures an IP firewall, but not running as root"). It counts where the unit runs with more rights.

**Services and devices it does not use.** The daemon makes no D-Bus call and sends systemd no message: the unit is `Type=simple` with `NotifyAccess=none`, the program does not use
`NOTIFY_SOCKET`, and it links no D-Bus code of its own (`libdbus` comes with `libpulse`, which does not connect to a bus here). A running daemon has no
connection to one. Typing and pasting, the overlay, notices and the lock belong to `dictate-ui.service`, which keeps both buses. So `/run` holds only the
runtime directory for it, and `InaccessiblePaths=` closes what the daemon does not use there, `/dev/uinput` and `/dev/input`. Not all of `%t`, as in the units of the
tools: the daemon needs `pulse/native`, its own folder and the sockets of the tools there. Measured with `probe.py dictate`: each of these probes is allowed without
the hardening and denied under the unit; with `--drop InaccessiblePaths` or `--drop TemporaryFileSystem` the script ends with 1.

The other units close the same devices. The tools and the model download have no `/dev/uinput` and `/dev/input` anyway (`PrivateDevices=yes`); the lines
keep that if the option ever goes. The overlay closes `/dev/uinput` and keeps `/dev/input`: hold-to-speak asks there for the key state, and text goes out through
the compositor. A line with `-` applies to what exists when the unit starts.

What the daemon may write, each with a probe in `tests/systemd/inside.py`:

| Place | Option | For |
|---|---|---|
| `$XDG_RUNTIME_DIR/dictate` | `RuntimeDirectory=dictate`, kept on stop | socket and lock file, shared with the overlay and the settings window |
| `~/.local/state/dictate` | `StateDirectory=dictate` | `history.jsonl`, replaced atomically |
| `~/.local/state/dictate-palette` | `StateDirectory=dictate-palette` | the one-time move of an old `frecency.json` (`src/frecency_migration.rs`): it creates a file there and reads none |
| `~/.config/dictate` | `ConfigurationDirectory=dictate` | saving the settings, with the lock files; works too if the folder is a link |
| `~/.local/share/dictate/models` | `ReadWritePaths=` | `.dictate-fp32-starting`, the marker that notices a killed start of the fp32 encoder. Without it Parakeet stays on int8 ("fp32 startup marker inaccessible") |
| `~/.cache/dictate` | `CacheDirectory=dictate`, `CUDA_CACHE_PATH` | kernels that the CUDA driver compiles; its usual place `~/.nv` is read-only here |

Two units name `~/.local/state/dictate` and two `~/.local/state/dictate-palette`; systemd sets the mode at every start, so all of them name 0700
(`tests/systemd_units.rs`). An existing `~/.config/dictate` with another mode stays as it is, and systemd notes it in the journal.

Measured on 2026-12-25 (systemd 262, NVIDIA RTX 3060):

| Run under the options of the unit | Result |
|---|---|
| `probe.py dictate` | every needed probe stays allowed; every probe under "options" is denied but for the two without effect in a user manager. It ends with 1 without `ReadWritePaths=` and without `RestrictAddressFamilies=` |
| `engine_real` (5 tests), `stream_real` (2), `daemon_audio_real` (1) | recognition and voice activity detection on the GPU, streaming and recording pass |
| `engine_parakeet_real` (5 tests, build with ONNX, int8 on the CPU) | the texts are right. Two limits on the time were missed on a busy machine; three pairs of runs with and without the unit pass with the same times (preview 160 to 176 ms with, 153 to 173 ms without) |
| `daemon_pulse_real` (2 tests) | a virtual PulseAudio source, a daemon that records it, recognizes on the GPU and answers on its socket: pass |
| `daemon_preroll_pulse` (15 tests) | the standing recording against a PulseAudio server of its own: pass |
| `dictate daemon` with folders, socket and settings of its own | the model loads on the GPU from the read-only home directory, `set_config` saves and keeps the comment, an old `frecency.json` moves to the folder of the palette, no line about a denied call in the debug log |
| `restart_loop.py`, `model_download.py`, `programs.py`, `probe.py dictate-ui`, `probe.py dictate-model-download` | as expected |

With all of this closed, every run in the table was repeated on 2026-12-26 and passes, `engine_parakeet_real` with its limits on the time as well. The PulseAudio
tests used the real `%t/pulse/native`. The whole Wayland suite passes with the overlay under its unit (`DICTATE_UI_UNDER_UNIT=1`): text output, pasting and the
shortcuts work without `/dev/uinput`.

The fp32 encoder of Parakeet starts under the unit (the real daemon, a folder of models of its own, the pair verified by `dictate-model-download`; ONNX runs on the
CPU here, not on the GPU): ready after 3.6 s, without the hardening 3.3 s, two runs each, memory peak 2 GB both ways. The marker is written and empty again
afterwards. Without write access to the folder of the models the daemon falls back to int8, as the table says.

Not measured: the installed unit in a live session.

What changes for a user:

- A PulseAudio server on another machine (`PULSE_SERVER=tcp:…`) is out of reach, and so is a settings file that is a link to a place outside
  `~/.config/dictate` (reading works, saving fails with "Read-only file system"). Both need a drop-in: [If your setup needs more](#if-your-setup-needs-more).
- If the folder of the models does not exist when the daemon starts, it is not writable until the next start. This concerns only the marker above.

## What a unit sees in /run

`TemporaryFileSystem=/run:ro` gives a unit an empty `/run`, and `BindReadOnlyPaths=` puts back what it needs. A service that starts later, or makes its
socket anew, does not show up there.

| Unit | In `/run` | For |
|---|---|---|
| `dictate.service` | `%t`, `/run/media` | the sound server, its own socket, the sockets of the tools; a model on a mounted drive |
| `dictate-ui.service` | `%t`, `/run/dbus`, `/run/systemd/system` | the compositor, both buses, the sound server; `loginctl` and `systemctl` ask by the last one whether systemd runs, and refuse without it |
| `dictate-text`, `dictate-actions`, `dictate-palette` | `/run/systemd/resolve`, `/run/NetworkManager`, `/run/resolvconf`, `/run/avahi-daemon`, `/run/media` | name lookups (`/etc/resolv.conf` may be a link into one of the first three, Avahi answers names in `.local`); a key file or projects on a mounted drive |
| `dictate-model-download` | `/run/systemd/resolve`, `/run/NetworkManager`, `/run/resolvconf` | name lookups; its servers are fixed, none is in `.local` |

Folders and not single files are put back, so a socket that its owner makes anew in one of them is there at once. They are read-only: connecting to a socket
works, and the only writable place is `RuntimeDirectory=`. (`BindPaths=%t` would make all of the runtime directory writable, `probe.py` shows it.) A folder with
`-` that does not exist when the unit starts is missing until its next start.

Measured on 2026-12-26: `probe.py` lists `/run` and ends with 1 if there is an entry that the unit does not name. `run_folder.py` starts the options of all six
units in a user manager with a `/run` of its own and makes sockets there before and after the start: what a unit names is reached also when it is made anew,
everything else is not; with `--drop TemporaryFileSystem` it fails.
The runs of [the table above](#the-daemon-since-block-13a) and the whole Wayland suite with the overlay under its unit were repeated with these units and pass.

## Left out, and why

| Option | Unit | Why it is out |
|---|---|---|
| `ProtectSystem`, `ProtectHome`, `PrivateTmp`, `ProtectKernelTunables`, `ProtectKernelModules`, `ProtectKernelLogs`, `ProtectControlGroups` | diagnosis (until block 11a: daemon) | They break the Linux diagnosis. Its programs run as children of the daemon and inherit the mount namespace: `findmnt` reported a network share as `ro,nosuid` that is mounted `rw`, and listed it twice; `lsblk` showed `/var/tmp` as an extra mount point of the root partition. A diagnosis that reports the sandbox instead of the system is wrong. |
| `PrivateUsers`, and with it `ProtectClock`, `ProtectHostname`, `CapabilityBoundingSet=` | diagnosis (until block 11a: daemon) | In a user manager each of these puts the service into a user namespace (measured one by one; `CapabilityBoundingSet=` alone fails with 218/CAPABILITIES). From inside it `ss -Htulpn` no longer names the user's own processes behind a listening port, because `/proc/<pid>/fd` of a process outside the namespace is not readable. |
| `SystemCallFilter=~@privileged @resources` without exceptions | diagnosis (until block 11a: daemon) | `ip -j addr` and `ip -j route` ended with 1 and no output, `ping` with 255: both call `capset`, `ping` also `setuid`. And no probe started at all: 8 of the 19 tests in `tests/daemon_diagnose.rs` failed under the filter, because the daemon lowers each probe's priority with `setpriority` and `ioprio_set` first. With these four calls allowed again the programs answer as without the filter and the tests pass. |
| `MemoryDenyWriteExecute` | overlay | The NVIDIA OpenGL driver maps parts of `libnvidia-glcore` and `libGLX_nvidia` writable and executable: two such mappings in the overlay, also when it ran under the unit in the live session. In the windowless driver check the driver fell back and still drew under the option, but nothing shows that for the overlay's own path (GTK on Wayland), so the option stays out. The daemon has no such mapping (CUDA compiles for the GPU, not for the CPU) and keeps the option. |
| `PrivateDevices` | both | It hides the NVIDIA device nodes and `/dev/input`: tried on the overlay unit, `probe.py` reports `/dev/nvidiactl` and the key state as broken. |
| `PrivateNetwork`, `IPAddressDeny` | overlay (daemon: only the first) | `RestrictAddressFamilies=AF_UNIX` already removes the network. `IPAddressDeny=any` has no effect in a user manager: tried on the daemon unit, a TCP connection to 127.0.0.1 still went through. |
| `DevicePolicy`, `DeviceAllow` | both | No effect in a user manager: with `DevicePolicy=closed` on either unit `/dev/nvidia-uvm-tools`, which dictate does not need, could still be opened. |
| `ProtectProc=invisible` | both | No effect in a user manager (tried on the overlay unit: PID 1 stays visible), and the diagnosis reads `/proc`. |
| `ProtectHome=tmpfs` or `yes` | overlay | The overlay reads the GTK settings, fonts and the color file from the home directory. Read-only is enough to stop writes. |
| `MemoryMax`, `TasksMax` | both | Not security options (no effect on the exposure level). The daemon's memory follows the speech model the user picks and is several times higher without a GPU; a limit that fits one setup ends dictation on another. Peaks measured here: 546 MB for the daemon test below, 970 MB for the installed daemon over two days, 81 to 88 MB for the overlay. |

The diagnosis therefore keeps write access to the home directory. See [Open](#open).

## Method

These tools under `tests/systemd/` read the `[Service]` lines from the unit files themselves, so what is measured is
what is installed:

- `probe.py UNIT` runs the same probes twice as a transient user unit, without hardening and under the unit's options.
  A probe that is allowed without and denied under the unit shows an option that takes effect; one that is allowed both
  times shows an option without effect in a user manager; the probes under "needed" must stay allowed, or the script
  fails. Probes only open devices and connect to sockets, never read input devices and never touch the session's
  Wayland or niri socket.
- `programs.py` runs every program dictate starts as a child, once without and once under the unit that starts it:
  one command line per program of the diagnosis catalog under the options of `dictate-diagnose.service` (until block 11a
  under the daemon's), and read-only forms of the
  overlay's short commands (`pactl`, `playerctl`, `systemctl`, `loginctl`, `noctalia msg`, logind's `CanReboot` for
  the polkit decision) under the overlay's. Exit status, standard error and output must match once digits are masked
  and lines sorted; a command whose text differs runs a third time without hardening to tell a change of the system
  from an effect of the unit. It starts the programs directly, not through the daemon: what the daemon does around a
  probe is covered by running its tests under the unit (below).
- `under-unit.py UNIT -- COMMAND` runs any command under a unit's options with exactly the caller's environment. The
  Wayland tests use it for the overlay (`DICTATE_UI_UNDER_UNIT=1 tests/wayland/run.sh`).
- `run_folder.py` starts the options of six units in a user manager with a `/run` of its own (`unshare`), where sockets can be made and replaced.
- `gl-check.py` loads the machine's OpenGL driver without a window (an EGL context on the device), compiles a shader,
  draws and reads a pixel back. The Wayland tests render in software, so this is what shows the graphics driver under
  the overlay's system call filter, user namespace and read-only home directory.

Rules for every transient run: the directory options never go to a transient unit under the name `dictate` (systemd
would create, chmod or remove the directories of the running services; the tools use `dictate-unit-probe` or
`ReadWritePaths` on test folders), the command gets the caller's environment and not the user manager's (which holds
the real session), and nothing is copied to `~/.config/systemd`.

## Results

### Options that take effect (`probe.py`)

The column of the daemon is its unit until block 13a, which is that of the diagnosis today. Since then `probe.py dictate` ends with 1 if any probe
under "options" is allowed (but for the two options without effect), as for the programs of the tools.

| Probe | Daemon unit (until 13a), diagnosis | Overlay unit |
|---|---|---|
| Write in the home directory | allowed (no file system options) | denied, read-only |
| Write in a user-writable folder below `/etc` | allowed | denied, read-only |
| Write in `$XDG_RUNTIME_DIR` outside `dictate/` | allowed | denied, read-only |
| See a file in the host's `/tmp` | allowed | denied |
| New user namespace | denied | denied |
| `AF_BLUETOOTH` socket | denied | denied |
| `AF_INET` and `AF_NETLINK` sockets | allowed (needed) | denied |
| Writable and executable memory | denied | allowed (NVIDIA OpenGL) |
| `sched_setaffinity` | denied | denied |
| `personality(READ_IMPLIES_EXEC)` | denied | denied |
| A control group below its own | allowed | denied, read-only |
| `/usr/lib/modules` | allowed | denied |
| `/proc/<pid>/environ` of a process outside the unit | allowed | denied (user namespace) |
| `AF_PACKET`, `SCHED_FIFO`, `/dev/kmsg` | denied either way | denied either way |

`ProtectClock`, `ProtectKernelLogs`, `ProtectHostname`, `RestrictRealtime` and the empty capability set guard what an
unprivileged user cannot do anyway. In the overlay unit they cost nothing and keep the unit right if it ever runs with
more rights; `KeyringMode=private` has no probe.

### What stays allowed

Under both units: reading the home directory, the PulseAudio socket, `/dev/nvidiactl`, the unit's runtime, state and cache directory. Under the daemon unit also the places of
[its table](#the-daemon-since-block-13a), `/dev/nvidia-uvm`, `/proc/meminfo` and its own control group. Under the overlay unit also the session bus, the system bus and the
key state of an input device (`EVIOCGKEY`; the group `input` still applies inside the user namespace).

### Pausing media over the session bus (F2)

"Pause media while you dictate" (`features.pause_media`) talks to MPRIS players on the **session bus** from inside
**`dictate-ui`** (GIO, no `playerctl`, no child process, so no sandbox is inherited by anything). The daemon unit is not
involved and stays as it is (still 5.9); the overlay unit needed **no change** (still 1.4, `systemd-analyze --user
security --offline=yes`, 2026-12-01). Why nothing has to be opened:

- The session bus is a Unix socket at `$XDG_RUNTIME_DIR/bus`. `RestrictAddressFamilies=AF_UNIX` allows it,
  `ProtectHome=read-only` and `PrivateTmp` do not touch the runtime directory, and the user namespace keeps the user ID
  for the bus authentication.
- It was **measured**, not assumed: `tests/systemd/inside.py` has a new probe "session bus authenticated call ListNames
  (MPRIS needs it)" in the "needed" group. Under both units it is `allowed`, as without hardening (`probe.py dictate-ui`
  and `probe.py dictate`, verdict "kept", no "BROKEN"). The older probe only connected to the socket; this one logs in and
  gets an answer. The output of the call is not shown.
- Under the overlay unit the whole function also runs against fake players on a private session bus:
  `DICTATE_UI_UNDER_UNIT=1 tests/wayland/run.sh` (section M1–M11 in `tests/wayland/media.sh`: pause, resume, a player that
  vanishes, a hung player, SIGTERM during a recording, switched off, no bus). The test never reaches the real session bus.

What the code limits itself to, so a bug in it reaches little: it reads one property (`PlaybackStatus`), never `GetAll`
or `Metadata`; it calls only `Pause` and `Play` on the unique name of a player it saw playing; every call is made with
`NO_AUTO_START` and a 400 ms limit; it never connects when no session bus is configured (GIO would otherwise fall back to
`dbus-launch` as a child). The overlay unit already
allowed the session bus (see "What stays allowed"), so no new permission is taken; a bus policy that would let only the
MPRIS calls through is not something a user manager's unit options can express, so the limits above are the ones that
count.

### A scope for each panel

The overlay starts the panels as its children and then asks the user manager over the session bus to move each one into a scope of
its own (`StartTransientUnit`, `crates/dictate-ui/src/bin/dictate-ui/scopes.rs`), so that a panel with the text of a running
Replace outlives a crash of the overlay. The unit needs no change for this, and the sandbox stays: mounts, system call filter,
`NoNewPrivileges` and the empty capability sets belong to the process, not to the control group. `tests/wayland/scope.sh` runs the
unit in a user manager of its own and compares them. The panel is handed over as a pidfd, so a number that
was given to another process meanwhile does no harm. The overlay queries `GetUnitByPIDFD` twice to confirm the same scope and invocation
before recording them. The default control socket retains `ui.panels` on upgrade. Other sockets use their full name
with `.lock.panels` appended. A managed Replace needs a matching record on disk. Without a manager the actions panel
uses `PR_SET_PDEATHSIG` and verifies the parent PID after arming the signal. For the panels of an earlier overlay, SIGTERM goes only to a noted scope whose ID is still in
use, through the object that systemd gives for this ID. A scope of another program with such a name is never touched.

### Programs started by dictate (`programs.py`)

All 22 command lines of the diagnosis catalog under the daemon unit and all 10 short commands under the overlay unit
answered as without hardening: same exit status and standard error, same output apart from counters, timestamps and
measured values. `resolvectl status` ended with 1 both ways (systemd-resolved does not run on this machine), so it was
not exercised. Three controls show that the comparison catches the failures above: with `ProtectClock=yes` added to
the daemon unit it reports `ss -Htulpn` as different (the user namespace), with `ProtectSystem=strict` also `findmnt`
and `lsblk`, and with `capset` and `setuid` removed from the filter `ip` and `ping`.

### The shared runtime directory

Two transient units with `RuntimeDirectory=dictate-unit-probe` and `RuntimeDirectoryPreserve=yes`, each with a
listening socket in it: after one unit stopped, the directory and the other unit's socket were still there and the
socket still answered; a process outside both units could create a file in it (as the settings window does).

### dictate under the hardening

The daemon, under the options of `dictate.service` (`under-unit.py dictate -- <test binary> --ignored`):

| Run | What it shows | Result |
|---|---|---|
| `dictate transcribe` on a test recording, with debug log | the model loads on the GPU | whisper.cpp logs `ggml_cuda_init: found 1 CUDA devices`, `CUDA0 total size = 573.45 MB`, `using CUDA0 backend` |
| `engine_real` (5 tests) | recognition and voice activity detection on the GPU | passed in 4.4 s, memory peak 390 MB |
| `daemon_pulse_real` (2 tests) | end to end like holding `Mod+E`: a virtual PulseAudio source plays recordings, a daemon captures them, recognizes on the GPU and answers on its socket | passed in 70 s ("Test 1, 2, 3" from the quiet recording), memory peak 546 MB |
| `daemon_diagnose`, `daemon_palette`, `daemon_actions`, `daemon_ai`, `ai_http`, `diagnose_ai_http`, `palette_ai_http` | the daemon's own paths around child processes and the network: starting, throttling, stopping and reaping probes (fake programs), the HTTP client against local mock servers | all pass (134 tests); before the four calls were allowed again, 8 of 19 in `daemon_diagnose` failed |
| the library's unit tests `diagnose::`, `http::`, `palette::` | the same paths at module level | 574 pass |
| the library's unit tests `pipeline::history` (2026-11-30) | the history file's atomic rewrite (temporary file with 0600, `fsync`, `rename`, removing the file) and its retention, under the unit's system call filter | 12 pass |

The overlay, under the options of `dictate-ui.service`:

| Run | What it shows | Result |
|---|---|---|
| `DICTATE_UI_UNDER_UNIT=1 tests/wayland/run.sh` | the whole Wayland suite in a nested niri with `dictate-ui` as a transient unit: the overlay appears, hold and release, text output through the input method, the clipboard and the virtual keyboard into a text field and terminals, the panels, the command palette with its short commands and niri actions, the lock through a (fake) logind | 543 checks pass, none fail (8 min), the same 543 as without the unit; the overlay's logs hold the same warnings as in the run without the unit (all provoked by the tests) and no line about a denied call or a read-only file system; no transient unit is left afterwards |
| `gl-check.py` without hardening, under the unit, and under the unit plus `MemoryDenyWriteExecute` | the NVIDIA OpenGL driver under the unit | all three draw (renderer "NVIDIA GeForce RTX 3060", the pixel read back is the drawn color); the shader cache lands below `XDG_CACHE_HOME` (2 files); one writable and executable mapping without the option, none with it |

| the overlay binary as a transient unit with the unit's 30 options in the live niri session, in place of the stopped `dictate-ui.service` for a few seconds (2026-11-25, agreed beforehand; `dictate-ui toggle`, then `cancel`) | the overlay itself on the real compositor with the real driver | connected to the daemon, renderer ready 490 ms after start (509 ms for the unhardened service right after), logind watched, overlay shown 648 ms after `toggle`, cancelled, no warning or error in the log; the NVIDIA libraries mapped, shader and font caches written below `~/.cache/dictate`, memory peak 88 MB; the regular service started again and reconnected |

The nested session renders in software and reads the key state from a file. The graphics driver is therefore shown by
`gl-check.py` and the live start, and the key state of a real input device (`EVIOCGKEY` under the unit) by `probe.py`.
Not shown live: holding the key, text output into a real application and the panels under the hardened unit; these
ran only in the nested session.

## The settings window is started by niri

The overlay used to start `dictate-settings` as a child process (the "Settings" button in a panel). A child inherits
the unit's sandbox: it could not download models (read-only home), and a browser opened from its About page would have
run without network. The button now asks niri to start the window, the same way the command palette already did, so
the window runs outside the sandbox like one started from the shortcut. Applications and terminals from the palette
were started by niri before; only the short commands listed above run inside the overlay's unit.

## If your setup needs more

Add a drop-in with `systemctl --user edit dictate-ui.service` (or `dictate.service`); nothing in the unit has to be copied.

- A PulseAudio server on another machine, for `dictate.service`: `[Service]`, `RestrictAddressFamilies=AF_INET AF_INET6` (adds to the list) and
  `IPAddressDeny=` (empty).
- `config.toml` or `dictate.toml` is a link into another folder (stow, a repository of dotfiles) and dictation is to save through it, for `dictate.service`:
  `ReadWritePaths=` with that folder.

- Something else in `/run`: a key file of a secret manager (`BindReadOnlyPaths=/run/secrets` for `dictate-text.service`, `dictate-actions.service` and
  `dictate-palette.service`), a PulseAudio server for the whole system (`BindReadOnlyPaths=/run/pulse` for `dictate.service` and `dictate-ui.service`), or the
  graphics driver of NixOS (`BindReadOnlyPaths=/run/opengl-driver /run/current-system`, both units).
- A mounted drive: a unit sees drives below `/run/media`, also those that are mounted later, if that folder was there when the unit started. On Arch,
  udisks2 makes it when the system boots. If you have just installed udisks2, restart the units once.

- The overlay finds its color file through a symbolic link that leaves `~/.local/state/dictate`, or your XDG
  directories are links to another disk: reading works everywhere, writing only in the three directories above. Add
  `ReadWritePaths=` for a path the overlay must write.
- A graphics driver that fails under an option: remove it with an empty assignment for list options (for example
  `SystemCallFilter=` followed by the filter you want) or `=no` for switches, and please report it.
- To see what a unit may do on your system: `tests/systemd/probe.py dictate-ui` from a clone of the repository.

## Open

- **Tighten the unit of the daemon further**: name what it may reach in the runtime directory instead of what it may not. This has to survive a restart of PipeWire
  and of the socket units, so it needs a design and a test of its own.
- **File system options for `dictate-diagnose.service`.** They need the probes outside the sandbox of the program (as
  transient units of the user manager, for example). That changes how the diagnosis starts, limits and stops programs, which
  is security-reviewed code (the catalog is the only gate, nothing runs through a shell), so it needs a design and a security
  review of its own.
- **`MemoryDenyWriteExecute` for the overlay**, once it is shown that GTK draws with the NVIDIA driver's fallback.
- **Live use under the installed units** (hold to speak, text output into applications, panels, and pausing a real
  media player) after the units are installed on the author's machine.

## Packaging

The AUR package installs the unit files from the release tarball (`packaging/aur/PKGBUILD` rewrites only the path of
the binaries), so the hardened units ship with the first release after 0.1.0; `dictate 0.1.0-1` keeps the units
without hardening. For that release the PKGBUILD should also install this page as
`/usr/share/doc/dictate/docs/systemd-hardening.md`, next to the README that links to it (the unit files name the page
in the repository). Since `0.2.0`, both AUR PKGBUILDs install the hardened units and this documentation page.
The units of the tools are in the packages of the tools (`packaging/aur/dictate-tools/PKGBUILD`, same change of the path); no unit of a package
starts or pulls in something of another package, which `scripts/aur-build.sh` checks.

The unit file of the overlay and the `dictate-ui` binary belong together: a `dictate-ui` from before this change
under the new unit would start the settings window inside the sandbox.

Outbound connections under the daemon unit were tried as well: name resolution (`getent ahosts`) answers as without
the unit, and a TLS handshake with an AI provider's host completes.
