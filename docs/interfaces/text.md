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
  connection; without socket activation the program binds the path itself (`dictate-text serve --socket PATH`).
- Mode 0600. The program reads the peer credentials of every connection (`SO_PEERCRED`) and answers a connection of
  another uid with the fixed error `refused: dictate-text serves only the user who runs it`, then closes it.
- JSON lines: one request object per line (UTF-8, at most 1 MiB), one reply object per request, in order. A connection
  may carry several requests; dictation opens one per request. A connection that sends nothing for two minutes is
  closed.
- Text crosses the interface only over the socket: never as an argument, an environment variable or a file. Neither side
  writes it to a log (only sizes, kinds and fixed messages), also not with `DICTATE_DEBUG` or `DICTATE_LOG=debug`. The
  program wipes the text of a request after use.

## Requests

Every reply has `ok`. With `"ok": false` it has `error`, a text for the user; with `"ok": true` the fields below.

| Request | Fields | Reply | Used by |
|---|---|---|---|
| `rewrite` | `mode` (name of an AI mode), `text` (the local final text) | `text`: the rewritten text | dictation, once per session with an AI mode |
| `ai_test` | `mode`, `text` | `text` | the AI page of the settings window, forwarded by dictation |
| `ai_models` | none | `models`: list of `{"name": ...}`; optional `note` when the list is the static one of the preset | the AI page, forwarded by dictation |

- `rewrite` and `ai_test` make the same provider call. They differ only in the error text: `rewrite` answers with the
  text of dictation's error event, which never quotes the provider (`AI timeout, raw text typed`, `AI error: HTTP 404
  (model or address not found)`); `ai_test` answers with the full error for the settings window.
- Any other `cmd` gets `unknown request`; a missing `mode` or `text` gets `<cmd> needs the string fields mode and text`; a
  line that is no JSON object gets a fixed error that names the position, never the content.
- Cancel: if the client closes the connection while a provider call runs, the program cancels the call and answers
  nothing. Dictation does this when the user cancels the session during `finalizing`.

## Configuration

Until block 12 the program reads the section `[ai]` of the configuration file of dictation
(`~/.config/dictate/config.toml`, or `dictate-text serve --config PATH`), read-only, again for every request: provider,
endpoint, model, `api_key_file`, `timeout_ms`, the modes and their models, the form of address. It reads the file form
of the modes with the same function as dictation (`dictate_ai::expand_modes`) and applies the same checks
(`AiCfg::check`). The settings window writes the file through the daemon as before, so the section has one writer. The
key is read from `api_key_file` for each call, by this program only, and goes only to the provider.

## Dictation's side

- A session whose profile has an `ai_mode`, or with `ai.default_mode` set, and `features.ai` on: after the local
  finishing (voice commands, vocabulary, profile) dictation sends `rewrite` and waits up to the AI timeout of the mode
  plus two seconds (the program enforces the timeout itself).
- When no answer comes, the local text is typed and the `error` event names the case (plan section 2.4):
  - socket path missing: `AI rewriting skipped, raw text typed: dictate-text is not installed or not enabled (package
    dictate-text, unit dictate-text.socket)`
  - connection refused: `... dictate-text is installed but not running (unit dictate-text.socket)`
  - no answer in time: `... dictate-text is installed but did not answer in time (unit dictate-text.service)`
  - error answer: the program's `error`, unchanged (`AI timeout, raw text typed`, `AI error: ...`).
- `ai_test` and `ai_models` on the dictation socket are forwarded to the program line by line (transition release,
  plan section 2.4 and D5); with the program missing, the reply is `{"ok": false, "error": <the text of the case>}`.
