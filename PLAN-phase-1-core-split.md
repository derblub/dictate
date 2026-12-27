# Plan: Phase 1, split the Linux core and run the tools as separate programs

Status on 27 December 2026 at `2ffab53`: blocks 1–13 are on main. Block 12e was merged with the typed reader
retained for the daemon and compatibility commands (#150–152). Final acceptance (block 14) remains open.
The measurements below describe the starting point at `765cc5e` after #62.
The block descriptions record the original targets. Later results in each block supersede earlier proposals.

## 0. Goal and fixed decisions

Phase 1 is done when:

- the speech core is its own Rust library without UI, compositor, Pulse, file history or network,
- dictation with local corrections, shortcuts, vocabulary, profiles, punctuation and voice commands for text input works
  on its own,
- AI rewriting, the command palette, the diagnosis and the text actions run as separate programs,
- the old configuration is migrated,
- dictation runs under niri on CPU and CUDA without any additional service,
- all pull requests are merged.

Decisions that are fixed for this plan:

1. **Stays in dictation:** local corrections, shortcuts, vocabulary, profiles, punctuation, voice commands for text input.
2. **Become separate programs:** AI rewriting (`src/pipeline/ai.rs`), the palette (`pal_*`), the diagnosis and system
   probes (`diag_*`), the text actions on the selection (`act_*`). Each is its own process with its own rights,
   settings and updates. Dictation and each tool talk over a narrow, documented interface. Dictation gets no plug-ins.
   A tool never links against dictation internals, and the two sides share no internal data structure.
3. **Native front ends come later** (Swift and Kotlin over UniFFI). So the core depends on nothing from UI, compositor
   (`niri-ipc`, `gtk4`, `gtk4-layer-shell`, `egui`, `eframe`, `wayland-*`), `libpulse*`, file history or network.
   Audio enters as normalised mono PCM, 16 kHz, in blocks over a bounded queue. The core emits the level, the running
   text, the final text or an abort, each with a session number.
4. **Linux keeps its service and socket.** `dictate.service` and `$XDG_RUNTIME_DIR/dictate.sock` stay.

## 1. Measurement of shared state

Only read-only commands were used (`rg`, `cargo tree --offline`, small Python counters over `src/`; see appendix A).
Counts exclude `//` comments. They are lower bounds where noted.

### 1.1 Overview

| # | Shared state | Count | Where | Consequence for the cut |
|---|---|---:|---|---|
| S1 | **`Config` monolith**: one struct with 25 top-level sections, passed by value or `&Config`. There is no global `Config` static. | 64 `&Config` occurrences in 10 modules; 17 public config types in one 3,495-line file; daemon reads 12 sections incl. `ai`, `actions`, `palette`, `diagnose` | `daemon` 19, `diagnose` 11, `engine` 8, `stream` 7, `pipeline` 5, `actions` 5, `simulate` 4, `bench` 2, `models` 2, `main` 1 | Core and engines must take small option structs instead of `&Config` (block 2). The file splits into one versioned file per program (block 7). |
| S2 | **One daemon process serves every tool.** | 22 of 38 `Request` variants belong to tools (`act_*` 5, `pal_*` 5, `diag_*` 10, `ai_*` 2; `PaletteVoice` stays with dictation); 60 lines in `daemon.rs` match a tool request | `src/protocol.rs`, `src/daemon.rs` | Each tool block removes one family from the dictation protocol and leaves a forward for the transition release (blocks 8 to 11). |
| S3 | **`src/pipeline/ai.rs` is the AI client for everyone.** | used by `diagnose` 22, `daemon` 17, `palette` 6, `pipeline::process` 3, `actions` 3, `gui` 2; 3 process-wide `OnceLock<Mutex<HashMap>>` caches (thinking, tool capabilities, token parameter) | `pipeline/ai.rs:384`, `:486`, `:549`; `INPUT_GUARD` and `ASK_FRAME` sit in `config.rs:490`, `:502` | The client moves to a leaf crate used only by tools (block 3). The dictation path calls `ai::rewrite_with` today (`pipeline/mod.rs:161`); that call becomes a hand-off (block 8). |
| S4 | **`actions` doubles as the guard library.** | 91 references from outside: `bin/dictate-ui` 24, `diagnose` 13, `ui` 12, `config` 11 (`BUILTIN`), `daemon` 10, `protocol` 7, `palette` 7, `gui` 5, `pipeline` 1, `sock_client` 1 | `secrets::{scan, residue, describe, KINDS}`, `store::{SecretText, wipe, Source}`, `markdown::{code_blocks, fenced_ranges}` | Secret filter, `SecretText` and `wipe` move to a leaf crate before any tool leaves (block 3). |
| S5 | **Files compiled into several binaries via `#[path]`.** | 10 inclusions: `config.rs` and `actions/mod.rs` into `dictate-ui` and `dictate-settings`; `protocol.rs`, `sock_client.rs`, `ui/mod.rs` into `dictate-ui`; `src/ui/` into `dictate-settings`; `ui/ctl.rs` into `dictate-hotkey` | `bin/dictate-ui/main.rs:52-64`, `bin/dictate-settings.rs:33-43`, `bin/dictate-hotkey.rs:30` | Invisible to `crate::` cross-reference counts. Crates replace every inclusion (blocks 3 and 6). |
| S6 | **Module cycles and tool-to-tool links.** | `config` ↔ `actions` (11 / 9), `daemon` ↔ `palette` (6 / 2, `MAX_PAL_RESOLVE_LINE`), `palette` ↔ `diagnose` (4 / 1: `catalog::Term`, `profile::Profile`, `service::DISABLED` against `write_atomic`), `palette`/`diagnose` → `protocol` (`SessionEnv`, `Reply`, `DIAG_COLLECT_REPLY_TIMEOUT`), `stream` → `pipeline::vocabulary` 3, `engine` → `pipeline::vocabulary::prompt_base` 1, `filter` → `engine::Segment` 1, `palette` → `ui` 4 | see table 1.3 | Broken in place before any move (block 2). |
| S7 | **Process-wide statics on the core path.** | `engine/whisper.rs:70-74`: 5 (`WHISPER_LOG_INIT`, `WHISPER_LOAD_LOCK`, `WHISPER_WATCHING`, `WHISPER_GPU_FALLBACK_SEEN`, `WHISPER_FILE_ERR_SEEN`); `engine/parakeet.rs:306`: ORT environment; `pulse_capture.rs:91-108`: 3 public atomics; `daemon.rs:1342-1346`: 2 public test knobs | 47 `static` items in total, 24 `OnceLock`/`thread_local!` lines; most of the rest are tool-side or test counters | Whisper statics stay in the engine crate (one whisper.cpp log hook per process is a real global). Test knobs become constructor parameters. |
| S8 | **Environment variables read inside library code.** | 38 reads in 22 files, 17 distinct `DICTATE_*` names | `engine/mod.rs:123` (`DICTATE_NO_FALLBACK`), `protocol.rs:855-858` (`DICTATE_SOCKET`, `XDG_RUNTIME_DIR`), `ui/ctl.rs` (`DICTATE_UI_SOCKET`), `simulate.rs` (`DICTATE_TUNE`, `DICTATE_SIM_TAIL_MS`); `DICTATE_DEBUG` is read in two places only (`main.rs:92`, `gui/layout_log.rs:67`) | Core and engines read no environment; the binaries read it once and pass values in (block 2). |
| S9 | **Second entry protocol for key bindings.** | 8 bindings in `niri/dictate-binds.kdl`, 3 of them open tools (`dictate-ui actions`, `dictate-ui diagnose`, `dictate-ui palette`); commands travel as `UiCmd` over `DICTATE_UI_SOCKET` (`src/ui/ctl.rs`, also compiled into `dictate-hotkey`) | `niri/dictate-binds.kdl:12-19`, `src/ui/ctl.rs` | Each tool block gives the tool its own entry (`dictate-actions open`, ...) and keeps the old one as a relay for the transition release. |

The three largest shared states are S1 (`Config`, 64 `&Config` occurrences over 10 modules), S4 (`actions` as guard
library, 91 outside references) and S2 (22 of 38 protocol requests owned by tools). S3 is the most sensitive one,
because it carries `INPUT_GUARD`, `ASK_FRAME` and every network call.

### 1.2 Configuration sections read per module

Field accesses through `cfg.`, `config.`, `self.cfg.` and `desired()`; a lower bound (the settings window works on its
own DTO, `gui` has 70 `config::` references but only 23 counted field accesses).

| Module | `&Config` occurrences | Field accesses | Sections read |
|---|---:|---:|---|
| `daemon` | 19 | 52 | `ai` 9, `actions` 9, `features` 8, `source` 5, `palette` 5, `idle_unload_s` 4, `profiles` 3, `max_listen_s` 3, `history` 3, `model`, `diagnose`, `overlay` |
| `pipeline` | 5 | 30 | `features` 11, `vocabulary` 7, `profiles` 4, `initial_prompt` 4, `ai` 3, `typing` 1 |
| `actions` | 5 | 26 | `actions` 12, `ai` 12, `language` 2 |
| `gui` | 0 | ≥ 23 | `palette` 11, `diagnose` 5, `ai` 4, `typing` 2, `max_gain_db` 1 |
| `diagnose` | 11 | 22 | `diagnose` 16, `ai` 6 |
| `stream` | 7 | 13 | `step_ms`, `final_beam_size`, `blocklist`, `commit_silence_ms`, `max_phrase_ms`, `max_gain_db` |
| `engine` | 8 | 4 | `threads`, `final_beam_size`, `language` |
| `bench`, `models`, `simulate`, `main` | 9 | 9 | `threads`, `language`, `final_beam_size`, `model`, `vad_model` |

Signatures that already take a section: `&PaletteCfg` 16 (palette), `&DiagnoseCfg` 14 + 3 (diagnose, gui),
`&AiCfg` 13 (pipeline) + 6 elsewhere. Those sections can move with their tool unchanged.

### 1.3 Cross-references between modules

`crate::x` and `dictate::x` paths, outgoing, `#[path]` inclusions not included (see S5).

| From | To (count) |
|---|---|
| `daemon` | `engine` 40, `pipeline` 22, `config` 11, `actions` 10, `palette` 6, `models` 5, `audio` 2, `stream` 2, `diagnose` 1, `preroll` 1, `protocol` 1 |
| `stream` | `engine` 14, `pipeline` 3, `config` 1, `filter` 1, `gain` 1 |
| `engine` | `models` 22, `config` 4, `pipeline` 1 |
| `pipeline` | `config` 13, `http` 1, `actions` 1 |
| `palette` | `actions` 7, `config` 5, `ui` 4, `diagnose` 4, `protocol` 3, `pipeline` 3, `daemon` 2 |
| `diagnose` | `actions` 13, `config` 11, `pipeline` 9, `protocol` 2, `palette` 1 |
| `bin/dictate-ui` | `ui` 65, `actions` 24, `protocol` 6, `config` 6, `sock_client` 4 (plus own modules) |
| `gui` | `config` 70, `models` 10, `ui` 7, `actions` 5, `engine` 1 |
| `ui` | `actions` 12, `config` 3, `protocol` 2 |
| `config` | `actions` 11 |
| `protocol` | `actions` 7, `config` 1 |
| `filter`, `gain`, `models` | `engine` 1 + `config` 1; `config` 1; `config` 8 |

### 1.4 Size per area

| Area | Lines (incl. tests in the file) |
|---|---:|
| Core candidates: `stream`, `gain`, `filter`, `preroll`, `engine/*`, `models`, `decode`, `wav` | 5,688 |
| Local final text: `pipeline/{mod,commands,vocabulary,profile}` | 1,252 (+ `history` 614) |
| Linux service: `daemon`, `protocol`, `sock_client`, `audio`, `pulse_capture` | 6,757 |
| AI rewriting: `pipeline/ai.rs` (+ settings page) | 1,978 (+ 312) |
| Text actions: `actions/*` (+ `dictate-ui` `act`, `primary`, `clip`; settings page) | 5,055 (+ 1,162; 270) |
| Palette: `palette/**` (+ `src/ui` `pal_*`, `cmdpal*`; `dictate-ui` `pal*`; settings page) | 11,813 (+ 4,261; 1,455; 487) |
| Diagnosis: `diagnose/**` (+ `src/ui` `diag_*`, `boot_hint`; `dictate-ui` `diag*`; settings page) | 22,834 (+ 3,864; 1,440; 446) |
| Shared: `config.rs` 3,495, `http.rs` 1,027, `src/ui` 14,734, `src/bin/dictate-ui` 11,012, `src/gui` 9,899 | |

### 1.5 Order derived from the measurement

1. Pin today's behaviour before anything moves (block 1).
2. Break the cycles and narrow `&Config` in place, while everything still compiles as one crate (S1, S6, S7, S8;
   block 2). Moving first would turn each cycle into a crate cycle that does not compile.
3. Move the leaves that everyone shares and that carry the safety rules (S3, S4: guard, network, AI client), so the
   tools can later leave without linking dictation (block 3).
4. Cut the core, then the engines and the local final text, then put the Linux service on the core and replace the
   `#[path]` inclusions with crates (blocks 4 to 7; S5).
5. Move the tools out, each with its backend, window and settings page, smallest interface first: AI rewriting, text
   actions, palette, diagnosis (blocks 8 to 11; S2, S3).
6. Split the configuration once every owner of a section exists (block 12; S1).
7. Harden the dictation unit, package and accept (blocks 13 and 14).

## 2. Target layout: Cargo workspace

The repository root stays the package `dictate` (Linux service and CLI), so `tests/`, `.github/workflows/ci.yml`,
`packaging/aur/*`, `scripts/verify-no-cuda.sh` and the user units keep working through the whole phase. New crates live
under `crates/`. Binary names follow the existing `dictate-*` pattern.

### 2.1 Crates and dependency rules

The forbidden column is the end state. Rules marked with a block number become active in that block (section 2.2).

| Crate | Kind | Purpose | Allowed normal dependencies | Forbidden (checked) |
|---|---|---|---|---|
| `dictate-core` | lib | Session: input queue, gain, VAD gating, phrase cutting, streaming agreement, final pass, cancel; `Recognizer` and `Vad` traits; level, partial, final and abort events with session number | `std`, `anyhow` or `thiserror`, `tracing` (facade), `unicode-segmentation` | every other `dictate-*` crate; `whisper-rs`, `ort`; `libpulse*`, `gtk4*`, `niri-ipc`, `wayland-*`, `eframe`, `egui`; `rustls`, `socket2`, `httparse`, `url`, `webpki-roots`; `dirs`, `toml*`; `signal-hook` (from block 4) |
| `dictate-engines` | lib | Whisper (CPU or CUDA feature) and Parakeet (`onnx` feature) behind `Recognizer`; Silero VAD behind `Vad`; CUDA detection and fallback plan | `dictate-core`, `dictate-models`, `whisper-rs`, `ort` (optional), `sha2`, `anyhow`, `tracing`, `serde` | UI, compositor, Pulse and network crates as for the core; `dictate-finish` and every crate above it (from block 5) |
| `dictate-finish` | lib | Local final text: voice commands for text input, punctuation, corrections, shortcuts, vocabulary prompt, profile selection by app id. No AI, no program start | `serde`, `serde_json` (no other dictate crate since block 7: `tail_chars` is a copy of the one in the core, tested against it) | network, UI, Pulse, `dictate-core` (from block 7), `dictate-engines`, `dictate-ai` (from block 5) |
| `dictate-guard` | lib | Secret filter, `SecretText`, `wipe`, fenced code ranges, the panic hook without content (`panic_report`, since block 7: daemon, overlay and settings window share it) | `std`, `serde` | network, UI, every other `dictate-*` crate (from block 3) |
| `dictate-net` | lib | The one HTTP/1.1 client (today `src/http.rs`): rustls with webpki roots, cancellable connect, no "ignore certificate" | `rustls`, `webpki-roots`, `httparse`, `socket2`, `libc`, `url` | every `dictate-*` crate (from block 3) |
| `dictate-ai` | lib | Provider client: ask, structured answer, model list, streamed deltas, cancel flag, capability caches (since block 8); re-exports `dictate-ai-config`, so a tool links one AI crate | `dictate-ai-config`, `dictate-net`, `serde_json`, `dirs` (`~/` in the key path), `unicode-segmentation` (grapheme boundaries of streamed answers) | `dictate-core`, `dictate-engines`, `dictate-finish`, `dictate-protocol` (from block 3); `dictate-config`, `dictate-models`, UI, Pulse (from block 8) |
| `dictate-ai-config` | lib | The network-free part of the AI: `AiCfg` (the section `[ai]`), presets, `INPUT_GUARD`, `ASK_FRAME`, the default prompts of the modes, `BUILTIN_MODES` and the list of superseded prompts (PR #76). Split from `dictate-ai` in block 8 (see the decision there), so that the configuration and the front ends link the AI types without the network. Since block 9 also the reader of `[ai]` for the separate programs (`ai_from_value`) and the catalogue of the built-in text actions (`actions::BUILTIN`, `ACTION_PROMPTS`, the bounds of `[actions]`), which `dictate-config` re-exports | `serde`, `serde_json` (`expand_modes`, since block 8), `url` | every `dictate-*` crate, network, UI, Pulse; allow list (from block 8) |
| `dictate-protocol` | lib | Wire types of the dictation socket (JSON lines), socket path, client, the control socket of the overlay (`ctl`, shared with `dictate-hotkey`); also the wire types `Source` (`act_grab`) and `OverlayCfg` (the `overlay` event), which block 7 moved here; the peer checks `peer` re-export those of `dictate-socket` (block 9) | `serde`, `serde_json`, `anyhow`, `dictate-guard`, `dictate-socket` (from block 9; brings `libc` and `tracing`, also into `dictate-hotkey` through this crate) | network (`dictate-net`, `url`, TLS crates), UI, engines, the core, the configuration, every tool crate (from block 7) |
| `dictate-socket` | lib | The socket server and the peer checks that every program shares (from block 9, decision of 18.12.2026): the private directory of a socket or lock file, the uid of the other end (`SO_PEERCRED`), and the server of the tools (mode 0600 from the start, lock file, socket activation, uid check, connection slots, one deadline per line); since block 9c-2b also the wire types and the panel's client of the panel session on the overlay's `ui.sock` (`panel`), and the process id of the other end; from block 10 also `private_file` (owner-only atomic file writes, moved from `src/private_file.rs` for `frecency.json` and the diagnosis boot hint) and the palette panel session messages (`kind = "palette"`). `dictate-protocol` re-exports its checks; `dictate-text` serves on it, the later tools too | `dictate-guard`, `serde_json`, `libc`, `tracing` | everything else: no program, configuration, network, UI or audio server (allow list, from block 9) |
| `dictate-tool-config` | lib | The settings of the tools as their programs read them (from block 12c-1): types, defaults, bounds and messages of `[actions]`, `[palette]` and `[diagnose]`, moved out of the service programs so that the settings windows check with the same code | `dictate-config-files`, `dictate-ai-config`, `dictate-guard`, `serde`, `serde_json`, `toml`, `url` | network, UI, `dictate-ai`, `dictate-config`, `dictate-protocol`, every program crate (from block 12c-1) |
| `dictate-config-files` | lib | The set of configuration files (block 12): which file holds which key, the composed document in the shape of the old `config.toml`, and private locked writing. It knows no setting of a program | `dictate-socket` (private files), `toml`, `toml_edit`, `libc` | every other `dictate-*` crate, network, UI, Pulse (from block 12) |
| `dictate-config` | lib | Dictation configuration: types, defaults, validation, reload kinds, file location, migration logic; it re-exports the catalogue of the built-in text actions (`actions::BUILTIN`, `ACTION_PROMPTS`), which lives in `dictate-ai-config` since block 9. Tool sections stay typed as before until their tool block, then opaque TOML (block 12 at the latest); the `[ai]` section is typed through `dictate-ai-config` until block 12 (see the decisions in blocks 7 and 8) | `serde`, `serde_json`, `toml`, `toml_edit`, `serde_path_to_error`, `dirs`, `url`, `dictate-models`, `dictate-protocol`, `dictate-finish` (profile type), `dictate-ai-config` (until block 12) | network (`dictate-net`, TLS crates), `dictate-ai` (from block 8), UI, engines, the core, Pulse, every tool crate (from block 7) |
| `dictate-models` | lib | Model catalogue and file checks without loading anything (`CATALOG`, `Engine`, `find`, `default_vad_entry`, `Accepts`: what an engine kind takes, the one table behind the hints of the settings window and the capabilities of the engines); features `cuda` and `onnx` say how the build was made. The SHA-256 check stays in `dictate-settings` | `serde_json`, `dirs` | every other `dictate-*` crate, `whisper-rs`, `ort`, network, UI, Pulse (from block 7) |
| `dictate-gtk-kit` | lib | Pieces of the Linux front ends that more than one program shares. Block 7 moved the colour palette, the pixel wave and the file helpers (no GTK needed, so the settings window links them without a GTK library); GTK code (layer-shell panel, keys, lock, markdown view) joins when a second GTK program needs it, in the blocks of the tools. **When GTK code moves in, the GTK parts go behind a cargo feature that `dictate-settings` and `dictate-egui-kit` do not enable, or the kit splits into a plain kit and a GTK kit** (those two deny `gtk4*`; the block that moves the code does that and relaxes no rule). **Block 9c took the split** (a feature holds in the unified workspace build, see block 9): the plain parts of the panels (`gate`, `markdown`, `panel`) are here, the GTK window is `dictate-gtk-panel`. From block 10 also `panel::CallErr` (shared by the palette and diagnosis panels) and `programs` (`Exe`, `Programs`, `Launch`, `settings_launch`, pure `std` executable/directory checks shared by `dictate-ui` and `dictate-palette-panel`) | `serde_json`, `libc`; `dictate-guard` for the tests | `dictate-core`, `dictate-engines`, `dictate-ai`, `dictate-protocol` (from block 7); `gtk4*`, `niri-ipc`, `dictate-gtk-panel` (from block 9) |
| `dictate-gtk-panel` | lib | The GTK window of the panels of the overlay, `dictate-actions-panel` (since block 9c, decision of 19.12.2026 in block 9) and `dictate-palette-panel` (from block 10): shell with header, rows and buttons, stylesheet, key routing to the program's entries, height fit over the compositor calls the program passes in (`WindowSizer`), layout log | `gtk4`, `async-channel`, `tracing`, `dictate-gtk-kit`, `dictate-guard` | every program and tool crate, `dictate-core`, `dictate-engines`, `dictate-finish`, `dictate-models`, `dictate-ai*`, `dictate-protocol`, `dictate-socket`, `dictate-net`, `dictate-config`, `dictate-egui-kit`, network, Pulse, `niri-ipc`, egui (from block 9) |
| `dictate-egui-kit` | lib | Theme, fonts, widgets, file watcher and layout trace of the settings windows | `egui`, `skrifa`, `dirs`, `libc`, `dictate-gtk-kit` (palette and wave) | as `dictate-gtk-kit` (from block 7) |
| `dictate` (root) | bin + lib | Linux service and CLI: Pulse capture, pre-roll ring, socket server, history, bench, file transcription, simulate, dictation config, migration command | `dictate-core`, `dictate-engines`, `dictate-finish`, `dictate-protocol`, `dictate-guard`, `dictate-socket` (the hang-up watch, block 9c), `libpulse*`, `signal-hook`, `toml*`, `dirs`, `symphonia`, `rubato`, `hound` | `gtk4*`, `egui`, `eframe`, `niri-ipc` (from block 3); every tool crate (from block 8); `dictate-ai`, `dictate-net`, `rustls`, `socket2`, `httparse`, `webpki-roots` (from block 11) |
| `dictate-ui` | bin (with a library of its parts without GTK, for the unit tests and for the tests of the root package that need both sides of a wire format) | Overlay, hold to talk, text output into the focused field; the panel session on `ui.sock` (block 9c-2b, extended for the palette in block 10c-1) | `dictate-protocol`, `dictate-config`, `dictate-gtk-kit`, `dictate-gtk-panel` (from block 9), `dictate-socket` (the wire types of the panel session, block 9c-2b), `dictate-guard`, `gtk4*`, `niri-ipc`, `wayland-*` | `dictate-core`, `dictate-engines`, `dictate-net` (from block 7); `dictate-ai` (**from block 8**: the typed configuration links only `dictate-ai-config`, see block 8); every tool crate (from block 8); `dictate-actions-panel` (from block 9c-2b); `dictate-palette-panel` (from block 10c-2) |
| `dictate-settings` | bin | Settings window of dictation only | `dictate-protocol`, `dictate-config-files`, `dictate-models`, `dictate-egui-kit`, `dictate-gtk-kit`, `dictate-guard`, `dictate-model-download` (model downloads only), `dictate-socket` (no core dump) | `dictate-core`, `dictate-engines`, every tool crate, `dictate-ai`, `dictate-config`, `dictate-ai-config`, `dictate-gtk-panel` |
| `dictate-hotkey` | bin | Short-lived client for niri bindings | `std`, `dictate-protocol` | everything else (from block 7) |
| `dictate-text` | bin | AI rewriting of the final text of a dictation session (D1, D2) | `dictate-ai`, `dictate-guard`, `dictate-socket` (from block 9), `dictate-gtk-kit`, `dictate-egui-kit` | `dictate`, `dictate-core`, `dictate-engines`, `dictate-finish`, `dictate-protocol`, the other tools (from block 8) |
| `dictate-actions` | bin | Text actions on PRIMARY with preview (D1): the socket-activated service with network access and the key file; `dictate-actions open` relays the shortcut to the overlay, whose child execs `dictate-actions-panel` (block 9c-2b) | as `dictate-text`, plus `dictate-socket` | as `dictate-text` (from block 9); `gtk4*`, `niri-ipc`, `wayland-*` (from block 9); `dictate-gtk-panel`, `dictate-actions-panel` (from block 9c-2b); `dictate-palette-panel` (from block 10c-2) |
| `dictate-actions-panel` | bin | The window of the text actions (from block 9c-2b, decision 1 of 9c-2b): automaton and view of the panel, focus read-only over niri (decision (2) of 18.12.2026), a client of `dictate-actions.sock` for every AI request and of the overlay's panel session on `ui.sock` for the selection, Replace and Copy | `gtk4`, `async-channel`, `dictate-gtk-panel`, `dictate-gtk-kit`, `dictate-guard`, `dictate-socket`, `niri-ipc`, `serde_json`, `tracing` | `dictate-ai*`, `dictate-net`, `rustls*`, `socket2`, `http*`, `url`, `webpki-roots` (no provider client, never the key file), `dictate-protocol`, `dictate-config`, `dictate-core`, `dictate-engines`, `dictate-finish`, every program crate (from block 9c-2b); `dictate-palette-panel` (from block 10c-2); `deny-src` on `std::net` and `std::fs` |
| `dictate-palette` | bin | Command palette service (block 10, split as `dictate-actions` in block 9c-2b): socket-activated service with network access, the key file and `StateDirectory=dictate-palette` (`frecency.json`); serves the five `pal_*` requests; `dictate-palette open` relays the shortcut to the overlay, whose child execs `dictate-palette-panel` | `dictate-ai`, `dictate-guard`, `dictate-socket`, `toml`, `dirs`, `url`, `serde`, `serde_json`, `tracing` (plus `dictate-gtk-kit` and `dictate-egui-kit` from block 12) | as `dictate-actions` (from block 10); `gtk4*`, `niri-ipc`, `wayland-*`, `dictate-gtk-panel`, `dictate-actions-panel`, `dictate-palette-panel` (from block 10) |
| `dictate-palette-panel` | bin | The window and command executor of the palette (from block 10c-2, matching `dictate-actions-panel`): automaton, URL/context/execution logic, short-runner host, view, niri IPC (window/workspace queries, actions and spawns), direct client of `dictate-palette.sock` and client of the overlay's panel session on `ui.sock` (`kind = "palette"`, for lock, voice, notices and handoffs; never PRIMARY or CLIPBOARD) | `gtk4`, `async-channel`, `dictate-gtk-panel`, `dictate-gtk-kit`, `dictate-guard`, `dictate-socket`, `niri-ipc`, `serde`, `serde_json`, `tracing` | as `dictate-actions-panel` (from block 10c-2): `dictate-ai*`, `dictate-net`, every HTTP or TLS crate (`url` included), `dictate-protocol`, `dictate-config`, `dictate-core`, `dictate-engines`, `dictate-finish`, `dictate-models`, `dictate-egui-kit`, every program and tool crate (`dictate-palette` and `dictate-actions-panel` included), `whisper-rs*`, `ort`, `libpulse*`, `eframe`, `egui`, `wayland-*`; `deny-src` on `std::net` and `std::fs` |
| `dictate-diagnose` | bin | Read-only probe catalogue, reports, AI explanation, diagnosis panel | as `dictate-text` | as `dictate-text` (from block 11) |

A tool never links dictation internals and never another tool: that is the forbidden column of the four tool rows.
Dictation stops linking `dictate-net` and `dictate-ai` in block 11, when the last AI caller has left the daemon; from
then on `dictate.service` needs no network.

### 2.2 Dependency check

New step `deps` in `scripts/check.sh` (cheap, runs before `clippy`), implemented in `scripts/check-deps.sh`. The policy
lives as data in `scripts/deps-policy.txt`, one line per rule: `crate  deny  package-pattern`. Each block adds the rules
it makes true, so the step is green after every block and never relaxed afterwards. For each crate the script runs
`cargo tree --offline --locked -e normal -p <crate> --prefix none --format {p}` once per feature set
(`--no-default-features`, default, `--features onnx`) and stops at the first forbidden package, printing crate, feature
set and the path from `cargo tree -i <package> -p <crate>`. CI runs it in the `lint` job. Since the review of block 4 a crate
can also have an allow list (`crate  allow  package-pattern`): then every package of its tree, its build and dev
dependencies included (`-e normal,build,dev`), must be listed; `dictate-core` has one, because deny rules alone let
unnamed UI or audio crates and dev dependencies through. Since the review of block 8 (N8) a crate without an allow list
is checked with `-e normal,build`: a build dependency runs its build script on the build machine, so a deny rule holds
for it too; dev dependencies stay allowed there, because they are linked only into the crate's tests. The format in
full is in the header of the policy file.

### 2.3 Public API sketches

`dictate-core` (new in block 4; today `stream::Streamer`, `stream::Tuning`, `preroll::Ring` and `engine::Engine`
exist, but neither a session number nor a bounded input queue):

```rust
pub struct SessionId(pub u64);

/// Mono PCM, 16 kHz, f32 in [-1, 1]. The platform adapter resamples and downmixes.
pub struct AudioBlock { pub session: SessionId, pub samples: Box<[f32]> }

pub struct SessionOptions {
    pub language: String, pub step_ms: u64, pub commit_silence_ms: u64, pub max_phrase_ms: u64,
    pub max_listen_s: u64, pub final_beam_size: usize, pub max_gain_db: u32, pub threads: usize,
    pub blocklist: Vec<String>, pub prompt: String, // vocabulary prompt prepared by dictate-finish
    pub queue_ms: u64,                               // bound of the input queue in audio time (block 6)
}

pub enum Event {
    Level { session: SessionId, rms_db: f32 },
    Partial { session: SessionId, stable: String, tail: String },
    Final { session: SessionId, text: String },
    Aborted { session: SessionId, reason: AbortReason },
}
pub enum AbortReason { Cancelled, AudioLost, EngineFailed(String), TooLong }

pub trait Recognizer: Send {
    fn decode(&mut self, pcm: &[f32], opts: &DecodeOptions) -> anyhow::Result<Vec<Segment>>;
    fn capabilities(&self) -> Capabilities;
}
pub trait Vad: Send { fn speech(&mut self, pcm: &[f32]) -> anyhow::Result<Vec<SpeechSpan>>; }
pub trait EventSink: Send { fn emit(&self, event: Event); }

pub struct Session { /* ... */ }
impl Session {
    pub fn start(id: SessionId, recognizer: Box<dyn Recognizer>, vad: Box<dyn Vad>,
                 opts: SessionOptions, sink: Box<dyn EventSink>) -> Self;
    /// Returns at once. A full queue drops the next preview, a gap in the audio ends the session with `AudioLost`.
    pub fn feed(&self, block: AudioBlock) -> Result<(), Backpressure>;
    pub fn finish(self);
    pub fn cancel(self);
}
```

The capture side hands blocks over and returns; recognition and drawing happen elsewhere. Under load the core gives up
previews before it gives up audio; if audio is missing it ends the session with a visible reason instead of guessing.
Every event names its session, so a front end can compare it with the session it started and check focus and field
again before it types. A profile that names a missing model fails; a fallback happens only on the local machine and is
shown.

`dictate-engines`:

```rust
pub struct EngineOptions { pub model: PathBuf, pub vad_model: PathBuf, pub threads: usize, pub allow_fallback: bool }
pub fn load(opts: &EngineOptions, env: &CudaFallbackEnv) -> anyhow::Result<Loaded>; // Loaded { recognizer, vad, status }
pub fn plan_global(opts: &EngineOptions, env: &CudaFallbackEnv, runtime_gpu_failure: Option<&str>) -> GlobalPlan;
pub fn capabilities_for_path(path: &Path) -> Capabilities;
pub mod models { pub fn catalogue() -> &'static [ModelSpec]; pub fn verify(path: &Path) -> Result<(), ModelFileError>; }
```

`dictate-finish`:

```rust
pub struct FinishOptions { pub features: Features, pub vocabulary: Vocabulary, pub profiles: Vec<Profile>, pub typing: Typing }
pub fn finish(opts: &FinishOptions, raw: &str, app: Option<&str>, last: Option<&Typed>) -> Output; // Output { text, command, ai_mode }
pub fn prompt_for(opts: &FinishOptions, app: Option<&str>, tail: &str) -> String;
```

Block 5b built this differently without changing behaviour: `FinishOptions<'a>` borrows from `Config` (it is not an
owned value), and the AI step is not a function of the crate but a `&mut dyn FnMut` closure (`RewriteStep`) that the
caller passes to `process`. `prompt_for(opts, app, tail)` does not exist yet; the crate has `vocabulary::prompt_base`
with plain arguments. The sketch stays the target for block 8; a front end or UniFFI needs owned mirror types for the
borrowing and closure-based parts.

`dictate-guard`: `secrets::{scan, residue, describe, KINDS}`, `SecretText`, `wipe`, `wipe_bytes`,
`markdown::{code_blocks, fenced_ranges}`, moved unchanged.

`dictate-ai`: `ask`, `ask_structured`, `list_models`, `rewrite_as`, `AskOpts`, `CancelFlag`, `AiError`, `Provider`,
`AiCfg`, `INPUT_GUARD`, `ASK_FRAME`, moved from `pipeline/ai.rs` and `config.rs` with their tests (no `temperature` to
Anthropic, guard before every mode and action prompt, `ASK_FRAME` only for `ask`).

`dictate-protocol`: `Request`, `Reply`, `State`, `socket_path()`, `Client` for the 16 dictation requests, plus the
transition forward of section 2.4.

### 2.4 Interface between dictation and a tool

- Each tool listens on its own socket `$XDG_RUNTIME_DIR/dictate-<tool>.sock` (JSON lines, mode 0600, peer uid check as
  today), documented in `docs/interfaces/<tool>.md` with example lines in `docs/interfaces/<tool>.jsonl`. Both sides
  test against the same example file; neither side links the other's types. Messages per tool:
  - `dictate-text`: `rewrite` (mode, text; answer text), `ai_models`, `ai_test`.
  - `dictate-actions`: the five `act_*` requests.
  - `dictate-palette`: `pal_resolve` (with the session environment), `pal_ask`, `pal_chosen`, `pal_sources_refresh`,
    `pal_frecency_clear`; a diagnosis intent becomes a `diag_plan` request to `dictate-diagnose` with profile name and
    term strings, validated there.
  - `dictate-diagnose`: the ten `diag_*` requests.
  - Dictation offers tools one request: `dictate` with the target (`palette`), which starts a session whose final text
    goes only to the requesting tool (today `PaletteVoice`).
- Text crosses the interface only over the socket, never as an argument, environment variable or file, and is never
  logged on either side.
- Transition release: the dictation socket still accepts `act_*`, `pal_*`, `diag_*` and `ai_*` and relays them line
  by line to the tool socket, including streamed intermediate lines (`act_run` deltas, `diag_collect` progress); if the
  client hangs up, dictation closes the tool connection and the tool cancels as it does today. If the tool socket is
  missing, dictation answers with a fixed error such as
  `"text actions moved to the separate program dictate-actions; install it to use them"`, which the overlay shows.
- Entry points: each tool has its own command for key bindings (`dictate-actions open`, `dictate-palette open`,
  `dictate-diagnose open`) that talks to its socket; `niri/dictate-binds.kdl` switches to them in the tool block. The old
  commands (`dictate-ui actions`, `dictate-ui palette`, `dictate-ui diagnose`) stay for the transition release and relay
  to the tool socket; requests that other clients still send to the dictation socket are relayed by the daemon. Both
  relays are removed together (D5).
- Start: each tool ships a socket unit `dictate-<tool>.socket` with its service, so it starts on first use and does not
  run otherwise. Dictation tells three cases apart: socket path missing ("not installed or not enabled", naming the
  package and the unit), connection refused or timed out ("installed but not running", naming the unit), error answer
  (passed through).
- Configuration during the transition (blocks 8 to 11): a tool reads its section of the old
  `~/.config/dictate/config.toml` read-only and reloads it on change; the settings pages of the tools stay in
  `dictate-settings`, which keeps writing that one file through the daemon as today. So every section has exactly one
  writer until block 12, which writes the new files, moves the pages into the tools and ends the shared file.
- The palette's diagnosis intent goes as a documented `diag_plan` request to the dictation socket between blocks 10
  and 11 and to `dictate-diagnose.sock` from block 11 on.

## 3. Blocks

Check commands use only the steps of `scripts/check.sh --list` (`fmt`, `licenses`, `clippy`, `unit`, `wayland`, `gui`,
`speech`, `gpu`, plus `xref` from block 2 and `deps` from block 3), always with `DICTATE_TEST_ROOT=/home/data/stt-test`. Blocks that touch
`Cargo.toml` run `scripts/third-party-licenses.py` first and include `licenses`. Blocks that add a child process or a
unit run the mandatory tests from `docs/agents/systemd.md`. Every block keeps the tests of block 1 green and changes
them only in import paths. "Rules" names the sections of `AGENTS.md` whose sources `docs/agents/rule-map.md` lists.

| # | Title | Model | Depends on | Risk |
|---|---|---|---|---|
| 1 | Characterisation tests | Sonnet | – | low |
| 2 | Untangle shared state in place | Opus | 1 | high |
| 3 | Workspace, `deps` step, leaf crates guard, net, AI client | Sonnet | 2 | medium |
| 4 | `dictate-core` with fake-audio comparison | Opus | 3 | high |
| 5 | `dictate-engines` and `dictate-finish` | Sonnet | 4 | medium |
| 6 | Linux service on the core session | Opus | 5 | high |
| 7 | `dictate-protocol`, GTK and egui kits, no `#[path]` | Sonnet | 6 | medium |
| 8 | Tool: AI rewriting (`dictate-text`) | Opus | 7 | high |
| 9 | Tool: text actions (`dictate-actions`) | Opus | 8 | high |
| 10 | Tool: palette (`dictate-palette`) | Opus | 9 | high |
| 11 | Tool: diagnosis (`diag_*`) | Opus | 7, 10 | high |
| 12 | Configuration split and migration | Opus | 9, 11 | high |
| 13 | Unit hardening and packaging | Sonnet | 12 | medium |
| 14 | Phase 1 acceptance | Opus | 13 | medium |

Block 10 builds on block 9's shared crates (`dictate-socket`, `dictate-gtk-panel`), `src/tool.rs` forwarder and `ui.sock`
panel session, and carries the same security surface (new network service with key file and state directory writes, plus
a panel binary that executes desktop actions and shares `ui.sock`), so it was raised from `Sonnet / medium` to
`Opus / high` during its preflight (20.12.2026). Block 11 follows block 10 because the palette's diagnosis intent has to
use the documented diagnosis request before the diagnosis leaves.

### Block 1: Characterisation tests

- **Goal:** pin today's behaviour of dictation before anything moves. Gap analysis first: the named tests already exist
  (`tests/daemon_protocol.rs` 28 functions, `tests/daemon_profile_models.rs` 13, `tests/daemon_cuda_fallback.rs` 17,
  `tests/daemon_pipeline.rs` 15, `tests/wayland/output.sh`). Add what is missing: one golden test per reply shape of
  the 16 dictation requests (`Cmd`, `Start`, `Toggle`, `Subscribe`, `GetConfig`, `SetConfig`, `Reload`, `ListSources`,
  `ListModels`, `History`, `HistoryDelete`, `HistoryClear`, `Commands`, `Meter`, `WindowCapture`, `PaletteVoice`) with
  synthetic text; a table test of `pipeline::process` without AI for corrections, shortcuts, vocabulary, punctuation,
  voice commands and profiles; a fake-audio run (`tests/audio_fixtures`, mock engine) that records event order and final
  text as a fixture for block 4; reply-shape tests of the 22 tool requests as the reference for the forward.
- **Files:** `tests/daemon_protocol.rs`, `tests/daemon_pipeline.rs`, new `tests/characterisation_*.rs`,
  `tests/fixtures/characterisation/` (synthetic text only).
- **Acceptance:** new tests green on `main` without code changes; the PR lists which behaviour each test pins.
- **Check:** `scripts/check.sh --only fmt,clippy,unit,speech`.
- **Rules:** no content in logs (fixtures synthetic), test isolation.

### Block 2: Untangle shared state in place

- **Goal:** remove the cycles and tool-to-tool links of S6 and the environment reads in core candidates, still inside
  one crate. `SessionOptions`, `DecodeOptions` and `EngineOptions` replace `&Config` in `stream`, `filter`, `gain`,
  `engine`, `models` (built from `Config` in one place each in `daemon`, `simulate`, `bench`); `prompt_base` and
  `tail_chars` move from `pipeline::vocabulary` into the options; `Segment` gets one home; `DICTATE_NO_FALLBACK` is read
  in `main` and passed as `allow_fallback`; `INPUT_GUARD` and `ASK_FRAME` move from `config.rs` to `pipeline/ai.rs`;
  `actions::BUILTIN` moves to the default of `ActionsCfg`; `MAX_PAL_RESOLVE_LINE` moves from `daemon` to `protocol`
  (`protocol.rs` is also compiled into `dictate-ui`, so it must not import `palette`); the palette checks diagnosis
  terms and profile names as strings against a list the diagnosis exports, instead of importing `Term` and `Profile`;
  `write_atomic` moves to a neutral module; the links of `palette` and `diagnose` to `protocol` (`SessionEnv`, `Reply`)
  stay until their tool blocks, which give each tool its own wire-compatible types;
  `METER_TIMEOUT_MS`, `PREROLL_RETRY_MS`, `REVERIFY_MS` become constructor parameters with test constructors.
- **Files:** `src/{config,stream,filter,gain,models,daemon,simulate,bench,main,protocol}.rs`, `src/engine/*`,
  `src/pipeline/{mod,vocabulary,ai}.rs`, `src/actions/mod.rs`, `src/palette/*`, `src/diagnose/*`.
- **Acceptance:** the cross-reference counter of appendix A reports no cycle and no `palette` ↔ `diagnose` or
  tool → `daemon` path; no `&Config` in `stream`, `filter`, `gain`, `src/engine`; no `env::var` in
  `engine`, `stream`, `filter`, `gain`, `preroll`; block 1 green.
- **Check:** `scripts/check.sh --only fmt,clippy,unit,speech,gpu`.
- **Risk:** largest diff in shared code; split by cycle before starting if the preflight estimate passes 1,500 lines.
- **Rules:** Silero VAD stays on; INPUT_GUARD before every mode and action prompt (`docs/agents/decisions.md`).

### Block 3: Workspace, `deps` step, leaf crates

- **Goal:** turn the repository into a workspace with the root package `dictate` unchanged; add `crates/dictate-guard`
  (from `actions/secrets.rs`, `SecretText`/`wipe` of `actions/store.rs`, the ranges of `actions/markdown.rs`),
  `crates/dictate-net` (from `src/http.rs`, `src/http/tests.rs`) and `crates/dictate-ai` (from `pipeline/ai.rs` with
  `AiCfg`); the root crate re-exports them under the old paths for now. Add `scripts/check-deps.sh`,
  `scripts/deps-policy.txt`, the `deps` step and the rules marked "from block 3". `INPUT_GUARD`, `ASK_FRAME` and
  `with_guard` move from `config.rs` into the `dictate-ai` leaf crate, and the settings page and the actions catalog
  import them from there (moved here from block 2, where `#[path]` inclusions of `config.rs` and `actions/mod.rs` in
  `dictate-ui` and `dictate-settings` blocked it); the guard still comes before every mode and action prompt.
- **Files:** `Cargo.toml`, `Cargo.lock`, `crates/dictate-{guard,net,ai}/**`, `src/actions/*`, `src/http.rs`,
  `src/pipeline/ai.rs`, `scripts/check.sh`, `scripts/check-deps.sh`, `scripts/deps-policy.txt`,
  `.github/workflows/ci.yml`, `THIRD-PARTY-LICENSES.txt` (generated).
- **Acceptance:** `deps` fails on a planted forbidden edge (shown in the PR, not committed) and passes on the tree;
  offline TLS tests, `tests/ai_http.rs`, `tests/palette_ai_http.rs`, `tests/diagnose_ai_http.rs` green; block 1 green.
- **Check:** `scripts/third-party-licenses.py`, then `scripts/check.sh --only fmt,deps,licenses,clippy,unit`.
- **Rules:** network only through the HTTP layer, never "ignore certificate", no `temperature` to Anthropic, licence
  header in every new file.
- **Split (17.12.2026):** the preflight estimate passed 1,500 changed lines (the move of the AI block of `config.rs` alone
  is about 1,000), so block 3 is three pull requests. **3a:** review follow-ups of block 2, workspace, `deps` step and
  `dictate-guard` (done). **3b:** `dictate-net` (`src/http.rs`, `src/http/tests.rs`, mostly renames; done). **3c:** `dictate-ai`
  with `AiCfg`, `AiPreset`, the prompts, `INPUT_GUARD`, `ASK_FRAME`, `with_guard` and `replace_tokens`, which move out of
  `config.rs`, `actions/mod.rs` and `pipeline/ai.rs`; the settings page and the actions catalog import from the new crate
  (done).
- **3b result (17.12.2026):** `src/http.rs` and `src/http/tests.rs` moved by rename to `crates/dictate-net/src/{lib,tests}.rs`
  with no code change (only the module header no longer links `crate::pipeline::ai`); the root crate keeps the path with
  `pub use dictate_net as http;`, so no caller changed. The root package drops its direct dependencies on `rustls`,
  `webpki-roots`, `httparse`, `socket2` and the dev-dependency `rcgen` (they belong to `dictate-net` now) and keeps `libc`
  and `url`, which other modules use. The `deps` rule is `dictate-net deny dictate-*`; the dependency lines of section 2.1
  for the crate hold as written.
- **3c result (17.12.2026):** `crates/dictate-ai` holds `AiCfg`, `BUILTIN_MODES`, `builtin_mode`, `AiPreset`, `AI_PRESETS`,
  `ai_preset`, `Endpoint`, `parse_endpoint` (all of the AI block of `config.rs`), the prompts (`PROMPT_*`, `INPUT_GUARD`,
  `ASK_FRAME`, `with_guard`, the length note, the form of address, the refine limits) and `replace_tokens` (from
  `actions/mod.rs`), moved with no change of code or prompt text (doc links adapted, one constant became `pub(crate)`); the six tests that need no `Config` moved with them
  (`crates/dictate-ai/src/tests.rs`), the tests that go through `Config::from_toml` stay in `config.rs`. `config.rs` re-exports
  every moved name, so no other caller changed; `actions/mod.rs`, `pipeline/ai.rs` and `gui/pages/ai.rs` import from
  `dictate_ai` directly. `pipeline/ai.rs` only re-exported the guard and presets, nothing else of it moved: the provider
  client (ask, structured answer, model list, deltas, cancel flag, capability caches) stays in the root crate for now: the
  3c task did not move it, and it would have pushed the pull request far past the size limit. It joins `dictate-ai` (and
  with it `dictate-net`, `dictate-guard`, `serde_json`) in the first step of block 8 at the latest (review note N4 of
  #68); section 2.1 describes the end state.
- **Deviations from section 2.1 found in 3c:** `dictate-ai` depends on `url` besides `serde` (`parse_endpoint` reads hosts with
  the same parser as the HTTP client; the plan listed `dictate-net` for this, but a crate that only checks a URL needs no
  network code). It depends on neither `dictate-net` nor `dictate-guard` yet. Finding (review note N1 of #68):
  `dictate-ai` has no network crate and its sources do not use `std::net` today; both crates come with the client. The four forbidden crates of the table (`dictate-core`, `dictate-engines`, `dictate-finish`,
  `dictate-protocol`) do not exist yet; the rules are in `scripts/deps-policy.txt` and were shown failing against a
  temporary stub crate.
- **Deviations from section 2.2 found in 3a:** the policy line has an optional fourth field, the feature set
  (`no-default`, `default`, `onnx`), because the root package still builds `dictate-ui` and `dictate-settings` behind
  the features `ui` and `gui` until block 7; its "no UI crate" rule therefore holds for `--no-default-features`
  (service and CLI) and moves to every feature set in block 7. A feature set that a crate has no feature for is skipped.
  `default-members` lists every member, so `cargo test`, `clippy` and `build` at the root still cover the whole
  workspace, and `fmt` runs with `--all`.

### Block 4: `dictate-core` with fake-audio comparison

- **Goal:** move `stream`, `gain`, `filter`, the PCM part of `preroll` and the session logic into `crates/dictate-core`
  with the API of section 2.3. The Linux service keeps its current path in this block; a comparison test feeds the
  fixtures of block 1 through the old daemon path and through `Session` with the same mock recogniser and compares
  event order, final text and abort reasons.
- **Files:** `crates/dictate-core/**`, `src/{stream,gain,filter,preroll}.rs` (thin re-exports), `tests/core_vs_daemon.rs`.
- **Acceptance:** comparison green for all fixtures; `deps` holds the core rules; `cargo test -p dictate-core` needs no
  Pulse, GTK or network; tests for backpressure and audio loss.
- **Check:** `scripts/check.sh --only fmt,deps,licenses,clippy,unit,speech`.
- **Rules:** audio and transcripts never in logs (`docs/agents/audio.md`); Silero VAD on.
- **Split (17.12.2026):** the old paths stay as thin re-exports, so git pairs no renames and the moved files count in
  full; the preflight estimate passed 1,500 changed lines and block 4 is two pull requests. **4a:** the decisions of
  section 4, the crate `dictate-core` with `stream`, `gain`, `filter`, `segment` and the engine trait (`Recognizer`,
  still offered as `dictate::engine::Engine` with `DecodeOpts` and `Capabilities`), the `deps` rules of the core and the
  `xref` rules extended to the crate. **4b:** the PCM ring of `preroll` and the level meter of `audio`, `Session` with
  bounded queue, events and session number, `tests/core_vs_daemon.rs`, tests for backpressure and audio loss.
- **Deviations found in 4a:** the trait keeps `speech_ranges` (Silero VAD) until block 5, because one engine object owns
  model and VAD context today and the streamer asks the same object for both; the separate `Vad` of section 2.3 comes
  with `dictate-engines`. `MAX_GAIN_DB_LIMIT` exists in the core and in `config.rs` (a test in `core_options` keeps them
  equal), because `config.rs` is compiled into `dictate-ui` and `dictate-settings` by `#[path]` until block 7. The
  filter tests stay in `src/filter.rs`, because they read the default blocklist of the configuration.
- **Second split (17.12.2026):** 4b passed 1,500 changed lines as well (about 550 moved lines count twice), so it is two
  pull requests. **4b:** the level meter of `audio.rs` (`dictate_core::level`) and the ring of `preroll.rs` with its
  arrival check (`dictate_core::preroll`) move into the core; `Standing`, `LiveGuard` and the `CLOCK_BOOTTIME` clock stay
  in `src/preroll.rs`, the old names are re-exported, and the test that keeps sample-derived tracing out of the standing
  path also reads the core's ring. **4c:** `Session`, `tests/core_vs_daemon.rs`, tests for backpressure and audio loss.

- **4c result (17.12.2026):** `crates/dictate-core` holds `session`. `Session` runs the logic of the daemon's engine
  thread on its own thread behind a `Transcriber` seam (the methods of `daemon::Session`; `StreamTranscriber` is the
  streamer over a `Recognizer`): backlog in one push and at most one pass, one second of backoff after a failed pass,
  three failures or an overrun end the session, `max_listen_s` of audio ends it like a stop. The bounded queue
  (`queue_blocks`, default 1,000 blocks) loses a block that finds it full and ends the session with `AudioLost`.
  `tests/core_vs_daemon.rs` runs the four fixture scenarios of block 1 and one with failing passes through the daemon
  and through `Session` with the same mock session and compares end, failed passes and abort reasons; the daemon side
  also equals the recorded fixture.
- **Deviations from section 2.3 found in 4c:** `max_listen_s` ends with the text, as the service does (the fixture
  `max-listen` types it), so there is no `AbortReason::TooLong`. The core counts the limit in audio, the service in
  wall-clock time from the start; with a pre-roll head or a stalled capture they differ, which block 6 settles; `AudioLost` and `EngineFailed` carry the message the
  service shows. A failed preview is its own event (`PassFailed`), because the service reports it and goes on.
  `Event::Level` carries the speech flag of the overlay besides `rms_db`. `feed` returns `FeedError` (`QueueFull`, `Ended`,
  `OtherSession`) instead of `Backpressure`. `EventSink` is `Send + Sync`, because levels come from the caller's thread
  and the other events from the session's thread. `finish`, `cancel` and `audio_lost` return an `Ending` whose `wait`
  gives the transcriber back, so the service can keep a loaded model for the next session (block 6). `SessionOptions`
  is the streamer's struct with `language`, `max_listen_s` and `queue_blocks` added; `threads` stays with the engine
  options, the recogniser is loaded with it. `Session::start` takes one recogniser (VAD inside, see 4a).
- **Review fixes in 4c (17.12.2026):** the sink is never called under a lock of the session; the last event waits until
  every running delivery (a `Level` on the caller's thread) has returned, so nothing follows it, and the contract of
  `EventSink` is documented (do not block, do not wait for a lock a feeding thread holds, do not call back into the
  session). `Transcriber::reset` runs inside the panic guard. After an abort no event but the last starts (no late
  preview after `cancel`), and an overrun wins over the third failed pass in the same step, as in the daemon. S4, S5 and
  N5 of the review are risks of block 6.

### Block 5: `dictate-engines` and `dictate-finish`

- **Goal:** move `engine/*`, the model catalogue and checks of `models.rs` and the CUDA fallback plan into
  `crates/dictate-engines` (features `cuda` and `onnx` forwarded from the root); move `pipeline/{mod,commands,
  vocabulary,profile}` without the AI call into `crates/dictate-finish`. The AI mode stays visible as
  `Output::ai_mode` and is still executed by the service until block 8.
- **Files:** `crates/dictate-engines/**`, `crates/dictate-finish/**`, `src/engine/*`, `src/models.rs`,
  `src/pipeline/*`, `Cargo.toml`, `scripts/verify-no-cuda.sh` if paths change.
- **Acceptance:** `tests/daemon_profile_models.rs`, `tests/daemon_cuda_fallback.rs`, `tests/engine_real.rs`,
  `tests/engine_parakeet_real.rs`, `tests/stream_real.rs` green; CI jobs `cpu` and `onnx` green.
- **Check:** `scripts/check.sh --only fmt,deps,licenses,clippy,unit,speech,gpu`.

- **Split (17.12.2026):** moving `engine/*` and `models.rs` (about 2,700 lines) and `pipeline/{mod,commands,vocabulary,
  profile}` (about 1,250 lines) passes 1,500 changed lines, so block 5 is two pull requests. **5a:** `dictate-engines`.
  **5b:** `dictate-finish`.
- **5a result (17.12.2026):** `crates/dictate-engines` holds `engine/*` as its root and `models.rs` as `models`; `src/engine`
  and `src/models.rs` re-export them (`src/engine` with an explicit list, so the catalogue has one public path,
  `dictate::models`). The features `cuda` and `onnx` of the root forward to the crate, which now owns `whisper-rs` and
  `ort`. The `deps` step has the rules of the crate (no finish, AI, net, guard,
  protocol, Pulse, UI, compositor or network crate).
- **Deviations from section 2.1 found in 5a:** `dictate-models` does not exist before block 7, so the catalogue and the path
  helpers it needs (`models_dir`, `parakeet_int8_path`, `is_parakeet_path`, the ids, `onnx_available`, `expand_tilde`) live
  in `dictate_engines::models`; `config.rs` re-exports them, and its default model and VAD paths stay there. The crate
  also depends on `dirs`, `serde` and `serde_json` (catalogue JSON and the data directory), which section 2.1 does not list,
  and has `tracing-subscriber` as a dev dependency for one test. Block 7 splits `models` out into `dictate-models`.
  The `deps` step gives the crate an allow list as well (review of 5a, S1): measured with `cargo tree -e normal,build,dev`
  the tree is 55 packages without `onnx` (the `cuda` feature adds none) and 58 with it, so a closed list is feasible and
  stable while `whisper-rs` and `ort` are pinned; the three packages that only `onnx` brings (`ort`, `ort-sys`,
  `pkg-config`) are marked by feature set. The deny rules stay, they give the clearer message. A first version had deny
  rules only and let `glib` through. The `xref` rules (no `Config`, no environment) cover the crate.
- **5b result (17.12.2026):** `crates/dictate-finish` holds `commands`, `profile` and `vocabulary` and the pipeline's
  types and order (`process`, `Output`, `Typed`, `KEEP`, `FinishOptions`). It takes small options instead of `&Config`; the
  AI call is the caller's `rewrite` closure (`Rewrite::{Text, Cancelled, Failed}`), run between the profile and the
  trailing space as before. `src/pipeline/mod.rs` keeps `process(cfg, ...)` (builds the options, runs
  `ai::rewrite_with` when `features.ai` is on), `ai` and `history`; `profile` and `vocabulary` there are wrappers that
  read the configuration. `ProfileCfg` moved into the crate and `config.rs` re-exports it. Tests that need `Config` stay in
  `src/pipeline`. `deps` has an allow list for the crate (the core, serde, serde_json and their helpers) and deny rules
  for engines, AI, net, guard, protocol, rustls, Pulse, GTK, whisper-rs and ort; `xref` covers the crate.
- **Deviations from section 2.1 found in 5b:** the crate also depends on `serde_json` (the table of voice commands,
  `commands_table`) and uses `dictate_core::stream::tail_chars` besides "types only".
- **Merge of 5a and 5b (review, 17.12.2026):** the two pull requests were not independent: both add their crate to
  `Cargo.toml` (dependency line), `Cargo.lock`, `scripts/deps-policy.txt` (a rule block after the core's), the lists of
  `scripts/module-xref.py` and this section, so the second one needed a rebase with five conflicts, all mechanical
  (keep both blocks, regenerate the lock). Not "a one-line rebase".
- **A new crate goes into `members` and `default-members` (review of 5b, B1):** `scripts/check.sh` and CI run
  `cargo test` and `cargo clippy` at the root, which cover the default members only. A crate that is only a path
  dependency is a member without being a default member, and its own tests run nowhere (21 tests of `dictate-finish`
  in the first version of 5b). Check: the unit log of `scripts/check.sh --only unit` shows a line `Running unittests
  src/lib.rs` for the crate.

### Block 6: Linux service on the core session

- **Goal:** the daemon drives `dictate_core::Session`; Pulse capture becomes an adapter that feeds `AudioBlock`s; the
  old streaming path is deleted; the comparison of block 4 now runs the core against the recorded fixtures.
- **Files:** `src/daemon.rs`, `src/audio.rs`, `src/audio/pulse_capture.rs`, `src/preroll.rs`, `src/simulate.rs`,
  `src/bench.rs`.
- **Acceptance:** block 1, the comparison and every `tests/daemon_*` green; `tests/daemon_preroll_pulse.rs` and
  `tests/daemon_pulse_real.rs` green against the private Pulse server; Wayland output test green.
- **Check:** `scripts/check.sh --only fmt,deps,clippy,unit,wayland,speech,gpu`.
- **Rules:** tests only in nested niri, private Pulse server, own `DICTATE_SOCKET` and `--config`.
- **Known risks from the review of block 4 (17.12.2026):**
  - **S4, `finish` can block the caller.** `Session::finish` sends `Work::Finish` with a blocking `send`; with a full
    queue and a hanging pass the service's control thread would wait for the GPU. A bare `try_send` is wrong: a full
    queue does not mean an abort is set (exactly `queue_blocks` blocks may wait), and a dropped sender ends the worker
    with `Aborted(Cancelled)`, so the text would be lost silently. Direction: a "finish requested" flag in `Shared`;
    the worker finishes with the text once the queue is empty or disconnected, and `finish` only does
    `try_send(Work::Wake)`. Test: queue of two, a hanging pass, three blocks fed, `finish` returns at once and the
    session still ends with its text.
  - **S5, the bound of the queue can end sessions the daemon only delays.** `QUEUE_BLOCKS = 1000` is about 10 s of
    10-ms blocks; the daemon's channel is unbounded, so a slow pass only backs audio up. A final pass over a 15-s
    phrase (`max_phrase_ms`) with a large model on the CPU (`dictate-cpu`) can take longer, and today capture already
    runs while the model loads (blocks wait behind `Work::Begin`), whereas `Session::start` takes a loaded recogniser.
    Direction: bound the queue in audio time instead of blocks (the adapter chooses the block size), keep capture
    during model loading in the adapter, and measure the worst final pass on the CPU before the bound is set.
  - **N5, the public API is not UniFFI-shaped.** Every module is `pub`; `Session<T>`/`Ending<T>` are generic and take
    `self` by value; `audio_lost` is generic; `DecodeOpts<'a>` has a lifetime; `Recognizer` uses `anyhow::Result` and
    `Range<usize>`; `SessionOptions` uses `usize`. Plan a narrow non-generic facade for the bindings here or in block 5.
- **Result (17.12.2026):** the engine thread of the service keeps loading, caching and the final text; per recording it
  starts a `dictate_core::session::Session` over the prepared engine (`src/daemon/live.rs`). The cache keeps its entry
  while a session borrows the engine (`Lent`, a second reference to the cached slot), so limits, idle unloading and the
  list of loaded models are unchanged. The capture adapter `live::Feed` is fed by the capture and by the pre-roll head;
  it holds the audio while the model loads (the capture starts at once, as before) and hands it to the session as one
  block under the same lock the capture takes. The session's sink forwards previews and failed passes to the core
  thread; an end the service did not ask for is reported with the messages of the old path (lost audio like a failed
  capture, `EngineFailed`, a panic as "engine thread panicked"), and the core thread cancels as before. The old
  streaming path of the engine thread (`Work::Audio`, backlog, pass counting, backoff) is deleted. `tests/core_vs_daemon.rs`
  compares the bare session and the service each with the recorded fixtures of block 1 (with each other where no fixture
  exists). Measurements, raw data and the CPU build used: `/home/data/stt-test/block6-s5/` (not in the repository).
  - **S4:** the queue is counted in audio now (S5), so its channel is unbounded and `finish` sends `Work::Finish` without
    ever waiting; it is queued behind every block fed before it, so the session still finishes with all of it. The
    "finish requested" flag of the direction is not needed with an unbounded channel. Test
    `finish_returns_at_once_behind_a_hanging_pass_and_keeps_the_text` (queue of two blocks, a hanging pass, three blocks
    fed: `finish` returns while the pass hangs, the session ends with the text of all three).
  - **S5:** `SessionOptions::queue_blocks` became `queue_ms`; an empty queue takes a block of any length (pre-roll head,
    audio held during a model load), otherwise a block must fit. Measured worst pass on the CPU build
    (`--no-default-features`, four threads, beam 1, i7-7700K, a 15-s phrase of the test set): final pass 25.1 s with
    `large-v3-turbo-q5_0` (RTF 1.68), 23.2 s with `large-v3-turbo` (RTF 1.55); the longest preview 13.1 s; the warm-up
    at load 24 s. Chosen bound: `QUEUE_MS = 120_000` (almost five times the worst pass). Because Whisper on this CPU is
    slower than real time, the backlog of a long dictation grows beyond one pass; the service therefore raises the bound
    to its own length limit plus 5 s (`core_options::service_session`, default 125 s), so a slow machine only delays
    the text, as before. Capture during model loading stays in the adapter (`live::Feed`).
  - **Review of #77 (F1 to F7, 17.12.2026):** once the end with text is asked for (stop, or a cut at a lost block), an
    overrun or the third failed pass no longer aborts: the final pass runs and keeps the text, as the service did before
    (F1, tests `an_overrun_after_the_stop_keeps_the_text`, `the_third_failed_pass_after_the_stop_keeps_the_text`).
    Without a length limit (`max_listen_s = 0`) the service's queue has no bound, as before block 6, because passes over
    a backlog grow on a machine slower than real time and can pass any fixed bound (F2). A block that does not fit no
    longer aborts the session: it ends at the gap with the text before it (no guessing over the gap, nothing after it),
    `feed` returns `QueueFull` once and `Ended` after that (no stream of wake-ups), and the service's adapter reports it
    to the core thread at once (`Msg::AudioCut`), which shows the error and stops the recording; the text is typed when
    the running pass ends. `AbortReason::AudioLost` remains for a capture that fails. `finalize_ms` again covers only
    the final pass and the final stage (F4); a session panic resets the engine thread's recording state (F3). Memory is
    bounded by the captured audio, not by the bound (F6).
  - **N5 decision:** the narrow non-generic facade for UniFFI does not fall out of this block (the service needs the
    generic `Session<T>` to lend a cached engine), so it is not built here. It belongs to the first native front end
    after phase 1 (section 0, point 3), as a crate of its own over the core: one non-generic session type behind an
    `Arc` with `&self` methods (`finish` and `cancel` return at once, the end arrives as an event), owned `Vec<f32>`
    blocks, `u32`/`u64` options, string errors, and a recogniser loaded inside the facade instead of a trait object.
- **Deviations found in block 6:** the length limit stays in the service in wall-clock time (the core session gets
  `max_listen_s = 0`): counted in audio, a pre-roll head ends the session before the service stops listening and loses
  the end of what was said. `simulate` and `bench` keep driving the streamer directly: they measure the streamer and
  the engines, not the service, and moving them onto `Session` would change their numbers. A panic of the engine
  inside a session reports "engine thread panicked: " with the fixed withheld text of `panic_report` instead of a
  literal payload (the core never passes the payload on). Levels come from the capture side, as before; the session's
  own `Level` events are not used by the service (a handed-over backlog would produce a burst of stale levels).
- **For block 7:** `src/daemon/live.rs` depends only on the core and the `Msg` type of the daemon; it moves with the
  daemon. Nothing of the wire protocol changed.

### Block 7: `dictate-protocol`, GTK and egui kits, no `#[path]`

- **Goal:** `crates/dictate-protocol` replaces `protocol.rs` and `sock_client.rs`; `crates/dictate-config` takes
  `config.rs` (tool sections typed as today until their tool block, then opaque); `crates/dictate-models` takes the
  catalogue part of `models.rs`; `crates/dictate-gtk-kit` and
  `crates/dictate-egui-kit` take the shared front-end pieces; `dictate-ui`, `dictate-settings` and `dictate-hotkey`
  become workspace members that depend on crates instead of `#[path]` inclusions (S5). No behaviour change.
- **Files:** `crates/dictate-{protocol,config,models,gtk-kit,egui-kit}/**`, `src/protocol.rs`, `src/sock_client.rs`,
  `src/config.rs`, `src/models.rs`, `src/actions/mod.rs` (`BUILTIN`), `src/ui/**`,
  `src/gui/{theme,fonts,widgets}.rs`, `src/bin/**`, `Cargo.toml`.
- **Acceptance:** `rg '#\[path' src` only finds test modules; Wayland and GUI suites green; `deps` rules "from block 7".
- **Check:** `scripts/third-party-licenses.py`, then `scripts/check.sh --only fmt,deps,licenses,clippy,unit,wayland,gui`.
- **Note from the review of 5b (N4):** the test `gui_fallback_table_in_sync` in `crates/dictate-finish/src/commands.rs`
  reads `src/gui/pages/commands.rs` with `include_str!("../../../src/gui/pages/commands.rs")`; the path must move with
  `src/gui` in this block (the test fails at compile time if it does not).
- **Result (18.12.2026):** `rg '#\[path' src crates` finds test modules only. Where things went:
  - `dictate-models` has the catalogue of `dictate-engines` (which re-exports it under the old path); new there is the table
    `Accepts` (prompt and language hint per engine kind): the settings window needs it for its hints and must not link
    `dictate-engines`, so the engines now build their `Capabilities` from it (one source). The features `cuda` and `onnx`
    moved with the code that reads them (`cfg!`); `dictate-config` asks `default_model_id()` instead of its own `cfg!`.
  - `dictate-protocol` has `protocol.rs`, the client (`sock_client.rs`) and the control socket of the overlay (`ctl`,
    which `dictate-hotkey` includes). Two wire types came with it: `Source` (was `actions::store`) and `OverlayCfg` (was
    `config.rs`; the configuration re-exports it). The plan allowed neither `config` nor `actions` below the protocol.
  - `dictate-config` has `config.rs` and the catalogue `BUILTIN` (with `Output`, `covered_mode`), because the settings
    window and the overlay read it without the daemon's prompt building (`src/actions/mod.rs` keeps `catalog`).
  - `dictate-guard` took `panic_report` (the hook without content): the daemon, the overlay and the settings window use
    it, and the two windows no longer link the root crate (they did before: `dictate::models`, `dictate::config`, `dictate::http`).
  - `dictate-gtk-kit` (palette, wave, file helpers) and `dictate-egui-kit` (theme, fonts, widgets, watcher, layout trace) hold
    what `dictate-ui` and `dictate-settings` shared through `#[path]`. The kit has no GTK code yet; the GTK-free parts of the
    overlay stay in the library of the `dictate-ui` package, the GTK parts in its binary. The keys, lock, markdown and
    panel modules move to the kit when a tool block needs them in a second program.
  - `dictate-ui`, `dictate-settings` and `dictate-hotkey` are packages under `crates/` with the old binary names, so
    `target/release/dictate-ui` and the units stay. The root package lost the features `gui` and `ui` and the front-end
    dependencies: build with `cargo build --release` (all members) and install with `scripts/install.sh` (one `cargo install --path`
    per package with one feature set, `--cpu` or `--cuda [--onnx]`; README). The settings window has the features `cuda` and `onnx` for a build of its own.
- **Decision (trap 1, the configuration and the AI types; confirmed by nox on 18.12.2026):** a typed `Config` pulls
  `dictate-ai` (`AiCfg`), `dictate-finish` (`ProfileCfg`) and, through it, `dictate-core` into every front end, which
  section 2.1 forbids for `dictate-ui` and `dictate-settings` (core, AI, network). Today `dictate-ai` has no network code
  (the client is still `pipeline/ai.rs`), so `dictate-config` can link it without network; the client moves in with block 8.
  Chosen, with no new crate: (1) `dictate-config` keeps `[ai]` typed through `dictate-ai`, as "typed as today until their
  tool block" says; (2) `dictate-finish` stops linking the core (it used one ten-line helper, `tail_chars`; the finish crate
  has its own copy, `tests/tail_chars_copies.rs` runs both on multibyte text, grapheme clusters, the empty string, a count of
  zero and a count larger than the text, and both copies point to each other and to the test); (3) `OverlayCfg` and
  `Source` move into the protocol, `BUILTIN` into the configuration. Reason: smallest change that keeps behaviour and every
  deny rule that is true today. **Two rules start later and are written where they become active:** `dictate-ui` denies
  `dictate-ai` from block 8 (opaque route) or from block 12 (feature route, see block 8), `dictate-settings` from block 12 (the window keeps the tool pages until then, section 2.4). A rule
  that starts later is not a rule that is weakened: nothing the policy file holds is relaxed afterwards. Block 8 has to keep
  `dictate-net` out of `dictate-config`, `dictate-ui` and `dictate-protocol`, see there. **Changed by block 8:** neither
  route held, so the network-free AI part became the crate `dictate-ai-config`, and both rules (`dictate-ui` and
  `dictate-settings` deny `dictate-ai`) start in block 8 (see the decision there).
- **Rules active from this block (`scripts/deps-policy.txt`):** `dictate-models` (deny every dictate crate, engines, network, UI;
  allow list of nine packages), `dictate-protocol` (deny core, engines, finish, models, configuration, AI, net, every tool
  and front end, network, UI), `dictate-config` (deny net, core, engines, every tool and front end, network, UI, Pulse),
  `dictate-finish` (deny `dictate-core`; allow list without it), and for the front ends `dictate-ui` (deny core, engines,
  net), `dictate-settings` (deny core, engines), `dictate-gtk-kit`, `dictate-egui-kit` and `dictate-hotkey` (see the file).
- **For the release (block 13):** `packaging/aur/*` still build the pinned tag with `--features gui,ui`; the PKGBUILDs change
  with the first release that contains this block (no `gui,ui`, all members built, binaries from `target/release`). The
  commands of `.github/workflows/ci.yml` already changed.

### Block 8: Tool: AI rewriting (`dictate-text`)

- **First step (review note N4 of #68):** move the provider client of `pipeline/ai.rs` (ask, structured answer, model
  list, streamed deltas, cancel flag, capability caches) into `dictate-ai`, which then depends on `dictate-net`,
  `dictate-guard` and `serde_json` as section 2.1 says; the root crate re-exports it under the old path until block 11.
  It has to happen here at the latest, because `dictate-text` must not link the root crate. If the preflight estimate of
  the block passes 1,500 changed lines, this step is its own pull request before the program.
  **Condition from block 7:** `dictate-config`, `dictate-ui` and `dictate-protocol` must not link `dictate-net` once the
  client sits in `dictate-ai` (the policy file denies it from block 7). Block 8 picks one way and says why: the client
  behind a cargo feature of `dictate-ai` that those crates do not enable (the settings window, which may link the network,
  enables it), or the `[ai]` section of `dictate-config` is opaque by then (and `dictate-ui` drops `dictate-ai`).
  With the second way the rule `dictate-ui` denies `dictate-ai` starts in this block. With the first the section stays
  typed through `dictate-ai`, so the rule does not start here: it starts in block 12, where the section turns opaque
  (see the acceptance there). Block 8 states in its result which way it took and, with the first, copies this line into
  the Block 12 acceptance as a fixed item.
- **Decision (18.12.2026, confirmed by nox): a third way, the crate `dictate-ai-config`.** Neither way above holds:
  - The feature route breaks the rule it should keep. Planted (`dictate-ai` with an optional `dictate-net` behind a
    feature `client`, the root package enabling it), `scripts/check-deps.sh` fails with `dictate-config links dictate-net
    (rule: dictate-config deny dictate-net; feature set: workspace)`, path `dictate-net <- dictate-ai <- dictate-config <-
    dictate-ui`. The set `workspace` reads the unified build of all members, and cargo unifies features there, as
    `cargo build` of all members does: the overlay binary would really link the network crates. Limiting the rule to
    the other sets would relax it.
  - The opaque route is block 12 work: it moves the AI checks of `Config::validate` and `validate_new`, the file form of
    the modes (`expand_modes`, `keep_only_overrides`, the superseded prompts of PR #76) and the three `model_for(&AiCfg)`
    out of the configuration, and the tests of block 1 (`tests/characterisation_tools.rs` and others set `c.ai.*`) would
    change beyond import paths.
  - Chosen: the network-free part of `dictate-ai` (`AiCfg`, presets, prompts with `INPUT_GUARD` and `ASK_FRAME`,
    `BUILTIN_MODES`, the superseded prompts) is the crate `dictate-ai-config` (a rename of the block 3c crate, with an allow
    list); `dictate-ai` is the provider client and re-exports it, so `INPUT_GUARD` keeps one definition and a tool links one
    AI crate. `dictate-config` and the settings window link `dictate-ai-config`; the rules `dictate-config`, `dictate-ui`
    and `dictate-settings` deny `dictate-ai` start in this block (`dictate-protocol` denies it since block 7), and the
    deny rules for `dictate-net` stay as they are. The section `[ai]` stays typed until block 12.
- **Goal:** new binary `dictate-text` with its own socket and socket unit, user unit with network access and sandbox; it serves `rewrite`, `ai_models` and `ai_test`. Dictation hands the final text of a session with an AI mode
  (profile `ai_mode` or `ai.default_mode`) to `dictate-text` and types the answer; if the program is missing or fails,
  dictation types the local text unchanged and shows a notice (D2). `ai_models` and `ai_test` are forwarded. The text
  actions are not part of this program; they become their own program in block 9 (D1).
- **Files:** `crates/dictate-ai/**` (provider client), `crates/dictate-text/**`, `src/daemon.rs`, `src/pipeline/*` remnants,
  `systemd/dictate-text.{socket,service}`, `docs/interfaces/text.md`, `docs/interfaces/text.jsonl`, `tests/daemon_ai.rs`,
  `tests/systemd/*`, `tests/privacy_log.rs`.
- **Acceptance:** dictation with an AI mode works through `dictate-text` against the mock HTTP server; without it the
  local text is typed and the notice shown; INPUT_GUARD and "no `temperature`" tests green in their new place; no text
  in any log on either side; the rules of `scripts/deps-policy.txt` that deny `dictate-net` for `dictate-config`,
  `dictate-ui` and `dictate-protocol` stay green after the client moved, and the new rules (`dictate-ai-config`, and
  `dictate-ai` denied for `dictate-config`, `dictate-ui` and `dictate-settings`) hold (planted-edge check as in block 7).
- **Check:** `scripts/check.sh --only fmt,deps,licenses,clippy,unit,wayland`, plus `tests/systemd/probe.py dictate`,
  `tests/systemd/probe.py dictate-text`, `tests/systemd/programs.py` and
  `systemd-analyze --user security --offline=yes systemd/dictate-text.service`.
- **Review:** security review (network, key file, new process).
- **Result (18.12.2026):** two pull requests, #82 (first step: `dictate-ai` client, `dictate-ai-config`) and the program on top.
  - `crates/dictate-text`: library (server, configuration) and binary. Socket `$XDG_RUNTIME_DIR/dictate-text.sock`
    (`DICTATE_TEXT_SOCKET` overrides it on both sides), mode 0600, `SO_PEERCRED` against the uid of the process (another
    uid gets a fixed refusal), a lock file next to the socket without socket activation, `LISTEN_FDS` with
    `dictate-text.socket`. It reads `[ai]` of the old configuration file again for every request, through the same
    `expand_modes` and `AiCfg::check` as the configuration (both moved into `dictate-ai-config`, which therefore links
    `serde_json`). The text of a request is wiped after use; a hang-up cancels the provider call.
  - Dictation: `pipeline::process_with` sends `rewrite` to the socket and waits for the AI timeout of the mode plus two
    seconds (`dictate_ai::call_timeout_ms`); the three failures of section 2.4 give fixed notices (`src/text_tool.rs`).
    `ai_models` and `ai_test` are forwarded with the same texts. The daemon takes the socket at start
    (`daemon::run_with_text_target`; the old entry points resolve it with `text_tool::target`, see the review below).
  - Interface: `docs/interfaces/text.md` and `text.jsonl`; the program runs every example against a mock provider, the
    client every example against a fake program. Units `systemd/dictate-text.{socket,service}`, score 1.2 OK;
    `probe.py dictate-text` added to the probes with its own needed list. `scripts/install.sh` installs the program.
  - Deviations: `dictate-ai` links `dirs`, `tracing` and `unicode-segmentation` (the client needed them before) and not
    `dictate-guard` (the client does not use it; `dictate-text` does). The tests of the root package run the program
    in-process through a dev dependency and reach it only over its socket. The program does not exit when idle.
  - Left for later blocks: the daemon keeps the network for the palette, the diagnosis and the text actions (blocks 9 to
    11); the AUR packages install `dictate-text` and its units with block 13; the AI page stays in the settings window
    until block 12.
- **Review of #82 and #83 (18.12.2026), fixed in #83:**
  - S1: the client reads the uid behind the socket (`SO_PEERCRED`) and sends nothing to another user
    (`text_tool::check_owner`); neither side falls back to `/tmp` without `XDG_RUNTIME_DIR` (dictation types the local
    text with a fixed notice, `dictate-text` exits with an error).
  - S2: `dictate-text.service` cannot reach the runtime directory (`InaccessiblePaths=%t`: session bus, systemd manager,
    agents, desktop sockets) nor the system bus; `probe.py dictate-text` shows the bus probes denied.
  - S4: without `DICTATE_TEXT_SOCKET`, a daemon with another configuration file than the default one does not rewrite
    through the program of the session (which reads the default file) and types the local text with a fixed notice;
    with `DICTATE_TEXT_SOCKET` the caller names its own instance (`dictate-text serve --config FILE --socket PATH`).
  - Nits: the socket has mode 0600 from the start, only a socket is ever removed (also in the daemon), a listening socket
    is never replaced, at most 16 connections, one deadline per request line and write timeouts, `TasksMax` and
    `MemoryMax`, one deadline for all attempts of a rewrite, build dependencies in the deps check (section 2.2), test
    daemons never reach the program of the session.
- **For the release (block 13):** no release from `main` before block 13 without an adjusted PKGBUILD. The PKGBUILDs of
  0.4.0 install neither `dictate-text` nor its units, so a user of an AI mode would lose the rewriting after an update;
  `CHANGELOG.md` (Unreleased) names the step for an installation from source.

### Block 9: Tool: text actions (`dictate-actions`)

- **Goal:** new binary `dictate-actions`, its own program next to `dictate-text` (D1), with its own socket
  `$XDG_RUNTIME_DIR/dictate-actions.sock`, socket unit and user unit with network access and sandbox. It takes
  `actions/*` (store, selection, diff, wordlist) and the action panel (`bin/dictate-ui/{act,primary,clip}.rs`) and gets
  the entry `dictate-actions open`; the five `act_*` requests are served there and forwarded during the transition. It
  links the shared leaf crates `dictate-ai` and `dictate-guard` (D4) and never `dictate-text`. PRIMARY only, never
  CLIPBOARD, nothing sent without preview, secret filter before every send.
- **Files:** `crates/dictate-actions/**`, `src/actions/*`, `src/bin/dictate-ui/{act,primary,clip,app}.rs`,
  `src/ui/ctl.rs`, `niri/dictate-binds.kdl`, `src/daemon.rs`, `crates/dictate-protocol`,
  `systemd/dictate-actions.{socket,service}`, `docs/interfaces/actions.md`, `docs/interfaces/actions.jsonl`,
  `tests/daemon_actions.rs`, `tests/wayland/actions.sh`, `tests/systemd/*`.
- **Acceptance:** `tests/daemon_actions.rs` green against `dictate-actions` directly and through the forward, including
  streamed deltas and cancel on hang-up; missing program gives the notice; `dictate-ui` has no `act` module; `deps`
  shows no `dictate-text` in `dictate-actions`; no text in any log on either side.
- **Check:** `scripts/check.sh --only fmt,deps,licenses,clippy,unit,wayland`, plus `tests/systemd/probe.py dictate`,
  `tests/systemd/probe.py dictate-actions`, `tests/systemd/programs.py` and
  `systemd-analyze --user security --offline=yes systemd/dictate-actions.service`.
- **Review:** security review (network, key file, new process). Opus and the security review were confirmed by Daniel on
  17.12.2026 (a new process with network access and the key file, like block 8).
- **Preflight (18.12.2026): split in three pull requests, in this order.** The estimate of the whole block is far above
  1,500 changed lines (9b alone about 2,000 to 2,500: a new crate with server, configuration and catalogue, the forward
  and about 450 lines leaving `daemon.rs`, the tests against both sides, units and probes; 9c a GTK program of its own).
  - **9a** (follow-ups of the block 8 re-check and the control sockets): R1 to R4, and the daemon's control socket and the
    overlay's `ui.sock` without a `/tmp` fallback, with the peer uid check at both ends (`dictate_protocol::peer`).
    Status (18.12.2026, PR #85): code complete. `check.sh` found two broken tests in `text_tool` (fixed,
    `cargo test --lib text_tool` green); `systemd-analyze --offline` unchanged (dictate-text 1.2, dictate-ui 1.4,
    dictate 5.9); mutation probes: without the daemon's `peer::accept` call, without `check_owner` in
    `text_tool::request_as` and without `peer::check` in the overlay's `CtlServer` the matching test fails each time.
    The next `check.sh` found the license header of `dictate_protocol::peer` incomplete (fixed, `license_headers`
    green). Then green: `check.sh --only fmt,xref,deps,licenses,clippy,unit,wayland` (1103 s, wayland 590 ok), `gui`, and
    `DICTATE_UI_UNDER_UNIT=1 check.sh --only wayland` (590 ok as without the unit, no uid refusal in the logs), and under
    their units (`tests/systemd/under-unit.py`) `daemon_protocol` (27) and the overlay's `link` and `dictate_protocol`
    tests. Ready for review.
  - **9b, the program** `dictate-actions` with its socket, units, the five `act_*` requests, the forward, `docs/interfaces/actions.*`
    and `tests/daemon_actions.rs` against the program directly and through the forward. Proposals of the preflight:
    1. The catalogue of the built-in actions (`dictate_config::actions`: `BUILTIN`, `Output`, `covered_mode`) and
       `ACTION_PROMPTS` move into `dictate-ai-config`, which `dictate-config` re-exports; `dictate-actions` reaches them
       through `dictate-ai` without linking the configuration.
    2. `dictate-actions` reads `[actions]`, `features.actions`, `language`, `palette.enabled` and `palette.model` of the
       old file read-only with types of its own; a test of the root package (dev dependency, as for `dictate-text`)
       compares them with `dictate-config` for sample files, defaults and bounds included. The `[ai]` reader of
       `dictate-text` (`config::from_toml`) moves into `dictate-ai-config` as a function over a JSON value, so both tools
       read the section the same way.
    3. The socket server of `dictate-text` (bind with a lock file, mode 0600, socket activation, peer uid check,
       connection slots, a deadline per line) is needed by all four tools; copying it is not acceptable. It needs a
       home that every tool may link: a module of `dictate-guard` (with `libc`) or a new leaf crate. **Decision open**
       (section 2.1 names no such crate).
    4. The palette's sources of `act_grab` (`clipboard`, `question`) belong to the same request family and go to
       `dictate-actions` too, until block 10 decides where the palette asks.
    5. The forward relays line by line, `delta` lines included, and closes the tool connection when the client hangs
       up; the target resolution of `text_tool` (uid check, the configuration file named in each request, the three
       failures) is generalised for both tools instead of copied.
    6. `diagnose` takes its own copy of `TargetKey`; the daemon loses `ActStore`, `Msg::ActCfg` and `Deps::act_ttl`.
  - **9c, the panel** in `dictate-actions` with `dictate-actions open`, the KDL, `tests/wayland/actions.sh` and no `act`
    module in `dictate-ui`. **Decisions open before it starts:** the panel's Replace types into the focused field, which
    today the output thread of `dictate-ui` does (text back to the overlay over its socket, or an output of its own);
    focus capture needs niri IPC, which section 2.1 allows only for the palette; the rule "one panel at a time" and the
    clearing on session lock span two programs; the palette's handoff to the panel (`ask`, `explain_clipboard`) stays
    in `dictate-ui` until block 10; the GTK parts of the panel need `dictate-gtk-kit` behind a feature or split (row of
    the kit in section 2.1).
  - **Decisions of 18.12.2026 (Daniel and nox):** (1) the shared socket server is a leaf crate of its own,
    `dictate-socket`, and `dictate-text` serves on it, which removes the third `SO_PEERCRED` copy (review of block 9a,
    N6); (2) the palette and the action panel may query the focused window themselves under niri, read only (section
    2.1, rows of the two tools), instead of asking the overlay; (3) Replace sends its text back to the overlay over
    `ui.sock`, which types it; (4) the overlay enforces one panel at a time and the clearing on session lock; (5) the GTK
    parts of the panel come into `dictate-gtk-kit` behind a feature, no split of the kit (**replaced on 19.12.2026**, see
    below); (6) the palette's handoff to the panel stays in `dictate-ui` until block 10.
  - **Decision of 19.12.2026 (nox), replaces (5):** the plain shared parts of the panels (`gate`, `markdown`, the items,
    keys and placement math in `dictate_gtk_kit::panel`) go into `dictate-gtk-kit` without a feature, and the GTK window
    of the panels into a new leaf crate `dictate-gtk-panel` that only `dictate-ui` links. Reason: with resolver 2 a
    feature that `dictate-ui` turns on holds for the whole workspace build, so `dictate-settings` and `dictate-egui-kit`,
    which link the kit, would link `gtk4` there; their `deny gtk4*` rules hold in the `workspace` set too and are never
    relaxed (measured in 9c-2a: an optional `gtk4` behind a `gtk` feature of the kit, turned on by `dictate-ui`, failed
    `check-deps.sh` with `dictate-egui-kit links gtk4 (feature set: workspace)`, while a tree of `dictate-settings`
    alone had no `gtk4`). The panel crate links no compositor client: the program passes the niri calls of the height fit
    in (`WindowSizer`).
  - **9b in two pull requests (18.12.2026)** by size, in this order: **9b-1** the leaf crate `dictate-socket` with the
    server of `dictate-text` moved onto it, `dictate_protocol::peer` re-exporting its checks, and the two nits of the 9a
    re-check (Q1: the owner check isolated without root through `private_dir_for`, a time limit in the daemon test; Q2:
    only the direct directory is checked, documented as the known limit); **9b-2** the program `dictate-actions` as
    planned above (proposals 1, 2, 4, 5 and 6, on `dictate-socket`).
  - **9b-2 in two pull requests (19.12.2026, nox)** by size: **PR A** the review nits of 9b-1 (N1: the daemon test
    cleans up after a failure; N2: the log target `dictate_socket` documented; N3: this table; V1: an empty socket path
    is refused before the lock file; V2: the busy reply only after the uid check) and proposals 1 and 2 (the catalogue
    `actions` with `ACTION_PROMPTS` and the bounds of `[actions]` in `dictate-ai-config`, re-exported by
    `dictate-config`; `ai_from_value`, the reader of `[ai]` that `dictate-text` uses); **PR B** the program
    `dictate-actions` with the forward, the daemon cleanup, units, interface and tests.
  - **Status of 9b-2 (19.12.2026):** PR A is #91. PR B: `crates/dictate-actions` (catalogue, diff, store, its own
    reader of the file, server on `dictate-socket`), units, `docs/interfaces/actions.{md,jsonl}`; the daemon forwards the
    five `act_*` requests through the generalized target resolution `src/tool.rs` (`src/actions_tool.rs`, `text_tool`
    on the same code) and lost `ActStore`, `Deps::act_ttl` and the action code; `diagnose` has its own `TargetKey`; the
    hang-up watch of `dictate-text` is `dictate_socket::watch`, shared. Deviations: the daemon keeps one configuration
    message (`Msg::Cfg`, for `pal_ask` and the diagnosis) and its own `HangupWatch` (for `pal_ask`, the diagnosis and
    the forwards). Checks: the examples run against the program and through the daemon, `deps` refuses an injected
    `dictate-actions → dictate-text`, `probe.py dictate-actions` keeps every needed probe and denies the rest,
    `systemd-analyze --offline` 1.2. Open: the security review of the block; 9c (the panel).
  - **9b merged (19.12.2026):** 9b-1 as PR #88 (`9e0feb1`), 9b-2 PR A as PR #91 (`3caecc3`), 9b-2 PR B as PR #92
    (`36f1689`, with the fixes of its review: S1 a blocked selection is not kept, tested; S2 the README says that the
    daemon still reads the key for the palette and the diagnosis; N1 a counting provider in the examples; N2 only pure
    `delta` lines are relayed; N3 hand edits of the file documented). Review N4 went to 9c-1.
  - **9c in three pull requests (19.12.2026, nox)** by size. The preflight of the panel move found that the panel window
    of the overlay (`bin/dictate-ui/panel.rs`, about 1,300 lines), its automaton `ui::panel` (about 1,600), `markdown`
    (about 740) and `gate` are shared with the palette and the diagnosis panel, that `dictate-actions` may not link
    `dictate-protocol` (so the panel needs a client of its own), and that PRIMARY and Copy run on the overlay's
    data-control device today. Estimate of the move: 3,000 to 4,500 changed lines without renames, 8 to 12 hours, far
    above one pull request. Order:
    - **9c-1** (PR #94): review N4 of PR #92, the daemon's hang-up watch is `dictate_socket::watch::Watch` (one copy
      left); the test directories under the temporary directory are removed by their tests through a guard with `Drop`
      (`tests/test_dir`, included by each crate for its tests; `tests/daemon_common::TempDir` for the integration
      tests), also when a test fails or panics, and the directories a `static` shares are removed at exit; only a test
      program killed by a signal or an abort leaves them; this status. **Merged** (PR #94, `b13a7f3`).
    - **9c-2a**: the parts of the panel that the palette and the diagnosis share (panel window, automaton, `markdown`,
      `gate`) move into `dictate-gtk-kit` behind its `gtk` feature (decision (5) of 18.12.), without a change of
      behaviour, with a deps probe that `dictate-settings` and `dictate-egui-kit` still link no `gtk4*`.
      **Done as decided on 19.12.2026 (see above; PR #96):** `gate.rs` and `markdown.rs` moved whole into
      `dictate-gtk-kit` (`dictate-ui` re-exports them under the old names); from the automaton `ui::panel` only what
      the diagnosis and the palette use moved (`dictate_gtk_kit::panel`: `Item`, `ItemKind`, `Mods`, `Scroll`,
      `plural`, `DAEMON_DOWN`, `SHOW_DELAY`), together with the placement math of the window (`Placement`,
      `shift_into_view`, from `niri.rs`); the automaton `Panel` itself serves the text actions only and stays (it also
      names `dictate_protocol::Source`, which the kit denies). The window `bin/dictate-ui/panel.rs` moved to
      `crates/dictate-gtk-panel/src/lib.rs` as the shared `Shell<M>` (header, rows and buttons, highlight, stylesheet,
      key routing, height fit through `WindowSizer`, layout log); the program's channel type comes in as `M:
      From<UiEv>`. Kept in `dictate-ui`: `panel.rs` (`PanelUi`, which keeps the shell in a private field and derefs to it read-only, with forwarders for what the views change (review S1: no `&mut Shell` outside `panel.rs`, guarded at compile time), with the diagnosis field and
      report, the palette's input line and vanish wait, and the text actions' answer, hint and copy marks; their resets
      stay on `show`, `hide`, `begin_keeping` and `update_palette`), the view of the text actions in `act_view.rs` (next
      to `diag_view.rs` and `pal_view.rs`) and the niri calls (`NiriSizer`). The panel window logs under the target
      `dictate_gtk_panel`, so the Wayland scripts and the README name it next to `dictate_ui`. The deps rules: the kit
      denies `gtk4*`, `niri-ipc` and `dictate-gtk-panel`; `dictate-gtk-panel` denies the protocol, configuration, AI,
      network, engines, core, every program and tool, egui and `niri-ipc`; `dictate-settings`, `dictate-egui-kit` and
      `dictate-hotkey` deny `dictate-gtk-panel`; all in every feature set, `workspace` included.
    - **9c-2b**: the program `dictate-actions open` with the panel, focus read-only over niri (decision (2); the deps
      policy `dictate-actions deny niri-ipc` and the unit's `InaccessiblePaths=%t` change only as narrowly as needed and
      are named in the pull request), Replace over `ui.sock` (decision (3)), one panel at a time and the clearing on
      session lock in the overlay (decision (4)), the KDL, `tests/wayland/actions.sh` and no `act` module in
      `dictate-ui`. **Decided by Daniel (19.12.2026):** the overlay also reads PRIMARY and serves Copy over `ui.sock`,
      like Replace; the panel process gets no Wayland data-control and no clipboard access.
      **From the review of 9c-2a (N2), for 9c-2b or block 10:** limit `UiEv` of `dictate-gtk-panel` to the events of
      `Shell` and carry the program events (diagnosis field, palette line, vanishing frame) in the program type `M`.
    - **Decisions for 9c-2b (19.12.2026, nox):**
      1. **The panel is a package and binary of its own**, `crates/dictate-actions-panel` (`dictate-actions-panel`).
         `dictate-actions open` relays the shortcut to the overlay. Its child `dictate-actions open --from-overlay`
         replaces itself with the sibling panel executable, preserving the process id for the session check.
         Reason: the socket-activated service has network access and reads
         the key file; it links no `gtk4*`, `dictate-gtk-panel` or `niri-ipc`. Its rules `deny gtk4*` and
         `deny niri-ipc` stay as they are, `deny dictate-gtk-panel` and `deny dictate-actions-panel` join, in every
         feature set. The panel package denies `dictate-ai`, `dictate-net` and every HTTP or TLS crate (it has no
         provider client and never reads the key file: every AI request goes through `dictate-actions.sock`), also
         `dictate-protocol`, `dictate-config` and every program crate. The service's unit does not change.
      2. **The panel session on `ui.sock`.** A connection whose first line is the JSON request `panel_open` becomes the
         session and stays open. Every request of the session (`read`, `replace`, `copy`, `close`) goes over that
         connection only: no id or token leaves it, and the same requests on any other connection are refused
         (`no panel session`). On top of the peer uid check the overlay accepts a session only while the session is not
         locked and no panel is open; an open panel (its own or another session) is closed instead and the new session
         refused, as a second Mod+I does today. `read` is served until one succeeded, and only while niri reports (within
         three seconds) that the focused window has the panel's `app_id` and the process id of the session's peer
         (`SO_PEERCRED`): a process without a visible, focused panel window gets no selection; a failed check gives
         nothing and may be asked again. Right before PRIMARY is read and before the clipboard is filled, the overlay
         checks that the session is still open. `replace` and `copy` need a successful read of the same session
         first; Replace types only into the window the panel names and only while it has the focus (as before). Lock,
         another panel, the end of the overlay or a hang-up end the session: the overlay sends the event `closed` with
         its reason and hangs up. Not prevented: a process of the same user with its own Wayland connection can read the
         selection through data control and type through a virtual keyboard anyway; the session gives such a process no
         path it does not have. The niri check binds the session to the process that connected; it does not authenticate the
         process that reads the reply (review of block 9c-2b-1, N1), so it gives no gain against processes of the same
         uid. Admission also requires the launch secret and matching child PID, before any toggle. A failed
         window check cannot keep the output blocked past ten seconds.
      3. **The palette's handoff** (decision (6), answer of nox): the handoff and its sources stay in `dictate-ui`. The
         overlay starts `dictate-actions open` itself with a one-time secret in an inherited descriptor or the
         environment, never in argv or a log; `panel_open` carries it, the open reply names the source, the preselected
         action and the origin window, and `read` returns the question or the CLIPBOARD text once, within a few seconds
         of the start. These texts go only to that session and are dropped on lock; one panel at a time holds as today.
      4. **Copy** stays on CLIPBOARD (decision 12); PRIMARY is only the source the overlay reads for the panel.
    - **Preflight of 9c-2b (19.12.2026): two pull requests.** Estimate without renames: the session (wire types and
      client in `dictate-socket`, the automaton of the session in the library of `dictate-ui`, the server part and the
      glue of the overlay, tests, interface) about 1,500 changed lines; the panel program (automaton `Panel`, view, a
      client of `dictate-actions.sock`, focus, `exec` entry, the handoff, removal of `act`, review N2, KDL,
      `tests/wayland/actions.sh`, deps rules) about 2,500. Order:
      - **9c-2b-1**: the panel session on `ui.sock` (decision 2 above) with one panel at a time and the clearing on lock
        in the overlay, next to the built-in panel, which stays until 9c-2b-2; tests that each request is refused
        without the session and from another uid; the interface in `docs/interfaces/actions.{md,jsonl}`.
      - **9c-2b-2**: `crates/dictate-actions-panel` and `dictate-actions open`, the handoff (decision 3 above), no `act`
        module, no `act_view.rs` and no automaton `Panel` in `dictate-ui`, review N2, the KDL, `tests/wayland/actions.sh`
        and the deps rules of decision 1; plus S3, S4, the order rule of N1 and the run against a real niri (review of 9c-2b-1,
        below), before the real panel ships.
    - **Status of 9c-2b-1 (19.12.2026): PR #99.** Wire types and client `dictate_socket::panel` (`Link`), the automaton
      `dictate_ui::panel_link`, the server part `bin/dictate-ui/panel_link.rs` (`Sessions`, reader and writer thread per
      session, `read_for` and `copy_for` check that the session is still open right before PRIMARY and the clipboard),
      `niri::focus_is` (focused window: `app_id` and process id), the glue in `app.rs` (one panel at a time with the
      built-in panels, lock, `queue_replace` shared with the built-in panel), the interface in
      `docs/interfaces/actions.md` with four examples on `ui.sock` (run by the overlay's tests, skipped by the program's
      and the forward's), `sources_stay_apart` knows `panel_link.rs` (PRIMARY asked only there and in `act.rs`), rule in
      `docs/agents/wayland-ui.md` and the rule map. A failed read (window check or output) gives nothing and may be
      asked again; only a successful read counts. No deps rule and no unit changed (`systemd-analyze --offline`:
      dictate-ui 1.4, dictate-actions 1.2, dictate 5.9). Checks: `check.sh --only
      fmt,xref,deps,licenses,clippy,unit,gui,wayland` green (2695 s: clippy 562, unit 965, wayland 537, gui 223); no
      new entry under `/tmp` after the unit run. Main merged in after PR #98 (the two flaky tests). Open for 9c-2b-2:
      everything of its item above; the panel program is the first real client of the session, so the window check runs
      against a real niri only there (`tests/wayland/actions.sh`).
    - **Review of 9c-2b-1 (20.12.2026) and what PR #99 did with it.** Fixed in the PR: S1 (a request without a reply in
      time ends the session, `REPLY_WAIT` 25 s derived from the server's worst case of 18.1 s and pinned by a
      compile-time assertion, replies that nobody takes are wiped), S2 (`Link` hangs up when it is dropped), S5 (a child
      process as the connecting client, the wiring of `read_task` and `copy_task`, the uid check of the client), N1 (the
      wording: the niri check binds the session to the connecting process and does not authenticate the reader), N2 (first
      line at most 1024 bytes, read byte by byte, a following request is served, one-time secret up to 256 bytes), N3
      (the output thread asks `Still` directly before PRIMARY, CLIPBOARD and the copy, for the session and `act.rs`),
      N4 (process id 0 refused), N5 (an empty `replace` queues nothing).
    - **Status of 9c-2b-2 (20.12.2026).** The second half of the split above moves the automaton and view to
      `dictate-actions-panel`. This keeps GTK and niri away from the service and the provider client out of the
      window. The panel connects directly to the actions socket. The overlay keeps the palette sources and owns
      the launch, lock, output and clipboard. The child deliberately inherits its network and filesystem restrictions.
      No unit change. The new package denies the service, protocol, configuration and network dependencies.
      The service denies both panel crates. The shortcut and old relay share the same admission path.
      - Review S3/S4/N1: one ticket per process on stdin, consumed at open, ten seconds to verify focus, close on
        focus loss. Construct the GTK window before admission and present after it. niri checks the connecting PID
        and app ID at check time, independently of the ticket. See `docs/interfaces/actions.md`.
      - R1/R2: fixed capacity for the first line and a generation check at the output thread for diagnosis Copy.
        N2 of 9c-2a: program messages live outside the shell's input enum.
      - The palette's own resolution and the handoff remain in the overlay until block 10.

### Block 10: Tool: palette (`dictate-palette`)

- **Goal:** two new binaries following the block 9c-2b split — `dictate-palette` (socket-activated service with network
  access, the key file and `StateDirectory=dictate-palette` for `frecency.json`; serves `pal_resolve`, `pal_ask`, `pal_chosen`,
  `pal_sources_refresh` and `pal_frecency_clear`; entry `dictate-palette open` relays to the overlay and
  `dictate-palette open --from-overlay` execs the sibling panel) and `dictate-palette-panel` (GTK panel and command
  executor without network, key file or clipboard access; inherits `dictate-ui.service`'s sandbox and runs on the
  overlay's `ui.sock` panel session with `kind = "palette"`). The daemon forwards the five `pal_*` requests during the
  transition; the diagnosis handoff stays on `diag_plan` until block 11; voice input into the palette keeps using the
  daemon's `PaletteVoice` request via the overlay.
- **Files:** `crates/dictate-palette/**`, `crates/dictate-palette-panel/**`, `src/palette/**`, `src/private_file.rs`,
  `src/tool.rs`, `src/palette_tool.rs`, `src/daemon.rs`, `crates/dictate-socket/src/{lib,private_file,panel}.rs`,
  `crates/dictate-gtk-kit/src/{lib,panel,programs}.rs`, `crates/dictate-ui/src/{lib,cmdpal*,pal_*,diag_panel,panel_link}.rs`,
  `crates/dictate-ui/src/bin/dictate-ui/{main,app,pal*,panel,panel_link,launch,niri,link,primary}.rs`,
  `systemd/dictate-palette.{socket,service}`, `docs/interfaces/palette.{md,jsonl}`, `niri/dictate-binds.kdl`,
  `scripts/{deps-policy.txt,check.sh,install.sh}`, `packaging/aur/{PKGBUILD,dictate-cpu/PKGBUILD}`,
  `tests/{daemon_palette,palette_ai_http,palette_diagnose_agreement,characterisation_tools,actions_config_agreement}.rs`,
  new `tests/{palette_config_agreement,palette_ui_mirror}.rs`, `tests/wayland/{run,palette,lock,logout,mock_daemon,diag-shots,readme-shots}.*`,
  `tests/systemd/{unit,inside,probe,programs,under-unit}.py` (short-runners stay under `dictate-ui.service`, because
  `dictate-palette-panel` runs as its child; `dictate-palette.service` spawns no child processes).
- **Acceptance:** P1 to P27 of `tests/wayland/palette.sh`, `tests/wayland/lock.sh` (28c, 31b, 33) and
  `tests/wayland/logout.sh` (P28) green in nested niri both directly and under `DICTATE_UI_UNDER_UNIT=1`; `ASK_FRAME`
  tests green (`dictate-actions` + P14); `tests/daemon_palette.rs` green against `dictate-palette` directly and through
  the daemon forward; `tests/palette_ai_http.rs` and `tests/characterisation_tools.rs` green; `dictate-palette` service
  probes green (`probe.py dictate-palette`, `programs.py`, `systemd-analyze --offline`); the root crate has no `palette`
  module and `dictate-ui` has no `pal*` or `cmdpal*` module; `deps` shows strict isolation on both new crates (no
  `gtk4*`/`niri-ipc` in `dictate-palette`, no `dictate-ai*`/`dictate-net`/HTTP/TLS/`std::net`/`std::fs` in
  `dictate-palette-panel`); no input, window title, target or answer in any log on either side.
- **Check:** `DICTATE_TEST_ROOT=/home/data/stt-test scripts/check.sh --only fmt,xref,deps,licenses,clippy,unit,wayland`,
  `DICTATE_TEST_ROOT=/home/data/stt-test DICTATE_UI_UNDER_UNIT=1 scripts/check.sh --only wayland`, plus
  `tests/systemd/probe.py dictate`, `tests/systemd/probe.py dictate-palette`, `tests/systemd/programs.py`,
  `tests/systemd/programs.py --panel-only` and
  `systemd-analyze --user security --offline=yes systemd/dictate-palette.service`.
- **Review:** security reviews with Opus are planned after `10b-2`, `10c-1` and `10c-2` (nox decision): new network
  process with key file and `StateDirectory=dictate-palette` writes in `10b-2`, `ui.sock` palette session, voice forwarding and
  handoffs in `10c-1`, and the `dictate-palette-panel` binary with desktop command execution in `10c-2` (matching
  blocks 8 and 9).
- **Measurement (20.12.2026, at `37bf9fb` after PR #104):**
  - **Files to move: 25 files, 17,503 lines, 305 unit tests** (~3x block 9's 5,826 lines across `dictate-actions` and
    `dictate-actions-panel`):
    - **Backend (`src/palette/**` -> `crates/dictate-palette/`): 16 files, 11,786 lines, 225 unit tests** —
      `mod.rs` (54), `ai.rs` (576, 10 tests), `catalog.rs` (1,074, 9), `intent.rs` (700, 12), `resolve.rs` (1,358),
      `resolve/context.rs` (559, 11), `resolve/fuzzy.rs` (624, 17), `resolve/keywords.rs` (569, 3),
      `resolve/tests.rs` (1,592, 63), `service.rs` (860, 16), `sources.rs` (519, 7), `sources/desktop.rs` (1,242, 29),
      `sources/frecency.rs` (1,236, 29), `sources/projects.rs` (364, 9), `widgets.rs` (192, 4), `ui_mirror.rs` (267, 6;
      moves to a root integration test `tests/palette_ui_mirror.rs` so service and panel crates never link each other).
    - **UI library (`crates/dictate-ui/src/` -> `crates/dictate-palette-panel/`): 6 files, 4,261 lines, 64 unit tests** —
      `cmdpal.rs` (1,066), `cmdpal_tests.rs` (823, 32), `pal_exec.rs` (963), `pal_exec_tests.rs` (817, 21),
      `pal_context.rs` (388, 7), `pal_url.rs` (204, 4; pure `std`, no `url` crate). Stays in `dictate-ui`:
      `voice_owner.rs` (296, 9 tests — owns `Mod+E`/`Mod+Shift+E` routing between window dictation and palette voice).
    - **UI binary (`crates/dictate-ui/src/bin/dictate-ui/` -> `crates/dictate-palette-panel/`): 3 files, 1,456 lines,
      16 unit tests** — `pal.rs` (603, 7), `pal_host.rs` (453, 8), `pal_view.rs` (400, 1).
  - **Cross-references between palette code and the rest:**
    - *Backend outgoing:* `crate::private_file::{sync_dir, write_atomic, write_new}` (`frecency.rs`, shared with
      `src/diagnose/boot_hint.rs` — 86 lines of pure `std`, moves to `dictate-socket::private_file`);
      `crate::config::{AiCfg, PaletteCfg, expand_tilde}` and `crate::config::actions::BUILTIN` (`ai.rs`, `service.rs`,
      `widgets.rs`, `sources/projects.rs`, `intent.rs`, `resolve.rs`, `ui_mirror.rs` — `AiCfg`, `ai_from_value` and
      `actions::BUILTIN` come via `dictate-ai`; `PaletteCfg` and `[diagnose] enabled` get a local read-only config reader
      pinned by `tests/palette_config_agreement.rs`); `crate::pipeline::ai::*` -> `dictate_ai::*`;
      `crate::pipeline::history::default_path()` -> `$XDG_STATE_HOME/dictate/frecency.json` via `dirs`;
      `crate::protocol::SessionEnv` -> wire-compatible own struct in `dictate-palette` (`dictate-protocol` keeps its copy
      for the daemon transition forward until D5); `dictate_guard::secrets::{scan, describe}`; `url::Url`. Zero
      `Command::new` and zero `niri-ipc` in `src/palette/`.
    - *Root crate incoming:* `src/lib.rs` (`pub mod palette`), `src/daemon.rs` (`Core::palette`, `Deps::palette_env`,
      `adopt_legacy` at startup (replaced by the daemon's own migration, see 10b-2), `Core::set_config` wiring, `PalResolve`/`PalAsk`/`PalChosen`/`PalSourcesRefresh`/
      `PalFrecencyClear` handlers; `Msg::Cfg` stays until block 11 for diagnosis), `tests/actions_config_agreement.rs`
      (`PALETTE_OFF == dictate::palette::service::DISABLED`), `tests/palette_diagnose_agreement.rs`. **Deps constraint:**
      `dictate deny dictate-palette` is already active in `scripts/deps-policy.txt`, so the PR that removes `src/palette/`
      from the root crate must wire the daemon forward in the same PR. **Security gap found in `src/tool.rs`:**
      `Target::with_socket` currently wipes only `req.get_mut("text")`; `pal_resolve` and `pal_ask` carry sensitive data
      in `"input"` and `"context"` (window titles), so `src/tool.rs` must wipe the full cloned request JSON via
      `dictate_socket::panel::wipe_value`.
    - *Overlay (`crates/dictate-ui`) shared edges:*
      1. `pal_exec::settings_launch`, `Programs`, `Exe` and `Launch` (pure `std`, lines 346-473 of `pal_exec.rs`) are
         called in four non-palette paths of `app.rs` (model-missing hints and `Effect::Settings` from actions) and by
         `--fake-programs` (`tests/wayland/first_start.sh`). Moving them (plus `is_abs_dir`) into
         `dictate_gtk_kit::programs` shares one audited implementation without copying and removes the only non-test
         `std::fs` calls from `dictate-palette-panel` (allowing all ten `deny-src` rules of `dictate-actions-panel`).
      2. `CallErr` (`diag_panel.rs`, 42 lines, `std` + `serde_json`) is shared by `cmdpal.rs`, `pal.rs`, `diag_panel.rs`
         and `diag.rs`; moves to `dictate_gtk_kit::panel::CallErr`.
      3. `pal_exec.rs` reads `dictate_config::actions::BUILTIN`; since `dictate-palette-panel` denies `dictate-config` and
         `dictate-ai*`, it keeps a plain `TEXT_ACTIONS` slice pinned by `tests/palette_ui_mirror.rs` against
         `dictate_ai_config::actions::BUILTIN` (same pattern as its existing `SETTINGS_PAGES` and `DIAG_PROFILES`).
      4. `panel.rs` (`PanelUi`) drops `pal_box`, `pal_entry`, `pal_changed`, `pal`, `vanish_wait`, `PAL_KEYS` and
         `set_opacity(1.0)`; `dictate-gtk-panel::Shell<M>` already provides every widget and method `pal_view` needs.
      5. `niri.rs` moves palette-only helpers (`windows_at`, `workspaces_at`, `context_window`, `context_workspace`,
         `run_op_at`, `action_of`) to `dictate-palette-panel/src/niri.rs`, keeping `focused`, `focus_is`, `own_window`,
         `set_window_height`, `placement`, `move_window_by` and `spawn_at` (for `dictate-settings`) in `dictate-ui`.
      6. `link.rs` drops `Msg::Pal`, `Msg::PalChanged`, `Msg::Vanished`, `Msg::PalAskTimeout` and the `palette.timeout_ms`
         read; keeps `Commander::send_palette` (`Request::PaletteVoice`) and `UiCmd::Palette` (transition relay).
      7. `primary.rs` removes `pal.rs`, `pal_host.rs`, `pal_view.rs` from `MODULES` and drops `pal_host.rs` dynamic
         `Command::new` from `dictate-ui` (leaving zero dynamic `Command::new` in `dictate-ui`); `dictate-palette-panel`
         gets its own `no_shell_anywhere` test.
      8. `crates/dictate-settings/src/gui/pages/palette.rs` sends `pal_sources_refresh` and `pal_frecency_clear` to the
         daemon socket, which the transition forward serves unchanged until block 12.
  - **Requests, sockets and units that change:**
    - *Requests:* the five `pal_*` requests (`pal_resolve`, `pal_ask`, `pal_chosen`, `pal_sources_refresh`,
      `pal_frecency_clear`, with the 512 KiB `MAX_PAL_RESOLVE_LINE` limit for `pal_resolve`/`pal_ask`) move to
      `dictate-palette` and are forwarded by `dictate` through `src/palette_tool.rs` (`src/tool.rs`) during the transition.
      `PaletteVoice` (`start`/`toggle` with `target: "palette"`) stays on `dictate.sock`. Diagnosis handoffs continue to
      send `diag_plan` to `dictate.sock` until block 11.
    - *Sockets:* new `$XDG_RUNTIME_DIR/dictate-palette.sock` (`DICTATE_PALETTE_SOCKET` override, mode 0600, lock file,
      `LISTEN_FDS`, `SO_PEERCRED` uid check, 16-connection limit, hang-up watch via `dictate-socket`). Existing `ui.sock`
      gains `kind = "palette"` on the panel session (requests: `shown`, `leaving`, `voice_cancel`, `notice`, `handoff`,
      `close`; server-pushed events: `voice_state`, `voice_partial`, `voice_level`, `voice_final`, `closed`; strict
      per-kind privilege separation so `palette` never gets `read`/`replace`/`copy` and `actions` never gets palette
      commands).
    - *Units and launchers:* new `systemd/dictate-palette.{socket,service}` with the hardening of `dictate-actions.service`
      (`ProtectSystem=strict`, `ProtectHome=read-only`, `PrivateTmp/Users/Devices/IPC`, `InaccessiblePaths=%t`,
      `InaccessiblePaths=-/run/dbus`, `MemoryDenyWriteExecute=yes`, `LimitCORE=0`, `TasksMax=128`, `MemoryMax=256M`,
      `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6`, `RestrictNamespaces=yes`, `CapabilityBoundingSet=`,
      `SystemCallFilter=@system-service ~@privileged @resources`) **plus `StateDirectory=dictate-palette`,
      `StateDirectoryMode=0700` and `InaccessiblePaths=-%S/dictate`** (its own state folder for `frecency.json`, and the
      daemon's folder hidden; review of 10b-1, F1). `dictate-palette.service` spawns no child processes; short-runners
      (`pactl`, `playerctl`, `systemctl`, `loginctl`, `noctalia msg`) remain children of `dictate-palette-panel` under
      `dictate-ui.service`, so `tests/systemd/programs.py` keeps them under `dictate-ui` and adds
      `dictate-palette open --from-overlay` to `--panel-only`. `niri/dictate-binds.kdl` switches `Mod+Alt+Space` to
      `spawn "dictate-palette" "open"`; `scripts/install.sh` and `packaging/aur/{PKGBUILD,dictate-cpu/PKGBUILD}` install
      both new binaries and units.
  - **Test coverage map:**
    - *`tests/wayland/palette.sh` (943 lines, P1-P27 + P12):* P1 open/focus/context/no-PRIMARY/Esc; P2 `launch_app` +
      `pal_chosen` without `pal_ask`; P3 `focus_window` real niri ID; P4 `confirm` (`reboot`), Esc cancels confirm only,
      second Return executes; P5 Return during slow `pal_resolve`; P6 disabled palette neutral error; P7 Ctrl+Return
      `pal_ask`, Esc hang-up cancellation, retry + execute; P8-P10 voice input (`Mod+E` -> `start_target palette`, overlay
      stays hidden, `final` fills entry without running/typing, Esc cancels and drops late `final`, next `Mod+E` returns
      to window dictation); P11/P13 one panel at a time (no key stealing across panels, shortcuts close other panel);
      P14 `ask` handoff (`dictate-actions` `act_grab` `source: question` + `act_run ask` + deferred `pal_chosen ask`);
      P15a/P15/P16/P16b `explain_clipboard` handoff (held-key repeat, CLIPBOARD read only on intent, Esc/held Return do
      not send, password hint blocks read, own-source fast memory read); P17 `text_action` via `pal_ask` -> `dictate-actions`
      (PRIMARY preview, preselected action waits for Return, Replace offered); P18 `diagnose` handoff with preset ->
      `diag_plan` + deferred `pal_chosen diagnose`; P19 `open_project`, `open_folder`, `open_url`, `web_search`,
      `show_widget` emoji, `dictate_settings --page palette`; P20 short-runners (`loginctl`, `noctalia`, custom commands,
      `playerctl`, `pactl` capped at 100% with overlay notice); P21 `poweroff` confirm + failing `suspend` skips
      `pal_chosen` and shows overlay error; P22-P26 live niri window/workspace ops (`focus_window`, `view_workspace`,
      `previous_workspace`, `column_display`, `move_window_to_workspace`, `toggle_window`, `close_window` confirm &
      missing target); P27 `screenshot` (`full`, `window`, `area`) vanish order + pixel-diff (no panel/ring/shadow in
      capture, opaque on reopen, nothing in `~/Pictures`); P12 cleanup + `run.sh` log-privacy assertions.
    - *`tests/wayland/lock.sh` (28c, 31b, 33) and `tests/wayland/logout.sh` (P28, 29 lines):* lock closes palette, hangs
      up `pal_ask` and cancels palette voice; `Mod+Alt+Space` refused while locked; lock-off notice shown; `logout`
      records `pal_chosen logout` before niri `Quit`.
    - *`ASK_FRAME` tests:* `crates/dictate-ai-config/src/prompts.rs`, `crates/dictate-ai/src/client.rs` (only exception
      to `INPUT_GUARD`), `crates/dictate-actions/src/catalog.rs` (`ask` action), `tests/daemon_actions.rs:646` (asserts
      `system == ASK_FRAME`), and end-to-end P14 in `palette.sh`; all stay green under D7 option A.
    - *`tests/daemon_palette.rs` (913 lines, 23 tests):* local resolve, frecency ordering and 0600/0700 perms, persistence,
      Noctalia `palette.json` safety, `adopt_legacy` (becomes the daemon's migration tests, 10b-2), `pal_frecency_clear`, unoffered `pal_chosen` refusal, `frecency = false`,
      disabled palette and live config toggle, `SessionEnv` validation, `pal_sources_refresh` + live config changes,
      bad context and exact 512 KiB `MAX_PAL_RESOLVE_LINE` boundary, subscriber connection, `pal_ask` (local target
      resolution, no context sent to model, never invents target, hang-up and half-close cancellation, server errors
      without quoting provider text, `open_url` host guard), and TRACE log privacy.
    - *`tests/palette_ai_http.rs` (352 lines, 10 tests):* `ask_intent` over Anthropic (strict tools + `no_match`), OpenAI
      (strict `json_schema`) and Ollama (flat schema): `INPUT_GUARD`, no `temperature`, search-word trimming, neutral
      invalid-answer and provider errors, timeout, cancel flag, Claude capability learning, local-server secret rule.
    - *Contract, characterisation and systemd tests:* `tests/characterisation_tools.rs` (`pal_requests_reply_shapes`, golden
      `tools-pal-replies.json`), `tests/palette_diagnose_agreement.rs` (3 tests: profile names, term rules, `DIAGNOSIS_OFF`),
      `src/palette/ui_mirror.rs` (6 tests -> `tests/palette_ui_mirror.rs`), new `tests/palette_config_agreement.rs`, and
      `tests/systemd/{unit,inside,probe,programs,under-unit}.py`.
- **Preflight and split (20.12.2026): five pull requests, in strict order.** At 17,503 moving lines (~3x block 9) plus
  new service, panel, `ui.sock` voice/handoff protocol, units and Wayland/systemd harness wiring, block 10 far exceeds
  one session. Each sub-block below stays independently mergeable and green with at most ~2,400 non-rename changed lines.
  - **Technical proposals (proposed by this plan; product decisions D7 and D8 in section 4 are decided):**
    1. *Two-binary split (`dictate-palette` + `dictate-palette-panel`),* directly inheriting block 9c-2b decision 1:
       the socket-activated service holds network access, the key file and `StateDirectory=dictate-palette`, links no GTK or
       `niri-ipc` and spawns no children; `dictate-palette open` relays to the overlay and
       `dictate-palette open --from-overlay [--fake-programs DIR]` execs sibling `dictate-palette-panel` keeping the PID
       for session admission. The panel inherits `dictate-ui.service`'s sandbox (niri IPC, Wayland, D-Bus, Pulse for
       `pactl`, read-only home, `AF_UNIX` only), links no AI/HTTP/TLS crates and enforces all ten `deny-src` rules on
       `std::net` and `std::fs`.
    2. *Direct service socket and fixed 40 s ceiling timeout:* `dictate-palette-panel` talks directly to
       `dictate-palette.sock` (`DICTATE_PALETTE_SOCKET`, uid-checked) for `pal_resolve`, `pal_ask` and `pal_chosen` so
       local palette use works even when `dictate.service` is stopped. Because `dictate-palette` enforces the live
       `palette.timeout_ms` on the server side, the panel drops `GetConfig`/`Msg::PalAskTimeout` and uses the fixed
       ceiling (`PALETTE_MAX_TIMEOUT_MS + ASK_RESERVE` = 40 s), keeping `tools-pal-replies.json` unchanged.
    3. *`ui.sock` panel session (`kind = "palette"`) with strict per-kind rights:* reuses ticketed launch (64-hex stdin
       secret, PID + secret + expiry checked before any panel-state change, 10 s `WindowDeadline`). `KIND_PALETTE` may
       send only `shown`, `leaving`, `voice_cancel`, `notice`, `handoff` and `close` (never `read`, `replace` or `copy`);
       `KIND_ACTIONS` may never send palette commands. `shown` triggers `niri::focus_is(APP_ID, pid)` (up to 3 s) and
       marks `seen = true`. `dictate-ui` keeps `VoiceOwner`, `Hold`, `Mpris` and `Request::PaletteVoice`, pushing
       `voice_state`/`voice_partial`/`voice_level`/`voice_final` (wiped after write, never logged) while the session is
       open and not `leaving`; `voice_cancel`, close, lock or hang-up cancels palette voice. `handoff` ends the palette
       session atomically and launches `dictate-actions` (existing ticketed `Start`) or opens built-in `diag`, storing
       `act_origin`/`diag_origin` (wiped on drop/lock/cancel) and sending deferred `pal_chosen` directly to
       `dictate-palette.sock` (uid-checked) on `Effect::Chosen`.
    4. *Shared leaf-crate moves before the tool moves:* `src/private_file.rs` -> `dictate_socket::private_file` (pure
       `std`, zero new deps; root re-exports until block 11); `CallErr` -> `dictate_gtk_kit::panel::CallErr`;
       `Exe`/`Programs`/`Launch`/`settings_launch`/`is_abs_dir` -> `dictate_gtk_kit::programs`; `src/tool.rs` wipes the
       entire cloned request JSON (`dictate_socket::panel::wipe_value`) instead of only `"text"`.
    5. *Unit and short-runner boundary:* `systemd/dictate-palette.service` copies `dictate-actions.service` plus
       `StateDirectory=dictate-palette` (`StateDirectoryMode=0700`); short-runners stay children of `dictate-palette-panel`
       under `dictate-ui.service`.
  - **10a — Shared prerequisites and request wiping** (~0.5 to 1 session; ~400 to 600 changed lines; low risk):
    - *Goal:* move `private_file` into `dictate-socket`, `CallErr` and `programs` (`Exe`, `Programs`, `Launch`,
      `settings_launch`, `is_abs_dir`) into `dictate-gtk-kit` without behaviour change, and generalize `src/tool.rs` to
      wipe the full cloned request JSON (`wipe_value`) so `pal_resolve`/`pal_ask` `"input"` and `"context"` are never
      left in memory.
    - *Files:* `src/private_file.rs`, `src/lib.rs`, `src/tool.rs`, `crates/dictate-socket/src/{lib,private_file}.rs`,
      `crates/dictate-gtk-kit/src/{lib,panel,programs}.rs`, `crates/dictate-ui/src/{diag_panel,pal_exec,pal_exec_tests}.rs`,
      `crates/dictate-ui/src/bin/dictate-ui/{app,primary}.rs`.
    - *Acceptance:* `dictate-socket` allow list unchanged (zero new deps); `dictate-gtk-kit` keeps `deny gtk4*` and
      `deny niri-ipc` in every feature set including `workspace`; `dictate_gtk_kit::programs` has no `Command::new` or
      `Action::Spawn` and `no_shell_anywhere` stays green; unit tests prove `src/tool.rs` wipes `"input"`, `"context"`
      and nested strings in forwarded requests; `tests/wayland/first_start.sh` (`--fake-programs`) stays green.
    - *Check:* `DICTATE_TEST_ROOT=/home/data/stt-test scripts/check.sh --only fmt,xref,deps,licenses,clippy,unit`.
    - *Inherits from block 9:* `dictate-socket` closed allow list (9b-1); feature-free `dictate-gtk-kit` keeping `gtk4*`
      out of `dictate-settings` and `dictate-egui-kit` in `workspace` builds (9c-2a decision of 19.12.2026); moving the
      two `std::fs` path checks into `dictate-gtk-kit` so `dictate-palette-panel` can enforce PR #104 `N6`'s `deny-src`
      on `std::fs`; `tests/test_dir` `Drop` guards (9c-1 PR #94); full request wiping (PR #99 `S1`, PR #104 `N5`).
    - **Status of 10a (21.12.2026): PR #106.** Code complete, no behaviour change.
      - `src/private_file.rs` is now `dictate_socket::private_file` (two unit tests added; the root file re-exports it
        until the palette and the diagnosis have left the crate). The `dictate-socket` allow list is unchanged.
      - `CallErr` is `dictate_gtk_kit::panel::CallErr` (with `UNKNOWN_SESSION_MARK`); `Exe`, `Programs`, `Launch`,
        `settings_launch`, `is_abs_dir` and `ENV` are `dictate_gtk_kit::programs`. The tests of the search path moved with
        them, plus a test that the module contains no process start; `no_shell_anywhere` scans the file as part of the kit.
        `Launch::new` and `Exe::arg` became `pub` (an `Exe` still comes only from `Programs`). `Programs::session()` is
        empty only in the unit tests of the kit itself; no other unit test calls it. The root crate got `dictate-gtk-kit`
        as a dev dependency for `palette::ui_mirror` (no new package in `Cargo.lock`).
      - `src/tool.rs` wipes the whole copy of a forwarded request with `dictate_socket::panel::wipe_value`. A request of a
        caller that named its own socket (`Target::Socket`) is not copied, so that caller still wipes its own request.
        The test `the_copy_of_a_forwarded_request_is_wiped_in_every_field` fails with the wipe skipped and with the old
        `text`-only wipe (both probes run, then reverted).
      - Separate commit: the flaky recorder test `test_an_upload_past_its_deadline_gets_408_not_an_error` (the receiver
        answers 408 and closes while the client still sends) is deterministic; five `check.sh --only recorder` runs green.
      - Review of 10a (Opus, 21.12.2026) fixed in the same PR: the shared test helper is strict again (S1); the copy is
        wiped by a drop guard on every way out, tests for `Missing`, `ok:false` and a panic (S2); the request line is
        serialised into one exactly sized buffer that is wiped on drop (S3); the recorder server reads and drops the rest of
        an unread body for at most 2 seconds after a refusal, so a proxy gets the 408 and not a reset (S4);
        `no_shell_anywhere` allows `Launch::new(` only in `pal_exec.rs` and `programs.rs` and `Programs::session(` only in
        `main.rs` (N2, N3). The requirement from N1 is in 10b-2.
  - **10b-1 — Service crate skeleton, read-only config reader, units and probes** (~0.5 to 1 session; ~700 to 1,000
    changed lines; medium risk):
    - *Goal:* create `crates/dictate-palette` (in both `members` and `default-members`), add its standalone read-only
      config reader (`[palette]`, `[diagnose] enabled`, `[ai]` via `dictate_ai::ai_from_value`), pin it against
      `dictate-config` with `tests/palette_config_agreement.rs`, add `dictate-palette` rules to `scripts/deps-policy.txt`,
      add `systemd/dictate-palette.{socket,service}` and extend `tests/systemd/{unit,inside,probe,under-unit}.py` so the
      sandbox is verified before moving backend code.
    - *Files:* `Cargo.toml`, `Cargo.lock`, `crates/dictate-palette/{Cargo.toml,src/{lib,config,main}.rs}`,
      `scripts/deps-policy.txt`, `systemd/dictate-palette.{socket,service}`, `tests/palette_config_agreement.rs`,
      `tests/systemd/{unit,inside,probe,under-unit}.py`, `THIRD-PARTY-LICENSES.txt` (if deps change).
    - *Acceptance:* `tests/palette_config_agreement.rs` green (defaults, bounds, `model_for`, `timeout_ms` clamp,
      `project_roots`, `web_search_url`, custom commands, `diagnose.enabled`); `deps` green with `dictate-palette`
      denying dictation, other tools, `dictate-config`, `dictate-protocol`, `gtk4*`, `niri-ipc`, `wayland-*`,
      `dictate-gtk-panel`, `dictate-actions-panel` and `dictate-palette-panel`; `probe.py dictate-palette` allows
      `StateDirectory=dictate-palette` atomic rename, config/key reads and AI networking while denying `$HOME`/`config.toml`
      writes, `%t` session bus/systemd private socket, `/run/dbus`, `/dev/nvidiactl`, `AF_NETLINK` and `RWX` maps;
      `systemd-analyze --user security --offline=yes systemd/dictate-palette.service` score recorded (target ~1.2-1.6).
    - *Check:* `DICTATE_TEST_ROOT=/home/data/stt-test scripts/check.sh --only fmt,xref,deps,licenses,clippy,unit`,
      `tests/systemd/probe.py dictate-palette`,
      `systemd-analyze --user security --offline=yes systemd/dictate-palette.service`.
    - *Inherits from block 9:* `members` + `default-members` registration and immediate `deps-policy.txt` rules checked
      with `-e normal,build` (block 8 N8) and `workspace` set (9c-2a); shared `ai_from_value` + root dev-dep config
      agreement test (9b-2 PR A / `tests/actions_config_agreement.rs`); `dictate-actions.service` hardening baseline
      (`InaccessiblePaths=%t`, `InaccessiblePaths=-/run/dbus`, `TasksMax=128`, `MemoryMax=256M`, block 8 S2) widened
      only by `StateDirectory=dictate-palette` (`StateDirectoryMode=0700`) and `InaccessiblePaths=-%S/dictate` (review of
      10b-1, F1: the first version used `StateDirectory=dictate` and was changed before merge).
    - **Status of 10b-1 (21.12.2026): PR #107.** Code complete; the backend has not moved.
      - `crates/dictate-palette` is in `members` and `default-members` (a root dev dependency for the agreement test only).
        Its reader (`config::Config`, own types, `ai_from_value` for `[ai]`, `[diagnose]` read for `enabled` only) is pinned by
        `tests/palette_config_agreement.rs` (6 tests: defaults, the full file and the settings window's form, the bounds of every
        key, the search address, the four argv fields, the constants and `DISABLED`); the bounds of `timeout_ms` and the trim
        check of `argv[0]` are mutation-checked. `main.rs` parses `serve`, `--socket`, `--config`, loads the configuration and
        then says that the server comes in 10b-2.
      - `deps` has the `dictate-palette` rules (the same as `dictate-actions`, plus `dictate-gtk-panel`, `dictate-actions-panel`
        and `dictate-palette-panel`) and `dictate-ui deny dictate-palette`. Planted violations that fail: a normal
        dependency on `dictate-config` and a build dependency on `dictate-gtk-panel` (reported as `gtk4` in the first feature set).
      - `systemd/dictate-palette.{socket,service}` are `dictate-actions` widened by `StateDirectory=dictate-palette`,
        `StateDirectoryMode=0700` and `InaccessiblePaths=-%S/dictate` (the daemon's folder with `history.jsonl` is hidden;
        only if it exists when the service starts). `probe.py dictate-palette`: every needed probe kept (config read, AI
        networking, name lookup, write, rename and a 0600 file in the state directory); denied: writes anywhere else below
        `$HOME` (`~/.local/state` outside its folder, `~/.config/dictate`, by rename too), reading a file in the daemon's folder,
        `%t` bus and manager socket, `/run/dbus`, `/dev/nvidiactl`, `AF_NETLINK`, RWX maps; with `StateDirectory` dropped the three
        state probes end the script with 1, with `InaccessiblePaths` dropped the read probe is "allowed either way".
        **`systemd-analyze --user security --offline=yes systemd/dictate-palette.service`: 1.2 OK** (the same as
        `dictate-actions`; the state directory does not change the exposure level).
      - Review of 10b-1 (Opus, 21.12.2026), fixed in the same PR: F1 (the palette must not write in the folder of the daemon,
        which follows symlinks: own state folder, the daemon's folder hidden, and `history.rs` opens with `O_NOFOLLOW` and
        creates its temporary file with `create_new`), F2 (`probe.py` ends with 1 on any deviation from the expected
        denials, and a test pins the unit against `dictate-actions.service`), F3 (the daemon's folder is hidden from
        `dictate-text` and `dictate-actions` too), F4 (gone with F1: no folder is shared), F5 to F7 and F9 (tests); F8 and the
        frecency migration are in the 10b-2 entry.
        Re-check (same day): N1 (`tests/systemd_units.rs` compares in file order against a literal baseline), N2 (`deny-src`
        scans code after the test module), N3 (docs), and the conditions of the frecency migration (10b-2 entry).
      - The re-check of 10a is in the same PR: R1 (`exchange_as_sends_the_request_through_the_sized_line`; with `exchange_as`
        back to `req.to_string()` the test fails, probe reverted), R2 (`step_recorder` runs `python3 -I -X
        pycache_prefix=$RUN/pycache`), R3 (10c-2 acceptance).
  - **10b-2 — Move palette backend to `dictate-palette`, server, daemon forward and interface** (~1 to 1.5 sessions;
    ~1,400 to 1,800 non-rename changed lines, +11,786 renamed lines; high risk, Opus):
    - *Goal:* `git mv` `src/palette/**` (15 files) into `crates/dictate-palette/src/` and move `ui_mirror.rs` to root
      integration test `tests/palette_ui_mirror.rs`; implement `server.rs` on `dictate-socket` (512 KiB
      `MAX_PAL_RESOLVE_LINE`, `dictate_socket::watch::Watch` hang-up cancel on `pal_ask`, uid check,
      16-connection cap, live config reload) and `dictate-palette serve`; add `src/palette_tool.rs` and wire daemon
      forwarding of the five `pal_*` requests in `src/daemon.rs` while deleting `Core::palette`, `Deps::palette_env` and
      `pub mod palette` from the root crate in the same PR (required because `dictate deny dictate-palette` is already
      active); **the frecency migration leaves the palette** (decision of nox, 21.12.2026, review of 10b-1 F1): the palette
      lives in its own state folder `$XDG_STATE_HOME/dictate-palette` and cannot see `%S/dictate` (`InaccessiblePaths`), so
      it never runs `adopt_legacy`. The owner is the daemon: a small file-only function (a module of the root crate, for
      example `src/frecency_migration.rs`; no palette code, no `dictate-palette` link), run once at daemon start, that moves
      an existing `~/.local/state/dictate/frecency.json`, or a legacy `palette.json` recognised as frecency by its content
      (the recognition, the safe read and the emptying through the descriptor move over from `adopt_legacy` with their tests,
      Noctalia's colour file stays untouched), to `$XDG_STATE_HOME/dictate-palette/frecency.json` with
      `dictate_socket::private_file::write_new` and then empties the old copy. **The target wins** (nox decision and
      conditions of the re-check of 10b-1, 21.12.2026): when the target already exists, nothing is moved and nothing is merged
      (merging would make the unsandboxed daemon parse a file the network process can write), but a recognised old copy is
      emptied all the same, because after the split nothing else can reach it (the palette cannot see `%S/dictate`,
      `Frecency::clear` no longer touches it) and the user believes it cleared. Cost: if the palette ran before the daemon ever
      did, its older counts are lost instead of merged (rare, low-value). Conditions, each with a test:
      - only a file recognised by its content is read or emptied, never another file; it is opened with `O_NOFOLLOW`, must be
        regular, and the emptying acts on the same inode that was read (the path still names it, as `adopt_legacy` checks);
      - the daemon only creates in the palette folder: `write_new` (`create_new` temp file plus `hard_link`), never read,
        parse, `chmod`, remove or follow anything there; the folder itself is created by the daemon with mode 0700 when it is
        missing (`DirBuilder`, not recursive beyond `$XDG_STATE_HOME`), because `write_new` does not create it;
      - "target exists" means `AlreadyExists` from `write_new` (or `symlink_metadata`), never `Path::exists`, which says
        "absent" for a dangling symlink that a compromised palette planted;
      - order: `write_new`, then `sync_dir` of the palette folder, only then the old copy is emptied (a crash in between
        leaves both files, and the next start empties the old one); a crash inside `write_new` can leave a
        `.frecency.json.tmp-*` with counts in the palette folder (litter; the palette may remove such files older than a
        minute);
      - the old `~/.local/state/dictate/frecency.json` is not the colour file, so it may simply be removed (`unlink` does not
        follow); the descriptor-emptying stays for a legacy `palette.json` only, which Noctalia may replace at any time.
      After this the palette never touches `%S/dictate`. If the palette starts before the daemon ever ran, it starts with an
      empty frecency. **10b-2 must not install the
      units before the server exists** (`dictate-palette serve` exits with failure today, `Restart=on-failure`, review F8):
      `scripts/install.sh` and the AUR packages add the palette binary and units only in the commit that makes `serve`
      work, and no earlier commit of the PR installs them; write `docs/interfaces/palette.{md,jsonl}` and run all backend tests against
      both the service directly and through the forward.
    - *Files:* `src/palette/**` (moved), `crates/dictate-palette/src/**`, `src/{lib,daemon,palette_tool}.rs`,
      `docs/interfaces/palette.{md,jsonl}`, `tests/{daemon_palette,palette_ai_http,palette_diagnose_agreement,
      palette_ui_mirror,characterisation_tools,actions_config_agreement}.rs`, `scripts/{check.sh,install.sh}`,
      `Cargo.toml` (root dev-dep `dictate-palette`), the new migration module and its tests, and the places that name the
      old frecency path: `README.md` (line 587, `~/.local/state/dictate/frecency.json` becomes
      `~/.local/state/dictate-palette/frecency.json`; line 231 keeps `palette.json`, the colour file), the help text of the
      frecency toggle in `crates/dictate-settings/src/gui/pages/palette.rs` (line 324, same path), the path
      `state/dictate/frecency.json` in `tests/daemon_palette.rs` (line 160, and the legacy-file tests at lines 245 to 346,
      which move to the migration module's tests) and `docs/interfaces/palette.md`.
    - *Acceptance:* root crate has no `palette` module; all 23 tests of `tests/daemon_palette.rs` green directly against
      `dictate-palette` and through the daemon forward (including 512 KiB boundary, hang-up/half-close cancel, frecency
      0600/0700 perms in `dictate-palette/`, the daemon's migration (its tests replace the `adopt_legacy` cases), missing-service notice and TRACE log privacy); `tests/palette_ai_http.rs` (10),
      `tests/palette_diagnose_agreement.rs` (3), `tests/palette_ui_mirror.rs` (6), `tests/characterisation_tools.rs`
      (`tools-pal-replies.json` unchanged) and `tests/actions_config_agreement.rs` green; `docs/interfaces/palette.jsonl`
      examples green against both service and forward; `step_unit` isolates `DICTATE_PALETTE_SOCKET`; `under-unit.py
      dictate-palette` passes protocol tests under the unit; existing built-in overlay palette stays green via the forward.
    - *Check:* `DICTATE_TEST_ROOT=/home/data/stt-test scripts/check.sh --only fmt,xref,deps,licenses,clippy,unit,wayland`,
      `tests/systemd/probe.py dictate`, `tests/systemd/probe.py dictate-palette`,
      `tests/systemd/under-unit.py dictate-palette ...`.
    - *Inherits from block 9:* `dictate-socket` server conventions (empty path refused before lock 9b-2 PR A `V1`, busy
      reply only after uid check `V2`, shared `dictate_socket::watch::Watch` 9c-1 PR #94); `src/tool.rs` generalized
      forward with three distinct failure notices (9b-2 PR B); `DICTATE_PALETTE_SOCKET="$RUN/no-dictate-palette.sock"` in
      `step_unit` so test daemons never reach the session service (block 8 nit); counting provider in interface example
      tests (PR #92 `N1`); `TempDir` `Drop` guards (PR #94); negative deps probe (`dictate-palette -> dictate-actions`
      and `dictate-palette -> gtk4*` refused). **Security review (Opus, nox decision)** after `10b-2` on the service,
      state writes, request wiping and unit.
    - *Requirement (review of 10a, N1, nox 21.12.2026):* callers wipe only the text, not the whole request, today
      (`text_tool::rewrite`, `AiTest` and `forward_actions` clear only `"text"`). `Target::Socket` hands the caller's own
      `Value` to the program without a copy, and `tool.rs` wipes only the copy it makes for `Target::Session`. So every
      caller that forwards a `pal_*` request in `10b-2` (`PalResolve`, `PalAsk`, `PalChosen`, `PalSourcesRefresh`,
      `PalFrecencyClear`) must wipe its own `Value` with `dictate_socket::panel::wipe_value` on **both** target paths and
      on every way out (a drop guard), with a test for each path that reads the value after the call. The same goes for
      the line that `forward_actions` builds with `req.to_line()` (a growing `String`, as `RequestLine` in `tool.rs`
      avoids): it moves to the sized buffer there or in `10b-2`.
    - **Status of 10b-2 (21.12.2026): PR #108.** Code complete.
      - `src/palette/**` lives in `crates/dictate-palette` (15 files moved with `git mv`; `ui_mirror.rs` is the root test
        `tests/palette_ui_mirror.rs`); the root crate has no `palette` module, no `Core::palette`, no `Deps::palette_env`.
        `dictate-palette serve` runs `server.rs` on `dictate-socket` (uid check, 16 connections, 512 KiB `pal_resolve`/`pal_ask` and
        64 KiB other lines, counted without the newline and without the daemon's `config` field, hang-up cancel through `Watch`,
        the configuration read for every request); the state folder is `$STATE_DIRECTORY`, else `$XDG_STATE_HOME/dictate-palette`.
        The daemon forwards the five `pal_*` requests through `src/palette_tool.rs` (`Tools.palette`).
      - Frecency migration: `src/frecency_migration.rs`, run once at daemon start with the target as the sibling `dictate-palette` of
        the history folder; 19 unit tests (recognition by content, `O_NOFOLLOW`, the same inode, target wins, two old copies,
        dangling link as target, folder as link, race on the colour file, crash between move and emptying, order by hook).
        Mutation probe (reverted): `AlreadyExists` replaced by `Path::exists` plus `fs::write` fails 2 of 19 tests.
        `tests/daemon_palette.rs` adds three migration tests through the daemon and one that joins the palette's own file shape with
        the migration.
      - N1 of 10a: every forwarding caller (`forward_palette`, `forward_actions`) hands its `Value` to `Target::exchange_owned`,
        which wipes it on both target paths and on every way out. Tests read the value after the call: `tool::tests` (socket, session,
        missing program, refused answer, no target, a panic in the relay) and `daemon::tests::forwards` (all five `pal_*` requests and
        `act_grab`, both paths, every way out). `forward_actions` no longer builds `req.to_line()`.
      - `docs/interfaces/palette.{md,jsonl}`: 9 examples run in `crates/dictate-palette/src/server/tests.rs` against the server and a
        mock provider, and in `tests/daemon_palette.rs` directly and through the forward (`ignore` leaves the scores out). 22 backend
        tests run both ways (`<name>::directly`, `<name>::through_the_daemon`): 512 KiB boundary on both target paths, hang-up and
        half-close cancel, 0600/0700 permissions, TRACE log privacy; plus the missing-program notice and the agreement of the constants.
      - The last commit installs: `scripts/install.sh` (eight programs), both PKGBUILDs (the binary only; they ship no unit of the
        tools so far), `step_unit` isolation (`DICTATE_PALETTE_SOCKET`), README, hardening notes. `deny-src` now reads the real palette
        source; `scripts/check-deps.sh` had to learn `#[cfg(test)] mod tests;` (a test module in a file of its own), with three cases in
        `tests/deps/run.sh`.
      - `systemd-analyze --user security --offline=yes systemd/dictate-palette.service`: 1.2 OK. `probe.py dictate-palette` and
        `probe.py dictate`: exit 0. The real program under `under-unit.py dictate-palette` answers `pal_resolve`, `pal_chosen`
        (`frecency.json` 0600 in a 0700 folder, nothing else), `pal_frecency_clear` and the other-configuration refusal as without the
        unit, and the 9 server tests pass in the unit. Not run: the `wayland` step (the check list of this block has none; the overlay
        speaks to the mock daemon there, so the built-in palette through the real forward is untested).
      - Open for the review: a palette that opened its (empty) store before the daemon migrated overwrites the migrated file with its
        next `pal_chosen` (`Frecency::record` writes its in-memory snapshot without re-reading); the forward re-serialises the request,
        so the 512 KiB limit holds for the compact form of `serde_json` (exponent floats in a context can make the line longer than the
        one the daemon accepted); the `.frecency.json.tmp-*` litter after a crash inside `write_new` is not removed by the palette.
      - Review of 10b-2 (Opus, 21.12.2026, 0 blocker, 3 should fix, 7 nits), fixed in the same PR: S1 (`write_new` took a taken
        temporary name for "target exists": now only the hard link gives `AlreadyExists`, the next name is tried, 16 taken names
        are an error, only a name created by the call is removed, the migration checks the target with `lstat`, and the old copy
        stays on any other error), N7 (the folder `fsync` of the migration reports its error and keeps the old copy), S2 (a test
        for the 4 MiB limit of a reply), S3 (`CHANGELOG.md`), N3 (no relay for `pal_*`), N4 (two sentences of the interface
        document). N2, N6 and open points 1 to 3 are recorded in 10c-1, 10c-2, block 13 and block 14; N1 and N5 are accepted.
  - **10c-1 — Panel session on `ui.sock` for `kind = "palette"`** (~1 session; ~1,100 to 1,500 changed lines; high risk,
    Opus):
    - *Goal:* extend `dictate_socket::panel` and `dictate-ui`'s `panel_link`/`launch`/`app` to support `kind = "palette"`
      next to `kind = "actions"` while keeping the built-in palette in `dictate-ui` until `10c-2`. Add ticketed palette
      launch (`--fake-programs` forwarded when set), `shown`-driven niri focus verification, strict per-kind command
      allow-lists, server-pushed voice events (`voice_state`, `voice_partial`, `voice_level`, `voice_final`) with
      `leaving`/`voice_cancel`, overlay `notice`, and atomic `handoff` (to `dictate-actions` or built-in `diag`, with
      deferred `pal_chosen` directly to `dictate-palette.sock`).
    - *Carried from the review of 10b-2 (21.12.2026), the palette side, with tests:* (a) the palette-side reload in
      `Frecency::record` (open point 3 of the review): keep `(dev, ino, len, mtime)` of what the store last loaded or wrote;
      in `record`, under the `io` lock, `lstat` the file; if it changed, reload and apply the increment to the reloaded map,
      then write. It matters from this block on, because the panel connects to the palette directly, so after an update the
      palette can start before the daemon restarts and migrates (the daemon must never read there). Test: open the store, let
      the migration write the target, then `record`; both counts are kept. (b) N2: the palette (never the daemon) unlinks
      regular `.frecency.json.tmp-*` in its own folder on Clear and at open, for names older than a minute; test: a leftover
      is gone after Clear and after open, a fresh one stays. (c) The update notice says: restart `dictate.service` before the
      first use of the new palette.
    - *Files:* `crates/dictate-socket/src/panel.rs`, `crates/dictate-ui/src/panel_link.rs`,
      `crates/dictate-ui/src/bin/dictate-ui/{panel_link.rs,panel_link/tests.rs,launch.rs,app.rs,link.rs}`,
      `docs/interfaces/palette.{md,jsonl}` (`"socket": "ui.sock"` examples).
    - *Acceptance:* every palette session command is refused without a ticketed `KIND_PALETTE` session and from another
      uid; `KIND_PALETTE` cannot call `read`/`replace`/`copy`, and `KIND_ACTIONS` cannot call `shown`/`leaving`/
      `voice_cancel`/`notice`/`handoff`; `shown` verifies `niri::focus_is(APP_ID, pid)` within the 10 s `WindowDeadline`
      and marks `seen`; `REPLY_WAIT` compile-time bound holds; ticket timeout and early exit emit distinct notices;
      voice events push over `ui.sock`, wipe text after write, never log text, stop on `leaving` and cancel voice on
      `voice_cancel`/close/lock/hang-up; `handoff` launches `dictate-actions` or opens `diag` atomically, preserves
      `question` across a failed read and wipes on success/cancel/lock, and sends deferred `pal_chosen` directly to
      `dictate-palette.sock` (uid-checked) on `Effect::Chosen`; `docs/interfaces/palette.jsonl` `ui.sock` examples pass
      in `panel_link/tests.rs`; built-in palette remains green.
    - *Check:* `DICTATE_TEST_ROOT=/home/data/stt-test scripts/check.sh --only fmt,xref,deps,licenses,clippy,unit,wayland`.
    - *Inherits from block 9:* ticket admission on stdin checked against peer PID + secret + expiry **before** any
      panel-state toggle, tested on the real socket path with a child process (9c-2b-1 `S5`, 9c-2b-2 `S1`/`S3`); distinct
      ticket timeout vs early exit notices (PR #104 `N1`); `REPLY_WAIT` compile-time assertion, wipe unused replies,
      `Link` hang-up on drop, 1024-byte bounded first line (`R1`), `pid == 0` refusal, no dead `Closed` variants (`N4`),
      in-flight interruption test (`N2`) and S4 reliance documented (PR #99 `S1`/`S2`/`N2`/`N4`, PR #104 `N2`/`N4`);
      preserve handoff `question` across failed read and wipe on success/lock/cancel (PR #104 `N5`); `sources_stay_apart`
      and output-thread `Still` check right before PRIMARY/CLIPBOARD/Copy (PR #99 `N3`, PR #104 `R2`). **Security review
      (Opus, nox decision)** after `10c-1` on the `ui.sock` palette session, ticket admission, per-kind rights, voice
      forwarding and handoffs.
    - **Status of 10c-1 (21.12.2026): PR #109.** Code complete; the built-in palette is unchanged (nothing launches the palette
      panel yet, the cutover is 10c-2).
      - Carried points: `Frecency::record` reloads when the `lstat` identity (`dev`, `ino`, `len`, `mtime`) of the file differs from
        what the store last loaded or wrote (tests: a file that appears after open, one that is replaced, changed in place or
        removed, and an unchanged one is not read again); `.frecency.json.tmp-<digits>-<digits>` regular files older than a
        minute are unlinked at open and on clear (a link, a folder, other names and fresh files stay; a disabled store touches
        nothing at open). The update notice is in `CHANGELOG.md` and in the closing note of `scripts/install.sh`.
      - Wire and automaton: `KIND_PALETTE`, `shown`, `leaving`, `voice_cancel`, `notice`, `handoff`, `Request::allowed_for` (one gate
        at the top of `PanelLink::request`), pushed `voice_*` events that `Link` never takes for a reply. A ticket carries its kind
        (`redeem` checks it before any state change). `shown` runs the focus check on a helper thread and marks the window seen.
        Every exit of a palette session (`close`, hang-up, idle, lock, another panel, the deadline, a handoff) and `leaving` emit
        `VoiceCancel` from the automaton. The handoff ends the session in the same step and is checked against the built-in
        actions and the diagnosis profiles. Pushed events have a bounded queue (the level and the running text are dropped
        first) and every queued message is wiped when it is dropped.
      - Overlay: the deferred `pal_chosen` of a handoff from a palette panel goes straight to `dictate-palette.sock`
        (`DICTATE_PALETTE_SOCKET`, else the runtime folder, uid-checked by `Conn`); the built-in palette still records through the
        daemon, so `mock_daemon.py` serves no `dictate-palette.sock` yet (10c-2). `launch` starts `dictate-palette open
        --from-overlay [--fake-programs DIR]` for kind `palette`; only tests issue such a ticket in this PR.
      - Docs: `docs/interfaces/palette.md` (section on the session) and four `ui.sock` examples in `palette.jsonl` with a push step,
        run by `panel_link/tests.rs`; the server tests and `tests/daemon_palette.rs` skip them. The example "another kind of panel
        is refused" of `actions.jsonl` is now "a ticket of the text actions opens no other kind of panel" (`no panel session`).
      - Check: `fmt,xref,deps,licenses,clippy,unit,recorder` and `wayland` (640 s) green, unit 1,913 tests. Mutations run and
        reverted: reload dropped, the `lstat` of the cleanup replaced by a following `metadata`, the per-kind gate off, the ticket
        kind off; each is caught by the new tests.
      - Review of 10c-1 (Opus, 21.12.2026, 0 blocker, 2 should fix, 9 nits): S1 fixed in the same PR (the fixed sets of a palette
        handoff: `a_handoff_outside_the_fixed_sets_is_refused_and_the_session_stays` and two refused handoffs on the real socket;
        the reviewer's mutation, any diagnosis profile accepted, is now caught). S2, N1, N2, N3, N5 to N9 are carried to 10c-2
        (below); N4 is a comment only.
      - Open for the review: the window between the `lstat` and the `rename` of `write_atomic` (a migration `hard_link` in that
        window is overwritten; the plan prescribes the `lstat` mechanism); the scores of a long-running store follow the file
        only at the next `record`; `N1` of the 10b-2 review is accepted and not part of 10c-1; the real chain overlay, daemon and
        palette program with a panel binary is untested before 10c-2 (no program answers `dictate-palette open` yet).
  - **10c-2 — Panel binary `crates/dictate-palette-panel`, `dictate-palette open` and cutover** (~1.5 to 2 sessions;
    ~1,800 to 2,400 non-rename changed lines, +5,717 renamed lines; high risk, Opus):
    - *Goal:* create `crates/dictate-palette-panel` (in `members` + `default-members`); `git mv` `cmdpal.rs`,
      `pal_exec.rs`, `pal_context.rs`, `pal_url.rs`, `pal.rs`, `pal_host.rs` and `pal_view.rs` into it (placing
      `cmdpal_tests.rs` and `pal_exec_tests.rs` under `crates/dictate-palette-panel/tests/` so `deny-src` on `std::fs`
      scans only production `src/`); wire `PanelUi` over `dictate-gtk-panel::Shell<Msg>`, direct `dictate-palette.sock`
      and the `ui.sock` `KIND_PALETTE` session; add `dictate-palette open` (relay to `dictate-ui palette`) and
      `dictate-palette open --from-overlay [--fake-programs DIR]` (`exec` sibling `dictate-palette-panel` preserving
      PID); delete all built-in palette modules and plumbing from `dictate-ui`; switch `niri/dictate-binds.kdl`, update
      `scripts/deps-policy.txt`, `scripts/check.sh`, `scripts/install.sh`, AUR PKGBUILDs, Wayland/systemd harnesses and
      agent docs; verify in real nested niri both directly and under `DICTATE_UI_UNDER_UNIT=1`.
    - *Carried from the review of 10c-1 (21.12.2026), each with a test:* (S2) one resolver and one bounded exchange for the
      daemon, the overlay and the panel (move `Tool::resolve` and the bounded exchange into a crate the overlay may link, for
      example `dictate-socket`): refuse a relative `DICTATE_PALETTE_SOCKET`, read at most 4 MiB of a reply, and send `config` (the
      default file) when the session's socket is used; the mock serves `dictate-palette.sock` and an end-to-end test covers the
      direct `pal_chosen`. (N1) `takes_voice` also requires `shown == Done`; a recording that started before the window was
      verified is discarded with a notice, and the panel is tested to send `leaving` on focus loss. (N2) one shared check of the
      handoff for the built-in path and `from_wire`. (N3) `SecretText` fields in `pal_exec::Handoff` and `Handover`, or a wipe on
      the early return of `pal_handoff`. (N5, open point 4 of 10c-1) when the `lstat` in `Frecency::record` found no file,
      create the folder (0700) and publish with no-clobber (`write_new`); on `AlreadyExists` reload, apply the increment again and
      publish with `write_atomic`; test with a seam between the `lstat` and the publish. (N6) `read_limited` opens with
      `O_NOFOLLOW` and treats `ELOOP` as a broken file. (N7) the panel's `on_event` only hands the event to its main loop (it
      runs on the reader thread of `Link`). (N8) leave `source` out of the `panel_open` reply for kind `palette`, or document
      that it has no meaning there. (N9) `Frecency::clear` writes an empty document instead of unlinking, so a migration after a
      clear finds the target and the old counts cannot come back; test: clear, migrate with an old copy, the store stays empty.
    - *Review point from 10b-2 (N6, trust boundary of argv):* the palette's reply carries `Target::App.argv`, `terminal`,
      `project_command` and `clipboard_command`, and the executing side runs them. Before 10b-2 they came from the
      unsandboxed daemon; now they come from the sandboxed network process, whose sandbox ends at its reply, so a
      compromised palette can label a candidate "Firefox" with any argv. The security review of this block decides: either the
      panel re-derives argv (the desktop-file id read by the panel, the preferences from the configuration), or the documents
      (`docs/interfaces/palette.md`, `docs/systemd-hardening.md`) state that the palette is trusted for argv.
    - **Status of 10c-2 (23.12.2026): PR #110.** Code complete; the panel runs in the nested niri (full `tests/wayland/run.sh`,
      600 checks, none failed, directly).
      - Done: the crate `dictate-palette-panel` (the palette modules moved with `git mv`, `PanelUi` over `Shell<Msg>` with
        read-only `Deref` and the compile-time `NoDerefMut` guard, the ticket order rule, `leaving` on focus loss and on
        vanish before the tool starts), `dictate-palette open` and `open --from-overlay [--fake-programs DIR]` (a pure function
        `dictate_palette::open::exec_for` decides, `execv` replaces the process; `Command::new` stays out of the service,
        `deny-src` unchanged), the overlay without the palette (`chosen.rs` records `pal_chosen` through
        `dictate_socket::client::record_chosen`), the key `Mod+Alt+Space` -> `dictate-palette open`, `scripts/{deps-policy.txt,
        check.sh,install.sh}`, both PKGBUILDs, the mock (serves `dictate-palette.sock`), `tests/systemd/programs.py`, the docs.
      - Carried notes with tests: S2 (`dictate-socket::client`: one resolver, a relative override refused, 4 MiB reply, `config`
        named; tests in `client.rs`, `tool.rs`, `chosen.rs`), N1 (`PanelLink::takes_voice` needs `shown == Done`, no recording
        starts while a palette window is not verified, with a notice; the panel's `route_event` sends `leaving`), N2 (one
        `HandoffKind::check` in `dictate-socket`, the sets `TEXT_ACTIONS` and `DIAG_PROFILES` pinned against
        `config::actions::BUILTIN` and `DiagProfile::NAMES` in `tests/palette_ui_mirror.rs`), N3 (`SecretText` in both
        `Handoff` types and `Handover.target_id`), N4 (comment), N5, N6, N9 (`frecency.rs` with a seam; `tests/daemon_palette.rs` for
        clear-then-migrate), N7 (the callbacks of the link only `try_send`; source test), N8 (`complete_meta`).
      - Argv trust boundary (N6 of 10b-2): decided to **document** that the palette is trusted for argv (`docs/interfaces/palette.md`,
        `docs/systemd-hardening.md`), because the panel may not read desktop entries (`deny-src std::fs`, no `dictate-config`);
        what the panel does with it is pinned (`the_argv_of_the_palette_is_run_as_given_and_never_interpreted`).
      - Deviations: the test files of the moved modules are `src/cmdpal/tests.rs` and `src/pal_exec/tests.rs`, not
        `tests/` (`check-deps.sh` cuts only `#[cfg(test)] mod tests;` of a file named `tests.rs`, so `deny-src` still scans
        production code only); `DICTATE_PALETTE_SOCKET` is now unset in `tests/wayland/run.sh`; the panel's `Handoff` is
        converted by `HandoffKind::check` before it is sent; `ExecOptions` is the old `ExecPrefs` (the name contained `fs::`).
      - Found in the nested run: removing a glib source that already fired panics; the panel's deadline timer is now `Deadline`
        (test `a_deadline_that_fired_is_cancelled_without_a_panic`).
      - Follow-up to the two independent reviews of PR 110 (head `fa37f0c` and after): commands run only for a verified,
        not revoked session and every side effect goes through `Guarded` (a step after a wait does not run once the session
        ended); hiding the window sends `leaving` (dictation and output free at once, no second release, the three shortcuts
        end a leaving session); while the palette opens, shortcuts only stop (`stop`, never a start) or are refused,
        including a start that no state event has answered and finalizing; a real loss of the focus hangs up at once;
        the last 50 inputs are kept in the overlay's memory (`shown` reply, `leaving` with `text`), so the history works across
        openings; one deadline from connect to read with a non-blocking connect (no thread left behind); confined paths only in
        test mode. Not run in isolation (they use the user manager or the live desktop): the second wayland round
        `DICTATE_UI_UNDER_UNIT=1`, `tests/systemd/probe.py dictate-ui`, `tests/systemd/programs.py` and `--panel-only`.
      - Second re-check of PR 110 (head `8ed59b7`): the clock window for starts is gone (`start_sent`, `START_ANSWER`):
        while the palette opens, a shortcut always sends `stop` behind earlier starts (a daemon test shows that `stop`
        takes back `pending_start` during finalizing); niri actions bound the connect, watch the revocation at the
        connect and before every write slice; the general client checks cancel before every attempt and the first write,
        and its write is bounded by the one deadline per slice; the output refusal in the screenshot transition is tested
        and documented. Gap: a real dictation during a real screenshot is not deterministic in the nested harness.
    - *Files:* `Cargo.toml`, `crates/dictate-palette-panel/**`, `crates/dictate-palette/src/main.rs`,
      `crates/dictate-ui/src/{lib,cmdpal*,pal_*}.rs`, `crates/dictate-ui/src/bin/dictate-ui/{main,app,panel,niri,link,
      primary,launch,pal*}.rs`, `niri/dictate-binds.kdl`, `scripts/{deps-policy.txt,check.sh,install.sh}`,
      `packaging/aur/{PKGBUILD,dictate-cpu/PKGBUILD}`, `tests/palette_ui_mirror.rs`,
      `tests/wayland/{run,palette,lock,logout,mock_daemon,diag-shots,readme-shots}.*`, `tests/systemd/programs.py`,
      `docs/agents/{wayland-ui,systemd,rule-map}.md`, `CHANGELOG.md`.
    - *Acceptance:* `dictate-ui` has no `cmdpal*` or `pal*` module and zero dynamic `Command::new`; `dictate-palette-panel`
      has its own `no_shell_anywhere` test (exactly one `Command::new(exe.path())` in `pal_host.rs` and one
      `Action::Spawn` in `niri.rs`, zero `SpawnSh`, zero shell; `crates/dictate-palette-panel/src` also joins the folders
      that `dictate-ui`'s `no_shell_anywhere` scans (re-check of 10a, R3: the crate calls `Launch::new`, so the scan must
      keep `Launch::new(` to `pal_exec.rs` and `Programs::session(` to `main.rs` there too, and refuse `-c`, shells,
      glib/gio starts and `SpawnSh` in it; the exceptions of the crate itself, one `Command::new(exe.path())` in `pal_host.rs` and one `Action::Spawn` in `niri.rs`, are named in the scan, not allowed by its folder)), wraps `Shell<Msg>` with read-only `Deref` and
      compile-time `NoDerefMut`, and passes every `deny` rule plus all ten `deny-src` rules (`std::net`, `TcpStream`,
      `TcpListener`, `UdpSocket`, `SocketAddr`, `ToSocketAddrs`, `std::fs`, `fs::`, `File::open`, `OpenOptions`);
      `tests/palette_ui_mirror.rs` green (including `TEXT_ACTIONS == dictate_ai_config::actions::BUILTIN`); full
      `tests/wayland/run.sh` (P1-P27 + P12, `lock.sh` 28c/31b/33, `logout.sh` P28, `actions.sh`, `first_start.sh`) green
      in nested niri both directly and under `DICTATE_UI_UNDER_UNIT=1` with zero private-text leaks in logs;
      `tests/systemd/programs.py` and `programs.py --panel-only` green.
    - *Check:* `DICTATE_TEST_ROOT=/home/data/stt-test scripts/check.sh --only fmt,xref,deps,licenses,clippy,unit,wayland`,
      `DICTATE_TEST_ROOT=/home/data/stt-test DICTATE_UI_UNDER_UNIT=1 scripts/check.sh --only wayland`,
      `tests/systemd/programs.py`, `tests/systemd/programs.py --panel-only`, `tests/systemd/probe.py dictate-ui`.
    - *Inherits from block 9:* **order rule** (9c-2b-2 `S3`/`S4`/`N1`: read stdin ticket -> capture `NiriHost::opened()`
      prior focus and context while still unmapped -> construct hidden GTK window -> `panel_open` -> present after
      admission -> send `shown` so `focus_is` succeeds within 10 s and own panel stays excluded from P1 context); focus
      loss closes the panel and shuts down the session socket immediately via `Interrupt` (PR #104 `P2`/`N2`), while
      screenshot vanish sends `leaving` + `LEAVING_TITLE` + `1/255` opacity before spawning the screenshot tool (P27,
      decision 17); read-only `Deref` + compile-time `NoDerefMut` on `PanelUi` and program messages outside `UiEv`
      (9c-2a `S1`/`N2`); full `deny` + ten `deny-src` rules across both crates and all siblings (PR #104 `N6`);
      `packaging/aur/{PKGBUILD,dictate-cpu/PKGBUILD}` and `scripts/install.sh` updated for both binaries and units
      (PR #104 `f6ea9d8`); `mock_daemon.py` serves `dictate-palette.sock` alongside `dictate-actions.sock` and Wayland
      scripts `unset DICTATE_PALETTE_SOCKET`; `lock.sh` counts revoked sessions before locking (PR #104 `N3`); mandatory
      real-niri run both standalone and under `DICTATE_UI_UNDER_UNIT=1` (9a, 9c-2b-2). **Security review (Opus, nox
      decision)** after `10c-2` on `dictate-palette-panel`, command execution, deps/`deny-src` rules and cutover before
      closing block 10.
  - **Total block 10 size:** 5 pull requests (`10a`, `10b-1`, `10b-2`, `10c-1`, `10c-2`), **4.5 to 6.5 implementation
    sessions** plus **1 to 2 sessions** for security review and follow-ups (**5.5 to 8.5 sessions** total, matching
    block 9's 7 PRs).

### Block 11: Tool: diagnosis (`diag_*`)

- **Goal:** new binary `dictate-diagnose` with `diagnose/**` (catalogue as the only limit, probe runner, reports, AI
  explanation, Docker over the local socket with an empty `DOCKER_CONFIG`), the diagnosis panel and boot hint
  (`src/ui/{diag_*,boot_hint}`, `bin/dictate-ui/diag*`), the entry `dictate-diagnose open` and its own units; the ten `diag_*` requests
  are forwarded during the transition. Afterwards no AI or network code is left in the root crate, so the rules
  "from block 11" become active.
- **Files:** `crates/dictate-diagnose/**`, `src/diagnose/**`, `src/ui/{diag_notes,diag_panel,diag_panel_tests,
  boot_hint}.rs`, `src/bin/dictate-ui/diag*.rs`, `src/ui/ctl.rs`, `niri/dictate-binds.kdl`, `src/daemon.rs`,
  `systemd/dictate-diagnose.{socket,service}`, `docs/interfaces/diagnose.*`, `tests/daemon_diagnose.rs`, `tests/diagnose/*`,
  `tests/diagnose_ai_http.rs`, `tests/wayland/diagnose.sh`, `tests/systemd/*`.
- **Acceptance:** diagnosis tests green against the new program; probes report the same results outside the dictation
  namespace (`tests/systemd/under-unit.py`); `deps` shows no `dictate-net` or `rustls` in `dictate`.
- **Check:** `scripts/check.sh --only fmt,deps,licenses,clippy,unit,wayland`, plus every systemd test of
  `docs/agents/systemd.md`.
- **Review:** security review (rights, child processes, Docker).
- **Risk:** largest move (22,834 lines plus 5,300 lines of panel); moves first, behaviour changes only in the
  unit; split into backend and panel before starting if the preflight file count passes 80.
- **Preflight (23.12.2026, on `main` `bad0d8c`): split into `11a` and `11b`.** The block touches far more than 80 files:
  - backend 44 files, 27,730 lines (`src/diagnose/**`, `tests/diagnose/*`, `tests/{daemon_diagnose,diagnose_ai_http,
    palette_diagnose_agreement}.rs`, `tests/fixtures/characterisation/tools-diag-replies.json`); panel 9 files, 6,046 lines
    (`crates/dictate-ui/src/{boot_hint,diag_notes,diag_panel,diag_panel_tests}.rs`, `bin/dictate-ui/{diag,diag_view}.rs`,
    `tests/wayland/{diagnose,diag-shots}.sh`, `tests/gui/diagnose.sh`): 53 files are the diagnosis itself;
  - 115 more tracked files name it (upper bound, comments and plans included). Of these about 45 change in `11a` (daemon, tool
    client, test harness and every test that builds `Deps`, units, scripts, packaging, documents) and about 35 in `11b`
    (overlay, `dictate-socket::panel`, palette panel, mock, Wayland scripts, KDL, scripts, packaging, documents).
  - The three acceptance points above land in exactly one part each: *diagnosis tests green against the new program* and
    *same results outside the dictation namespace* in `11a`; *no `dictate-net` or `rustls` in `dictate`* in `11b`.
  - **Conflict to decide before `11b`:** with the feature `onnx` the root crate links `dictate-model-download`, and through it
    `dictate-net` and `rustls`, for the fp32 encoder download of the daemon (`src/daemon/encoder.rs`, PR #103). The third
    acceptance point cannot hold until that download leaves the daemon. The settings window already calls the same function
    (`dictate_model_download::upgrade`), so moving it there is one way; the other is to limit the rule to the default features.
    The first keeps the goal of block 13 (`dictate.service` without network), the second does not.
  - **11a: backend, socket, service and forwarding** (~2 sessions; about 2,600 changed lines without the renames, above the
    bound of 2,400 for one pull request because the ten requests, the cut in the daemon and the unit only work together; high
    risk, Opus):
    - *Goal:* the binary `dictate-diagnose` with `diagnose/**`, `dictate-diagnose.sock` and its units. The daemon forwards the
      ten `diag_*` requests (`diag_plan`, `diag_units`, `diag_collect`, `diag_preview`, `diag_check`, `diag_send`, `diag_copy`,
      `diag_boot_hint`, `diag_cancel`, `diag_clear`) and holds no diagnosis state. The overlay is unchanged.
    - *Order:* untangle in place (own reader of `[diagnose]` and `[ai]`, no `crate::config`, `crate::protocol` or
      `crate::pipeline` left), then `git mv` with path edits only, then server, forward and cut, then the units.
    - *Files:* `crates/dictate-diagnose/**`, `src/{daemon,tool,diagnose_tool,lib}.rs`, `crates/dictate-socket/src/client.rs`,
      `systemd/dictate-diagnose.{socket,service}`, `docs/interfaces/diagnose.{md,jsonl}`, `tests/{daemon_diagnose,
      diagnose_ai_http,diagnose_config_agreement,palette_diagnose_agreement,characterisation_tools,systemd_units}.rs`,
      `tests/daemon_common/mod.rs` and the tests that build `Deps`, `tests/systemd/{unit,programs}.py`, `scripts/{deps-policy.txt,
      check.sh,install.sh,module-xref.py}`, both PKGBUILDs, the agent documents, `CHANGELOG.md`.
    - *The unit is not the palette's:* the probes are children of this process and must see the real system, so it takes no option
      that needs a namespace. It carries the options of `dictate.service` and drops what dictation alone needs;
      `tests/systemd_units.rs` pins the two against each other. The process has the network, the key file, a writable home and
      the session bus at once, as the daemon has today: the main point of the security review.
    - *Progress lines:* the forward passes `{"progress":{…}}` lines only for `diag_collect` and `diag_check`; every other
      request keeps the strict rule of `delta` lines.
    - *State:* `diagnose.json` (last hinted boot) gets a folder of its own; no migration, the cost is one repeated hint.
    - *Acceptance:* diagnosis tests green against the new program, directly and through the daemon, with
      `tools-diag-replies.json` unchanged; the probes report the same results under the units of `dictate` and
      `dictate-diagnose` (`tests/systemd/{under-unit,unit}.py`); tests for the limits that stay: the catalogue as the only limit
      of what runs, Docker over the local socket with an empty `DOCKER_CONFIG`, nothing sent without the preview number that was
      shown, the uid check of the socket, private files.
    - *Check:* `scripts/check.sh --only fmt,xref,deps,licenses,clippy,unit` and every systemd test of `docs/agents/systemd.md`.
    - *Review:* security review (Opus) on the pull request.
    - **Status of 11a (23.12.2026): PR #111.** Code complete.
      - `src/diagnose/**` lives in `crates/dictate-diagnose` (moved with path edits only); `dictate-diagnose serve` runs
        `server.rs` on `dictate-socket` (uid check, 16 connections, 64 KiB lines counted without the daemon's `config` field,
        hang-up cancel through `Watch`, the configuration read for every request). The daemon forwards the ten `diag_*` requests
        through `src/diagnose_tool.rs` (`Tools.diagnose`) and has no probe, report or session.
      - The unit has the options of `dictate.service`, pinned as a literal list, plus `LimitCORE=0` and a state folder of its own.
      - Session ids start at the time of the program's start, so an id of an earlier run names no session.
      - Mutation probes (reverted): the uid check of `dictate-socket` accepting everyone fails 1 test of the crate, the check of
        the characters of a unit or container name switched off fails 19.
      - *Left to 11b:* a `diag_clear` that the daemon cannot forward is not repeated (the panel talks to the program itself
        there); the options of `dictate.service` that only the probes needed can go once they are measured.
  - **11b: panel, `dictate-diagnose open`, cutover and the rules "from block 11"** (~2 sessions; high risk, Opus):
    - *Goal:* the diagnosis panel and the boot hint leave `dictate-ui` (a panel crate on `dictate-gtk-panel::Shell`, a `ui.sock`
      session of its own kind); `dictate-diagnose open` and `open --from-overlay`; the key in `niri/dictate-binds.kdl`; the
      palette's `diag_plan` and the overlay's `diag_boot_hint` go to `dictate-diagnose.sock`; the forward stays for one
      transition like those of blocks 8 to 10.
    - *Files:* the nine panel files above, `crates/dictate-ui/src/bin/dictate-ui/{app,panel,lock,overlay,main}.rs`,
      `crates/dictate-ui/src/panel_link.rs`, `crates/dictate-socket/src/panel.rs`, `crates/dictate-palette-panel/src/pal_exec.rs`,
      `src/{lib,text_tool,tool}.rs`, `src/pipeline/ai.rs`, `src/daemon/encoder.rs`, `tests/ai_http.rs`, `tests/wayland/*`,
      `scripts/deps-policy.txt`, `scripts/install.sh`, both PKGBUILDs.
    - *Acceptance:* `deps` shows no `dictate-net` or `rustls` in `dictate` (after the decision above: also the re-export
      `pipeline::ai`, `dictate::http`, `dictate_ai::call_timeout_ms` and `AiCfg` in `src/text_tool.rs`, `CancelFlag`);
      `tests/wayland/diagnose.sh` green against the panel program, directly and with `DICTATE_UI_UNDER_UNIT=1`.
    - *Check:* `scripts/check.sh --only fmt,xref,deps,licenses,clippy,unit,wayland` and the systemd tests.
    - **Status of 11b (23.12.2026):** code complete, pull request open.
      - `dictate-diagnose-panel` is the window (moved with path edits only, then cut loose): a session of the kind `diagnose` on
        `ui.sock` (`shown`, `alive`, `copy`, `chosen`, `close`), the calls straight to `dictate-diagnose.sock`. The overlay keeps
        the display of the boot hint, asks for it directly, and has no window of its own any more.
      - From the security review of PR #111: panel and overlay repeat `diag_clear` until it is confirmed; the program takes
        `diag_clear` and `diag_cancel` beyond its 16 connections and with another `config`; the session time counts suspend;
        `PartOf=dictate.service`; `LimitCORE=0` for dictation too and `RLIMIT_CORE` 0 when started by hand; `TasksMax=512` and
        `MemoryMax=1G` after a measurement.
      - The palette sends no `diag_plan` (its handoff goes through the overlay), so nothing had to move there.
      - *The conflict:* `dictate` links no `dictate-ai` in any feature set and no `dictate-net` or rustls without `onnx`
        (`scripts/deps-policy.txt`). With `onnx` the upgrade of the Parakeet encoder in the daemon stays, unchanged for the user.
        Proposal: a small download helper of its own, started by its unit, so that the daemon keeps the behaviour and loses the
        network; needed at the latest for block 13. Moving it to the settings window alone would end the automatic upgrade.

### Block 11c: Follow-ups of the reviews of #111 and #112

Two pull requests: fixes (this section's first list), then the download of the Parakeet encoder out of the daemon.

- **Text with line breaks (24.12.2026, after the review):** one commit through the input method, so decision 11 ("clipboard
  untouched") stands. Measured in a nested niri with throwaway profiles (short text, blank lines, leading and trailing break,
  150 lines): order right, nothing submitted.

  | Program | One commit with line breaks |
  |---|---|
  | GTK 4 text view, Qt 6.12 `QPlainTextEdit` and `QTextEdit` | exact, no key |
  | Chromium 159: `textarea`, `contenteditable`, Quill 2.0.3, Slate 0.148, Lexical 0.54, ProseMirror 1.45, CodeMirror 6 | exact (plain `contenteditable`: same lines as after a paste), no key |
  | Firefox 162: the same fields | exact except Quill, which joins the lines (`onetwo`); a paste is right there |
  | single-line fields | browsers turn the break into a space, GTK and Qt keep it; nothing submitted |
  | commit of one `\n` alone | Chromium: a press of Enter (`keypress`), so breaks alone stay Shift+Return |

  Real chat programs (Slack, Discord) were not measured; Quill and Slate are the public editors they are known to build on.
  Pasting stays for fields without an input method and for Firefox (`loses_line_breaks`).
- **Paste path (24.12.2026):** the old clipboard comes back only after a fetch (`clip.rs`). Before: old content in the field
  with a history that reads twice and a field busy for 1.5 s, and with a field that hangs for 7 s; both cases are in
  `tests/wayland/order.sh`. What remains is named at the top of `clip.rs`.
- **Fixes (24.12.2026):** a text with line breaks takes one way (`tests/wayland/order.sh`: on `main` a busy field got the
  wrong order in 5 of 5 runs, also when niri answered in time); `RestartMode=direct` in `dictate.service`; notices that
  name a missing program; the key of `V` carries no other character.
- **Moved here from block 13:** both PKGBUILDs install `dictate-text` and the socket and service units of the four tools, and
  the install notes name the sockets. Nothing is enabled or published. The split into separate packages stays in block 13.
- **Download of the fp32 encoder (24.12.2026):** `dictate-model-download` is a program with a unit of its own, pulled in by
  `Wants=` of `dictate.service` and never waited for; the conditions are those the daemon had. Fixed encoder pair, no
  argument, no request. The daemon reads a private status file (`dictate_models::upgrade_status`) and links no
  `dictate-net` and no rustls in any feature set, which closes the conflict named in block 11 and the third acceptance point.
  Without the program or its unit the daemon keeps int8 and says once in the log and in the settings window how to get fp32.
  After the review: a try without any transfer (no network at login, less than 1 GiB would stay free) is repeated after 16
  minutes, the folder of the models is found with systemd before 256 as well, and the unchanged unit has a test.
  `AF_INET` stays in `dictate.service` until block 13 (a PulseAudio server over TCP needs it).
- **Typing under XWayland (24.12.2026):** a program under XWayland reads a key with the map that is current when it gets to it.
  Before, every text brought a map of its own, with more than 47 different characters several. Now all ordinary text, the
  backspaces and the `Ctrl+V` share one map with two characters per key (`ui::keymap::STANDARD`); rare characters take places
  the text does not need, and only more than 94 different ones need a second map. Two letters of 483 and 480 characters, five
  runs each, right before / after: GTK 0 / 10, Chromium in X11 mode 1 / 10, xterm 10 / 10 of 10 (it is fast enough when idle;
  held while the letter is typed it was wrong before and is right now, as the GTK window, `tests/wayland/output.sh`).
  niri sends a map only if it differs from the last one it sent, so a program started since then would read an unchanged map
  with the one of the real keyboard; each upload therefore has a name of its own.
  Considered and left out: holding every pasted text for five seconds in the clipboard would close one of the two remaining cases
  (a history that reads late while the field is busy), but whoever pastes a copy by hand right after dictating would get the
  dictated text instead.
  What remains: two different maps for a text with rare characters and the next one, and a real key pressed while the program
  is still behind, which brings the map of the real keyboard back.

### Block 12: Configuration split and migration

- **Goal:** one versioned file per program (`schema_version = 2`): `~/.config/dictate/dictate.toml` (dictation),
  `text.toml`, `actions.toml`, `palette.toml`, `diagnose.toml`, plus one shared AI file `ai.toml` (D6: provider,
  endpoint, path of the key file and the default model) that all four tools read; a tool file may only override the model
  (`[ai] model = ...`), nothing else of the AI settings. The migration writes the old `ai` section to `ai.toml` and no
  `[ai]` section into the tool files. New command `dictate config migrate`: `--preview` (default) prints the
  planned split with secret-like values masked; `--apply` writes the new files that do not exist yet, keeps the old
  file untouched and stores a backup copy `config.toml.bak-<timestamp>` plus a manifest; `--rollback` removes the files
  of the last apply if they are unchanged since then. Dictation reads `dictate.toml` if present, otherwise the old file
  read-only. API keys are never copied: only `api_key_file` paths move; a key never appears on a command line or in the
  preview. Nothing migrates on its own; the settings window shows the preview and an apply button. The settings pages of
  the tools (`src/gui/pages/{ai,actions,palette,diagnose}.rs`) move into settings windows of the tools
  (`<tool> settings`, built on `dictate-egui-kit`), each writing its own file. Every one of them may also write `ai.toml`
  (D6): the shared AI page of `dictate-egui-kit` edits provider, endpoint, key path and default model, and the write
  takes a file lock (`ai.toml.lock` next to it, proposal of the plan) and rereads the file under it, so two open windows
  never lose each other's change; the model override stays in the tool's own file.
- **Files:** `crates/dictate-config/**` (new `migrate` module), the config modules of the four tools and their shared
  `ai.toml` reader and locked writer (in `dictate-ai`), the shared AI page (`crates/dictate-egui-kit`),
  `src/gui/pages/{ai,actions,palette,diagnose}.rs`, `crates/dictate-{text,actions,palette,diagnose}/**` (settings windows),
  `src/main.rs`, `src/gui/` (migration notice), `tests/gui/*`, `README.md` (user text).
- **Acceptance:** tests with synthetic old files of v0.1.0 to v0.4.0: preview equals apply, apply then rollback restores
  the previous state byte for byte, unknown keys kept and reported, a second apply changes nothing, tool files written in
  blocks 8 to 11 are respected, an inline secret-like value is refused with a message; `SetConfig` writes only
  `dictate.toml` after migration; every tool reads provider, endpoint, key path and default model from `ai.toml` and only
  its model override from its own file; two writers of `ai.toml` at once (two settings windows, tested with two
  processes) lose no change and never leave a half-written file; no key and no key path appears in a tool file; the rules
  `dictate-settings` and `dictate-ui` deny `dictate-ai` hold since block 8 (block 8 split the network-free AI part into
  `dictate-ai-config`), and in this block both also deny `dictate-ai-config`: the window reads `ai.toml` through its own page
  over plain values (D6) and links no AI crate, and the section is opaque now, so the overlay has no reason left to link
  the AI types.
- **Check:** `scripts/check.sh --only fmt,deps,clippy,unit,gui`.
- **Review:** security review (secrets, file permissions, migration).
- **Risk:** migration and four page moves in one block; split into 12a (migration) and 12b (settings windows) before
  starting if the preflight estimate passes 1,500 changed lines.
- **Rules:** never touch the real `~/.config/dictate/config.toml`; tests use `--config` and temporary directories.
- **Preflight (24.12.2026): five pull requests (ten after four splits), about 9,000 changed lines** (the four pages alone are 1,517 lines). The command
  comes after the windows: if a user could apply the migration earlier, the tool pages of `dictate-settings` would have no
  file left that they may write. Nothing creates a new file on its own: from 12b-2 on a window does when its user saves, and
  who never saves there keeps everything as before after every merge.

  | Part | Content | Lines, about |
  |---|---|---:|
  | 12a | File set and its rules, readers of the new files in all programs, `ai.toml` with the locked writer, `dictate.toml` in the daemon | 1,400 |
  | 12b-1 | Dictation and `dictate-settings` get along with files that somebody else changes | 500 |
  | 12b-2a | Reading and saving the AI settings for a window: merge with changes on disk, conflicts, checks | 1,400 |
  | 12b-2b | Frame of the tool windows, shared AI page, `dictate-text settings` | 1,800 |
  | 12b-3 | The AI page leaves `dictate-settings`; switch and button stay | 700 |
  | 12c-1 | `dictate-tool-config`, a page of its own for each tool window, `dictate-actions settings`; the actions page leaves | 1,400 |
  | 12c-2 | `dictate-palette settings`; the palette page leaves | 1,000 |
  | 12c-3 | `dictate-diagnose settings`; the diagnosis page leaves | 1,000 |
  | 12d | `dictate config migrate` (`--preview`, `--apply`, `--rollback`), preview and apply button in the settings window | 1,500 |
  | 12e | Tool sections opaque in `dictate-config`, `dictate-ui` and `dictate-settings` deny `dictate-ai-config` (planted-edge check) | 900 |

- **One rule for every reader:** the value comes from the new file if that file exists, otherwise from its section in the old
  `config.toml`. So a user who never migrates loses nothing: a tool window saves its own new file, only when the user
  saves, filled from the old section, and never writes the old file.
- **File set:** the new files stand next to the file named `config.toml`. `--config FILE` with any other file name stays one
  file with all sections. The field `config` of the requests keeps naming `config.toml`, as the name of the set.
- **One home per key:**

  | Old key | New home | Also read by |
  |---|---|---|
  | `ai.*` (server, key path, default model, modes, `mode_models`, `formality`, `timeout_ms`, `default_mode`) | `ai.toml`, same keys at the top level | all tools; dictation reads the mode names, `default_mode` and `timeout_ms` |
  | `actions.*`, `palette.*`, `diagnose.*` | `actions.toml`, `palette.toml`, `diagnose.toml`, same keys at the top level | – |
  | `actions.model`, `palette.model`, `diagnose.model` | `[ai] model` of the tool's file | – |
  | `features.actions` | `enabled` in `actions.toml` | – |
  | `actions.terminal_classes` | `typing.terminal_classes` in `dictate.toml` (dictation needs it without the text actions) | text actions |
  | `language` | `dictate.toml` | text actions (answer language when their own is empty) |
  | `palette.enabled`, `diagnose.enabled` | `palette.toml`, `diagnose.toml` | text actions, palette (D8) |
  | everything else | `dictate.toml`, unchanged | – |

  Dictation and a tool read a switch of another program only where they read it in the old file today, read-only.
  `text.toml` holds only the model override. With `palette.toml` present the text actions answer `ask` and
  `explain_clipboard` with their own model (D7).
- **Windows (proposal for 12b):** the policy denies `egui`, `eframe` and `wayland-*` for the four tool programs, and no rule
  is relaxed. So `<tool> settings` starts a window program of its own next to it, as `open` starts the panel.
- **Unknown keys (12d):** the readers stay strict, so the migration names an unknown key in the report by section and line. It does not take it
  over (see the result of 12d-2).
- **12a, result (24.12.2026):** the rules live in the new leaf crate `dictate-config-files`; it puts the new files together in the
  shape of the old one, so the types, checks and messages of every program stay. `docs/interfaces/configuration.md`
  describes files and writing. While no new file exists, dictation reads `config.toml` exactly as before, messages included.
  `set_config` refuses a changed setting of a tool that has its own file, with the name of the file.
- **Left for the later parts:** (12b) dictation reads the mode names and limits of `ai.toml` only at start and on `reload`, so
  a window that saves `ai.toml` sends `reload` to the daemon. (12e) The same for a broken `ai.toml`: dictation should go on without
  AI modes. (12d) The lock files stay next to the settings; the rollback does not count or remove them, but
  empties them (see below). (12d) The scan for
  secrets covers comments and unknown keys too.
- **12b, second preflight (24.12.2026):** about 1,900 lines, so it is two pull requests. 12b-1 comes first because each of its
  points breaks at the moment a window writes `ai.toml` for the first time.
- **12b-1, result (24.12.2026):** with an `ai.toml`, a profile may name a mode that is gone (the text stays as dictated, the page
  Profiles says so), and a model of a tool that the new server does not offer blocks only a change of the AI settings, not the
  saving of others; a mode or model chosen anew is checked as before. `dictate-settings` sends and saves only the sections
  its user changed, so an open window does not put back an older state of another section. With the old file alone nothing of
  this applies.
  From the review of 12a: `set_config` reads `dictate.toml` again under its lock and writes only the changed fields, so a change
  by hand without a `reload` stays (`Config::save_changes`), and a refused change names the new file, also while it is missing.
- **12b-2, split again (24.12.2026):** the AI page leaves `dictate-settings` in a pull request of its own, 12b-3, and what is left
  goes in two parts: reading and saving (12b-2a, no program uses it yet), then the window (12b-2b). In between both pages exist: as long as there is no `ai.toml`, the old one works as before;
  after that dictation refuses a change there and names the file.
- **12b-2a, result (24.12.2026):** the crate `dictate-tool-window` with reading and saving. The locked writer of `ai.toml` moved
  there from `dictate-ai`, because the windows are its only callers and are to link no network. Provider, endpoint, key file and
  model count as one setting when two sides changed the file. `scripts/deps-policy.txt` keeps the crate away from
  `dictate-settings`, `dictate-ui` and `dictate-egui-kit`.
- **12b-2b, result (24.12.2026):** frame and shared AI page in the same crate, and the program `dictate-text-settings`, which
  `dictate-text settings` starts; a later tool adds a small program and its own page.
- **For 12b-3:** `features.ai` ("dictation uses AI") is a key of dictation, so its switch stays in `dictate-settings` when the AI
  page leaves, with a button that opens `dictate-text settings` and a clear notice when that program is missing.
- **12b-3, result (24.12.2026):** the page AI stays as a short one, because `--page ai`, the palette and the notice of a lost
  `ai.toml` lead there: the switch, server, model and default mode as they are in use, and the button. The button starts
  `dictate-text settings --config FILE` from the folder of `dictate-settings` or from `PATH` and names the program that is missing.
  `dictate-settings` sends no AI setting any more and links none of the tools (`scripts/deps-policy.txt`, unchanged). It reads
  the settings again when it gets the focus and when the other window closes. Two things differ from the old page. A
  daemon with `--config FILE` of another name than `config.toml` has no window for its section `[ai]` any more, because the
  tool window opens such a file for reading only (12b-2b). And another provider no longer empties the models of the text
  actions, the palette and the diagnosis that it does not offer: the window names them, and they are changed on their pages.
- **For 12b-2 (done):** the frame and the shared AI page go into a crate of their own
  and not into `dictate-egui-kit`: `dictate-settings` links the kit, and from 12e on it must link no AI crate. The window
  reaches no provider and reads no key file: model list and test go to `dictate-text.sock`. A path of a key file that is no path (a
  pasted key) is refused without being quoted. A change of the server names the tools whose own model it does not offer.
- **A lost `ai.toml` (finding 1 of the reviews of 12a and 12b-1), done before 12b-2 (24.12.2026):** a deleted `ai.toml` brought back
  the provider of the old file, which may be a cloud one. The first plan was that a folder with `dictate.toml` counts as migrated.
  That is too late and too much: the windows of 12b-2 write `ai.toml` long before there is a `dictate.toml`, and a `dictate.toml`
  made by hand would switch off an AI that never had a file of its own. So the writer leaves a mark at the first write, and the
  mark is the content of the lock file, which stays anyway: no further file, and it is written under the lock and before the
  settings. `ConfigSet::lost` reads it, `compose` then leaves out the section `[ai]` and says why (`Composed::ai_off`), and
  `dictate_ai` refuses every call. Test for all programs: `a_lost_ai_file_turns_the_ai_off`.
- **Must be done in 12d, before the migration is delivered:** the mark is written for every file but not read for `dictate.toml`
  (for the files of the tools it is since 12c-1). The rule is decided there. It is about the restart: a running dictation refuses to read or save
  while the file it had read is gone, but one that starts then uses the old `config.toml` without a word. The migration writes through `ConfigSet::write`, so it sets the marks, and
  its rollback has to empty the lock files (under the lock, not delete them), or AI stays off after it. `ConfigSet::seed` copies a key
  that stands in the place of a model or in the address (only the windows leave it out), so the migration has to look at both too. The migration writes
  `dictate.toml` last. The guide to the migration says what
  happens with links (stow, home-manager): `dictate.toml` as a link is read but not written, `config.toml` was written through
  the link.
- **For 12c:** `features.actions` moves to `actions.toml`, so `dictate-settings` must not send it inside `features` any more.
- **12c, decisions (24.12.2026):** three pull requests, one for each tool, because the pages, their checks and the shared part come to
  about 3,400 lines. The readers of `[actions]`, `[palette]` and `[diagnose]` move out of the service programs into a crate without
  network, `dictate-tool-config`, so that a settings window applies exactly the bounds and messages of the program that reads the
  file, and links neither the program nor a provider client. The move changes no message, no bound and no default, and the tests
  move unchanged. No rule of `scripts/deps-policy.txt` is relaxed for it. `dictate-settings` keeps one short page "Tools" with a
  button for each tool; `--page actions`, `--page palette` and `--page diagnose` lead there. The terminal classes stay in
  `dictate-settings` on that page: they are a setting of dictation (`typing.terminal_classes`), which needs them without the text
  actions too.
- **12c-1, result (24.12.2026):** a window program brings its settings as `dictate_tool_window::own::Own` (read, defaults, check,
  names, page). Reading, the merge with a changed file, conflicts and saving are the same code as for the AI settings, and the last
  check before a file is replaced is the reader of the program itself. The window has two pages then, the one of the tool and the
  shared AI settings, and the model of the tool stands on its own page. `<tool> settings` is one function for all tools
  (`dictate_socket::settings_window`). `dictate-settings` changes neither `features.actions` nor anything of `[actions]` but the
  terminal classes. Unlike planned under "For 12c", it still sends them with a section that it saves, as it has read them, in `config` and in
  `base`, so the daemon changes nothing there: a daemon of 0.4.0 that runs on after an
  update sets what is missing to its default. As for the AI settings in 12b-3, a daemon with `--config FILE` of another name than `config.toml` has no
  window for its section `[actions]` any more. The page Tools shows no state of a tool: dictation does not know it once the tool
  has a file of its own.
- **12c-1, decisions after the review (25.12.2026):** a file of a tool that a program has written and that is gone stops the tool with
  a message, as a lost `ai.toml` stops the AI: the old section may have weaker safeguards. A key in the place of an old model is
  not taken over into a new file, and the window says so. An old address with a part behind `?` or `#` keeps the window from writing
  `ai.toml` until the user has chosen an address. 12c-2 and 12c-3 do the same for `palette.toml` and `diagnose.toml`.
- **12c-2, result (24.12.2026):** the page of a tool can send its program a request without arguments (`Page::call`), which goes to the socket
  of the program with the file that the window edits, and shows the answer. Rescan and Clear history use it instead of the
  dictation socket. The hint at the model names the model that answers questions now: the one of the palette before
  `palette.toml` exists, the one of the text actions afterwards (D7). Lists of folders and arguments fit a window of 420 px. In
  `dictate-settings` the section `[palette]` is an unchanged copy of what it has read, like `[ai]`, and it never sends it.
- **12c-3, result (24.12.2026):** `dictate-settings` holds no setting of a tool any more but the terminal classes; the sections `[ai]`,
  `[palette]` and `[diagnose]` are unchanged copies that it never sends. It asks nothing about models of the provider either. In a
  window narrower than 600 px a ping target has two rows. `tests/gui/diagnose.sh` tests the new window, and the mock of dictation
  no longer checks settings that nobody sends.
- **12d, preflight (25.12.2026):** about 2,300 lines with the tests, so it is two pull requests. 12d-1 has the rule for a lost `dictate.toml` and the
  steps of splitting and of the way back, which no program uses yet. 12d-2 has what goes into the files, the command and the window.
- **12d-1, result (25.12.2026):** a `dictate.toml` that a program has written and that is gone stops dictation at its start and the text
  actions, each with a message; it was a silent way back to `config.toml` before. Stopping and not only a notice, because the old file may have
  the history or the AI switched on, and because the other programs do the same. `ConfigSet::apply_split` writes the manifest `config.toml.migration`, the
  backup, the files of the tools and `dictate.toml` last; each file holds what its section says, so every reader sees the same settings
  at every point. The mark in the lock file has two stages now: "begun" before the first write and "written" after it. Without that an interruption between mark and
  file would look like a file that was lost after changes, and running it again would have to refuse. `ConfigSet::undo_split` goes the other way round, removes
  nothing if one of the files has changed, and empties the lock files.
- **12d-2, result (25.12.2026):** `dictate config migrate` and, on the page General of `dictate-settings`, the same preview with a button. **What triggers it:** only the user,
  with `--apply` or that button; no program, no update and no package does it, and nothing asks for it. **The way back to the version before:** `config.toml` is never written, so 0.4.0
  finds it as it was at the split; `--rollback` removes the new files as long as they are unchanged, and afterwards the message says how to go back without the
  changes. The rules of the content are in `dictate_config::migrate`: it takes the old document apart, reads the result as every program would and refuses if the two configurations differ.
  A key in the place of a model is left out. An address with `?` or `#`, or a key anywhere else, stops the whole split and not only `ai.toml`: with a
  `dictate.toml` but no `ai.toml` the old section would go on holding unnoticed. Comments stay in the old file, so a key in a comment cannot
  get anywhere. No released version up to 0.4.0 has a setting that this one does not know, so unknown settings are mistakes or come from a later version; dictation does not start with
  such a file, but the split works.
- **12d-2, after the review (25.12.2026):** unknown settings are reported with section and line and no longer kept as a comment, because no rule tells a short password
  from a word. In `[actions]`, `[features]` and `[history]`, and as an unknown section, they stop the split: they may be a misspelled protection. A save by dictation between
  the comparison with `config.toml` and the writing of `dictate.toml` went to the old file and was lost; both sides now lock the folder
  (`ConfigSet::lock_old`), which needs no new file. Editors and versions up to 0.4.0 do not take that lock, so for them the instant remains.

- **12e, front ends:** Neither the overlay nor the dictation settings window links `dictate-ai-config` or `dictate-config`.
  The window keeps opaque tool sections for older services and reads the mode names. The installed sibling `dictate` provides
  the server summary, validates old files, merges offline edits under lock and compares all sections before migration.
  The private connection holds the preview until Apply or cancellation (see `docs/interfaces/configuration.md`).
  The typed reader remains in `dictate-config` for the daemon and compatibility commands.

- **12d, points left of the second review of #133 and #134 (25.12.2026)**:
  - Every unknown setting stops the split now, in any section and at the top level, also when dictation has its own file already. The two
    paragraphs above were narrower: `enabld = false` in `[palette]` was only reported and dropped.
  - Without a daemon, `dictate-settings` does not save a list that the file has changed too since the window read it. Before, a window that had
    found no file, or one half written, replaced the whole list. Since #137 a running daemon also merges
    list edits under the lock and reports conflicts (see `a_list_changed_by_hand_is_never_replaced` in `tests/config_files.rs`).
  - `Config::lock` looks for a lost `dictate.toml` only under the lock. Before, a save between the mark and the file of a split was refused instead of waiting.
  - The test of the tool window that failed now and then had "Text file busy": a child that another test forked (`fc-match`) held the new program open for
    writing. The tests write it through a process of its own now. Other test modules that write a program and start it have the same gap or repeat the start.
  - `t15` of the speech set ("Ignorier" for "Ignoriere") stays as it is. The word is wrong in the raw text of Whisper, without a prompt, in some runs only
    (1 of 193, later 2 of 2, none in the runs of 25.12.), and the stage after it changes nothing. Only another recognition or a softer check would help. The
    first is out of scope, the second would hide a swallowed start of a sentence.

### Block 13: Unit hardening and packaging

- **Goal:** `dictate.service` without network (`IPAddressDeny=any`, `RestrictAddressFamilies=AF_UNIX`) and with the file
  system options of `dictate-ui.service`, now that no probe runs as its child (open point 4 of `docs/agents/status.md`);
  separately installable packages: `dictate` (CUDA) and `dictate-cpu` as today, plus the tools (D3: one split PKGBUILD
  `dictate-tools`, one build, four packages `dictate-text`, `dictate-actions`, `dictate-palette`, `dictate-diagnose`),
  each with binary, units, desktop file and licence files; tools without CUDA build dependency; the shared `ai.toml`
  (D6) belongs to no package, each tool package reads it; CI builds CPU dictation, CUDA dictation
  (build only) and the tools; the release workflow attaches one source tarball and per program a checksum list, so
  each AUR recipe can pin its own source.
- **From the review of 10b-2:** the PKGBUILDs had no units of the tools. Done in block 11c for all four (`sed` of `ExecStart` to
  `/usr/bin` with the check of the existing loop, and `dictate-text` itself). Left here: the split into packages of their own.
- **Files:** `systemd/*.service`, `docs/systemd-hardening.md`, `packaging/aur/**`, `.github/workflows/ci.yml`,
  `docs/agents/release.md`, `README.md` (install section), `CHANGELOG.md`.
- **Acceptance:** `systemd-analyze` score of `dictate.service` lower than before (both numbers in the PR); each PKGBUILD
  builds in the `archlinux:latest` container following `docs/agents/release.md` (under the host lock, CUDA with one
  architecture); `.SRCINFO` only from `makepkg --printsrcinfo`; installing only `dictate` or only `dictate-cpu` gives
  working dictation with no other unit; leak check of `docs/agents/release.md` clean; the PKGBUILD installs
  `dictate-text` with `dictate-text.socket` and `dictate-text.service` (block 8), and an update from 0.4.0 with an AI
  mode keeps rewriting, or its notice and `dictate.install` name a command that works.
- **Check:** `scripts/check.sh --only fmt,deps,licenses,clippy,unit`, plus every systemd test of
  `docs/agents/systemd.md` and the container builds.
- **Review:** security review (unit rights).
- **Risk:** two topics; split into 13a (unit hardening) and 13b (packaging) if the hardening review needs a second round.
- **Rules:** installing units, tag, release and AUR only with Daniel's approval; this block prepares, it publishes
  nothing. The forward of section 2.4 stays for one release after this block (D5).

- **13a, result (25.12.2026):** `dictate.service` has no network and the options of `dictate-ui.service`; `systemd-analyze --user security --offline=yes` went
  from 5.9 to 1.2. No unit had to take a download over: since block 11c the daemon loads no model, the settings window and `dictate-model-download` do.
  `IPAddressDeny=any` is in the unit as planned but has no effect in a user manager; `RestrictAddressFamilies=AF_UNIX` closes the network. Two places that the plan
  did not name have to stay writable: the folder of the models (marker of a killed fp32 start) and the state folder of the palette (move of an old
  `frecency.json`). The CUDA driver gets its cache below `~/.cache/dictate`. `dictate-diagnose.service` keeps its options and has its own pinned list now.
  A PulseAudio server over TCP and settings that are a link into another folder need a drop-in. System services
  and input devices that a program does not use are closed in all units but the one of the diagnosis (`InaccessiblePaths=`, probes in `inside.py`).

- **13b, result (26.12.2026):** `dictate` and `dictate-cpu` contain dictation only; the recipe `packaging/aur/dictate-tools/` builds the four packages of
  the tools once, without CUDA, ONNX Runtime, clang and cmake. Each tool needs `dictate` (which `dictate-cpu` provides, now with its version): its window
  is opened by the overlay, and the icon and the shortcuts are there. After an update from 0.4.0 the tools are missing until their packages are installed; the
  install text of the update names packages and commands. `scripts/aur-build.sh` builds a recipe from the committed state and checks the packages (CI job
  `packages`). `scripts/release-source.sh` makes the source and three checksum lists, one per recipe, all of the same file; `.github/workflows/release.yml`
  attaches them to a published release. The recipes still name the archive of the tag 0.4.0, which has no such file; the switch is a step in
  `docs/agents/release.md`.

### Block 14: Phase 1 acceptance

Status at `7e0dd2b`: the [rule map](docs/agents/rule-map.md#phase-1-acceptance) links the automated checks.
Record the commit and results of the following runs before closing this block. A passing CI build alone covers only part of the list.

- [ ] Full `scripts/check.sh` run, including Wayland, GUI, speech and GPU.
- [ ] Nested niri with only dictation and the overlay, once on CPU and once on CUDA. Verify delivery of locally corrected text.
- [ ] Start each of the four tools separately, then repeat without dictation. Check usable operations and missing-service notices.
- [ ] Check the preview, apply and rollback of the synthetic 0.4.0 fixture in `tests/config_migrate.rs`.
- [ ] Live test of the overlay, daemon and palette together on the author's desktop.
- [x] Block 12e complete and merged (#150–152).
- [ ] All remaining changes merged.

- **Goal:** prove the done criteria. Full suite once in the main session; dictation in nested niri on CPU and on CUDA
  with only `dictate` and `dictate-ui` running; each tool started alone and with dictation missing; migration of a
  synthetic v0.4.0 config; a checklist of every safety rule with the test that guards it (PRIMARY only, preview before
  send, secret filter, INPUT_GUARD, ASK_FRAME, no dictated text in any log with or without `DICTATE_DEBUG`, no shell,
  catalogue as the only limit, network only through `dictate-net`).
- **From the review of 10b-2:** the `wayland` step runs once in the full suite (it was not run in 10b-2: its mock daemon
  answers `pal_*` itself, so it proves the overlay only); the real chain overlay, daemon and palette is part of Daniel's
  live test.
- **Files:** `docs/agents/status.md`, `docs/agents/rule-map.md`, this plan (status), `README.md` if needed.
- **Acceptance:** full `scripts/check.sh` green; checklist complete; live test by Daniel on the real desktop.
- **Check:** `DICTATE_TEST_ROOT=/home/data/stt-test scripts/check.sh` (about 25 minutes).

### Effort

14 blocks, nominally 14 sessions. Blocks 2, 11, 12 and 13 carry their own split rule, and in practice block 9 split
into 7 pull requests (6 to 8 sessions including review) and block 10 splits into 5 pull requests (`10a` through `10c-2`,
4.5 to 6.5 implementation sessions plus 1 to 2 sessions for security review and follow-ups). Block 11 splits into 2
(`11a` backend, `11b` panel; about 4 sessions plus the reviews). With block 10 as the
seventh security-relevant block (Opus security reviews planned after `10b-2`, `10c-1` and `10c-2`, alongside 8, 9, 11,
12, 13 and the security part of 3), the original 18 to 23
session estimate grows accordingly for the split tool blocks (blocks 9 and 10 together account for ~12 to 16 sessions
before blocks 11 to 14). A bound of 14 one-session blocks alone cannot reach that range; the difference is splitting
large moves to keep pull requests reviewable, security review and real-niri verification.

## 4. Decisions

D1 to D6 were decided by Daniel on 17.12.2026 and D7 and D8 on 21.12.2026; the blocks above follow them. Where a
decision needed a detail that Daniel did not state, the detail is marked as a proposal of this plan and still needs his
confirmation.

- **D1 One or two programs for AI rewriting and text actions: decided, two programs.** `dictate-text` rewrites the final
  text of a dictation session (block 8); `dictate-actions` runs the text actions on the selection (block 9). Each has its
  own socket, units, systemd tests and interface document, and both use the shared leaf crates (D4). Reason (a proposal
  of this plan, not part of Daniel's decision): the text actions can be installed without AI modes after dictation and
  the other way round, and each process gets only the rights it needs. The cost (a second socket, unit and settings
  window) is held small by the shared leaf crates.
- **D2 AI mode after dictation: decided, A.** Dictation hands the final text of a session with a configured mode to
  `dictate-text` over its socket (one text per session, no event stream, opt-in per profile); a missing program types
  the local text and shows a notice. It keeps the feature with one narrow message.
- **D3 Packaging of the tools: decided, A.** One extra split PKGBUILD `dictate-tools`: one source, one build, four
  installable packages (`dictate-text`, `dictate-actions`, `dictate-palette`, `dictate-diagnose`), no CUDA,
  independent of the CPU or CUDA choice of dictation (block 13).
- **D4 Shared leaf crates or copies: decided, A.** The tools and the front ends share the leaf crates of section 2.1
  (`dictate-guard`, `dictate-net`, `dictate-ai`, the two kits), versioned in this workspace and linked statically into
  each program; dictation and tools still share no internal data structure. One audited TLS path, one secret filter and
  one place for INPUT_GUARD keep the safety rules testable in one spot; every program pins its own build.
- **D5 Length of the forward: decided, A.** The forward of `act_*`, `pal_*`, `diag_*` and `ai_*` stays for one release
  after block 13 and is removed in the next minor release; it is the kind of plug-in path dictation should not keep.
- **D6 AI settings of the tools after block 12: decided, one shared file.** `~/.config/dictate/ai.toml` holds provider,
  endpoint and the path of the key file, and all four tools read it. A tool may override only the model in its own file
  (so the palette can use a faster model than the diagnosis); the key itself stays in one file that the tools reference
  by path. Confirmed by Daniel on 17.12.2026: `ai.toml` also holds the default model that the tool overrides replace,
  and every tool's settings window may write `ai.toml` through one shared AI page of `dictate-egui-kit`, with a file
  lock against concurrent writes; besides that each window writes only its own file (block 12). Detail proposed by this
  plan: the page is a widget over plain values, and reading and writing `ai.toml` under the lock live next to the reader
  in `dictate-ai`, so `dictate-egui-kit` keeps its rule of not linking `dictate-ai`.
- **D7 Where the palette answers free questions (`ask`) and explains the clipboard (`explain_clipboard`): decided, A
  (Daniel, 21.12.2026).** Keep `ask` (`ASK_FRAME`) and `explain_clipboard` in `dictate-actions` /
  `dictate-actions-panel`; `dictate-palette-panel` hands them off through the overlay as today. If a user installs
  `dictate-palette` without `dictate-actions` under D3, selecting `ask`, `explain_clipboard` or a text action shows a
  clear notice naming `dictate-actions`. Reason: `dictate-actions` already owns the streaming answer panel, fenced-code
  copy, secret preview, `ASK_FRAME` tests and the CLIPBOARD exception (`sources_stay_apart`); moving them would
  duplicate the answer view and grant a second panel binary `ui.sock` CLIPBOARD `read` and `copy` access. Detail
  proposed by this plan for block 12: once `palette.toml` splits from `config.toml`, `dictate-actions` uses `ai.toml`'s
  default model (or `actions.toml`'s model override) for `ask` and `explain_clipboard`.
- **D8 Palette entries whose target tool (`dictate-actions`, `dictate-diagnose`) is not installed: decided, A (Daniel,
  21.12.2026).** Keep offering `ask`, `explain_clipboard`, `text_action` and (when `diagnose.enabled` is true)
  `diagnose` in the palette catalogue; selecting one when its target tool is missing shows a clear, neutral notice
  naming the missing package and unit (matching D2 and section 2.4). Reason: silently hiding commands makes features
  disappear without explanation, and probing whether another tool is installed would force `dictate-palette.service`
  (which denies `%t` via `InaccessiblePaths=%t`) to inspect other sockets or binaries.

## 5. Out of scope for Phase 1

macOS, Windows, Android and iOS, and the UniFFI bindings themselves. They limit only the core API: everything public
in `dictate-core` stays free of platform types, uses `Box<[f32]>` blocks and plain structs and enums that UniFFI can
describe later (no lifetimes or trait objects in option and event types), and recogniser and VAD stay behind traits so
other platforms bring their own adapters.

## Appendix A: measurement commands

```sh
rg -n '^\s*(pub(\([a-z]+\))?\s+)?static\s' src                      # 47 statics
rg -n 'OnceLock|OnceCell|LazyLock|lazy_static|thread_local!' src     # 24 lines
rg -c 'env::var(_os)?\(|env::set_var|env::remove_var' src            # 38 reads in 22 files
rg -o 'DICTATE_[A-Z_]+' src | sort | uniq -c                         # 17 names
rg -n '#\[path' src                                                  # S5
rg -o '&(crate::config::)?(AiCfg|PaletteCfg|DiagnoseCfg)\b' src      # section signatures
rg -n 'crate::(ui|diagnose|protocol|daemon)::' src/palette src/diagnose   # tool links of S6
awk '/^pub enum Request/,/^\}/' src/protocol.rs                      # 38 variants
cargo tree --offline -e normal --depth 1 --no-default-features
```

Cross-references (table 1.3) and configuration accesses (table 1.2) come from two small read-only Python counters that
walk `src/**/*.rs`, strip `//` comments, map each file to its top-level module and count `crate::<module>` paths
(including `use crate::{...}` groups) and `cfg.<section>` accesses. They are not part of the repository; block 2 adds an
equivalent check where its acceptance needs it.
