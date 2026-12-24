# Interface: dictation and `dictate-palette`

`dictate-palette` is the separate program behind the command palette (phase 1, block 10b of
`PLAN-phase-1-core-split.md`): it resolves what the user typed against the windows, workspaces, applications, projects
and settings of the session, asks a model when the local resolving finds nothing, and counts what the user chose
(frecency). The palette's window, `dictate-palette-panel` (block 10c-2), talks to the program's socket directly for
`pal_resolve`, `pal_ask` and `pal_chosen`, as the overlay does for the `pal_chosen` of a handoff, and so does [the settings window](#the-settings-window)
for `pal_sources_refresh` and `pal_frecency_clear`. During the transition release dictation still forwards all five. The overlay serves the palette window's session on `ui.sock` ([below](#the-panel-session-on-uisock)).
The example lines are in [palette.jsonl](palette.jsonl),
and both sides test against them: `crates/dictate-palette/src/server/tests.rs` runs every example against the program
(and a mock provider for the AI path), `tests/daemon_palette.rs` runs the same examples through dictation's forward.

## Socket

- Path: `$XDG_RUNTIME_DIR/dictate-palette.sock`; `DICTATE_PALETTE_SOCKET` overrides it on both sides (tests, a second
  instance). The socket unit `dictate-palette.socket` listens there and starts `dictate-palette.service` on the first
  connection; without socket activation the program binds the path itself (`dictate-palette serve --socket PATH`).
  Without `DICTATE_PALETTE_SOCKET` and without an absolute `XDG_RUNTIME_DIR` there is no socket: the program exits with
  an error, and dictation answers the palette requests with a fixed notice (below). A shared directory such as `/tmp` is
  never used (a directory the program creates itself is private, mode 0700).
- Mode 0600 from the moment the socket exists. The program reads the peer credentials of every connection
  (`SO_PEERCRED`) and answers a connection of another uid with the fixed error
  `refused: dictate-palette serves only the user who runs it`, then closes it. Dictation reads the credentials of the
  program before it sends anything and sends nothing to a process of another uid.
- JSON lines: one request object per line (UTF-8), one reply object per request, in order. A connection may carry several
  requests. Each request line must be complete within two minutes, otherwise the connection is closed. At most 16
  connections are served at a time; one more gets `busy: dictate-palette serves too many connections`.
- Line limits, the newline not counted: 512 KiB for `pal_resolve` and `pal_ask` (the input, the context with the window
  titles and the session's environment), 64 KiB for the other requests. A longer line gets `request too large`. A
  request that comes through dictation carries the field `config` (below); that field is not counted, so the line
  dictation accepted is accepted by the program too. The constants are pinned against each other by
  `tests/daemon_palette.rs`.
- Input, context, window titles, project names, clipboard, answers of the model and the choices never reach a log (only
  names of intents, counts, models and durations), also not with `DICTATE_LOG=debug`. The program wipes every string of
  a request when the request is done. Log lines of the socket server come under the target `dictate_socket`, the
  requests under `dictate_palette`.
- State: the counts of the frecency are `frecency.json` in `$STATE_DIRECTORY` (the unit's `StateDirectory=dictate-palette`,
  `~/.local/state/dictate-palette`), mode 0600 in a folder of mode 0700. The program writes nothing else and nothing
  elsewhere. Until the first start of this release the counts lay in dictation's folder; see "Moving the counts".

## Requests

Every reply has `ok`. With `"ok": false` it has `error`, a text for the user, and sometimes more fields (below). In
`palette.jsonl` an example is a sequence of steps on one connection; `$URL` stands for the address of the mock provider.
An example may name `ignore`, keys that are left out on both sides before the comparison (the scores).

| Request | Fields | Reply |
|---|---|---|
| `pal_resolve` | `input` (may be empty); optional `context` (an object: the niri `workspaces`, `windows` and `focus`), `path`, `desktop`, `data_dirs`, `data_home` (the session's environment, to find applications and programs), `config` | `candidates` (each `class`, `display`, `detail`, `intent`, `target`, `target_id`, `score`), `confident`, `web_search_url`, `terminal`, `project_command`, `clipboard_command`, `emoji_command` |
| `pal_ask` | as `pal_resolve` | `intent` (the validated intent the model chose) and `candidates` as above, plus the preferences. Only the input goes to the model, never the context |
| `pal_chosen` | `intent`, `target_id` (never trimmed: it must equal what was offered), optional `config` | `recorded` |
| `pal_sources_refresh` | optional `config` | nothing |
| `pal_frecency_clear` | optional `config` | nothing |

- The checks run before anything else: the line, the fields (`pal_resolve needs "input" (a string, may be empty)`,
  `pal_resolve "context" must be an object`, `pal_chosen needs "intent"`, `pal_chosen needs "target_id"`), a switched-off
  palette (`The command palette is off (Settings › Tools › Command palette)` for every request), the configuration. Any other `cmd` gets
  `unknown request`; a line that is no JSON object gets a fixed error that names the position, never the content.
- `pal_ask` checks the context and the environment first (no model call for an invalid request), blocks an input with a
  secret when the model is in the cloud (`Blocked: ...` with the field `secret`, the kinds found), and cancels the call
  when the client hangs up (`{"ok": false, "error": "Cancelled", "cancelled": true}`). Errors of the provider never quote
  it (`AI error: HTTP 404 (model or address not found)`). The waiting time is `palette.timeout_ms` (1 to 60 seconds).
- `pal_chosen` counts only what the program offered itself before (the candidates of the last `pal_resolve` or `pal_ask`):
  an unknown intent (`Unknown intent "<name>"`), a target that was not offered, and a free text are refused.

## Configuration

The program reads, read-only and again for every request, these keys of the configuration files
([configuration.md](configuration.md) says which file holds which key; `~/.config/dictate/config.toml`, or
`dictate-palette serve --config PATH`; the names here are those of `config.toml`): the section `[palette]`, the section `[ai]`
(read with `dictate_ai::ai_from_value`, as `dictate-text` and `dictate-actions` read it) and `diagnose.enabled`. The
defaults, bounds and messages are those of dictation (`tests/palette_config_agreement.rs`). A file the program cannot read gives the error
`configuration: <file>: <field>: <message>`; the messages never quote a key, an endpoint or a value of the wrong type. The
key is read from `api_key_file` for each call, by this program only, and goes only to the provider.

Dictation and the program must read the same file:

- Without `DICTATE_PALETTE_SOCKET`, dictation forwards only when its own configuration file is the default one (the program
  of the session reads that), and every forwarded request carries `config`, the absolute path of the daemon's file. The
  program compares it with the file it reads (the same file under another name counts as the same); if they differ it
  answers `{"ok": false, "error": "refused: dictate-palette reads another configuration file than the request names",
  "other_config": true}` without reading or sending anything, and dictation answers with the notice of the other
  configuration file.
- With `DICTATE_PALETTE_SOCKET`, the caller names an instance of its own: `dictate-palette serve --config FILE --socket
  PATH` together with `DICTATE_PALETTE_SOCKET=PATH dictate daemon --config FILE`.

## The settings window

`dictate-palette settings [--config PATH]` replaces itself with the program `dictate-palette-settings`, which stands next to it,
because `dictate-palette` links no UI. It works as the window of `dictate-text` ([text.md](text.md#the-settings-window)), with
two pages:

- "Palette" edits `palette.toml`: every key of `[palette]`, and the model of the palette. The first save fills the file from
  the section of `config.toml`, which stays unchanged; until then nothing is written. The next request of the panel uses the
  new settings.
- "AI" edits the shared `ai.toml`. Its model list and its test go to `dictate-text`; without it only these two are missing.

"Rescan apps and projects" and "Clear history" send `pal_sources_refresh` and `pal_frecency_clear` to the program's socket, with
`config`, the absolute path of the file that the window edits. If the program reads another file, it refuses, and the window
says so. With `DICTATE_PALETTE_SOCKET` the caller has chosen the instance, and `config` is left out. Both buttons wait until a palette that is switched on has been saved.

Questions to the palette and "Explain clipboard" are answered by `dictate-actions`. As long as there is no `palette.toml` they
use the model of the palette, afterwards the one of the text actions (D7). The page names the one that applies.

## Dictation's side

- The dictation socket forwards `pal_resolve`, `pal_ask`, `pal_chosen`, `pal_sources_refresh` and `pal_frecency_clear`
  (transition release): it checks the request as before (line limits, fields), sends it to the program and answers with the
  program's reply unchanged, also on a subscriber connection. If the client hangs up during `pal_ask`, dictation closes
  the connection to the program, and the program cancels its call. It waits for the reply of `pal_ask` up to the upper
  bound of `palette.timeout_ms` plus two seconds, for the others ten seconds.
- Dictation wipes the request it holds on every way out of the forward (both target paths, an error, a panic of the
  relay); the line that goes to the program is written from a buffer of exactly its size.
- When no reply comes, the reply is `{"ok": false, "error": <the text of the case>}`:
  - socket path missing: `the command palette moved to the separate program dictate-palette; install it to use it
    (install its units as the README says, then: systemctl --user enable --now dictate-palette.socket)`
  - connection refused: `dictate-palette is installed but not running (systemctl --user restart dictate-palette.socket)`
  - no answer in time: `dictate-palette is installed but did not answer in time (unit dictate-palette.service)`
  - the socket belongs to another uid: `the socket of dictate-palette belongs to another user, nothing was sent (check
    DICTATE_PALETTE_SOCKET)`
  - neither `DICTATE_PALETTE_SOCKET` nor `XDG_RUNTIME_DIR`: `dictate-palette cannot be reached: XDG_RUNTIME_DIR is not
    set (start dictate in the user session, or set DICTATE_PALETTE_SOCKET)`
  - another configuration file without `DICTATE_PALETTE_SOCKET`: `dictate runs with another configuration file than
    dictate-palette reads (start dictate-palette serve --config FILE --socket PATH and set DICTATE_PALETTE_SOCKET=PATH
    for dictate)`

## Moving the counts

Before this release the frecency lay in dictation's state folder (`~/.local/state/dictate/frecency.json`, older still in
`palette.json`, the name of the colour file, which the program recognises by its content). The daemon of dictation moves
it once at its start (`src/frecency_migration.rs`); the palette program never reads dictation's folder (its unit cannot
see it: `InaccessiblePaths=-%S/dictate`).

- Only a file recognised by its content is touched: a JSON object with exactly the keys `version` (a number) and
  `entries` (an object). It is opened without following a link (`O_NOFOLLOW`), must be a regular file, and the emptying
  acts on the same inode that was read.
- The daemon only creates files in the palette's folder (`create_new`, mode 0600), and makes the folder itself with mode
  0700 if it is missing. It never reads, parses, changes the mode of or follows anything there, and removes only the
  temporary name it created itself (after the hard link). The palette program, never the daemon, removes the leftovers of
  its own writer there: regular files named `.frecency.json.tmp-<digits>-<digits>` that are older than a minute, when it
  opens the counts and when they are cleared (a link, a folder or any other name is left alone). "The target exists" means that the hard link to the target failed
  with `AlreadyExists` (a taken temporary name is no target: the next name is tried, and if all are taken the migration fails
  and the old copy stays), never a check of the path beforehand.
- Order: create the target, fsync the folder (a failure ends the migration with the old copy whole), then empty the old copy; a crash between the two leaves both, and the next
  start finds the target and only empties the old copy. The target wins and nothing is merged: counts the palette wrote
  before the move are kept, the old ones are dropped. A recognised old copy is emptied anyway; the old `frecency.json`
  is removed, the colour file `palette.json` is only emptied, never removed.
- A failure is a warning in the log and never stops the daemon.

## The panel session on `ui.sock`

The palette's window is a separate program (block 10c-2) that runs on the overlay's control socket `ui.sock` as a panel
session of kind `palette`; the session, the ticket, the sockets and the rules of one panel at a time are those of the text
actions ([actions.md](actions.md#the-panel-session-on-uisock)). The differences:

- The overlay launches `dictate-palette open --from-overlay` (with `--fake-programs DIR` when the overlay runs with it) and gives
  the program a ticket of kind `palette` on its stdin. A ticket opens only the kind of session it was issued for: with an
  actions ticket `panel_open` of kind `palette` gets `no panel session`, and the other way round.
- One check decides which requests a kind may send, before anything else is looked at. `palette` may send `panel_open`,
  `shown`, `leaving`, `voice_cancel`, `notice`, `handoff` and `close`; it can never `read`, `replace` or `copy` (the palette
  has no text of the user's) and has no `chosen` and no `settings`. `actions` may send none of the palette's requests. A
  request that the kind may not send gets `this request is not allowed in this kind of session`; nothing changes.
- The palette does not read the selection, so the focus check that the text actions get with `read` is the palette's `shown`.

| Request | Fields | Reply |
|---|---|---|
| `shown` | none; sent after the window is presented | `history`: the inputs of the earlier windows that the overlay remembers, oldest first, at most 50 of at most 1000 characters each (empty at first). The overlay checks over niri (up to three seconds) that the focused window is the panel window of the session's process; otherwise `The panel window does not have the focus` and the panel may ask again. A session whose window is not verified within ten seconds of its `panel_open` (the launch ticket itself expires ten seconds after the launch) is closed with `no_window` |
| `leaving` | optional `text`: the input line of the command that was chosen | nothing. The panel's window is gone (hidden for a command, vanishing, closing, or its focus is lost): the overlay stops pushing voice events, cancels the palette's recording and frees the text output at once, although the session stays open until the panel closes it (a command may take seconds). A dictation that starts meanwhile goes to the focused window, and the end of the session frees nothing a second time. The shortcuts of the palette, the text actions and the diagnosis end such a session and open their own panel. The `text` goes into the history (below), once per session and only from a verified window; a vanishing window sends a plain `leaving` first and one more with only the `text` when the command starts. Any other second `leaving` is refused as `the panel is leaving already`; a `text` that is empty, has a control character or exceeds 1000 characters is refused as `the input is not valid` |
| `voice_cancel` | none | nothing. Cancels the palette's recording (Esc while recording) |
| `notice` | `text` (at most 300 characters, no control character), optional `error` | nothing. The overlay shows the text as a notice. Needs a shown window |
| `handoff` | `handoff` (`ask`, `text_action`, `explain_clipboard`, `diagnose`), `target_id` (for the deferred `pal_chosen`), optional `window` and `app` (the window that had the focus before the palette opened), and `question` (`ask`), `action` (`text_action`, one of the built-in actions), `profile`, `unit`, `container` (`diagnose`, the profile one of the diagnosis profiles) | nothing. Needs a shown window. The palette session ends in the same step (the connection is closed after the reply, and the recording is cancelled) and the overlay opens the other panel at once, the text actions or the diagnosis, both through the same ticketed launch. When that panel reports success, the overlay sends `pal_chosen` for `target_id` straight to this program's socket (`DICTATE_PALETTE_SOCKET`, else `$XDG_RUNTIME_DIR/dictate-palette.sock`, the uid of the other end checked). It is forgotten when that panel closes without success, and on lock |

**Recordings while the window opens.** From the launch of the window until the overlay has verified it (`shown` answered) the
hold-to-talk and toggle shortcuts only stop, in every state of the daemon: they send a plain `stop` behind whatever went
out before, which never starts a recording, takes back a start that still waits at the daemon (a recording that is still
finalizing keeps a waiting start as `pending_start`; a slow first start may answer late) and ends a hold or a latch without
starting any polling of the keys. No clock or event decides whether an earlier start is done, so a late answer, a late
state event or a late sample of the keys cannot bring one back. When nothing is known to run (idle, finalizing, error) the
user also sees `Command palette is not ready yet`.

**Commands after a revocation.** The panel runs a command only after `shown` was answered, and every side effect of the command
(a niri action, a program start, a short run) is refused as `The command palette was closed` once the session is gone: the
overlay ended it, a refused window check, or any refusal of `leaving` or `voice_cancel`. This holds for the step after a wait
(the `pal_chosen` of a logout, the reading of the volume) as well as for commands that wait in the queue. The connect to niri is bounded (one deadline for connect, write and the read of the reply) and watches the revocation, and so does the wait for the reply: a revocation
that arrives while the connect waits sends nothing, and the write checks it before every slice. Actions that niri has
taken already are not taken back. A real loss of the focus or a close request before any command was chosen hangs up at once;
with a command in flight the window hides on purpose and the result is still delivered.

**Dictation while a screenshot starts.** The window of a screen or area screenshot reports `leaving` as soon as it turns
transparent, so the voice mapping and the output block are free at once, but the transparent window keeps the focus until
niri has taken the shot (a frame, then up to two seconds). A dictation whose output falls into that moment is refused by the
`app_id` of the focused window (the panels of the text actions, the palette and the diagnosis share it), never typed into the panel; the user sees `a dictate panel has
the focus, text not written. Paste last pastes it`, and the text stays in the memory of `paste-last`. The output is not retried
after the focus has moved on.

**The history of the inputs.** The window is a new program at every opening, so the overlay, which lives on, keeps the
last 50 inputs of the palette's windows, in memory only: never written to a file, never in `history.rs`, never in a log, and
overwritten when an entry leaves or the overlay ends. It stays through a lock, as the single palette of the overlay did
before the window became a program. It gives them to a palette session in the reply to its verified `shown`, and takes the
input of a chosen command from `leaving` (an equal older entry moves up). Only a session of the palette gets or adds them: the
text actions and the diagnosis never, the palette service never, and no request reads them without a verified window. Nothing
that is typed but not chosen is kept (a draft, a closed or refused window, a screenshot that is cancelled before it starts).

- Voice. While the session is open and the panel is not leaving, the palette takes the recording of the user's hold-to-talk
  shortcut. The overlay pushes these event lines (no reply, at any time between replies; a client must not take one for
  the reply of a request): `{"event":"voice_state","state":"loading"|"listening"|"finalizing"|"idle"}`,
  `{"event":"voice_partial","stable":…,"tail":…}`, `{"event":"voice_level","level":0..1}` and `{"event":"voice_final","text":…}`
  (the text is empty if the recording was cancelled; it replaces the input line and never runs anything). The queue of
  events is bounded: the running text and the level are dropped while the panel does not read. Every way out of the
  session (`close`, hang-up, idle, lock, another panel, the opening deadline, a handoff) and `leaving` cancel the recording
  and discard its final text. The texts are wiped after they are written, and never logged.
- The examples with `"socket": "ui.sock"` in [palette.jsonl](palette.jsonl) are run against the overlay's server by the
  tests of `dictate-ui` (`panel_link/tests.rs`); the tests of the program and of dictation's forward skip them. A step
  `{"push": EVENT}` makes the overlay push `EVENT` and expects exactly that line.

## The window of the palette (`dictate-palette-panel`)

- **Start.** The key binding is `dictate-palette open`, which only relays to the overlay (`dictate-ui palette`); the
  overlay launches `dictate-palette open --from-overlay [--fake-programs DIR]`, which replaces itself (`execv`, the process
  id stays) with `dictate-palette-panel` next to it. Any other form of `open` is refused with exit code 2.
- **Order.** The panel reads its ticket from stdin, asks niri for the focused window and the context (windows and
  workspaces) while its own window is not mapped, builds the window hidden, sends `panel_open`, presents the window after
  the admission and sends `shown`. A panel that loses the focus, or is asked to close, sends `leaving` first and then ends
  its session.
- **Where the program is.** One resolver for the daemon, the overlay and the panel (`dictate_socket::client`): the
  override `DICTATE_PALETTE_SOCKET` must be an absolute path (a relative one is refused with
  `DICTATE_PALETTE_SOCKET is not an absolute path`, and nothing is sent), else `$XDG_RUNTIME_DIR/dictate-palette.sock`. A request
  to the program of the session carries `config` (the file that the caller uses, `~/.config/dictate/config.toml` by
  default), and the program refuses another one; a program that an override named reads its own file. A reply is read up to
  4 MiB and until one deadline; the uid of the process behind the socket is checked before anything is sent.
- **The argv of a desktop entry is trusted.** The reply of `pal_resolve` carries the launch command of an application
  (`target.argv`, from the `Exec` line of its desktop entry). The panel runs it and cannot check it: it reads no desktop
  entry and no file (`deny-src std::fs` in `scripts/deps-policy.txt`), so the program is trusted for that argv, as it is for
  the target of every other intent. What the panel does with it is fixed and tested (`the_argv_of_the_palette_is_run_as_given_and_never_interpreted`):
  `argv[0]` is resolved through the session's search path only (`dictate_gtk_kit::programs`: a name or an absolute path, never
  `./x` or `a/../b`) into an absolute executable; every other element stays one element, never joined, quoted or expanded; no
  shell is started and nothing becomes `-c`. A program that is a shell and sits in the search path runs like any other
  program; the residual risk is that a compromised `dictate-palette` can name one.
- **The meta of `panel_open`.** The reply to a palette session carries `lock_off` and no `source`: the palette reads no text.
- **Frecency.** `pal_frecency_clear` leaves an empty document `{"version":1,"entries":{}}` in the palette's folder
  and does not remove the file, so the migration of the daemon (which moves an old copy only where the target is missing)
  cannot bring an old history back. A first write with no file creates it without replacing anything (`write_new`); if the
  migration won in the meantime, its counts are loaded and the choice is added to them. A link in the place of the file is
  not followed when it is read (`O_NOFOLLOW`): the history starts empty and the next write replaces the link.
