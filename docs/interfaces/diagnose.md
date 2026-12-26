# Interface: dictation and `dictate-diagnose`

`dictate-diagnose` is the separate program behind the Linux diagnosis (phase 1, block 11a of `PLAN-phase-1-core-split.md`):
it runs read-only probes from a fixed catalogue, builds a redacted report, and, after the user has seen exactly that text,
asks a model for causes and for further read-only checks. Since block 11b its window, `dictate-diagnose-panel`, and the
overlay (the boot hint, the end of a report) talk to this socket directly. The dictation socket still forwards the ten
`diag_*` requests for the transition release, for a client that has not been updated. The example lines are in
[diagnose.jsonl](diagnose.jsonl), and both sides test against them: `crates/dictate-diagnose/src/server/tests.rs` runs every
example against the program (with probes against a fixture folder and a mock provider), `tests/daemon_diagnose.rs` runs the
same examples directly and through dictation's forward.

## Socket

- Path: `$XDG_RUNTIME_DIR/dictate-diagnose.sock`; `DICTATE_DIAGNOSE_SOCKET` overrides it on both sides (tests, a second
  instance). The socket unit `dictate-diagnose.socket` listens there and starts `dictate-diagnose.service` on the first
  connection; without socket activation the program binds the path itself (`dictate-diagnose serve --socket PATH`).
  Without `DICTATE_DIAGNOSE_SOCKET` and without an absolute `XDG_RUNTIME_DIR` there is no socket: the program exits with
  an error, and dictation answers the diagnosis requests with a fixed notice (below). A shared directory such as `/tmp` is
  never used (a directory the program creates itself is private, mode 0700).
- Mode 0600 from the moment the socket exists. The program reads the peer credentials of every connection
  (`SO_PEERCRED`) and answers a connection of another uid with the fixed error
  `refused: dictate-diagnose serves only the user who runs it`, then closes it. Dictation reads the credentials of the
  program before it sends anything and sends nothing to a process of another uid.
- JSON lines: one request object per line (UTF-8), one reply object per request, in order. Before the reply of
  `diag_collect` and `diag_check` come `progress` lines (below); a client reads until the first line with `ok`. A connection
  may carry several requests. Each request line must be complete within two minutes, otherwise the connection is closed. At
  most 16 connections are served at a time; one more gets `busy: dictate-diagnose serves too many connections`. The two
  requests that end work, `diag_cancel` and `diag_clear`, are served beyond that limit: up to four more connections may send
  one line within two seconds; one of these two requests is carried out and answered, anything else gets the `busy` error.
- Line limit, the newline not counted: 64 KiB. A longer line gets `request too large`. A request that comes through
  dictation carries the field `config` (below); that field is not counted, so the line dictation accepted is accepted by
  the program too. `tests/daemon_diagnose.rs` pins the constants against each other.
- Reports, outputs of the probes, names of units and containers, the user's own words (`symptom`) and the answers of the
  model never reach a log (only ids of probes, states, sizes, counts, models and durations), also not with
  `DICTATE_LOG=debug`. The user's own words in a request are wiped when the request is done.
- State: `diagnose.json` in `$STATE_DIRECTORY` (the unit's `StateDirectory=dictate-diagnose`,
  `~/.local/state/dictate-diagnose`), mode 0600 in a folder of mode 0700, holds the id of the boot that was last checked
  for the hint and nothing else. Reports and answers live in memory only, at most 30 minutes from the collection. The time the machine is suspended counts (`CLOCK_BOOTTIME`): a report that is older than that is
  deleted within 15 seconds of the wake-up, without a request. The one
  other thing the program creates is the empty Docker client folder `$XDG_RUNTIME_DIR/dictate/diag-docker-config` (0500).

## Requests

Every reply has `ok`. With `"ok": false` it has `error`, a text for the user, and sometimes more fields (below). In
`diagnose.jsonl` an example is a sequence of steps on one connection: `files` are the files of the fixture system, `$URL`
stands for the address of the mock provider, `progress` lists the lines before the reply, and `ignore` names keys that are
left out on both sides before the comparison (seconds and milliseconds). `$TIME` in a report is the time of its collection.

| Request | Fields | Reply |
|---|---|---|
| `diag_plan` | optional `profile`, `unit`, `container` | without a profile `profiles` (each `name`, `label`, `description`, `needs_unit`); with one `profile`, `label`, `description` and `items` (each `index`, `label`, `probe` or null, `selected`, `network`). Starts no probe |
| `diag_units` | none | `units` (each `unit`, `user`): the failed units, to choose one for the profile `unit` |
| `diag_collect` | `profile`; optional `unit`, `container`, `skip` (indexes of `diag_plan`) | `progress` lines, then the preview |
| `diag_preview` | `id`; optional `deselected` (ids of the sections to leave out, `[]` for none), `symptom` (one line of the user, at most 300 characters, empty to remove it) | the preview |
| `diag_check` | `id`, `checks` (1 to 16 probes that the last answer proposed), optional `network` (the user confirmed probes that send packets) | `progress` lines, then the preview |
| `diag_send` | `id`, `preview` (the number of the preview the user has seen) | `answer` (`findings`, `checks`, `notes`), `restore`, `model`, `rounds`, `max_rounds` and more: **the only request that sends anything off the machine** |
| `diag_copy` | `id` | `text`, `bytes`, `preview`: exactly the text of the preview |
| `diag_boot_hint` | none | `show`, `reason` (`unclean`, `clean`, `already_checked`, `no_previous`, `unknown`, `busy`, `off`) |
| `diag_cancel` | `id` | nothing; ends the running collection or call of this session |
| `diag_clear` | optional `id` | nothing; deletes the session, with `id` only if that session is the current one (so the late clear of a closed window never deletes the report of the next one). It succeeds as well when there is nothing to delete, so it can be repeated |

Every request may carry `config` (below). The checks run before anything else: the line, the fields
(`diag_collect needs "profile"`, `bad request: "skip"[1] must be a non-negative integer`; the messages never quote a value),
the configuration, the switch. With `diagnose.enabled = false` every request gets `Diagnosis is off (Settings › Tools › Diagnosis)`
and an existing session is deleted; `diag_cancel` and `diag_clear` always answer `{"ok": true}`, also when the configuration
cannot be read or the request names another configuration file (`config`) than the program reads: they delete and never read, and `diag_boot_hint` answers `{"ok": true, "show": false, "reason": "off"}`. Any other `cmd` gets
`unknown request`; a line that is no JSON object gets a fixed error that names the position, never the content.

- **A progress line** is `{"progress": {...}}` with this one key: `phase` `start` (`id`, `index`, `total`, `probe`,
  `params`) and `end` (`id`, `index`, `total`, `probe`, `status`, `message`, `bytes`, `ms`).
- **The preview** has `id`, `preview` (its number), `profile`, `rounds`, `max_rounds`, `text` (exactly what `diag_send`
  would send and `diag_copy` returns), `bytes`, `budget`, `sections`, `redactions`, `placeholders`, `pseudonymize`,
  `symptom`, `max_symptom_chars`, `target` (`host`, `model`, `cloud`, `ready`, sometimes `problem`) and `expires_in_s`.
- There is one session. A new `diag_collect` ends the running one. Ids are not reused, also not after a restart of the
  program: an id of an earlier run gets the error of an unknown session. A client that hangs up during `diag_units`,
  `diag_collect`, `diag_check`, `diag_send` or `diag_boot_hint` cancels it, and the probes that run are killed; the reply of
  a cancelled request is `{"ok": false, "error": "Cancelled", "cancelled": true}`.

### What a request can make the program run

A request never carries a command, an argument or a path. It names a profile, or probes of the catalogue with typed
parameters (`crates/dictate-diagnose/src/probe.rs`); a name of a unit or container is a search term that is resolved against
the real list on this machine, and only an entry of that list reaches an argument, behind `--`. An unknown probe, an unknown
field and a value out of range are errors (`Check 1: ...`). The answer of the model goes through the same validation, and
`diag_check` runs only what the last answer proposed. Programs are started from fixed argv templates with absolute paths
under `/usr/bin`, without a shell, and only to read (`crates/dictate-diagnose/src/argv.rs`). Docker is asked over the local
socket only, with an empty `DOCKER_CONFIG` of the program's own.

### What leaves the machine

Only `diag_send`, and only the text of the preview whose number the request names. A number that is no longer current gets
`The report changed since the preview; check the preview again`, another server or model than the preview showed
`AI server changed; check the preview again`; nothing is sent in either case. The text is redacted and, unless
`diagnose.pseudonymize` is off, names are replaced by placeholders before the preview is shown; `restore` gives the places
in the prose of the answer where the panel may show the real name again.

## Configuration

The program reads, read-only and again for every request, two sections of the configuration files
([configuration.md](configuration.md) says which file holds which key; `~/.config/dictate/config.toml`, or
`dictate-diagnose serve --config PATH`; the names here are those of `config.toml`): `[diagnose]` and `[ai]` (read with
`dictate_ai::ai_from_value`, as the other programs read it). The defaults, bounds and messages are those of dictation
(`tests/diagnose_config_agreement.rs`). A file the program cannot read gives the error `configuration: <file>: <field>: <message>`; the messages
never quote a key, an endpoint or a value of the wrong type. The key is read from `api_key_file` for each call, by this
program only, and goes only to the provider.

Dictation and the program must read the same file:

- Without `DICTATE_DIAGNOSE_SOCKET`, dictation forwards only when its own configuration file is the default one (the program
  of the session reads that), and every forwarded request carries `config`, the absolute path of the daemon's file. The
  program compares it with the file it reads (the same file under another name counts as the same); if they differ it
  answers `{"ok": false, "error": "refused: dictate-diagnose reads another configuration file than the request names",
  "other_config": true}` without running or sending anything, and dictation answers with the notice of the other
  configuration file.
- With `DICTATE_DIAGNOSE_SOCKET`, the caller names an instance of its own: `dictate-diagnose serve --config FILE --socket
  PATH` together with `DICTATE_DIAGNOSE_SOCKET=PATH dictate daemon --config FILE`.

## The settings window

`dictate-diagnose settings [--config PATH]` replaces itself with the program `dictate-diagnose-settings`, which stands next to it,
because `dictate-diagnose` links no UI. It works as the window of `dictate-text` ([text.md](text.md#the-settings-window)), with
two pages:

- "Diagnosis" edits `diagnose.toml`: every key of `[diagnose]`, and the model of the diagnosis. The first save fills the file from
  the section of `config.toml`, which stays unchanged; until then nothing is written. The next request uses the new settings,
  nothing has to be told to `dictate-diagnose`. The names of the ping targets go to the model, their addresses never do; the
  page says so at the fields.
- "AI" edits the shared `ai.toml`. Its model list and its test go to `dictate-text`; without it only these two are missing.

## Dictation's side

- The dictation socket forwards the ten requests (transition release): it checks the request as before (line limit, fields),
  sends it to the program and answers with the program's reply unchanged, also on a subscriber connection. Before the reply
  of `diag_collect` and `diag_check` it passes on lines of the form `{"progress": {...}}` and nothing else; a line of any
  other shape ends the request with an error. If the client hangs up, dictation closes the connection to the program, and the
  program ends its probes or its call.
- It waits two seconds longer than the overlay's panel: 42 seconds for requests that run probes, 332 seconds for `diag_send`,
  17 seconds for the others. So the panel's own deadline ends first, and closing its connection cancels the work.
- Dictation runs no probe, holds no report and wipes the request it passes on.
- The session lives in the program, not in dictation. A forwarded `diag_clear` is not repeated by dictation; the panel and the
  overlay therefore send theirs directly (below). `dictate-diagnose.service` is part of `dictate.service`
  (`PartOf=`): stopping or restarting dictation ends the program and with it the report.
  An automatic restart after a crash of dictation does not (`RestartMode=direct`).
- A program started by hand (`serve --socket`) and ended by a signal does not wait for a running probe: the probe, a read-only
  program, ends by itself. Under the unit systemd ends it together with the program.
- When no reply comes, the reply is `{"ok": false, "error": <the text of the case>}`:
  - socket path missing: `the Linux diagnosis moved to the separate program dictate-diagnose; install it to use it
    (install its units as the README says, then: systemctl --user enable --now dictate-diagnose.socket)`
  - connection refused: `dictate-diagnose is installed but not running (systemctl --user restart dictate-diagnose.socket)`
  - no answer in time: `dictate-diagnose is installed but did not answer in time (unit dictate-diagnose.service)`
  - the socket belongs to another uid: `the socket of dictate-diagnose belongs to another user, nothing was sent (check
    DICTATE_DIAGNOSE_SOCKET)`
  - neither `DICTATE_DIAGNOSE_SOCKET` nor `XDG_RUNTIME_DIR`: `dictate-diagnose cannot be reached: XDG_RUNTIME_DIR is not set
    (start dictate in the user session, or set DICTATE_DIAGNOSE_SOCKET)`
  - another configuration file without `DICTATE_DIAGNOSE_SOCKET`: `dictate runs with another configuration file than
    dictate-diagnose reads (start dictate-diagnose serve --config FILE --socket PATH and set DICTATE_DIAGNOSE_SOCKET=PATH
    for dictate)`

## The window and the overlay

- **Start.** The key binding is `dictate-diagnose open`, which only relays to the overlay (`dictate-ui diagnose`); the overlay
  toggles or refuses (locked session), then launches `dictate-diagnose open --from-overlay` with a launch ticket on its stdin.
  That process replaces itself (`execv`, the process id stays) with `dictate-diagnose-panel` next to it. Any other form of
  `open` is refused with exit code 2.
- **The session on `ui.sock`** is that of the text actions ([actions.md](actions.md#the-panel-session-on-uisock)) with the kind
  `diagnose`. It may send `panel_open`, `shown`, `alive`, `copy`, `chosen` and `close`, and nothing else: it cannot read the
  selection, type, show a notice, hand over or take a recording, and it gets no history. `copy` and `chosen` need a window that
  the overlay has verified (`shown`). `alive` has no effect but that the session does not count as idle: a user may read a report
  for longer than the 15 minutes after which a silent session ends. The reply to `panel_open` carries the preset of a handoff
  of the palette (`handoff`, `profile`, `unit`, `container`: search terms, never logged).
- **`copy`** carries the text of `diag_copy` from the panel to the overlay, which owns the clipboard. The panel program neither
  reads nor writes the clipboard or the selection, starts no program and reads no file.
- **The end of a report.** The panel sends `diag_clear` to this program when it closes, whatever the reason, and repeats it for up
  to 60 seconds until it is confirmed; its process lives on without a window until then. The overlay sends one as well when
  the session of the panel ends (also when the panel was killed), when the screen locks, and when the overlay starts, and
  repeats it for up to 31 minutes, longer than a report can live; it stops when the program confirms, when no program is
  behind the socket (then there is no report), or when a new window of the diagnosis is admitted. When the overlay ends it
  tries once.
- `diag_boot_hint` is asked by the overlay after its start, directly at this socket, which starts the service. While the program
  is not there or is busy the question is repeated, four times at most; without the program there is no hint and no error.

## The old state file

Before this release `diagnose.json` lay in dictation's state folder (`~/.local/state/dictate/diagnose.json`). It is not
moved: it only holds the id of one boot, and the file it leaves behind is never read again and may be deleted. The one
effect is that the hint after an unclean end of the previous boot can appear once more in the session of the update.
