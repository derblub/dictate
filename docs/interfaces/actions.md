# Interface: dictation and `dictate-actions`

`dictate-actions` is the separate program of the text actions (phase 1, block 9 of `PLAN-phase-1-core-split.md`,
decision D1): a client grabs a text (the selection, or from the command palette the clipboard or a question), gets the
actions with a preview of the AI target, runs one, and fetches its result. The panel uses the action socket directly.
During the transition release the dictation socket still forwards the five requests for existing clients.
The example lines are in [actions.jsonl](actions.jsonl), and both sides test against them:
`crates/dictate-actions/src/server/tests.rs` runs every example against the program and a mock provider,
`tests/daemon_actions.rs` runs the same examples through dictation's forward.

## Socket

- Path: `$XDG_RUNTIME_DIR/dictate-actions.sock`; `DICTATE_ACTIONS_SOCKET` overrides it on both sides (tests, a second
  instance). The socket unit `dictate-actions.socket` listens there and starts `dictate-actions.service` on the first
  connection; without socket activation the program binds the path itself (`dictate-actions serve --socket PATH`).
  Without `DICTATE_ACTIONS_SOCKET` and without an absolute `XDG_RUNTIME_DIR` there is no socket: the program exits with
  an error, and dictation answers the text actions with a fixed notice (below). A shared directory such as `/tmp` is
  never used: a path the program binds itself must lie in a directory that the user owns with mode 0700 (created so if
  missing; only that directory is checked, not the ones above it), as for the other sockets of dictate.
- Mode 0600 from the moment the socket exists. The program reads the peer credentials of every connection
  (`SO_PEERCRED`) and answers a connection of another uid with the fixed error
  `refused: dictate-actions serves only the user who runs it`, then closes it. Dictation reads the credentials of the
  program before it sends anything and sends nothing to a process of another uid.
- Binding the path itself, the program takes a lock file next to the socket (`<path>.lock`), replaces a stale socket,
  but never a socket that someone listens on (the one of `dictate-actions.socket`) and never a file that is not a
  socket.
- JSON lines: one request object per line (UTF-8, at most 1 MiB), one reply object per request, in order; before the
  reply of an answering `act_run` come `{"delta": "..."}` lines (below). A connection may carry several requests. Each
  request line must be complete within two minutes from the moment the program waits for it, otherwise the connection
  is closed. At most 16 connections are served at a time; one more gets
  `busy: dictate-actions serves too many connections` and is closed (a connection of another user gets the refusal
  instead, its uid is checked first).
- Texts (the selection, the clipboard, a question, an answer) cross the interface only over the socket: never as an
  argument, an environment variable or a file. Neither side writes them to a log (only sizes, kinds, names of actions
  and durations), also not with `DICTATE_DEBUG` or `DICTATE_LOG=debug`. The program wipes them after use. Log lines of
  the socket server come under the target `dictate_socket`, the requests under `dictate_actions`:
  `DICTATE_LOG=dictate_actions=debug,dictate_socket=debug` shows both.

## Requests

Every reply has `ok`. With `"ok": false` it has `error`, a text for the user, and sometimes more fields (below); with
`"ok": true` the fields below. In `actions.jsonl` an example is a sequence of steps on one connection; `$ID` stands for
the `id` of the last `act_grab`, `$CONFIG` for the file the program reads, `$URL` for the address of the mock provider,
`$SECRET` for an invented password assignment of 20 characters (`password: ` and a word; the tests put it together at
run time, so that no secret scanner of the repository reports the example).

| Request | Fields | Reply |
|---|---|---|
| `act_grab` | `text`; optional `app` (the `app_id` of the focused window), `source` (`selection`, the default; `clipboard` or `question` from the command palette), `config` | `id`, `source`, `chars`, `lines`, `target` (`host`, `model`, `cloud`), `secret` (kinds found), `blocked`, `replace_ok`, `actions` (each `key`, `name`, `label`, `output`, `allowed`, `model`) |
| `act_run` | `id`, `action` (a `name` of the grab's `actions`), optional `config` | `text`, `output` (`answer` or `replace`), `truncated`; optional `note` (a refined prompt longer than aimed for) and `diff` (`[op, piece]` with `=`, `-`, `+`; only for Rephrase and the AI modes other than translation, and only while at most half of the words change) |
| `act_cancel` | `id`, optional `config` | nothing (idempotent) |
| `act_result` | `id`, optional `config` | `text`, `output`, `truncated`, `action` |
| `act_clear` | optional `config`, optional `id` on the service socket | nothing. With an ID only that selection is cleared, so a late close cannot clear the next panel. Lock clears unconditionally |

- One session: `act_grab` replaces the previous one completely (a running call is cancelled, text and result are
  cleared). Ids count up, so an old id never reaches the new session. A session expires five minutes after its last
  use, never during a call.
- `act_grab` sends nothing. It checks the switch (`features.actions` for the selection, `palette.enabled` for the
  palette's sources), the size (`actions.max_chars`), the AI target and the secret filter: a secret blocks a cloud
  target (and with `actions.secrets = "block"` every target for a selection); a blocked text is not kept at all. For the
  clipboard this reply is the preview: its text goes to the provider only with `act_run`, after the user confirmed in
  the panel. `replace_ok` is false in a terminal (`actions.terminal_classes`) and for the palette's sources.
- `act_run` repeats the checks against the settings of the moment: a changed AI target since the grab gives
  `AI server changed, select again`, a block gives `Blocked: ...` with the field `secret`, a size above the limit the
  field `field` (`actions.max_chars`). Answering actions stream: `{"delta": "..."}` lines with pieces of the answer
  (at most one line per 50 ms), whose concatenation is the `text` of the reply. AI modes (`mode:<name>`) do not stream:
  their text is checked as a whole. A second `act_run` or an `act_cancel` cancels a running call, whose reply is then
  `{"ok": false, "error": "Cancelled", "cancelled": true}`. Errors of the provider never quote it (`AI error: HTTP 404
  (model or address not found)`, `AI timeout after 30 s`).
- Cancel: if the client closes the connection while a provider call runs, the program cancels the call.
- Any other `cmd` gets `unknown request`; a missing field gets `<cmd> needs "<field>"`; an unknown `source` gets
  `act_grab "source" must be "selection", "clipboard" or "question"`; a line that is no JSON object gets a fixed error
  that names the position, never the content.

## Configuration

The program reads, read-only and again for every request, these keys of the configuration files
([configuration.md](configuration.md) says which file holds which key; `~/.config/dictate/config.toml`, or
`dictate-actions serve --config PATH`; the names here are those of `config.toml`): the section `[actions]`, the
switch `features.actions`, the language of dictation `language` (the default answer language), `palette.enabled`,
`palette.model` (once `palette.toml` exists, the palette's two sources use the model of the text actions instead) and the
section `[ai]`. `[ai]` is read with the same function as `dictate-text` reads it
(`dictate_ai::ai_from_value`: the file form of the modes, the checks of the section); for the other keys the defaults,
bounds and messages are those of dictation (`tests/actions_config_agreement.rs` reads sample files with both). `dictate-actions settings` changes the settings (see [The settings window](#the-settings-window)); dictation writes only the
switch and the section of a `config.toml` that already has them, unchanged. A file the program
cannot read gives the error `configuration: <file>: <field>: <message>`; the messages never quote a key, an endpoint or
a value of the wrong type. The key is read from `api_key_file` for each call, by this program only, and goes only to
the provider.

Because the program reads the file itself, two edits by hand behave differently from the daemon, which reads it only
at start and on `reload`: a file made invalid by hand leaves the daemon on its old configuration after `reload`, while
every text action answers `configuration: …` until the file is fixed; and a hand edit of `[actions]` takes effect at the
next request. The service enforces the configured timeout. The panel waits up to 125 seconds for a run
(the maximum setting plus five seconds).
The settings window has neither effect: it checks like the program and replaces `actions.toml` in one step.

Dictation and the program must read the same file, as for `dictate-text`:

- Without `DICTATE_ACTIONS_SOCKET`, dictation forwards only when its own configuration file is the default one (the
  program of the session reads that), and every forwarded request carries `config`, the absolute path of the daemon's
  file. The program compares it with the file it reads; if they differ it answers
  `{"ok": false, "error": "refused: dictate-actions reads another configuration file than the request names",
  "other_config": true}` without keeping or sending anything, and dictation answers with the notice of the other
  configuration file.
- With `DICTATE_ACTIONS_SOCKET`, the caller names an instance of its own: `dictate-actions serve --config FILE --socket
  PATH` together with `DICTATE_ACTIONS_SOCKET=PATH dictate daemon --config FILE`.

## The settings window

`dictate-actions settings [--config PATH]` replaces itself with the program `dictate-actions-settings`, which stands next to it,
because `dictate-actions` links no UI. It works as the window of `dictate-text` ([text.md](text.md#the-settings-window)), with
two pages:

- "Text actions" edits `actions.toml`: the switch, the model of the actions and every other key of `[actions]` but
  `terminal_classes`, which belongs to dictation. The first save fills the file from the section of `config.toml`, which stays
  unchanged; until then nothing is written. The next request of the panel uses the new settings, nothing has to be told to
  `dictate-actions`.
- "AI" edits the shared `ai.toml`. Its model list and its test go to `dictate-text`; without it only these two are missing.

## Dictation's side

- The dictation socket forwards `act_grab`, `act_run`, `act_cancel`, `act_result` and `act_clear` (transition release,
  plan section 2.4 and D5): it checks the request as before (line limits, fields), sends it to the program, relays the
  `delta` lines as they come (also on a subscriber connection, between the events) and answers with the program's reply
  unchanged. If the client hangs up, dictation closes the connection to the program, and the program cancels its call.
  It waits for the reply of `act_run` up to the upper bound of `actions.timeout_ms` plus two seconds, for the others ten
  seconds.
- When no reply comes, the reply is `{"ok": false, "error": <the text of the case>}` (plan section 2.4):
  - socket path missing: `text actions moved to the separate program dictate-actions; install it to use them (install
    its units as the README says, then: systemctl --user enable --now dictate-actions.socket)`
  - connection refused: `dictate-actions is installed but not running (systemctl --user restart dictate-actions.socket)`
  - no answer in time: `dictate-actions is installed but did not answer in time (unit dictate-actions.service)`
  - the socket belongs to another uid: `the socket of dictate-actions belongs to another user, nothing was sent (check
    DICTATE_ACTIONS_SOCKET)`
  - neither `DICTATE_ACTIONS_SOCKET` nor `XDG_RUNTIME_DIR`: `dictate-actions cannot be reached: XDG_RUNTIME_DIR is not
    set (start dictate in the user session, or set DICTATE_ACTIONS_SOCKET)`
  - another configuration file without `DICTATE_ACTIONS_SOCKET`: `dictate runs with another configuration file than
    dictate-actions reads (start dictate-actions serve --config FILE --socket PATH and set DICTATE_ACTIONS_SOCKET=PATH
    for dictate)`

## The panel session on `ui.sock`

The shortcut runs `dictate-actions open`. It relays the existing `dictate-ui actions` command, so the overlay
can close another panel or refuse the shortcut while locked. The overlay starts the adjacent `dictate-actions open
--from-overlay` with a private stdin pipe. This process replaces itself with its sibling `dictate-actions-panel`
and keeps its PID. Both executables must be installed beside the overlay. The child inherits the overlay's sandbox.
It has no provider client and uses no Wayland data control. The overlay reads PRIMARY and handles Copy and Replace. Only
after a Replace that did not surely write the text, when the overlay is gone or cannot copy, does the panel put its own
result into CLIPBOARD, through GTK; it reads neither selection. Its process then stays without a window until something
else is copied, because on Wayland the program that copied serves the text.
With a separate service, set `DICTATE_ACTIONS_SOCKET` for the overlay as well as the daemon.

The wire types and the panel's client are `dictate_socket::panel`; the
overlay's side is `crates/dictate-ui/src/panel_link.rs` (automaton) and `crates/dictate-ui/src/bin/dictate-ui/panel_link.rs`
(server). The examples with `"socket": "ui.sock"` in [actions.jsonl](actions.jsonl) are run against the overlay's
server by its tests (`panel_link/tests.rs`); the tests of the program and of dictation's forward skip them.

- Path: `$DICTATE_UI_SOCKET`, else `$XDG_RUNTIME_DIR/dictate/ui.sock` (mode 0600 in a private directory), the socket of
  the shortcuts. The overlay checks the uid of every connection first; another uid gets the line
  `error refused: dictate serves only the user who runs it` and nothing is read from it.
- For every launch the overlay writes a fresh 32-byte random secret encoded as 64 hex digits to the pipe.
  The panel constructs its GTK window before sending `panel_open`, then presents it only after acceptance.
  The overlay checks both the secret and the connecting PID against the pending launch **before** changing panel
  state. The secret expires after ten seconds and is consumed once. A shortcut or lock discards the pending launch.
  A missing or invalid ticket gets `no panel session` and cannot displace another session.
- The first line is limited to 1024 bytes including newline. Further lines may be up to 1 MiB. Wait for the
  open reply before sending requests. Each request uses this same connection and receives one JSON line in order.
  No other connection can use a session number to read or type. Both peers verify uid before sending user data.
- The overlay blocks dictation from acceptance until the panel closes or its Replace is accepted (and again if that fails), independently of
  niri. It sends `{"event":"closed","reason":R}` on lock or sleep (`locked`), a panel shortcut (`another_panel`),
  fifteen idle minutes (`idle`), or ten seconds without a successful window check (`no_window`). Even a stream of
  requests cannot extend the window deadline. The panel hides and closes the session on focus loss, except from a
  Replace on (see "The end of a Replace"). Hang-up
  ends it too. Session operations run off the GTK thread.
- The client (`dictate_socket::panel::Link`) waits at most 25 s for a reply (`REPLY_WAIT`). The slowest reply is `read`:
  the window check asks niri until 3 s have passed and its last question may take 2 x 1.5 s more (write and read timeout)
  plus the 0.1 s pause, the text output then gets 10 s to start the read, and the read takes up to 2 s (the timeout of
  the selection): 18.1 s, and 5 s of reserve for the Wayland round trip of the output thread, which no timeout limits.
  The overlay pins that relation in a compile-time assertion (`READ_WORST_CASE` in `panel_link.rs`). A request without a
  reply in that time **ends the session**: the client hangs up and every later request fails as `closed` (`broken`), so a
  reply that comes late is never taken for the reply of the next request, and the overlay frees "one panel at a time" and
  the text output at once. A client that is dropped without `close` hangs up in the same way.

| Request | Fields | Reply |
|---|---|---|
| `panel_open` | `kind` (`actions`; the command palette's window uses `palette`, see [palette.md](palette.md#the-panel-session-on-uisock); the window of the diagnosis `diagnose`, see [diagnose.md](diagnose.md#the-window-and-the-overlay)), `secret` | `session`, `source`, `lock_off`. For palette launches also `handoff`, `window`, `app`, `preselect` |
| `read` | none | `source` (`selection`, `clipboard` or `question`), `text` |
| `chosen` | none | nothing. Record the first successful palette action after reading |
| `settings` | none | nothing. The overlay opens `dictate-settings --page actions`, which is the page Tools with the button for the settings window |
| `replace` | `window` (the niri id of the window that had the focus when the panel opened), `text` | `result` (`follows`); without it (an empty text, an older overlay) nothing more is told |
| `alive` | none | nothing; the panel asks every five seconds while its Replace runs |
| `copy` | `text` | nothing |
| `close` | none | nothing; the overlay hangs up |

- `read` is served until one succeeded (`the text was read already`). Before it reads PRIMARY, the overlay asks niri
  for up to three seconds whether the focused window has the panel's `app_id` (`dictate-panel`) and the process id of
  the session's peer (`SO_PEERCRED`); otherwise the reply is `The panel window does not have the focus` (or
  `Cannot check the panel window over niri`), nothing was read, and the panel may ask again. So the panel shows its
  window first and then reads. The overlay alone selects the source. Only an explicit palette handoff can
  supply a question or request CLIPBOARD. A normal launch always reads PRIMARY. The output thread
  checks that the session is still open on its own thread, directly before it reads PRIMARY and directly before it
  fills the clipboard for `copy` (also after a wait behind a running dictation job): a session that ended meanwhile
  (lock, close) gets `The panel was closed` and nothing is read or copied.
- `replace` and `copy` need a successful `read` of the same session (`nothing was read in this session`); `replace` is
  served once (`replaced already`). The overlay types into the window the panel names: the panel chooses the target
  (the window focused when it opened) and applies the terminal rule (`replace_ok` of `act_grab`), as the built-in panel
  did; the overlay still types only while that window has the focus. A `replace` with an empty text queues nothing and
  is answered `ok` (as the built-in panel, which only closes then). Otherwise the overlay queues an output job that
  types `text` only into `window` and only once that window has the focus again, as the built-in panel's Replace did
  (Mod+Ctrl+E stops it). `copy` puts `text` into CLIPBOARD without the password hint (decision 12), not into PRIMARY.
- **The end of a Replace.** After the `ok` the panel hides its window, so that the target gets the focus back, and keeps the
  text and the session. When the job has ended, the overlay pushes `{"event":"replaced","result":R,"reason":S}` once (no
  reply, no content in `reason`):

  | `result` | Meaning | The panel |
  |---|---|---|
  | `written` | the window has the text | closes |
  | `clipboard` | the window was asked to paste and has not fetched the text; it stays in the clipboard, and the overlay says so | closes |
  | `nothing` | certain: nothing was written (the focus did not come back, a terminal field, stopped before the first key) | shows the text and the reason, for Copy |
  | `unclear` | it ended after the first key, the first piece or the `Ctrl+V` | shows the text and says that it may be in the window, whole or in part |

  Before `nothing` and `unclear` the overlay blocks the text output again, because the panel comes back. If the session
  ends without that event and the panel is still running, the panel shows the text and says
  that it may already be in the window; if the session was over before `replace` was sent, it says that nothing was
  replaced. If the panel hangs up while its Replace runs (it got no reply for 25 seconds), the overlay stops the job,
  and a `replace` that it reads only after the panel hung up is not carried out. Replace is not offered a second time,
  so the text is never inserted twice. Until the text is copied or the panel is closed, losing the focus does not close
  it: the user may look into the window first. The reasons `locked`, `another_panel`, `idle` and `no_window` close the
  panel as ever. While the Replace runs, the shortcut of any panel is refused with a notice, and the panel and its text
  stay; `Mod+Ctrl+E` stops the job, and the panel then shows the text.
- With a systemd user manager, each panel runs in its own scope (`dictate-panel-<pid>-<random>.scope`,
  `PartOf=graphical-session.target`). The sandbox stays in effect and the panel can outlive an overlay crash.
  The overlay uses the panel's pidfd to confirm the scope name and invocation ID before releasing the launch ticket.
  The standard socket keeps its existing `ui.panels` file. Other sockets append `.lock.panels` to their full name.
  Replace requires a verified record at the time of the request. If registration fails, the result stays available for Copy.
  When the session locks or a new panel opens, the next overlay sends SIGTERM only to recorded invocations with the
  matching name. A panel that has closed its window and only serves the clipboard ignores that signal.
- Without a user manager the actions panel sets a parent-death signal and checks the overlay PID from the launch reply
  (`parent_pid`, with `managed` false) before offering Replace. In this mode an overlay crash ends the panel too.
- The texts (the selection, the text of `replace` and `copy`) cross only this socket, are wiped after use and never
  logged; the logs name requests, session numbers, sizes and durations only.
- The niri check compares the focused window's app ID and PID with the PID captured at connection time
  (`SO_PEERCRED`, nonzero). It proves focus at the time of the check. It cannot authenticate whoever reads a
  reply on an inherited descriptor or guarantee continued focus while the output thread is busy. The one-time
  secret also binds admission to the launch. Another process of the same uid with its own Wayland connection
  may still have direct access to data control and a virtual keyboard.
