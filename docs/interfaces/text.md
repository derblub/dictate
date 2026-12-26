# Interface: dictation and `dictate-text`

`dictate-text` is the separate program for AI rewriting (phase 1, block 8 of `PLAN-phase-1-core-split.md`, decisions D1
and D2). Dictation (`dictate daemon`) hands it the final text of a session with an AI mode and types the answer. This
file is the whole contract between the two; neither side links the other's types. The example lines are in
[text.jsonl](text.jsonl), and both sides test against them: `crates/dictate-text/src/server/tests.rs` runs every example
against the program and a mock provider, `src/text_tool/tests.rs` runs dictation's client against a fake program that
answers with the example replies.

## Socket

- Path: `$XDG_RUNTIME_DIR/dictate-text.sock`; `DICTATE_TEXT_SOCKET` overrides it on both sides (tests, a second
  instance). The socket unit `dictate-text.socket` listens there and starts `dictate-text.service` on the first
  connection; without socket activation the program binds the path itself (`dictate-text serve --socket PATH`). Without
  `DICTATE_TEXT_SOCKET` and without an absolute `XDG_RUNTIME_DIR` there is no socket: the program exits with an error,
  and dictation types the local text (below). A shared directory such as `/tmp` is never used: a path the program binds
  itself must lie in a directory that the user owns with mode 0700 (created so if missing; only that directory is
  checked, not the ones above it), as for the other sockets of dictate (`dictate-socket`, plan block 9).
- Mode 0600 from the moment the socket exists. The program reads the peer credentials of every connection
  (`SO_PEERCRED`) and answers a connection of another uid with the fixed error
  `refused: dictate-text serves only the user who runs it`, then closes it. Dictation reads the credentials of the
  program before it sends anything and sends nothing to a process of another uid.
- Binding the path itself, the program takes a lock file next to the socket (`<path>.lock`), replaces a stale socket,
  but never a socket that someone listens on (the one of `dictate-text.socket`) and never a file that is not a socket.
- JSON lines: one request object per line (UTF-8, at most 1 MiB), one reply object per request, in order. A connection
  may carry several requests; dictation opens one per request. Each request line must be complete within two minutes
  from the moment the program waits for it, otherwise the connection is closed. At most 16 connections are served at a
  time; one more gets `busy: dictate-text serves too many connections` and is closed (a connection of another user
  gets the refusal instead, its uid is checked first).
- Log lines of the socket server (refused connections, a stale socket replaced, too many connections) come under the
  tracing target `dictate_socket`, the requests under `dictate_text`: `DICTATE_LOG=dictate_text=debug,dictate_socket=debug`
  shows both.
- Text crosses the interface only over the socket: never as an argument, an environment variable or a file. Neither side
  writes it to a log (only sizes, kinds and fixed messages), also not with `DICTATE_DEBUG` or `DICTATE_LOG=debug`. The
  program wipes the text of a request after use.

## Requests

Every reply has `ok`. With `"ok": false` it has `error`, a text for the user; with `"ok": true` the fields below.

| Request | Fields | Reply | Used by |
|---|---|---|---|
| `rewrite` | `mode` (name of an AI mode), `text` (the local final text), optional `config` | `text`: the rewritten text | dictation, once per session with an AI mode |
| `ai_test` | `mode`, `text`, optional `config`, `tool` (the program whose window asks) | `text` | the window of `dictate-text settings`; older settings windows ask dictation, which forwards it |
| `ai_models` | optional `config` | `models`: list of `{"name": ...}`; optional `note` when the list is the static one of the preset | the settings windows of the four tools; older settings windows ask dictation, which forwards it |

`config` is the configuration file of the caller (see "Configuration" below); in `text.jsonl`, `$CONFIG` stands for the
file the program reads, and `"ai": true` beside a case means that dictation uses AI.

- `rewrite` and `ai_test` make the same provider call, which ends at the AI timeout of the mode for all its attempts
  together (a retry after a refused parameter included); then the reply is the timeout error. They differ only in the
  error text: `rewrite` answers with the
  text of dictation's error event, which never quotes the provider (`AI timeout, raw text typed`, `AI error: HTTP 404
  (model or address not found)`); `ai_test` and `ai_models` answer with the text of the server for the
  settings windows, without the API key and the model of the request (`(not shown)`) and without any other key in it.
- `ai_test` sends nothing while nothing uses AI: neither dictation (`features.ai`), the text actions (`features.actions` or
  `enabled` in `actions.toml`) nor the diagnosis (`enabled` in `diagnose.toml`, `diagnose.enabled`). One of them is enough. With `tool` `dictate-palette` the
  switch of the palette counts as well. The reply is then `AI is off, so nothing was sent. Turn on AI for dictation, the text actions or the
  diagnosis first.` The windows say so before the button is pressed; `dictate-text` and dictation check it themselves, so an older window
  sends nothing either. `ai_models` sends no text and is not refused.
- Any other `cmd` gets `unknown request`; a missing `mode` or `text` gets `<cmd> needs the string fields mode and text`; a
  line that is no JSON object gets a fixed error that names the position, never the content.
- Cancel: if the client closes the connection while a provider call runs, the program cancels the call and answers
  nothing. Dictation does this when the user cancels the session during `finalizing`.

## Configuration

The program reads `ai.toml` and the model of `text.toml`, or, as long as there is no `ai.toml`, the section `[ai]` of
`~/.config/dictate/config.toml` ([configuration.md](configuration.md); another set with `dictate-text serve --config
PATH`). It reads them read-only, again for every request: provider, endpoint, model, `api_key_file`, `timeout_ms`, the modes and their models, the form of address. It reads the file form
of the modes with the same function as dictation (`dictate_ai::expand_modes`) and applies the same checks
(`AiCfg::check`). `ai.toml` and `text.toml` are written by the window of `dictate-text settings` (below); `config.toml` still only
through the daemon. The key is read from `api_key_file` for each call, by this program only, and goes only to the provider.

Errors about the configuration name the file and the field. They may quote a mode name or a value of the file, but
never a key, and never an endpoint: the checks of the endpoint (for example one with credentials in it) give fixed texts.

Dictation and the program must read the same file, or the text could go to a provider that another file chose:

- Without `DICTATE_TEXT_SOCKET`, dictation sends only when its own configuration file is the default one (the program
  of the session reads that). A daemon started with `dictate daemon --config FILE` types the local text and shows a
  fixed notice instead.
- Each side computes the default file from its own environment, and the two can differ (a daemon started by hand with
  another `XDG_CONFIG_HOME`). So without `DICTATE_TEXT_SOCKET` every request also carries `config`, the absolute path of
  the daemon's file. The program compares it with the file it reads (the same path or the same file after resolving
  links); if they differ, or the path cannot be resolved inside its sandbox, it answers
  `{"ok": false, "error": "refused: dictate-text reads another configuration file than the request names",
  "other_config": true}` without calling a provider, and dictation shows the notice of the other configuration file.
- With `DICTATE_TEXT_SOCKET`, the caller names an instance of its own, so dictation sends to it whatever its file:
  `dictate-text serve --config FILE --socket PATH` together with `DICTATE_TEXT_SOCKET=PATH dictate daemon --config FILE`.

## Dictation's side

- A session whose profile has an `ai_mode`, or with `ai.default_mode` set, and `features.ai` on: after the local
  finishing (voice commands, vocabulary, profile) dictation sends `rewrite` and waits up to the AI timeout of the mode
  plus two seconds (the program ends the call at the AI timeout and answers with the timeout error).
- When no answer comes, the local text is typed and the `error` event names the case (plan section 2.4):
  - socket path missing: `AI rewriting skipped, raw text typed: dictate-text is not installed or not enabled (install
    its units as the README says, then: systemctl --user enable --now dictate-text.socket)`
  - connection refused: `... dictate-text is installed but not running (systemctl --user restart dictate-text.socket)`
  - no answer in time: `... dictate-text is installed but did not answer in time (unit dictate-text.service)`
  - error answer: the program's `error`, unchanged (`AI timeout, raw text typed`, `AI error: ...`).
  - Without sending anything:
    - the socket belongs to another uid: `... the socket of dictate-text belongs to another user, nothing was sent
      (check DICTATE_TEXT_SOCKET)`
    - neither `DICTATE_TEXT_SOCKET` nor `XDG_RUNTIME_DIR`: `... dictate-text cannot be reached: XDG_RUNTIME_DIR is not
      set (start dictate in the user session, or set DICTATE_TEXT_SOCKET)`
    - another configuration file without `DICTATE_TEXT_SOCKET`: `... dictate runs with another configuration file than
      dictate-text reads (start dictate-text serve --config FILE --socket PATH and set DICTATE_TEXT_SOCKET=PATH for
      dictate)`
- `ai_test` and `ai_models` on the dictation socket are forwarded to the program line by line (transition release,
  plan section 2.4 and D5); with the program missing, the reply is `{"ok": false, "error": <the text of the case>}`.

## The settings window

`dictate-text settings [--config PATH]` replaces itself with the program `dictate-text-settings`, which stands next to it, because
`dictate-text` links no UI. The window works without dictation and without a running `dictate-text`; then only the model list
and the test are missing.

- It edits `ai.toml`, which all tools share, and the model of `text.toml` ([configuration.md](configuration.md)).
- It reaches no provider itself and never opens the key file. About the key it says whether the file is there, private and not
  empty, not whether the key in it is right. The model list and the test are `ai_models` and `ai_test` on the socket above (with `config`, as dictation sends it) and
  use the saved settings. `dictate-text` sends the key to the saved provider for both. The window asks for the list only when the user opens it or
  presses Refresh, never by itself. If the provider is not on this machine, it asks only while something uses AI: dictation (`features.ai`),
  the text actions or the diagnosis, and in the window of the palette the palette. Otherwise the list says that AI is off. The same holds for the
  windows of the other tools.
- `reload` goes to dictation only if the window edits the file of the session or `DICTATE_SOCKET` names a daemon.
- The page AI of `dictate-settings` starts it as `dictate-text settings --config FILE` with the file that dictation reads.
- One window at a time (lock `$XDG_RUNTIME_DIR/dictate/dictate-text-settings.lock`). Its `app_id` is `dictate-text-settings`.
