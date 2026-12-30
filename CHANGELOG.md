# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Support for niri 26.12. You can update dictate while a niri 26.04 session is still running.
- Settings › Model now lets you opt into automatic Parakeet fp32 downloads (2.3 GiB). The default is off,
  including for existing installations. You can still download fp32 manually and use installed models.
- The command palette finds Settings › Tools by its name and by Text actions, Command palette and Diagnosis.
- AUR packages for the tools: `dictate-text`, `dictate-actions`, `dictate-palette` and `dictate-diagnose`, built together by the
  recipe `dictate-tools`, without CUDA, for use with `dictate` or `dictate-cpu`. **After an update from 0.4.0 with the AUR package, install
  the ones you use** and enable their sockets; `dictate` and `dictate-cpu` contain dictation only. The update prints the commands. Until
  then dictated text is typed without AI, with a notice. Nothing changes for an installation from source. Each tool has an entry for its
  settings in the application menu.
- Development tool for recording the speech test sentences on a phone: a small Android app under
  `android/testrecorder/` and its receiver `tests/speech/recorder_server.py`, reached through `tailscale serve`
  (see `android/testrecorder/README.md`). Not part of the installed programs.
- `dictate-text settings`: a window for the AI settings that all tools share. It saves them to `ai.toml` next to `config.toml`,
  which stays unchanged, and only when you save there; until then everything works as before. A change made by hand while
  the window is open is taken over, and if both sides changed the same setting, the window asks. The new program
  `dictate-text-settings` belongs to it; for the floating window, copy `niri/dictate-binds.kdl` again.
- `dictate-actions settings`: the settings of the text actions in a window of their own, with the program
  `dictate-actions-settings`. It saves to `actions.toml` in the same way. In `dictate-settings` the page Tools takes the place of
  the page Actions: it opens that window and keeps the list of the terminals, which dictation needs too.
  If `actions.toml` is deleted later, the text actions stop with a message until you save there again; they never go back to older
  settings on their own. An API key that stands in the place of a model or in the address in `config.toml` is not taken over.
- `dictate-palette settings`: the settings of the command palette in a window of their own, with the program
  `dictate-palette-settings`. It saves to `palette.toml` in the same way, and the page Tools opens it in place of the page Palette.
- `dictate-diagnose settings`: the same for the diagnosis, with the program `dictate-diagnose-settings` and the file
  `diagnose.toml`.
- `dictate config migrate`: splits `config.toml` into one file for each program and the shared `ai.toml`, if you want that. It shows the new files
  first, `--apply` writes them and `--rollback` takes them back; Settings › General has a button for the same. Nothing is split without you, and
  `config.toml` is never changed. An API key that stands in the wrong place is not taken over. Restart dictation after the update
  before you split.

### Fixed

- On niri 26.12, XWayland windows that read typed text late now receive the intended punctuation.
- Local dictation remains available when `ai.toml` cannot be read or contains invalid settings. Repair the file and reload to resume rewriting.
- "Clear history" and "Delete" tell when they fail, and the list stays. Dictation confirms the deletion only when the file is really gone, and
  says so if `history.jsonl` is a symbolic link. Neither the link nor the file behind it is touched then, also not by "Delete" and when old entries
  are trimmed: that put a regular file in place of the link, and the texts behind it stayed unnoticed. A history that cannot be read is an error and no longer an empty list.
- The settings windows of the tools no longer ask the provider for its models when they open or save, only when you open the list or press
  Refresh. A provider that is not on this machine is asked only while something uses AI (dictation, text actions or diagnosis; the palette in its
  own window).
- The panel of the text actions names `dictate-actions.socket` when it cannot reach its program, no longer dictation, and does not claim after an
  interrupted answer that the selection is still there. The command palette names `dictate-palette` and how to enable it.
- Errors that were dropped silently are shown or logged: the settings do not open from the text actions, a replacement fails, a link on the
  page About does not open, the lists of microphones and models do not load, dictation cannot take a connection or follow the default microphone.
- The text actions keep the text of Replace until it is in the window. If it is refused, stopped or the window does not get the focus back, or if the
  overlay crashes, restarts or stops answering, the panel shows the text with the reason, for Copy; before, the text was lost. It says so if the text may
  already be in the window, and never inserts it twice. Copy then works without the overlay. While a Replace runs, the shortcuts of the panels are
  refused with a notice. A panel that a crashed overlay left behind closes when the session locks and when a shortcut opens another panel.
- "Test" in the settings windows of the tools sends nothing while every use of AI is off: dictation, the text actions and the diagnosis (and the
  palette in its own window). One of them is enough for the test. The page says what holds, and `dictate-text` and dictation refuse the test of an
  older window themselves.
- A long message at the bottom of `dictate-settings` is shown in full. Before, it was cut off, often before the part that says what to do. Messages above
  and below the page, also in the settings windows of the tools, take at most a quarter of the window and scroll by themselves.
- The diagnosis is called "Diagnosis" everywhere. Its panel, its settings window and the palette called it "Diagnose" in some places.
- Every program that holds texts or keys switches core dumps off, also when it is started by hand and not by its unit.
- Settings › Model says that Silero VAD is needed next to every speech model, not only Whisper. The palette calls the pages "AI" and "Voice commands" as
  the settings window does.
- Text buttons of the settings window show the keyboard focus.
- In a low settings window every page can be reached: the list of the pages scrolls. The page follows the Tab key, so what has the
  focus is always in view, and in the smallest window no button "Remove" is cut off at the edge.
- When settings are refused, the window opens the page of the field and scrolls to it. Empty entries under Terms, Replacements and
  Blocklist are marked now; before, only the line at the bottom told of them.
- A message about refused settings calls the setting as the window does, such as "Terminal classes, entry 8: must not be empty", and no
  longer by the key of the file (`actions.terminal_classes[7]`).
- The settings windows no longer change a valid number on their own. Some fields of `dictate-settings` took less than dictation: a pause of
  8000 ms in the file became 5000 ms as soon as the page was open, and the next Apply saved it. Every number field now takes exactly
  what dictation and the tools take. "Longest phrase", which also offered values that were then refused, starts at 2000 ms.
- The note on a model that does not fit the AI server is a whole sentence.
- A settings window that opens while the settings cannot be read (a mistake in the file, a missing file) says so and lets nothing be changed. Before,
  it showed the defaults, and adding a term after the file was corrected replaced the whole list in it, just as with the blocklist and the profiles.
- A replacement without a search text is refused with its place in the list. Before, the settings window dropped it silently.
- When the bar with Apply grows, the page stays where you have scrolled to.
- A change that you make in the file by hand is not lost when the settings window saves next, with or without a running dictation: terms, blocklist
  entries, terminals and project folders from both sides stay. If both changed the same setting (or another list, such as the profiles) in different
  ways, nothing is saved and the message names it. This also holds for a window that has been open since before the change, and Revert shows what the
  file holds.
- A `config.toml` with an AI server that needs a model, and without one, no longer stops the saving of every other setting.
- The command palette says "No answer from niri in time" when niri is too busy to answer. Before, it said that niri refused the command.
- A `dictate.toml` that dictation has written and that is gone later never brings the old values of `config.toml` back, for example a history
  that you have switched off since. Dictation does not start then, and the text actions stop; the message names the file and the two ways out.
- A line break no longer lands behind the line that follows it. Text through the field's input method and keys of the virtual
  keyboard have no common order, so a busy program could swap them, however quickly niri answered. A text with line breaks
  now takes one way as a whole. Fields with an input method get it in one piece, line breaks included, so the clipboard stays
  untouched and no Enter key is sent. The one exception is Firefox (and browsers built on it, also as Flatpaks): some editors on web pages lose
  the line breaks there, so such a text is pasted, or typed with `typing.output = "type"`. Text that follows backspaces or
  typed text within five seconds in the same window is typed as well, so that it cannot overtake them. If niri stops answering
  during an output, it stops at the next check of the focus with a notice that says so.
- Pasting no longer inserts what was in the clipboard before in place of the dictated text. If a window was busy while a clipboard history read along (such as
  cliphist with `wl-paste --watch`), or hung for more than five seconds, the old content was back too early: the window
  inserted that instead of the dictated text. Now the old content comes back only after the text has been fetched, a few
  seconds later if something else reads the clipboard. If no window fetches the text, it stays in the clipboard until it is
  pasted, and the notice says so. Two rare cases remain, both with a busy window: a history that reads for the first time
  only after 0.3 seconds, or one that reads again while the window hangs for more than five seconds.
- A program under XWayland that hung during a paste could read the late `Ctrl+V` as another shortcut, because it uses the
  keyboard map of the next typed text. No typed text puts another character on the key of `V` any more.
- Typed text arrives correctly in programs under XWayland (such as xterm) that are slower than the typing. They read a key
  with the keyboard map that is current when they get to it, and every text brought its own map, longer ones several: a letter
  of 480 characters was often wrong. Now all ordinary text shares one map, with two characters per key as on a real keyboard.
- An API key pasted in the wrong place of the configuration is no longer repeated in a message. A broken `config.toml` made the
  answer to a reload and the journal show the whole line, a wrong value was quoted, and so was the content of
  `ai.api_key_file` when it was the key instead of the path of its file. The messages now name the field or the number of the
  line, and a model, preset or mode that does not fit is no longer repeated. The log no longer names the AI model, an own
  mode or a project folder either: a key pasted in the field of the model stood there with every text action and every
  question to the palette. The settings window shows the error text of an AI server without the key and the model that were
  sent to it.
- A mistyped setting is easier to find: the message names its section, its line and the setting that was probably meant.
  `dictate-text`, `dictate-actions`, `dictate-palette` and `dictate-diagnose` now name the line and the field in
  `config.toml` as dictation does.
- The settings window no longer loses settings when `dictate` is not running. A mistake in the configuration file made it
  replace everything with the defaults and report success; now it saves nothing and names the mistake. If the file was
  deleted while the window was open, it writes all settings it shows and not only the last change.
- A change of the configuration file by hand that the daemon has reloaded is no longer undone by a settings window that
  was open before. AI can always be switched off there, also while a chosen model does not fit the provider.
- Saving in the settings window while `dictate` runs no longer overwrites a `config.toml` that was changed by hand and not
  reloaded: the change stays and takes effect, and a file with a mistake is left alone with a message that names it.
- An API key typed or pasted into the field "API key file" of a settings window is shown as dots, is not saved and leaves the field
  when you click Apply. Cut, copy and undo give it to neither the clipboard nor the selection for the middle mouse button.
  This also holds for a key pasted behind the path that stands there, if it begins like the keys of a known provider.
- The secret filter of the text actions and the settings windows know the new keys of Google, which begin with `AQ.`.
- A key in the place of an AI model is refused with a message and no longer sent to the server. If you have saved one there, make a
  new key.
- **AI address with `?` or `#`:** such an address is refused, because it can carry a key. Up to 0.4.0 one that ended with `#`
  worked if it was complete (`http://host/v1/chat/completions#`), and one with `?` worked with some servers. After the update every AI request
  to it fails with a message, and dictated text comes without AI. What to do: open `dictate-text settings` and enter the address
  up to the version (`http://host/v1`; dictate appends the rest), and put a key that stood in the address into the API key file. A server that
  takes the key only in the address cannot be used any more. Until then you can still change every other setting outside of the AI settings.
- The error text of an AI server in the settings window hides the key and the model also when the server quotes them encoded,
  wrapped into lines or cut off, and pieces out of the middle or from the end of the key as well. A message about a wrong value
  no longer repeats a word of the vocabulary, only its line.
- A deleted `config.toml` no longer puts the defaults into a running `dictate` with the next reload.
- "Apply" can be read while there is nothing to save, in both themes, and a crash of a settings window leaves no core dump.
- The package `dictate-cpu` builds again: the features `gui` and `ui` no longer exist, the recipe asked for them.
- While `dictate.service` crashes in a loop, the Linux diagnosis keeps running (`RestartMode=direct`, systemd 254 or newer;
  copy `systemd/dictate.service` again). Stopping or restarting dictation by hand still ends it and deletes its report.
- If a program of the text actions, the palette or the diagnosis is missing next to `dictate-ui`, the notice names it and
  says how to install it, also for the windows (`dictate-diagnose-panel` and the others). One case stays silent: niri starts
  `dictate-diagnose` for `Mod+Shift+I` itself and reports no error if it is missing.
- The AUR packages now also contain `dictate-text`, the units of the four tools (`dictate-text`, `dictate-actions`,
  `dictate-palette`, `dictate-diagnose`) and, after its move to a package of its own, `dictate-hotkey` again; the notes of the
  package name the sockets to enable.
- While the command palette's window opens, the hold-to-talk and toggle shortcuts now always send a plain `stop`
  behind an earlier start (no three-second window), so a start that still waits at the daemon is taken back. A
  revocation of the palette session during the connect to niri sends no action, and the general socket client checks
  its cancel before every attempt and bounds each write by the deadline. A dictation refused in the transition of a
  screenshot says that a dictate panel has the focus and can be pasted with paste-last.

### Changed

- Parakeet automatically uses the fp32 encoder with the int8 decoder when RAM and detected cgroup memory limits
  allow at least 16 GiB. Existing catalog installations use int8 during verification or download in the background
  (2.3 GiB) and switch on restart. Settings shows the active encoder, download progress and updated disk usage.
  Failed loads or warm-up runs fall back to int8. A restart guard and a 15-minute download retry delay prevent
  repeated attempts after failures. Model downloads require HTTPS.
- The download of the fp32 encoder left the dictation service and runs in a program of its own, `dictate-model-download`, with a
  unit that `dictate.service` starts. If the network is not up yet at login or the disk has too little room, the unit tries again
  every 16 minutes. The service has no network code any more, in no build. From source, install it with
  `scripts/install.sh` and copy `systemd/dictate.service` and `systemd/dictate-model-download.service`; without them dictation
  keeps int8 and says so in the log and under **Settings › Model**, with the command that fetches fp32. The AUR packages
  contain both.
- AI rewriting of dictated text runs in a program of its own, `dictate-text`, started by its socket unit; the daemon
  sends it the final text over a private socket and types the answer. Install it with `scripts/install.sh` and copy its
  units as the README says (`systemd/dictate-text.socket` and `systemd/dictate-text.service` to
  `~/.config/systemd/user/`), then run `systemctl --user daemon-reload` and
  `systemctl --user enable --now dictate-text.socket`. Without it, a session with an AI mode types the local text and
  the notice names this step. `dictate-text` reads the same `[ai]` section and key file as before. A daemon started with
  `--config FILE` rewrites only through an instance of its own: `dictate-text serve --config FILE --socket PATH`, and
  `DICTATE_TEXT_SOCKET=PATH` for the daemon.

- Text actions on the selection and the palette's `?question` run in a program of their own, `dictate-actions`, started
  by its socket unit; the daemon forwards the panel's requests to it over a private socket and passes its answers on
  unchanged. Install it with `scripts/install.sh` and copy its units as the README says (`systemd/dictate-actions.socket`
  and `systemd/dictate-actions.service` to `~/.config/systemd/user/`), then run `systemctl --user daemon-reload` and
  `systemctl --user enable --now dictate-actions.socket`. Without it, the panel says that the program is missing and
  names this step. It reads `[actions]`, `[palette]` and `[ai]` from the same file and the same key file as before. A
  daemon started with `--config FILE` reaches it only through an instance of its own:
  `dictate-actions serve --config FILE --socket PATH`, and `DICTATE_ACTIONS_SOCKET=PATH` for the daemon.

- The command palette's backend (what you type resolved against windows, programs and projects, the AI question, and the
  counts of frequent picks) runs in a program of its own, `dictate-palette`, started by its socket unit; the daemon
  forwards the overlay's requests to it over a private socket and passes its answers on unchanged. After an update, until
  the program is installed the palette answers with a notice that it moved. Install it with `scripts/install.sh` and
  copy its units as the README says (`systemd/dictate-palette.socket` and `systemd/dictate-palette.service` to
  `~/.config/systemd/user/`), then run `systemctl --user daemon-reload` and
  `systemctl --user enable --now dictate-palette.socket`; restart `dictate.service` once after the update, so that the
  daemon moves the counts. The AUR has a package for it.
  The counts of frequent picks move from `~/.local/state/dictate/frecency.json` to
  `~/.local/state/dictate-palette/frecency.json`: the daemon moves them once when it starts and empties the old file. If
  the new file exists already (the palette wrote counts before the daemon moved the old ones), the new file wins and
  the old counts are dropped, nothing is merged. `dictate-palette` reads the same `[palette]` and `[ai]` sections and key
  file as before. A daemon started with `--config FILE` reaches it only through an instance of its own:
  `dictate-palette serve --config FILE --socket PATH`, and `DICTATE_PALETTE_SOCKET=PATH` for the daemon.

- The overlay can now serve the command palette's own window as a separate program (a panel session of kind `palette` on
  its control socket `ui.sock`, with a ticket for the launch, the focus check of the window, the voice events of the
  palette's recording, notices and the handoff to the text actions or the diagnosis). Nothing is switched yet: the
  shortcut still opens the built-in palette, and the separate window comes with the next block. The palette program also
  reads its counts again before it writes one, so counts that the daemon moved meanwhile are kept, and it removes
  leftover temporary files of its history (older than a minute) when it starts and when the history is cleared. **After
  updating, restart `dictate.service` once before the first use of the new palette** (`systemctl --user restart
  dictate.service`): the palette can now be used without the daemon, and only the daemon moves the counts from
  `~/.local/state/dictate/frecency.json`.

- The command palette's window is a program of its own, `dictate-palette-panel`: `Mod+Alt+Space` now runs
  `dictate-palette open`, which asks the overlay, and the overlay starts the window (with a ticket, as for the text actions)
  and only serves its session on `ui.sock`; the window asks `dictate-palette` directly and runs what you choose. The built-in
  window and the short commands are gone from `dictate-ui`. The new binary is installed by `scripts/install.sh` and the AUR
  package `dictate-palette`; `niri/dictate-binds.kdl` has the new key (copy the file again, `dictate-ui palette`
  still works for the transition release). Details: the voice of the hold-to-talk shortcut reaches the palette only once its
  window is verified, a cleared history stays cleared when the daemon moves an old one, and a relative
  `DICTATE_PALETTE_SOCKET` is refused. A command that waits when the window is refused or the session ends does not run;
  hiding the window for a command frees the dictation and the text output at once (the shortcut then opens the next
  window); a shortcut that stops a running recording is never refused while the palette opens; the last 50 inputs of the window are still recalled with `↑` across openings (the overlay keeps them in memory only and hands them to the next window); `DICTATE_PALETTE_SOCKET` must be set for the overlay as
  well as for the daemon when you run an instance of your own.

- The Linux diagnosis (probes, report, the AI answer) runs in a program of its own, `dictate-diagnose`, started by its
  socket unit; the daemon forwards the panel's requests to it over a private socket and passes its answers on unchanged, and
  no longer runs a probe or reads the API key for it. After an update, until the program is installed the diagnosis answers
  with a notice that it moved, and the hint after an unclean shutdown stays silent. Install it with `scripts/install.sh` and
  copy its units as the README says (`systemd/dictate-diagnose.socket` and `systemd/dictate-diagnose.service` to
  `~/.config/systemd/user/`), then run `systemctl --user daemon-reload` and
  `systemctl --user enable --now dictate-diagnose.socket`. The AUR has a package for it. It
  remembers the last boot checked for the hint in `~/.local/state/dictate-diagnose/diagnose.json`; the old
  `~/.local/state/dictate/diagnose.json` is not read any more and can be deleted, so the hint can appear once more after the
  update. A daemon started with `--config FILE` reaches it only through an instance of its own:
  `dictate-diagnose serve --config FILE --socket PATH`, and `DICTATE_DIAGNOSE_SOCKET=PATH` for the daemon.

- The window of the Linux diagnosis is a program of its own, `dictate-diagnose-panel`: `Mod+Shift+I` now runs
  `dictate-diagnose open`, which asks the overlay, and the overlay starts the window (with a ticket, as for the text actions and
  the palette). The window and the hint after an unclean shutdown ask `dictate-diagnose` directly, so the diagnosis no longer
  needs a running daemon. The new binary is installed by `scripts/install.sh` and the AUR package `dictate-diagnose`;
  `niri/dictate-binds.kdl` has the new key (copy the file again, `dictate-ui diagnose` still works for the transition release).
  If you run an instance of your own, `DICTATE_DIAGNOSE_SOCKET` must now be set for the overlay as well.
- A diagnosis report leaves the memory for certain: the window and the overlay repeat the deletion until `dictate-diagnose`
  confirms it (before, a daemon that was down when the screen locked left the report for the rest of its 30 minutes), the
  program accepts it even when it is busy or reads another configuration file, stopping or restarting `dictate.service` ends
  the program (`PartOf=`; copy `systemd/dictate-diagnose.service` again), and the 30 minutes include time in suspend.
- `dictate` and `dictate-diagnose` write no core dumps any more, as units (`LimitCORE=0`, copy `systemd/dictate.service`
  again) and when started by hand.
- The daemon no longer contains the client of the AI providers, and without the feature `onnx` no network code at all.

- Building from source: `dictate-ui`, `dictate-hotkey` and `dictate-settings` are packages of their own in the workspace
  (under `crates/`), and the Cargo features `gui` and `ui` are gone. `cargo build --release` still builds all four
  programs, and the binary names and the units are the same. `scripts/install.sh` installs all four with one feature set (`--cuda`
  by default, `--cuda --onnx`, or `--cpu`); the CPU build is `--no-default-features --features onnx` (before:
  `--no-default-features --features gui,ui,onnx`). `cargo install --path .` now installs only `dictate` and leaves the
  previously installed `dictate-ui`, `dictate-hotkey` and `dictate-settings` in `~/.cargo/bin` in place, so after an update
  from source run `scripts/install.sh`. Nothing changes for the installed programs.

### Fixed

- Restored Parakeet downloads after the original upstream revision became unavailable. The base file checksums are unchanged.
- Dictated text no longer reaches a log, with or without `DICTATE_DEBUG`. Before, the debug log of the daemon, the
  speech streamer and the AI correction contained partial results, the final text, the raw speech and the AI input and
  output of window dictations. `DICTATE_DEBUG` now adds only timings, character and word counts and engine details; the
  debug lines of whisper.cpp, which print decoded tokens in builds with debug assertions, are dropped.
  `dictate transcribe --stream` no longer repeats the recognized text in its statistics on stderr (stdout carries it). A
  panic message that was built at run time (it can quote the text a slice or `unwrap` failed on) is withheld from the
  log and from the error event of an engine panic; the source location stays. The notice of a failed AI correction shows
  the HTTP code and a fixed hint instead of the server's own message (a server can repeat the text it rejected; Settings
  › AI › Test still shows the full message). No setting changes, nothing to do after the update, except that journals
  written by earlier versions with `DICTATE_DEBUG` set can still contain dictated text.

### Security

- The service of the daemon (`dictate.service`) has no network any more, it can write only its own folders and the one of the models,
  and system services and input devices that dictate does not use are closed in all units but the one of the diagnosis. Copy the unit again if you
  installed from source. Two setups need a drop-in now: a PulseAudio server on another machine (`PULSE_SERVER=tcp:…`), and saving through a `config.toml` that is
  a link into another folder ([docs/systemd-hardening.md](docs/systemd-hardening.md), "If your setup needs more").
- All units but the one of the diagnosis see in `/run` only what they need. An API key file below `/run`, for example in `/run/secrets`, needs a drop-in (same page); one
  on a drive below `/run/media` works as before. Copy the units again if you installed from source.

## [0.4.0] - 2026-12-13

### Added

- Per-profile speech model choice (`[[profiles]]` `model`, Settings › Profiles › Recognition; `E5`). Leave empty to use
  the global model (default unchanged; `config.toml` stores only overrides). Profile models load on first use while
  buffering audio so window switches do not lose a dictation. The daemon keeps at most two engines in memory (LRU) and
  at most one GPU/CUDA engine in VRAM at a time, always evicting before loading and unloading idle models after
  `idle_unload_s`. If a profile's model is missing or cannot load, dictate does not fall back silently to the global
  model: that dictation fails with an error naming the profile and model and opens Settings › Model directly, leaving
  other profiles unaffected (and repeated attempts on an unchanged broken profile model fail directly without evicting
  the working engine). When at least one profile sets its own `model`, a missing global model on `window_start` is
  reported after focus resolution via `Event::Error { model_missing: true }` plus a cancelled `Final` rather than
  synchronously in the `window_start` reply, so windows with a working profile model keep working (`dictate-ui` opens
  Settings › Model in both cases). Note for downgrades: once a profile saves a non-empty `model`, `config.toml`
  contains the new `model` key under `[[profiles]]`, which `dictate` ≤ 0.3.2 rejects (`deny_unknown_fields`); removing
  that line restores compatibility.
- Settings shows the selected speech engine's capabilities on the **Model**, **Profiles**, **General**, **Vocabulary**
  and **Recognition** pages (including "detected automatically" for fixed language and "not used by this model" for
  vocabulary/prompt hints on Parakeet).
- Automatic fallback without CUDA in the CUDA build (`dictate`, `E6`): if no CUDA GPU is found (for example with
  `CUDA_VISIBLE_DEVICES=` or a missing driver) or Whisper fails to load on the GPU, dictate never silently falls back to
  Whisper on the CPU. When ONNX support is compiled in and `parakeet-tdt-0.6b-v3-int8` (plus Silero VAD) is installed,
  the daemon and `dictate transcribe` automatically switch to Parakeet (CPU) while leaving `config.toml` untouched
  (transient GPU load failures retry CUDA in the background on a separate probe thread while idle, starting after 60 s
  and backing off to 10 min without blocking dictations or evicting cached profile engines, and immediately unload
  Parakeet from RAM once CUDA recovers; free GPU VRAM is checked via `cudaMemGetInfo` before Whisper loads on CUDA;
  without Parakeet installed, every dictation retries directly; `DICTATE_NO_FALLBACK=1` / `--no-fallback` disables
  automatic fallback for benchmarks). Otherwise the overlay shows a
  one-time clickable startup notice (via the E3a hint path) and each dictate attempt shows a clear message pointing to
  `dictate-cpu` and **Settings › Model** (which offers to download Parakeet when ONNX support is present). Profiles that explicitly set a Whisper model override fail clearly
  naming the profile and model instead of silently substituting Parakeet; global dictations and profiles without an
  override use the Parakeet fallback. **Settings › Model** and the daemon log (without content) show the active engine
  and reason. `dictate-cpu` continues to start directly with Parakeet without probing for a GPU.
- Local model benchmarking (`dictate bench <model>`, `E7`): `dictate bench --list` lists catalog speech models and their
  install/build status; `dictate bench <model> --dir <folder>` validates the catalog ID or local Whisper/Parakeet path
  first, loads its own copy once (with automatic CUDA fallback disabled, noting on stderr when a GPU benchmark runs next
  to a running daemon), and reports load and warm-up time, process RAM (`VmHWM` peak, pre-load `VmRSS` baseline, peak
  delta, and post-load `VmRSS`) and peak VRAM (own PID via `nvidia-smi`), final-pass latency and RTF per file (matching
  `dictate transcribe`), live-preview latency on a growing phrase (250 ms step, approximating the live streamer,
  respecting `Capabilities::preview_window` by default with `--no-preview-cap` for the uncapped prefix, `n/a` under
  1 s), and pooled / per-clip CER and WER whenever `<id>.txt` references exist (latency-only otherwise; orphaned `.txt`
  files are counted without logging names) with the normalization rule stated. Without `--dir`, it exits with code 2 and
  explains how to prepare a folder of 3 to 5 own sentences (`<id>.wav` and `<id>.txt`; no bundled samples or synthetic
  audio). Outputs a formatted table by default or versioned JSON (`"schema": 1`) with `--json` on stdout, and never
  writes clip wordings or transcripts to logs or output.

### Changed

- Updated dependencies (#58). Symphonia 0.6.1 improves handling of malformed audio files and fixes MP3 silence
  and Xing/VBRI checksum issues. egui/eframe 0.38 centers single-line text vertically and smooths scrollbar highlighting.
  `toml` 1.2.1 and `toml_edit` 0.25.17 accept TOML 1.1 syntax in `config.toml`, including multi-line inline tables.
  For HTTPS downloads, rustls 0.23.48 now prefers P-384 for classical key exchange and webpki-roots 1.0.12
  removes distrusted and email-only roots.

## [0.3.2] - 2026-12-09

### Fixed

- The **Download** list on the Model page no longer shows a model as **Installed** when this build cannot run it: a
  Parakeet folder in a build without the Cargo feature `onnx` shows "Not available: this build has no ONNX support",
  like the model picker and the **Installed** list above it.
- A model or Silero VAD file whose checksum does not match the catalog is no longer shown as installed there. The row
  says "Failed verification" and offers **Download again**, which takes the same path as a missing file: the new file
  replaces the old one only after its SHA-256 check passes, and nothing is deleted before that. A model folder with
  several files only gets the notice, because the download never replaces an existing folder.

## [0.3.1] - 2026-12-09

### Fixed

- A build without the Cargo feature `onnx` no longer offers Parakeet as if it could run it. The model page lists it as
  not available ("this build has no ONNX support") without a **Download** or **Use** button, Settings refuses to change
  the model to a Parakeet folder, and a configuration that already names one fails at the start with that cause instead
  of "Speech model or Silero VAD is missing". A model that is already configured and not available stays as it is when
  you save other settings; the model page shows it as not available, with the reason.
- Model and Silero VAD files that were downloaded before the verification records existed showed **Unverified** although
  their checksum matched. The settings window now checks existing catalog files against the catalog checksum in the
  background (the small Silero VAD at once), writes the record and shows **Verified**; a file that does not match
  shows **Checksum mismatch**. A value that is the built-in default (for example the Silero VAD path) is marked as such.

## [0.3.0] - 2026-12-03

### Added

- Optional lead-in (pre-roll) buffer (`features.preroll`, Settings › Audio › Lead-in), **off by default**. Normally the
  microphone opens when you press the shortcut, and a USB or Bluetooth microphone needs a moment to deliver its first
  sample, so the first syllable can be missing. With the lead-in on, `dictate daemon` keeps the microphone open for as
  long as it runs and puts the last 500 ms in front of a recording. **While it is on, the microphone stays open as long
  as the daemon runs and your desktop shows the microphone as in use, also while you are not dictating.** Nothing older
  than 500 ms and nothing outside a dictation is used: the audio lives only in a ring in the daemon's memory, is never
  written to disk or logged, and goes only into a recording you start. It follows the default microphone when you
  change it, and it is pinned to the microphone you chose, so it never records from another one. Details and the
  measurements behind the 500 ms are in the README (Lead-in: keep the microphone open).
- Optional level envelope in the capture trace, for aligning test fixtures without logging audio, and measurements of
  hotkey, capture and recognizer startup timing (`F5`), documented in the plan.

### Fixed

- The beginning of a dictation is no longer lost: capture starts before the focused window is looked up, leading audio
  is kept, and short speech spans are accepted by the recognizer.
- The niri recording bindings use a client without GTK, and the exit status of the hotkey client is checked, so a
  failing binding is reported instead of ignored.

### Development

- `scripts/check.sh` runs its heavy steps under the shared host lock.

## [0.2.1] - 2026-12-02

### Fixed

- Tests no longer depend on network DNS: `http::tests::slow_name_lookup_is_cancelled_and_dropped` now injects an
  offline resolver instead of resolving `nonexistent.invalid`, so `cargo test` and AUR `check()` pass reliably offline.

## [0.2.0] - 2026-12-02

### Added

- Optional `cuda` Cargo feature (on by default): building with `--no-default-features --features gui,ui` drops CUDA and
  NVIDIA driver dependencies so Whisper runs on the CPU, verified by a dedicated no-CUDA CI job (`E2`).
- ONNX Runtime speech engine (`onnx` Cargo feature, linked via `pkg-config` against system `libonnxruntime.so.1`) for
  NVIDIA Parakeet TDT 0.6B v3 int8 on the CPU with a capped 2-second preview window (`E3`).
- Expanded model catalog with engine, language, storage, memory, license and attribution metadata, checksummed
  multi-file downloads in Settings › Model, local file validation before loading, and **Verified** / **Unverified** /
  **Not installed** status indicators recording verified file sizes and modification times (`E4`).
- Guided first start and CPU packaging (`E3a`):
  - Builds with `onnx` and without `cuda` default to Parakeet int8 and Silero VAD (`scripts/verify-no-cuda.sh` verifies
    CLI batch, CLI `--stream` and PulseAudio null-sink daemon speech recognition without CUDA/NVIDIA libraries).
  - When models are missing, `dictate-ui` shows a one-time clickable hint and `dictate-settings` opens on **Model**
    with a **Download default model** banner (downloading the default model and Silero VAD with SHA-256 verification),
    while `Mod+E` / `Mod+Shift+E` route directly to Settings › Model.
  - Added the `dictate-cpu` AUR package (`packaging/aur/dictate-cpu/`, no `cuda`/`nvidia-utils`, `provides=('dictate')`)
    alongside `dictate` (`packaging/aur/`, built with both Whisper CUDA and Parakeet ONNX) and a comparison table in the
    README.
- Pause media while you dictate (`features.pause_media`, **on by default**, also for existing installations; Settings ›
  General › Media). A recording longer than 300 ms pauses exactly the MPRIS players that are playing at that moment
  (music players, and videos in browser tabs as far as the browser reports them over MPRIS) and resumes exactly those
  afterwards, if they are still paused: players that were already paused, that you restarted yourself or that are gone
  are left alone, and a quick second dictation keeps the music paused in between. It runs inside `dictate-ui` over the
  session bus (no `playerctl`, no child process), reads only `PlaybackStatus` (never titles or other metadata), logs
  only counts, limits every call to 400 ms and never delays dictation, even when a player hangs. If `dictate-ui`
  crashes during a recording, the player stays paused. No change to the systemd units
  (`docs/systemd-hardening.md`).
- History with search and short retention (`features.history`, still **off by default**: nothing is saved and no file
  is created while it is off). Switched on, entries are kept for `history.retention_days` (default **7**, 0 to 3650,
  0 = only `history.max_entries`) and deleted automatically at start, on a settings change, on every new entry, on every
  read and once an hour; rewrites are atomic and keep the file at 0600 (directory 0700). Settings › History gets a search
  field (case-insensitive substring of raw speech and final text, searched locally in the daemon), a switch between text
  and raw speech, per-entry "Delete" and the days field. New socket requests: `history` takes `query`, new
  `history_delete` takes an `id` returned by `history`. Search terms and entries never reach the log. Existing history
  files keep working; with the history off, an old file still expires by the same rule.
- `dictate-ui paste-last` (`Mod+Alt+E` in `niri/dictate-binds.kdl`) pastes the last dictation again through the same output
  path. The text is kept only in the memory of `dictate-ui` for 30 minutes (not configurable), is never written to disk
  or the log, and is dropped when the session locks or the next dictation replaces it. A cancelled dictation, the
  command palette's voice input and text actions are never remembered. Install `niri/dictate-binds.kdl` together with
  the new `dictate-ui`.
- `dictate transcribe FILE` reads WAV in any sample rate, channel count and bit depth (8/16/24/32-bit integer, 32-bit
  float), FLAC, MP3, Ogg Vorbis, M4A/AAC and WebM/MKV (Vorbis), decoded and resampled to 16 kHz mono in pure Rust
  (symphonia, rubato), no ffmpeg needed. Unsupported codecs (Opus), damaged, truncated, empty or oversized files (more
  than 2 hours or 2 GiB) end with a clear message and exit code 1. 16 kHz mono WAV files take the old path and give
  the same samples as before. `--stream` accepts the same formats.
- `dictate-ui.service` sets `LimitCORE=0`, so a crash leaves no core dump with that text.
- A GitHub Sponsors link (`.github/FUNDING.yml` and a section in the README).

### Changed

- The systemd user units are hardened. `dictate-ui.service` runs with a read-only view of the system and the home
  directory, without network and with a system call filter (`systemd-analyze security`: 9.2 to 1.4);
  `dictate.service` gets the options that do not change what the Linux diagnosis sees (9.2 to 5.9). Measurements and
  reasons are in `docs/systemd-hardening.md`. After updating the unit files run `systemctl --user daemon-reload` and
  restart both services; install `dictate-ui.service` only together with the `dictate-ui` of the same version. The
  AUR package installs the unit files of the release it builds, so it gets the hardened units with the next release.
- The "Settings" button in a panel starts the settings window through niri instead of as a child of the overlay, so
  the window does not inherit the overlay's sandbox.

### Fixed

- Silero VAD models under **Settings › Model › Installed** were previously offered as recognition models via **Use**;
  they are now labelled **Voice activity model** and **Use** sets the **Voice activity model** (`vad_model`) path.

## [0.1.0] - 2026-11-24

The first public release of dictate. The history before it stays private; the repository starts with a single commit.

### Added

- Live dictation for the niri compositor: hold `Mod+E` and speak, or toggle hands-free mode with `Mod+Shift+E`. An
  overlay shows the words while you speak, and the final text lands in the focused field through its input method,
  the clipboard (restored afterwards, never in terminals) or a virtual keyboard.
- Local speech recognition with whisper.cpp (`large-v3-turbo`, quantized) on an NVIDIA GPU, Silero VAD against
  invented words in pauses, and a boost for quiet microphones.
- Optional AI post-processing with your own key (Anthropic, OpenAI-compatible servers, local servers such as Ollama):
  clean-up, e-mail, translation and turning a spoken request into a structured prompt.
- Text actions on the selection (`Mod+I`, off by default): explain, analyze an error, explain code, translate, rephrase
  and refine a prompt, with a preview of what is sent and a secrets filter before any cloud request.
- Command palette (`Mod+Alt+Space`): windows, workspaces, programs, projects, media, volume, screenshots and lock,
  typed or spoken. Matching is local; the AI only picks an intent from a fixed catalog.
- Linux diagnosis (`Mod+Shift+I`, off by default): read-only probes from a fixed catalog, redaction and pseudonyms,
  the exact report as a preview, then causes and further read-only checks suggested by an AI.
- Settings window `dictate-settings` with model downloads, colors from the Noctalia palette and the system font.
- License GPL-3.0-or-later with an additional permission for NVIDIA CUDA, third-party notices in
  `THIRD-PARTY-LICENSES.txt`, a contributor license agreement (`CLA.md`), a security policy and a code of conduct.
- CI on GitHub: formatting, license checks, clippy and the mock tests on every push to `main` and every pull request.
- Package for Arch Linux in the AUR (`dictate`), built from the release tag with CUDA from the system; the PKGBUILD is
  in `packaging/aur/`.

[Unreleased]: https://github.com/derblub/dictate/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/derblub/dictate/compare/v0.3.2...v0.4.0
[0.3.2]: https://github.com/derblub/dictate/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/derblub/dictate/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/derblub/dictate/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/derblub/dictate/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/derblub/dictate/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/derblub/dictate/releases/tag/v0.1.0
