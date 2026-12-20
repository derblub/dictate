# Interface: dictation and `dictate-actions`

`dictate-actions` is the separate program of the text actions (phase 1, block 9 of `PLAN-phase-1-core-split.md`,
decision D1): a client grabs a text (the selection, or from the command palette the clipboard or a question), gets the
actions with a preview of the AI target, runs one, and fetches its result. During the transition release the clients
(the action panel and the palette of `dictate-ui`) still send the five `act_*` requests to the dictation socket, and
dictation (`dictate daemon`) forwards them to the program line by line. This file is the whole contract; neither side
links the other's types. The example lines are in [actions.jsonl](actions.jsonl), and both sides test against them:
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
| `act_clear` | optional `config` | nothing |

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

Until block 12 the program reads, read-only and again for every request, these keys of the configuration file of
dictation (`~/.config/dictate/config.toml`, or `dictate-actions serve --config PATH`): the section `[actions]`, the
switch `features.actions`, the language of dictation `language` (the default answer language), `palette.enabled`,
`palette.model` and the section `[ai]`. `[ai]` is read with the same function as `dictate-text` reads it
(`dictate_ai::ai_from_value`: the file form of the modes, the checks of the section); for the other keys the defaults,
bounds and messages are those of dictation (`tests/actions_config_agreement.rs` reads sample files with both). The
settings window writes the file through the daemon as before, so every section has one writer. A file the program
cannot read gives the error `configuration: <file>: <field>: <message>`; the messages never quote a key, an endpoint or
a value of the wrong type. The key is read from `api_key_file` for each call, by this program only, and goes only to
the provider.

Because the program reads the file itself, two edits by hand behave differently from the daemon, which reads it only
at start and on `reload`: a file made invalid by hand leaves the daemon on its old configuration after `reload`, while
every text action answers `configuration: …` until the file is fixed; and a hand edit of `[actions]` takes effect at the
next request, while the overlay takes `actions.timeout_ms` for its own wait from the daemon until the next `reload`.
Changes through the settings window have neither effect: the daemon writes the file at once, as a whole.

Dictation and the program must read the same file, as for `dictate-text`:

- Without `DICTATE_ACTIONS_SOCKET`, dictation forwards only when its own configuration file is the default one (the
  program of the session reads that), and every forwarded request carries `config`, the absolute path of the daemon's
  file. The program compares it with the file it reads; if they differ it answers
  `{"ok": false, "error": "refused: dictate-actions reads another configuration file than the request names",
  "other_config": true}` without keeping or sending anything, and dictation answers with the notice of the other
  configuration file.
- With `DICTATE_ACTIONS_SOCKET`, the caller names an instance of its own: `dictate-actions serve --config FILE --socket
  PATH` together with `DICTATE_ACTIONS_SOCKET=PATH dictate daemon --config FILE`.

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

From block 9c-2b the action panel becomes a program of its own (`dictate-actions open`, started by the shortcut; the
second pull request of the block). It has no Wayland data control and no clipboard access: the overlay `dictate-ui`
reads the selection for it, types its Replace and fills the clipboard for its Copy (Daniel's decision of 19.12.2026),
over a session on the overlay's control socket. The wire types and the panel's client are `dictate_socket::panel`; the
overlay's side is `crates/dictate-ui/src/panel_link.rs` (automaton) and `crates/dictate-ui/src/bin/dictate-ui/panel_link.rs`
(server). The examples with `"socket": "ui.sock"` in [actions.jsonl](actions.jsonl) are run against the overlay's
server by its tests (`panel_link/tests.rs`); the tests of the program and of dictation's forward skip them.

- Path: `$DICTATE_UI_SOCKET`, else `$XDG_RUNTIME_DIR/dictate/ui.sock` (mode 0600 in a private directory), the socket of
  the shortcuts. The overlay checks the uid of every connection first; another uid gets the line
  `error refused: dictate serves only the user who runs it` and nothing is read from it.
- A connection whose first line is a JSON object is a panel's. Only `{"cmd": "panel_open", "kind": "actions"}` starts a
  session, and the connection stays open: every later request of the session goes over it, one reply line per request,
  in order. Any other request as a first line gets `{"ok": false, "error": "no panel session"}` and the connection is
  closed; there is no id or token that another connection could present. The **first line** is at most 1024 bytes with
  its newline (`FIRST_LINE_MAX` in `bin/dictate-ui/link.rs`, tested at 1024 and 1025): the `panel_open` is about 50
  bytes, so a one-time secret in it (9c-2b-2) may be up to 256 bytes of printable ASCII (hex or base64url, nothing to
  escape). A longer first line is cut and gets `no panel session`. The overlay reads the first line byte by byte, so
  a request that follows in the same write is served; a panel still waits for the reply to `panel_open` before it
  sends more. Later lines are at most 1 MiB.
- `panel_open` is refused (`{"ok": false, "error": ...}`, then the overlay hangs up) while the desktop is locked
  (`the session is locked`) and while a panel is open, the overlay's own or another session: that panel is closed
  instead and the request gets `a panel was open; it was closed`, as a second press of the shortcut closes the panel.
  Accepted, the reply is `{"ok": true, "session": N}`; from then on the overlay types no dictation into the panel.
- The overlay ends a session with the line `{"event": "closed", "reason": R}` and hangs up: `locked` (the desktop was
  locked or goes to sleep), `toggled` (a new `panel_open`), `another_panel` (a shortcut of a panel of the overlay;
  that panel does not open then), `idle` (no request for 15 minutes). A panel that hangs up ends its session too.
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
| `panel_open` | `kind` (`actions`) | `session` |
| `read` | none | `source` (`selection`), `text` |
| `replace` | `window` (the niri id of the window that had the focus when the panel opened), `text` | nothing |
| `copy` | `text` | nothing |
| `close` | none | nothing; the overlay hangs up |

- `read` is served until one succeeded (`the text was read already`). Before it reads PRIMARY, the overlay asks niri
  for up to three seconds whether the focused window has the panel's `app_id` (`dictate-panel`) and the process id of
  the session's peer (`SO_PEERCRED`); otherwise the reply is `The panel window does not have the focus` (or
  `Cannot check the panel window over niri`), nothing was read, and the panel may ask again. So the panel shows its
  window first and then reads; a process without a visible, focused panel window gets no selection. The output thread
  checks that the session is still open on its own thread, directly before it reads PRIMARY and directly before it
  fills the clipboard for `copy` (also after a wait behind a running dictation job): a session that ended meanwhile
  (lock, close) gets `The panel was closed` and nothing is read or copied.
- `replace` and `copy` need a successful `read` of the same session (`nothing was read in this session`); `replace` is
  served once (`replaced already`). The overlay types into the window the panel names: the panel chooses the target
  (the window focused when it opened) and applies the terminal rule (`replace_ok` of `act_grab`), as the built-in panel
  did; the overlay still types only while that window has the focus. A `replace` with an empty text queues nothing and
  is answered `ok` (as the built-in panel, which only closes then). The panel hides its window before `replace`: the overlay queues an output job that
  types `text` only into `window` and only once that window has the focus again, as the built-in panel's Replace did
  (Mod+Ctrl+E stops it). `copy` puts `text` into CLIPBOARD without the password hint (decision 12), not into PRIMARY.
- The texts (the selection, the text of `replace` and `copy`) cross only this socket, are wiped after use and never
  logged; the logs name requests, session numbers, sizes and durations only.
- What the niri check does and does not do: it binds the session to the **process that connected** (`SO_PEERCRED` is
  read once, when the connection is made; a process id of 0, a peer outside of the overlay's PID namespace, is refused).
  It does not authenticate the process that reads the reply: a process that connected, sent `panel_open` and then
  started a Wayland program with the same process id (it passes the connection on by `fork` and `exec`) satisfies the
  check, and whoever holds the connection reads. What is guaranteed is that the selection is read only while a visible,
  focused window with the `app_id` of the panel exists whose process is the one that connected. A real binding to the
  process needs the one-time secret of 9c-2b-2 or `SO_PEERPIDFD`. Reuse of a process id is practically excluded when
  the panel sends `panel_open` **before** it shows its window (that `panel_open` ends an old session): 9c-2b-2 keeps
  that order.
- Not prevented: a process of the same user with its own Wayland connection can read the selection through data
  control and type through a virtual keyboard anyway, and the check above gives it nothing more or less. The session
  gives such a process no path it does not have. A process that reaches `ui.sock` can open a session without a window:
  it reads and types nothing, but it holds "one panel at a time" and blocks the text output until the shortcut, the
  lock, a hang-up or 15 idle minutes end it (each line it sends restarts the idle time); 9c-2b-2 ends such a session
  after a deadline (review of block 9c-2b-1, S3).
