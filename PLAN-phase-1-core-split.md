# Plan: Phase 1, split the Linux core and run the tools as separate programs

Status 17.12.2026: plan and measurement only. No code has changed for this plan. Measured on `main` at `765cc5e`
(after PR #62). Every block below is one pull request and at most one agent session (2 to 4 hours).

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
| S4 | **`actions` doubles as the guard library.** | 74 references from outside: `bin/dictate-ui` 24, `ui` 12, `config` 11 (`BUILTIN`), `diagnose` 13, `protocol` 7, `palette` 7 | `secrets::{scan, residue, describe, KINDS}`, `store::{SecretText, wipe, Source}`, `markdown::{code_blocks, fenced_ranges}` | Secret filter, `SecretText` and `wipe` move to a leaf crate before any tool leaves (block 3). |
| S5 | **Files compiled into several binaries via `#[path]`.** | 10 inclusions: `config.rs` and `actions/mod.rs` into `dictate-ui` and `dictate-settings`; `protocol.rs`, `sock_client.rs`, `ui/mod.rs` into `dictate-ui`; `src/ui/` into `dictate-settings`; `ui/ctl.rs` into `dictate-hotkey` | `bin/dictate-ui/main.rs:52-64`, `bin/dictate-settings.rs:33-43`, `bin/dictate-hotkey.rs:30` | Invisible to `crate::` cross-reference counts. Crates replace every inclusion (blocks 3 and 6). |
| S6 | **Module cycles.** | `config` ↔ `actions` (11 / 9), `daemon` ↔ `palette` (6 / 2, `MAX_PAL_RESOLVE_LINE`), `palette` ↔ `diagnose` (4 / 1, `write_atomic`), `stream` → `pipeline::vocabulary` 3, `engine` → `pipeline::vocabulary::prompt_base` 1, `filter` → `engine::Segment` 1, `palette` → `ui` 4 | see table 1.3 | Broken in place before any move (block 2). |
| S7 | **Process-wide statics on the core path.** | `engine/whisper.rs:70-74`: 5 (`WHISPER_LOG_INIT`, `WHISPER_LOAD_LOCK`, `WHISPER_WATCHING`, `WHISPER_GPU_FALLBACK_SEEN`, `WHISPER_FILE_ERR_SEEN`); `engine/parakeet.rs:306`: ORT environment; `pulse_capture.rs:91-108`: 3 public atomics; `daemon.rs:1342-1346`: 2 public test knobs | 47 `static` items in total, 24 `OnceLock`/`thread_local!` lines; most of the rest are tool-side or test counters | Whisper statics stay in the engine crate (one whisper.cpp log hook per process is a real global). Test knobs become constructor parameters. |
| S8 | **Environment variables read inside library code.** | 38 reads in 22 files, 17 distinct `DICTATE_*` names | `engine/mod.rs:123` (`DICTATE_NO_FALLBACK`), `protocol.rs:855-858` (`DICTATE_SOCKET`, `XDG_RUNTIME_DIR`), `ui/ctl.rs` (`DICTATE_UI_SOCKET`), `simulate.rs` (`DICTATE_TUNE`, `DICTATE_SIM_TAIL_MS`); `DICTATE_DEBUG` is read in two places only (`main.rs:92`, `gui/layout_log.rs:67`) | Core and engines read no environment; the binaries read it once and pass values in (block 2). |

The three largest shared states are S1 (`Config`, 64 `&Config` occurrences over 10 modules), S4 (`actions` as guard library, 74
outside references) and S2 (22 of 38 protocol requests owned by tools). S3 is the most sensitive one, because it carries
`INPUT_GUARD`, `ASK_FRAME` and every network call.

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
4. Cut the core, then the engines and the local final text, then put the Linux service on the core (blocks 4 to 6).
   This removes S5 for the dictation binaries.
5. Split the configuration once all target owners exist (block 7).
6. Move the tools out, smallest interface first: AI rewriting, text actions, palette, diagnosis (blocks 8 to 11), then
   their panels and settings pages (block 12).
7. Package and accept (blocks 13 and 14).

## 2. Target layout: Cargo workspace

The repository root stays the package `dictate` (Linux service and CLI), so `tests/`, `.github/workflows/ci.yml`,
`packaging/aur/*`, `scripts/verify-no-cuda.sh` and the user units keep working through the whole phase. New crates live
under `crates/`. Binary names follow the existing `dictate-*` pattern.

### 2.1 Crates

| Crate | Kind | Purpose | Allowed normal dependencies | Forbidden (checked) |
|---|---|---|---|---|
| `dictate-core` | lib | Session: input queue, gain, VAD gating, phrase cutting, streaming agreement, final pass, cancel; `Recognizer` and `Vad` traits; level, partial, final and abort events with session number | `std`, `anyhow` or `thiserror`, `tracing` (facade), `unicode-segmentation` | every `dictate-*` crate; `whisper-rs`, `ort`; `libpulse*`, `gtk4*`, `niri-ipc`, `wayland-*`, `eframe`, `egui`; `rustls`, `socket2`, `httparse`, `url`, `webpki-roots`; `dirs`, `toml*`; `signal-hook` |
| `dictate-engines` | lib | Whisper (CPU or CUDA feature) and Parakeet (`onnx` feature) behind `dictate-core::Recognizer`; Silero VAD; model catalogue and checks; CUDA detection and fallback plan | `dictate-core`, `whisper-rs`, `ort` (optional), `sha2`, `anyhow`, `tracing`, `serde` | UI, compositor, Pulse and network crates as above; `dictate-finish` and up |
| `dictate-finish` | lib | Local final text: voice commands for text input, punctuation, corrections, shortcuts, vocabulary prompt, profile selection by app id. No AI, no program start | `dictate-core` (types only), `serde`, `unicode-segmentation` | network, UI, Pulse, `dictate-engines`, `dictate-ai` |
| `dictate-guard` | lib | Secret filter (`scan`, `residue`, `describe`, `KINDS`), `SecretText`, `wipe`, fenced code ranges | `std`, `serde` | network, UI, every other `dictate-*` crate |
| `dictate-net` | lib | The one HTTP/1.1 client (today `src/http.rs`): rustls with webpki roots, cancellable connect, no "ignore certificate" | `rustls`, `webpki-roots`, `httparse`, `socket2`, `libc`, `url` | every `dictate-*` crate |
| `dictate-ai` | lib | Provider client (ask, structured answer, model list, streaming deltas, cancel flag, capability caches), `INPUT_GUARD`, `ASK_FRAME`, `AiCfg` | `dictate-net`, `dictate-guard`, `serde`, `serde_json` | `dictate-core`, `dictate-engines`, `dictate-finish`, `dictate-protocol`; `temperature` field for Anthropic (existing test) |
| `dictate-protocol` | lib | Wire types of the dictation socket (JSON lines), socket path resolution, client | `serde`, `serde_json`, `dictate-guard` | network, UI, engines |
| `dictate-gtk-kit` | lib | Shared GTK pieces for Linux front ends: layer-shell panel, keys, lock, markdown view, file helpers, wave | `gtk4`, `gtk4-layer-shell`, `wayland-*`, `dictate-guard` | `dictate-core`, `dictate-engines`, `dictate-ai`, `dictate-protocol` |
| `dictate-egui-kit` | lib | Theme, fonts and widgets of the settings windows (`src/gui/{theme,fonts,widgets}.rs`) | `eframe`, `egui`, `skrifa`, `image` | as `dictate-gtk-kit` |
| `dictate` (root) | bin + lib | Linux service and CLI: Pulse capture, pre-roll ring, socket server, history, bench, file transcription, simulate, config of dictation, migration command | `dictate-core`, `dictate-engines`, `dictate-finish`, `dictate-protocol`, `dictate-guard`, `libpulse*`, `signal-hook`, `toml*`, `dirs`, `symphonia`, `rubato`, `hound` | `dictate-net`, `dictate-ai`, `rustls`, `socket2`, `httparse`, `webpki-roots`, `gtk4*`, `egui`, `eframe`, `niri-ipc` |
| `dictate-ui` | bin | Overlay, hold to talk, text output into the focused field | `dictate-protocol`, `dictate-gtk-kit`, `dictate-guard`, `gtk4*`, `niri-ipc`, `wayland-*` | `dictate-core`, `dictate-engines`, `dictate-ai`, `dictate-net` |
| `dictate-settings` | bin | Settings window of dictation only | `dictate-protocol`, `dictate-egui-kit`, `dictate-net` (model downloads only) | `dictate-core`, `dictate-ai` |
| `dictate-hotkey` | bin | Short-lived client for niri bindings | `std` (plus `dictate-protocol` if needed) | everything else |
| `dictate-text` | bin | AI rewriting and text actions on PRIMARY with preview (see decision D1) | `dictate-ai`, `dictate-guard`, `dictate-gtk-kit`, `dictate-egui-kit` | `dictate-core`, `dictate-engines`, `dictate-finish`, `dictate-protocol`, `dictate` |
| `dictate-palette` | bin | Command palette | as `dictate-text`, plus `niri-ipc` | as `dictate-text` |
| `dictate-diagnose` | bin | Read-only probe catalogue, reports, AI explanation | as `dictate-text` | as `dictate-text` |

The rule "a tool never links against dictation internals" is the forbidden column of the four tool rows. Dictation never
links `dictate-net` or `dictate-ai`, so `dictate.service` can drop network access after block 9 (today the AI call runs
inside the daemon).

### 2.2 Dependency check

New step `deps` in `scripts/check.sh` (cheap, runs before `clippy`), implemented in `scripts/check-deps.sh` with the
policy table above as data (`scripts/deps-policy.txt`, one line per crate: `crate  allow|deny  pattern`). For each
crate it runs `cargo tree --offline --locked -e normal -p <crate> --prefix none --format {p}` once per relevant feature
set (`--no-default-features`, default, `--features onnx`) and fails on the first forbidden package with crate, feature
set and path (`cargo tree -i <package> -p <crate>`). The step is added in block 3 with the crates that exist then and
grows with every block. CI runs it in the `lint` job.

### 2.3 Core API sketch (`dictate-core`)

```rust
pub struct SessionId(pub u64);

/// Mono PCM, 16 kHz, f32 in [-1, 1]. The platform adapter resamples and downmixes.
pub struct AudioBlock { pub session: SessionId, pub samples: Box<[f32]> }

pub struct SessionOptions {
    pub language: String, pub step_ms: u64, pub commit_silence_ms: u64, pub max_phrase_ms: u64,
    pub max_listen_s: u64, pub final_beam_size: usize, pub max_gain_db: u32, pub threads: usize,
    pub blocklist: Vec<String>, pub prompt: String, // vocabulary prompt prepared by dictate-finish
    pub queue_blocks: usize,                         // bound of the input queue
}

pub enum Event {
    Level { session: SessionId, rms_db: f32 },
    Partial { session: SessionId, stable: String, tail: String },
    Final { session: SessionId, text: String },
    Aborted { session: SessionId, reason: AbortReason },
}
pub enum AbortReason { Cancelled, AudioLost, EngineFailed(String), TooLong }

pub trait Recognizer: Send { fn decode(&mut self, pcm: &[f32], opts: &DecodeOptions) -> anyhow::Result<Vec<Segment>>; fn capabilities(&self) -> Capabilities; }
pub trait Vad: Send { fn speech(&mut self, pcm: &[f32]) -> anyhow::Result<Vec<SpeechSpan>>; }
pub trait EventSink: Send { fn emit(&self, event: Event); }

pub struct Session { /* ... */ }
impl Session {
    pub fn start(id: SessionId, recognizer: Box<dyn Recognizer>, vad: Box<dyn Vad>, opts: SessionOptions, sink: Box<dyn EventSink>) -> Self;
    /// Never blocks. A full queue skips the next preview; lost audio ends the session with `AudioLost`.
    pub fn feed(&self, block: AudioBlock) -> Result<(), Backpressure>;
    pub fn finish(self);
    pub fn cancel(self);
}
```

Rules that the API carries: the audio callback never blocks on recognition or drawing; with backpressure previews are
skipped, with lost audio the session aborts visibly; events carry the session number so the front end checks focus,
field type and session again before output; a missing profile model stays an error; fallback only local and visible.
Today `stream::Streamer`, `stream::Tuning`, `preroll::Ring` and `engine::Engine` exist, but neither a session number
nor a bounded input queue does; both are new in block 4.

### 2.4 Interface between dictation and a tool

- Each tool listens on its own socket `$XDG_RUNTIME_DIR/dictate-<tool>.sock` (JSON lines, 0600, peer uid check like
  today), documented in `docs/interfaces/<tool>.md` with example lines in `docs/interfaces/<tool>.jsonl`. Both sides test
  against the same example file; neither side links the other's types.
- Text crosses the interface only over the socket, never as an argument, environment variable or file, and is never
  logged on either side.
- Transition release: the dictation socket still accepts `act_*`, `pal_*`, `diag_*` and `ai_*` and forwards them
  verbatim to the tool socket. If the tool socket is missing, dictation answers with a fixed error such as
  `"text actions moved to the separate program dictate-text; install it to use them"` and the overlay shows it.
  The forward is removed one release later (plan default; see D4).

## 3. Blocks

Check commands use only the steps of `scripts/check.sh --list` (`fmt`, `licenses`, `clippy`, `unit`, `wayland`, `gui`,
`speech`, `gpu`, plus `deps` from block 3), always with `DICTATE_TEST_ROOT=/home/data/stt-test`. Blocks that touch
`Cargo.toml` run `scripts/third-party-licenses.py` first and include `licenses`. Blocks that add a child process or a
unit run the mandatory tests from `docs/agents/systemd.md`. Every block keeps the files of block 1 green and changes them
only in import paths. Rule sources per block refer to `docs/agents/rule-map.md`.

| # | Title | Model | Depends on | Risk |
|---|---|---|---|---|
| 1 | Characterisation tests | Sonnet | – | low |
| 2 | Untangle shared state in place | Opus | 1 | high |
| 3 | Workspace, `deps` step, leaf crates guard, net, AI client | Sonnet | 2 | medium |
| 4 | `dictate-core` with fake-audio comparison | Opus | 3 | high |
| 5 | `dictate-engines` and `dictate-finish` | Sonnet | 4 | medium |
| 6 | Linux service on the core session, `dictate-protocol`, no `#[path]` | Opus | 5 | high |
| 7 | Configuration split and migration | Opus | 6 | high |
| 8 | Tool: AI rewriting (`dictate-text`, part 1) | Opus | 3, 7 | high |
| 9 | Tool: text actions (`act_*`) | Sonnet | 8 | medium |
| 10 | Tool: palette (`pal_*`) | Sonnet | 7 | medium |
| 11 | Tool: diagnosis (`diag_*`) | Opus | 7 | high |
| 12 | Panels and settings pages out of `dictate-ui` and `dictate-settings` | Sonnet | 9, 10, 11 | medium |
| 13 | Packaging: separate programs, CPU and CUDA | Sonnet | 12 | medium |
| 14 | Phase 1 acceptance | Opus | 13 | medium |

Blocks 9, 10 and 11 only depend on block 7 and on the shared crates of block 3; they touch different files and could
run in parallel worktrees, but each removes a request family from `protocol.rs` and `daemon.rs`, so they are planned
one after the other.

### Block 1: Characterisation tests

- **Goal:** pin today's behaviour of dictation before anything moves. Gap analysis first: the named tests already exist
  (`tests/daemon_protocol.rs` 28 functions, `tests/daemon_profile_models.rs` 13, `tests/daemon_cuda_fallback.rs` 17,
  `tests/daemon_pipeline.rs` 15, `tests/wayland/output.sh`). Add what is missing: one golden test per dictation reply
  shape of the 16 dictation requests (`Cmd`, `Start`, `Toggle`, `Subscribe`, `GetConfig`, `SetConfig`, `Reload`,
  `ListSources`, `ListModels`, `History`, `HistoryDelete`, `HistoryClear`, `Commands`, `Meter`, `WindowCapture`,
  `PaletteVoice`) with synthetic text; a table test of
  `pipeline::process` without AI for corrections, shortcuts, vocabulary, punctuation, voice commands and profiles;
  a fake-audio end-to-end run (`tests/audio_fixtures`, mock engine) that records the event sequence and final text as a
  fixture for block 4; a test that the tool requests (`act_*`, `pal_*`, `diag_*`, `ai_*`) keep their reply shapes, as
  the reference for the forward.
- **Files:** `tests/daemon_protocol.rs`, `tests/daemon_pipeline.rs`, new `tests/characterisation_*.rs`,
  `tests/fixtures/characterisation/` (synthetic text only).
- **Acceptance:** new tests green on `main` without code changes; a list in the PR of which behaviour each test pins.
- **Check:** `scripts/check.sh --only fmt,clippy,unit,speech`.
- **Rules:** no content in logs (fixtures synthetic), test isolation.

### Block 2: Untangle shared state in place

- **Goal:** remove every cycle of table 1.3 and every environment read in core candidates, still inside one crate.
  `SessionOptions`, `DecodeOptions` and `EngineOptions` replace `&Config` in `stream`, `filter`, `gain`, `engine`,
  `models` (built from `Config` in one place in `daemon` and `simulate`/`bench`); `prompt_base` and `tail_chars` move
  from `pipeline::vocabulary` into the options; `Segment` gets one home; `DICTATE_NO_FALLBACK` is read in `main` and
  passed as `allow_fallback`; `INPUT_GUARD` and `ASK_FRAME` move from `config.rs` to `pipeline/ai.rs`;
  `actions::BUILTIN` moves to the default of `ActionsCfg` so `config` no longer imports `actions`;
  `MAX_PAL_RESOLVE_LINE` moves to `protocol`; `write_atomic` and the `ui::pal_context` types the palette needs move to
  neutral modules; `METER_TIMEOUT_MS`, `PREROLL_RETRY_MS`, `REVERIFY_MS` become parameters with test constructors.
- **Files:** `src/{config,stream,filter,gain,models,daemon,simulate,bench,main,protocol}.rs`, `src/engine/*`,
  `src/pipeline/{mod,vocabulary,ai}.rs`, `src/actions/mod.rs`, `src/palette/*`, `src/diagnose/*`, `src/ui/pal_context.rs`.
- **Acceptance:** the cross-reference counter of appendix A reports no cycle; `rg 'Config' src/{stream,filter,gain}.rs
  src/engine` finds no `&Config`; `rg 'env::var' src/{engine,stream,filter,gain,preroll}*` is empty; block 1 green.
- **Check:** `scripts/check.sh --only fmt,clippy,unit,speech,gpu`.
- **Risk:** largest diff of the phase in shared code; split by cycle if the diff passes about 1,500 lines.
- **Rules:** Silero VAD stays on, INPUT_GUARD before every mode and action prompt (`decisions.md`).

### Block 3: Workspace, `deps` step, leaf crates

- **Goal:** turn the repository into a workspace with the root package `dictate` unchanged; add `crates/dictate-guard`
  (from `actions/secrets.rs`, `actions/store.rs` `SecretText`/`wipe`, `actions/markdown.rs` ranges),
  `crates/dictate-net` (from `src/http.rs`, `src/http/tests.rs`), `crates/dictate-ai` (from `pipeline/ai.rs` with
  `AiCfg`); the root crate re-exports them under the old paths for now. Add `scripts/check-deps.sh`,
  `scripts/deps-policy.txt` and the `deps` step.
- **Files:** `Cargo.toml`, `Cargo.lock`, `crates/dictate-{guard,net,ai}/**`, `src/actions/*`, `src/http.rs`,
  `src/pipeline/ai.rs`, `scripts/check.sh`, `scripts/check-deps.sh`, `scripts/deps-policy.txt`, `.github/workflows/ci.yml`,
  `THIRD-PARTY-LICENSES.txt` (generated), `tests/license_headers.rs` if it needs the new paths.
- **Acceptance:** `deps` fails on a planted forbidden edge (shown in the PR) and passes on the tree; offline TLS tests,
  `tests/ai_http.rs`, `tests/palette_ai_http.rs`, `tests/diagnose_ai_http.rs` green; release `dictate` binary unchanged
  in behaviour (block 1 green).
- **Check:** `scripts/third-party-licenses.py`, then `scripts/check.sh --only fmt,deps,licenses,clippy,unit`.
- **Rules:** network only through the HTTP layer; no "ignore certificate"; no `temperature` to Anthropic; licence
  header in every new file.

### Block 4: `dictate-core` with fake-audio comparison

- **Goal:** move `stream`, `gain`, `filter`, the PCM part of `preroll` and the session logic into `crates/dictate-core`
  with the API of section 2.3 (session number, bounded queue, events). The Linux service keeps its current path in this
  block; a new comparison test feeds the fixtures of block 1 through both the old daemon path and the new `Session`
  with the same mock recogniser and compares event order, final text and abort reasons.
- **Files:** `crates/dictate-core/**`, `src/{stream,gain,filter,preroll}.rs` (thin re-exports), `tests/core_vs_daemon.rs`.
- **Acceptance:** comparison green for all fixtures; `deps` proves the forbidden column for `dictate-core`;
  `cargo test -p dictate-core` runs without Pulse, GTK or network on the CI runner; backpressure and audio-loss tests.
- **Check:** `scripts/check.sh --only fmt,deps,licenses,clippy,unit,speech`.
- **Rules:** audio and transcripts never in logs (`audio.md`), Silero VAD on.

### Block 5: `dictate-engines` and `dictate-finish`

- **Goal:** move `engine/*`, `models`, `decode`-independent model checks and the CUDA fallback plan into
  `crates/dictate-engines` (features `cuda`, `onnx` forwarded from the root); move `pipeline/{mod,commands,vocabulary,
  profile}` without the AI call into `crates/dictate-finish`. The AI mode decision stays visible as
  `Output::ai_mode` and is executed by the service until block 8.
- **Files:** `crates/dictate-engines/**`, `crates/dictate-finish/**`, `src/engine/*`, `src/models.rs`,
  `src/pipeline/*`, `Cargo.toml`, `scripts/verify-no-cuda.sh` if paths change.
- **Acceptance:** `tests/daemon_profile_models.rs`, `tests/daemon_cuda_fallback.rs`, `tests/engine_real.rs`,
  `tests/engine_parakeet_real.rs`, `tests/stream_real.rs` green; CPU build without `nvcc` green (CI job `cpu`).
- **Check:** `scripts/check.sh --only fmt,deps,licenses,clippy,unit,speech,gpu`.

### Block 6: Linux service on the core session

- **Goal:** the daemon drives `dictate_core::Session` (Pulse capture as adapter feeding `AudioBlock`s), the old
  streaming path is deleted; `crates/dictate-protocol` replaces `protocol.rs` and `sock_client.rs`; `dictate-ui`,
  `dictate-settings` and `dictate-hotkey` depend on crates instead of `#[path]` inclusions (S5).
- **Files:** `src/daemon.rs`, `src/audio.rs`, `src/pulse_capture.rs`, `src/protocol.rs`, `src/sock_client.rs`,
  `crates/dictate-protocol/**`, `src/bin/**`, `Cargo.toml`.
- **Acceptance:** `rg '#\[path' src/bin` only finds test modules; block 1 and the comparison of block 4 green (the
  comparison now runs core against the recorded fixtures); `tests/daemon_*` green; Wayland output test green.
- **Check:** `scripts/check.sh --only fmt,deps,licenses,clippy,unit,wayland,gui,speech,gpu`.
- **Rules:** testing only in nested niri; private Pulse server; own `DICTATE_SOCKET`.

### Block 7: Configuration split and migration

- **Goal:** one versioned file per program (`schema_version = 2`): `~/.config/dictate/dictate.toml` (dictation),
  `text.toml` (sections `ai`, `actions`), `palette.toml`, `diagnose.toml`. New command
  `dictate config migrate` with `--preview` (default: prints the planned split with values of secret-like fields
  masked), `--apply` (backup of the old file as `config.toml.bak-<timestamp>`, old file never modified), `--rollback`
  (removes the new files written by the last run, recorded in a manifest, after checking they are unchanged). Dictation
  reads `dictate.toml` if present, otherwise the old `config.toml` read-only. API keys are never copied: only
  `api_key_file` paths move; a key never goes on a command line or into the preview. The service never migrates on its
  own; the settings window offers the preview and the apply button.
- **Files:** `src/config.rs` (split into `src/config/{mod,dictation,migrate}.rs`), `crates/dictate-ai` (`AiCfg`),
  tool config types next to their future crates, `src/main.rs`, `src/gui/` (migration notice), `docs/` user text in
  `README.md`.
- **Acceptance:** tests with old files from v0.1.0 to v0.4.0 (synthetic): preview equals apply, apply then rollback gives
  back the original state byte for byte, unknown keys preserved and reported, a second apply is a no-op, a file with an
  inline secret-like value is refused with a message; `SetConfig` writes only `dictate.toml` after migration.
- **Check:** `scripts/check.sh --only fmt,deps,clippy,unit,gui`.
- **Review:** security review (secrets, file permissions, migration).
- **Rules:** never edit the author's real `~/.config/dictate/config.toml`; tests use `--config` and temp dirs.

### Block 8: Tool: AI rewriting (`dictate-text`, part 1)

- **Goal:** new binary `dictate-text` with its own socket, config (`text.toml`), user unit with network rights and
  sandbox; it serves `rewrite` (mode and text in, text out), `ai_models` and `ai_test`. Dictation hands the final text
  of a session with an AI mode (profile `ai_mode` or `ai.default_mode`) to `dictate-text` over the socket and types the
  answer; if the program is missing or fails, dictation types the local text unchanged and shows a notice (D2).
  `dictate.service` loses network access (`IPAddressDeny=any`, no `AF_INET`/`AF_INET6`).
- **Files:** `crates/dictate-text/**` (new), `src/daemon.rs`, `src/pipeline` remnants, `systemd/dictate-text.service`,
  `systemd/dictate.service`, `docs/interfaces/text.md`, `docs/interfaces/text.jsonl`, `tests/systemd/*`.
- **Acceptance:** dictation with AI mode works with a mock HTTP server through `dictate-text`; without it the local text
  is typed and the notice appears; `deps` shows no `dictate-net` in `dictate`; INPUT_GUARD and no `temperature` tests
  moved and green; text never in logs on either side (`tests/privacy_log.rs` extended).
- **Check:** `scripts/check.sh --only fmt,deps,licenses,clippy,unit,wayland`, plus `tests/systemd/probe.py dictate`,
  `tests/systemd/probe.py dictate-text`, `tests/systemd/programs.py`,
  `systemd-analyze --user security --offline=yes systemd/dictate.service systemd/dictate-text.service`.
- **Review:** security review (network, secrets, rights).

### Block 9: Tool: text actions (`act_*`)

- **Goal:** move `actions/*` (store, selection, diff, wordlist) into `dictate-text`; the five `act_*` requests are
  served by its socket; dictation forwards them verbatim during the transition release and answers with the fixed
  "moved" error when the socket is missing. PRIMARY only, never CLIPBOARD, never send without preview, secret filter
  before every send.
- **Files:** `crates/dictate-text/**`, `src/actions/*`, `src/daemon.rs`, `src/protocol.rs`/`dictate-protocol`,
  `docs/interfaces/text.md`, `tests/daemon_actions.rs`, `tests/wayland/actions.sh`.
- **Acceptance:** `tests/daemon_actions.rs` passes against `dictate-text` directly and through the forward; missing
  program gives the notice; `deps` clean.
- **Check:** `scripts/check.sh --only fmt,deps,clippy,unit,wayland`, plus the systemd tests of block 8.

### Block 10: Tool: palette (`pal_*`)

- **Goal:** new binary `dictate-palette` with `palette/**` (resolve, sources, frecency, AI intent, service), own socket
  and `palette.toml`; `pal_resolve`, `pal_ask`, `pal_chosen`, `pal_sources_refresh`, `pal_frecency_clear` forwarded
  in transition; `PaletteVoice` stays a dictation request (voice into the palette field like any input field) and only
  sends the final text of a session the user started for the palette.
- **Files:** `crates/dictate-palette/**`, `src/palette/**`, `src/daemon.rs`, protocol, `docs/interfaces/palette.md`,
  `tests/daemon_palette.rs`, `tests/palette_ai_http.rs`, `tests/wayland/palette.sh`, `tests/systemd/programs.py`
  (short-lived programs move to the new unit).
- **Acceptance:** P1 to P27 of `tests/wayland/palette.sh` green; ASK_FRAME test green; daemon has no `palette` module.
- **Check:** `scripts/check.sh --only fmt,deps,licenses,clippy,unit,wayland`, plus the systemd tests for
  `dictate-palette`.

### Block 11: Tool: diagnosis (`diag_*`)

- **Goal:** new binary `dictate-diagnose` with `diagnose/**` (catalogue as the only limit, probe runner, reports,
  AI explanation, Docker over the local socket with an empty `DOCKER_CONFIG`) and its own unit; the ten `diag_*`
  requests forwarded in transition. `dictate.service` no longer starts probe children, so it gets the file system
  options of `dictate-ui.service` (closes open point 4 of `docs/agents/status.md`).
- **Files:** `crates/dictate-diagnose/**`, `src/diagnose/**`, `src/daemon.rs`, protocol, `systemd/dictate-diagnose.service`,
  `systemd/dictate.service`, `docs/interfaces/diagnose.md`, `tests/daemon_diagnose.rs`, `tests/diagnose/*`,
  `tests/systemd/*`, `docs/systemd-hardening.md`.
- **Acceptance:** diagnosis tests green against the new program; `systemd-analyze` score of `dictate.service` lower than
  before (number in the PR); probes still report correctly outside the dictation namespace.
- **Check:** `scripts/check.sh --only fmt,deps,licenses,clippy,unit,wayland`, plus all systemd tests of
  `docs/agents/systemd.md`.
- **Review:** security review (rights, child processes, Docker).
- **Risk:** largest move (22,834 lines); purely mechanical moves first, behaviour changes only in the unit.

### Block 12: Panels and settings pages out of `dictate-ui` and `dictate-settings`

- **Goal:** `dictate-gtk-kit` and `dictate-egui-kit` from the shared GTK and egui pieces; the text action panel
  (`bin/dictate-ui/{act,primary,clip}.rs`), the palette window (`src/ui/{cmdpal*,pal_*}`, `bin/dictate-ui/pal*`) and the
  diagnosis panel (`src/ui/{diag_*,boot_hint}`, `bin/dictate-ui/diag*`) move into their programs; each tool gets its own
  settings window (`<tool> settings`) with its page from `src/gui/pages/`; niri bindings in `niri/dictate-binds.kdl`
  call the tools directly.
- **Files:** `crates/dictate-{gtk,egui}-kit/**`, `src/ui/**`, `src/bin/dictate-ui/**`, `src/gui/**`,
  `crates/dictate-{text,palette,diagnose}/**`, `niri/dictate-binds.kdl`, `tests/wayland/*`, `tests/gui/*`.
- **Acceptance:** `dictate-ui` has no `act`, `pal`, `diag` module; Wayland and GUI suites green with each tool started
  in nested niri; screenshots of the four windows checked against `DESIGN.md`.
- **Check:** `scripts/check.sh --only fmt,deps,clippy,unit,wayland,gui`.
- **Risk:** about 10,000 moved lines and test harness changes; if the preflight count of moved files is above 60,
  split into 12a (text and palette) and 12b (diagnosis and settings) before starting.

### Block 13: Packaging

- **Goal:** separately installable programs with release artefacts: `dictate` (CUDA) and `dictate-cpu` as today, plus
  the tools (D3). Each package installs its binary, unit, desktop file and licence files; tools have no CUDA build
  dependency. CI builds the CPU dictation, the CUDA dictation (build only) and the tools.
- **Files:** `packaging/aur/**`, `.github/workflows/ci.yml`, `docs/agents/release.md`, `README.md` (install section),
  `CHANGELOG.md`.
- **Acceptance:** `makepkg` in a clean chroot builds every package (local, not published); installing only `dictate`
  or only `dictate-cpu` gives working dictation without any other unit; `namcap` clean; leak check of
  `docs/agents/release.md` clean.
- **Check:** `scripts/check.sh --only fmt,deps,licenses,clippy,unit`, plus the chroot builds.
- **Rules:** tag, release and AUR only with Daniel's approval; this block prepares, it does not publish.

### Block 14: Phase 1 acceptance

- **Goal:** prove the done criteria. Full suite once in the main session; dictation under nested niri on CPU and on
  CUDA with only `dictate` and `dictate-ui` running; each tool started alone and against a missing dictation; migration
  from a synthetic v0.4.0 config; a checklist of every safety rule with the test that guards it (PRIMARY only, preview
  before send, secret filter, INPUT_GUARD, ASK_FRAME, no dictated text in any log with or without `DICTATE_DEBUG`, no
  shell, catalogue as the only limit, network only through `dictate-net`).
- **Files:** `docs/agents/status.md`, `docs/agents/rule-map.md`, this plan (status), `README.md` if needed.
- **Acceptance:** full `scripts/check.sh` green; checklist complete; live test by Daniel on the real desktop.
- **Check:** `DICTATE_TEST_ROOT=/home/data/stt-test scripts/check.sh` (about 25 minutes).

### Effort

14 blocks, nominally 14 sessions. With review rounds of the five security-relevant blocks, CI fixes, the likely split of
block 12 (and possibly block 2 or 11) and Daniel's live acceptance, the estimate is **17 to 22 sessions**, inside the
16 to 26 of the original estimate. The bound of 14 blocks with one session each cannot reach the upper part of that
range; the difference is review and repair work, not further blocks.

## 4. Open decisions

- **D1 One or two programs for AI rewriting and text actions.** Recommendation: one program `dictate-text`. Text actions
  call the same rewrite path (`rewrite_as`), use the same key file, secret filter and preview, and a second program
  would only duplicate the socket, unit and settings. Two programs would allow installing actions without AI modes.
- **D2 AI mode after dictation.** Option A: dictation hands the final text of a session with a configured mode to
  `dictate-text` over its socket (one text per session, no event stream, opt-in per profile); missing program types the
  local text and shows a notice. Option B: drop AI modes from dictation; rewriting only through a text action on the
  selection. Recommendation: A, it keeps the current feature and the narrow interface.
- **D3 Packaging of the tools.** Option A: one extra split PKGBUILD `dictate-tools` (one build, packages `dictate-text`,
  `dictate-palette`, `dictate-diagnose`, no CUDA). Option B: one PKGBUILD per tool. Recommendation: A, three
  installable packages with one source and one build, independent of the CPU or CUDA choice of dictation.
- **D4 Length of the forward.** Plan default: the forward of `act_*`, `pal_*`, `diag_*` and `ai_*` stays for one
  release after block 12 and is removed in the next minor release.

## 5. Out of scope for Phase 1

macOS, Windows, Android and iOS, the UniFFI bindings themselves, other compositors (Hyprland, sway, X11) and Vulkan.
They limit only the core API: everything in `dictate-core` stays free of platform types, works with `Box<[f32]>`
blocks and plain structs and enums that UniFFI can describe later (no trait objects in the public option and event types,
no lifetimes in them), and the recogniser and VAD stay behind traits so other platforms bring their own adapters.

## Appendix A: measurement commands

```sh
rg -n '^\s*(pub(\([a-z]+\))?\s+)?static\s' src                      # 47 statics
rg -n 'OnceLock|OnceCell|LazyLock|lazy_static|thread_local!' src     # 24 lines
rg -c 'env::var(_os)?\(|env::set_var|env::remove_var' src            # 38 reads in 22 files
rg -o 'DICTATE_[A-Z_]+' src | sort | uniq -c                         # 17 names
rg -n '#\[path' src                                                  # S5
rg -o '&(crate::config::)?(AiCfg|PaletteCfg|DiagnoseCfg)\b' src      # section signatures
awk '/^pub enum Request/,/^\}/' src/protocol.rs                      # 38 variants
cargo tree --offline -e normal --depth 1 --no-default-features
```

Cross-references (table 1.3) and configuration accesses (table 1.2) come from two small read-only Python counters that
walk `src/**/*.rs`, strip `//` comments, map each file to its top-level module and count `crate::<module>` paths
(including `use crate::{...}` groups) and `cfg.<section>` accesses. They are not part of the repository; block 2 adds an
equivalent check where it is needed for its acceptance.
