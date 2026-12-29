// Copyright (C) 2026 Daniel Kurdoghlian
// Pushing Pixels, Vienna <https://pushingpixels.at>
//
// This program is free software; you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free
// Software Foundation; either version 3 of the License, or (at your option)
// any later version.
//
// This program is distributed in the hope that it will be useful, but
// WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY
// or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU General Public License
// for more details.
//
// You should have received a copy of the GNU General Public License along
// with this program; if not, see <https://www.gnu.org/licenses>.
//
// Additional permission under GNU GPL version 3 section 7
//
// If you modify this Program, or any covered work, by linking or combining
// it with NVIDIA CUDA (the libraries of the NVIDIA CUDA Toolkit, such as
// libcudart, libcublas and libcublasLt, and the CUDA driver library libcuda
// of the NVIDIA driver) (or a modified version of that library), containing
// parts covered by the terms of the NVIDIA CUDA Toolkit End User License
// Agreement or the NVIDIA Driver License Agreement, the licensors of this
// Program grant you additional permission to convey the resulting work.

//! Daemon: Steuer-Socket, Zustandsmaschine, Engine-Thread, Broadcast an Subscriber.
//!
//! Threads (im Leerlauf alle blockiert, kein Polling):
//! - Kern (`Core::run`): besitzt Zustand und Subscriber, wartet blockierend auf `Msg`; einzige Zeitquelle ist die
//!   Frist für das Entladen des Modells (`recv_timeout`).
//! - Engine thread (`worker`): owns the cache of loaded engines (`Session`: engine and streamer), loads models and
//!   prepares the final text (`Work`). Per recording it starts a session of the core (`dictate_core::session`) over the
//!   prepared engine, on its own thread: one push of the backlog and at most one pass at a time, a bounded queue in audio
//!   time; previews and failed passes go straight to the core thread (`live.rs`).
//! - Audio thread (`audio::Recording`): only while listening; it feeds its blocks to the capture adapter of the
//!   recording (`live::Feed`, which holds them while the model loads) and sends levels to the core thread. With
//!   `features.preroll` (off by default) a stream runs all the time instead (`preroll::Standing`): idle, it only fills a
//!   ring of 500 ms in memory, and at the start it puts the ring in front of the recording; without the switch the
//!   microphone is open only while listening.
//! - Accept-Thread und je Verbindung ein Thread; je Subscriber zusätzlich ein Schreib-Thread. Weitergeleitete Anfragen
//!   an die eigenen Programme (`ai_test` und `ai_models` an `dictate-text`, die Textaktionen `act_*` an
//!   `dictate-actions`, phase 1, blocks 8 and 9) laufen auf dem Verbindungs-Thread, der Kern liefert nur kurz die
//!   Einstellungen.
//! - Befehlspalette (`pal_*`): seit Block 10b-2 ein eigenes Programm, `dictate-palette` (phase 1); der Daemon leitet die
//!   Anfragen wie die der Textaktionen auf dem Verbindungs-Thread weiter und zieht beim Start einmal eine alte
//!   `frecency.json` in den Ordner der Palette (`frecency_migration`).
//! - Diagnose (`diag_*`): seit Block 11a ein eigenes Programm, `dictate-diagnose` (phase 1); der Daemon leitet die Anfragen
//!   auf dem Verbindungs-Thread weiter, den Fortschritt als Zwischenzeilen, und legt auf, wenn der Client auflegt. Er
//!   startet keine Probe und hält keinen Bericht.
//! - Signal-Thread (nur im echten Betrieb): SIGTERM/SIGINT → `Msg::Quit`.

use crate::audio::{AudioSource, Capture, Level, LevelMeter, PulseSource};
use crate::config::{reload_kind, Config, OverlayCfg, ReloadKind, SCHEMA};
use crate::engine::Engine;
use crate::pipeline::history::{History, Policy};
use crate::pipeline::Typed;
use crate::preroll::{Standing, StandingEvent};
use crate::protocol::{self, Cmd, Event, Reply, Request, State};
use crate::stream::{Partial, Streamer};
use crate::tool::CancelFlag;
use crate::tool::{Intermediate, Relay};
use dictate_core::session::SessionId;
use dictate_socket::watch::Watch;
use live::{EngineSlot, Feed};

#[cfg(feature = "onnx")]
mod encoder;
mod live;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use tracing::{debug, info, warn};

/// Streamer-Nutzung hinter einem Trait, damit der Daemon ohne GPU testbar ist.
/// Eine Session besitzt Engine und Streamer; Drop gibt das Modell (VRAM) frei.
pub trait Session: Send {
    fn push(&mut self, pcm: &[f32]);
    fn due(&self) -> bool;
    fn tick(&mut self) -> Result<Option<Partial>>;
    fn finish(&mut self) -> Result<String>;
    fn needs_reload(&self) -> bool {
        false
    }
    fn reset(&mut self);
    /// Wächst die offene Phrase unkontrolliert (Festschreiben scheitert dauerhaft)?
    fn overrun(&self) -> bool {
        false
    }
    /// Übernimmt geänderte Einstellungen, die kein neues Laden des Modells brauchen (Schrittweite, Pause,
    /// Blocklist, Prompt …); wirkt ab dem nächsten Durchlauf.
    fn configure(&mut self, _cfg: &Config) {}
    /// Sprache dieser Sitzung aus dem Profil (`None` = aus der Konfiguration); gilt bis zum nächsten Aufruf.
    fn set_language(&mut self, _lang: Option<&str>) {}
}

/// Lädt das Modell und liefert eine Session.
pub trait Backend: Send + Sync + 'static {
    fn load(&self, cfg: &Config) -> Result<Box<dyn Session>>;
    /// Was den Start mit dem konfigurierten Modell samt Silero-VAD verhindert, als Ursache für den User (fehlende
    /// Dateien oder eine Engine, die diese Fassung nicht hat); `None` = bereit (Attrappen liefern `None`).
    fn problem(&self, _cfg: &Config) -> Option<String> {
        None
    }
    /// Whether this model uses GPU VRAM (enforces the single-GPU-engine cache limit).
    fn uses_gpu(&self, cfg: &Config) -> bool {
        crate::models::uses_gpu(&cfg.model_path(), cfg.parakeet_device == "cuda")
    }
    /// Refresh the live encoder after a possible switch during recognition.
    #[cfg(feature = "onnx")]
    fn parakeet_status(&self, status: &mut crate::engine::EngineStatus) {
        crate::engine::update_device(status);
    }
    /// Runtime CUDA/ONNX environment for E6 automatic fallback (`None` in existing unit-test mocks).
    fn cuda_fallback_env(&self) -> Option<crate::engine::CudaFallbackEnv> {
        None
    }
    /// How long a transient CUDA load failure keeps an installed Parakeet fallback active before retrying CUDA (52-S2).
    fn gpu_retry_after(&self) -> Duration {
        GPU_RETRY_AFTER
    }
}

/// Initial cooldown before retrying CUDA in the background after a transient GPU load failure with Parakeet installed
/// (52-S2, R2-M1). Consecutive failures double the wait up to `GPU_RETRY_MAX_FACTOR` times this base (60 s → 10 min).
const GPU_RETRY_AFTER: Duration = Duration::from_secs(60);
const GPU_RETRY_MAX_FACTOR: u32 = 10;

fn gpu_retry_delay(base: Duration, failures: u32) -> Duration {
    let shift = failures.saturating_sub(1).min(16);
    let factor = 1u32.checked_shl(shift).unwrap_or(u32::MAX).min(GPU_RETRY_MAX_FACTOR);
    base.saturating_mul(factor)
}

/// Transient runtime CUDA load failure kept while a usable Parakeet fallback is active (52-S2, R2-M1).
/// Dictations stay on the active fallback; CUDA recovery is retried in the background while idle with backoff.
#[derive(Clone, Debug)]
struct RuntimeGpuFailure {
    detail: String,
    next_retry_at: Instant,
    failures: u32,
}

fn active_gpu_failure(slot: &Option<RuntimeGpuFailure>) -> Option<&str> {
    slot.as_ref().map(|f| f.detail.as_str())
}

fn format_global_load_during_profile(err: &str) -> String {
    let base = err.trim_end_matches(protocol::OPENING_MODEL_SETTINGS);
    format!("{} ({base})", protocol::GLOBAL_LOAD_PROFILE_ACTIVE_PREFIX)
}

fn format_background_load_error(err: &str) -> String {
    let base = err.trim_end_matches(protocol::OPENING_MODEL_SETTINGS);
    let detail = base.strip_prefix("cannot load model: ").unwrap_or(base);
    format!("{}: {detail}", protocol::BACKGROUND_LOAD_ERROR_PREFIX)
}

/// The real engines. `allow_fallback` is `false` with `DICTATE_NO_FALLBACK` (read once by `main`, 52-M6).
pub struct RealBackend {
    pub allow_fallback: bool,
}

struct RealSession {
    engine: Box<dyn Engine>,
    streamer: Streamer,
}

impl Backend for RealBackend {
    fn load(&self, cfg: &Config) -> Result<Box<dyn Session>> {
        let engine = crate::engine::load(&crate::core_options::engine(cfg))?;
        session_with(engine, cfg)
    }
    fn problem(&self, cfg: &Config) -> Option<String> {
        crate::models::configured_paths_problem(&cfg.model_path(), &cfg.vad_model_path()).map(|problem| problem.message())
    }
    fn cuda_fallback_env(&self) -> Option<crate::engine::CudaFallbackEnv> {
        Some(crate::engine::CudaFallbackEnv::real(self.allow_fallback))
    }
}

/// Session über einer geladenen Engine (Tests geben eine Attrappe).
fn session_with(mut engine: Box<dyn Engine>, cfg: &Config) -> Result<Box<dyn Session>> {
    // Aufwärmen: der erste CUDA-Durchlauf ist deutlich langsamer, das soll nicht die erste Phrase treffen
    crate::engine::warm_up(engine.as_mut())?;
    Ok(Box::new(RealSession { engine, streamer: Streamer::new(&crate::core_options::session(cfg)) }))
}

impl Session for RealSession {
    fn needs_reload(&self) -> bool {
        self.engine.needs_reload()
    }

    fn push(&mut self, pcm: &[f32]) {
        self.streamer.push(pcm)
    }
    fn due(&self) -> bool {
        self.streamer.due()
    }
    fn tick(&mut self) -> Result<Option<Partial>> {
        self.streamer.tick(self.engine.as_mut())
    }
    fn finish(&mut self) -> Result<String> {
        self.streamer.finish(self.engine.as_mut())
    }
    fn reset(&mut self) {
        self.streamer.reset()
    }
    fn overrun(&self) -> bool {
        self.streamer.overrun()
    }
    fn configure(&mut self, cfg: &Config) {
        self.streamer.apply_options(&crate::core_options::session(cfg))
    }
    fn set_language(&mut self, lang: Option<&str>) {
        // nur Engines mit Sprachhinweis bekommen eine Sprache
        if self.engine.capabilities().language_hint {
            self.engine.set_language(lang)
        }
    }
}

/// Where the daemon reaches its separate programs (phase 1, blocks 8 to 10): `dictate-text` for the AI rewriting and the
/// forwarded `ai_models` and `ai_test`, `dictate-actions` for the forwarded `act_*` requests, `dictate-palette` for the
/// forwarded `pal_*` requests, `dictate-diagnose` for the forwarded `diag_*` requests (block 11a). The real entry points take
/// [`Tools::of`] the configuration file, read once at start; tests pass sockets of their own, as `DICTATE_TEXT_SOCKET` and
/// `DICTATE_ACTIONS_SOCKET` do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tools {
    pub text: crate::tool::Target,
    pub actions: crate::tool::Target,
    pub palette: crate::tool::Target,
    pub diagnose: crate::tool::Target,
}

impl Tools {
    /// The targets of a daemon that read its configuration from `config`, from the environment of this process.
    pub fn of(config: Option<&Path>) -> Tools {
        Tools {
            text: crate::text_tool::target(config),
            actions: crate::actions_tool::TOOL.target(config),
            palette: crate::palette_tool::TOOL.target(config),
            diagnose: crate::diagnose_tool::TOOL.target(config),
        }
    }
}

#[derive(Clone)]
pub struct Deps {
    pub backend: Arc<dyn Backend>,
    pub audio: Arc<dyn AudioSource>,
    /// Verlaufsdatei (`history.jsonl`)
    pub history: PathBuf,
    /// The uid a client must run as (re-check of block 8), fixed at start: the uid of this process; a connection of
    /// another uid gets only [`protocol::peer::REFUSED`]. Tests pass another uid to see the refusal.
    pub client_uid: u32,
}

impl Deps {
    /// Real capture, engines and files; `allow_fallback` as for [`RealBackend`].
    pub fn real(allow_fallback: bool) -> Deps {
        Deps {
            backend: Arc::new(RealBackend { allow_fallback }),
            audio: Arc::new(PulseSource::default()),
            history: crate::pipeline::history::default_path(),
            client_uid: protocol::peer::own_uid(),
        }
    }
}

/// Das zuletzt getippte Diktat (Länge, App, Zeitpunkt), solange seitdem nichts anderes getippt wurde; für
/// „rückgängig“. Der Kern setzt es beim `final`-Event, der Engine-Thread liest es in der Pipeline.
type LastTyped = Arc<Mutex<Option<Typed>>>;

#[cfg(all(test, feature = "onnx"))]
static UPGRADE_CALLS: AtomicU64 = AtomicU64::new(0);

enum Startup {
    Production,
    Injected { handle_signals: bool },
}

impl Startup {
    #[cfg(feature = "onnx")]
    fn upgrade(&self) -> Option<encoder::Upgrade> {
        if let Self::Injected { .. } = self {
            return None;
        }
        // Unit tests replace the production hook before any file or network access.
        if cfg!(test) {
            #[cfg(test)]
            UPGRADE_CALLS.fetch_add(1, Ordering::Relaxed);
            None
        } else {
            encoder::Upgrade::start()
        }
    }
}

/// Echter Betrieb: Standard-Socket, SIGTERM/SIGINT beenden sauber. `config_path` ist die TOML-Datei, in die
/// `set_config` schreibt und aus der `reload` liest.
pub fn run(cfg: Config, config_path: Option<PathBuf>, allow_fallback: bool) -> Result<()> {
    let sock = protocol::socket_path().map_err(|e| anyhow!(e))?;
    let tools = Tools::of(config_path.as_deref());
    serve(cfg, config_path, &sock, Deps::real(allow_fallback), Timings::default(), tools, Startup::Production)
}

// ---------------------------------------------------------------------------------------------------------------
// Nachrichten

fn capture_request(req: &Request) -> bool {
    matches!(req, Request::Cmd(Cmd::Start | Cmd::Toggle) | Request::Start { .. } | Request::Toggle { .. } | Request::PaletteVoice { .. })
}

#[derive(Default)]
enum CaptureApp {
    #[default]
    Unknown,
    Known(String),
    Pending(Receiver<Option<String>>),
}

enum Work {
    /// Background preload/reload of the global model, tagged with Core's monotonic load sequence number.
    Load(u64),
    /// Installs a Whisper/CUDA session already loaded on the dedicated background probe thread (55-S1, 55-S3),
    /// dropping any unreferenced fallback engine first (R2-M4) without ever blocking dictations during the load.
    InstallCudaRecovery {
        gen: u64,
        path: PathBuf,
        uses_gpu: bool,
        session: Box<dyn Session>,
        status: Option<crate::engine::EngineStatus>,
    },
    /// Mirrors Core's updated backoff record to the worker after a failed off-thread CUDA probe.
    UpdateGpuFailure(Option<RuntimeGpuFailure>),
    /// Clears runtime GPU failure on the worker (55-M3 / environment fallback) and drops unreferenced engines if idle.
    ClearGpuFailure,
    /// Start of a recording with this generation and the app name (`app_id`) for the profile. The capture already
    /// runs and fills `feed`; once the model is ready, a core session starts and the feed hands its audio over
    /// (`live::Feed`). `pending_load` carries the sequence number of any in-flight `Work::Load` queued ahead of this
    /// session so a failed global load is not run a second time inside `Begin`.
    Begin {
        gen: u64,
        app: CaptureApp,
        pending_load: Option<u64>,
        feed: Arc<live::Feed>,
    },
    /// Neue Einstellungen (Reihenfolge zu `Load`/`Unload` wie im Kern gesendet)
    Config(Box<Config>),
    Finish,
    Cancel,
    /// Unload specific cached models whose idle timeout expired.
    UnloadIdle(Vec<PathBuf>),
    Unload,
    Quit,
}

impl FinalMsg {
    fn cancelled(audio_ms: u64, finalize_ms: u64, model_path: Option<PathBuf>) -> FinalMsg {
        FinalMsg { text: String::new(), raw: String::new(), keys: Vec::new(), app: None, model_path, cancelled: true, audio_ms, finalize_ms }
    }
}

struct FinalMsg {
    /// Fertiger Text nach der Pipeline
    text: String,
    /// Text vor der Pipeline (Ausgabe von `Streamer::finish`)
    raw: String,
    /// Tastennamen (X-Keysym-Namen), die nach dem Text gedrückt werden
    keys: Vec<String>,
    /// `app_id` der Sitzung (für den Verlauf)
    app: Option<String>,
    /// Resolved model path used by this session (for updating idle timestamps in Core)
    model_path: Option<PathBuf>,
    cancelled: bool,
    audio_ms: u64,
    finalize_ms: u64,
}

/// Outcome of an off-worker background CUDA recovery probe thread (55-S1, 55-S3, 55-M3).
enum CudaProbeOutcome {
    Recovered { path: PathBuf, uses_gpu: bool, session: Box<dyn Session>, status: Option<crate::engine::EngineStatus>, elapsed_ms: u128 },
    CudaFailed(RuntimeGpuFailure),
    NonCudaFailed { status: crate::engine::EngineStatus },
}

struct PendingCudaRecovery {
    gen: u64,
    path: PathBuf,
    uses_gpu: bool,
    session: Box<dyn Session>,
    status: Option<crate::engine::EngineStatus>,
}

struct Subscriber {
    id: u64,
    lines: SyncSender<Arc<str>>,
    drained: Receiver<()>,
}

enum Msg {
    /// Anfrage; die Verbindungs-Id nennt den Besitzer, wenn sie über eine Subscriber-Verbindung kam
    Req(Request, Option<u64>, Sender<Reply>),
    WindowCapture {
        toggle: bool,
        focus: Receiver<Option<String>>,
        reply: Sender<Reply>,
    },
    Subscribe(Subscriber),
    Unsub(u64),
    Level(u64, Level),
    /// Pegel der reinen Pegelmessung (`meter`), Generation der Messaufnahme
    MeterLevel(u64, Level),
    MeterFailed(u64, String),
    AudioOpened(u64, Duration),
    AudioFailed(u64, String),
    /// The queue of the core session of this generation was full: audio was lost, the session ends with the text
    /// before the gap (`live::Feed`); the recording stops
    AudioCut(u64, String),
    /// Der dauerhaft offene Stream (`features.preroll`) hat seinen ersten Block gelesen / ist beendet; Generation des Streams
    StandingOpened(u64),
    StandingFailed(u64, String),
    /// Result of background `Work::Load` (global preload/reload)
    Loaded {
        result: Result<PathBuf, (String, bool)>,
        cache: Vec<PathBuf>,
        engine_status: Option<crate::engine::EngineStatus>,
        runtime_gpu_failure: Option<Option<RuntimeGpuFailure>>,
    },
    /// Result of an off-worker background CUDA recovery probe (`dictate-cuda-retry` thread, 55-S1 / 55-S3 / 55-M3)
    CudaProbeFinished {
        gen: u64,
        outcome: CudaProbeOutcome,
    },
    /// Worker finished installing a recovered CUDA session into `EngineCache` and dropping unreferenced fallback (R2-M4)
    CudaRecoveryInstalled {
        gen: u64,
        path: PathBuf,
        cache: Vec<PathBuf>,
        engine_status: Option<crate::engine::EngineStatus>,
    },
    /// Worker began loading a model for session `gen`
    SessionLoading(u64),
    /// Worker prepared or activated the model for session `gen`
    SessionReady {
        gen: u64,
        used: PathBuf,
        cache: Vec<PathBuf>,
        engine_status: Option<crate::engine::EngineStatus>,
        runtime_gpu_failure: Option<Option<RuntimeGpuFailure>>,
    },
    /// Worker failed to prepare the model for session `gen` (missing, unavailable, or load failure)
    SessionModelFailed {
        gen: u64,
        msg: String,
        model_missing: bool,
        profile: Option<String>,
        cache: Vec<PathBuf>,
        engine_status: Option<crate::engine::EngineStatus>,
        runtime_gpu_failure: Option<Option<RuntimeGpuFailure>>,
    },
    Partial(Partial),
    Final(FinalMsg),
    Discarded(PathBuf),
    /// Nicht fatale Fehlermeldung (z. B. ein fehlgeschlagener Zwischen-Durchlauf)
    Error(String),
    /// Der Engine-Thread hat einen Panic abgefangen; die Session ist weg
    Panicked(String),
    /// Die Engine scheitert dauerhaft (mehrere Durchläufe in Folge bzw. unkontrolliert wachsende Phrase)
    EngineFailed(String),
    /// KI-Einstellungen für `ai_models`/`ai_test` (die Verbindung ruft selbst, damit der Kern nicht wartet), and whether anything
    /// uses AI
    AiCfg(Sender<(crate::config::AiCfg, bool)>),
    Quit,
}

// ---------------------------------------------------------------------------------------------------------------
// Multi-engine LRU cache (E5: RAM and VRAM limits)

/// Maximum number of engines kept loaded in memory at the same time (RAM limit).
pub const MAX_LOADED_ENGINES: usize = 2;
/// Maximum number of GPU/CUDA engines kept loaded in VRAM at the same time (VRAM limit).
pub const MAX_GPU_ENGINES: usize = 1;

struct CachedEngine {
    path: PathBuf,
    uses_gpu: bool,
    /// A running dictation holds a second reference (`live::Lent`); the entry stays, so the limits count it
    session: EngineSlot,
}

/// LRU cache of loaded recognition sessions. Always evicts before loading a new engine so peak memory stays within
/// [`MAX_LOADED_ENGINES`] and peak GPU residency stays within [`MAX_GPU_ENGINES`].
struct EngineCache {
    /// Ordered from least recently used (front) to most recently used (back).
    entries: Vec<CachedEngine>,
}

impl EngineCache {
    fn new() -> Self {
        EngineCache { entries: Vec::new() }
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.entries.iter().map(|e| e.path.clone()).collect()
    }

    fn gpu_count(&self) -> usize {
        self.entries.iter().filter(|e| e.uses_gpu).count()
    }

    /// Marks `path` as most recently used and returns its session if loaded.
    fn touch(&mut self, path: &Path) -> Option<EngineSlot> {
        let idx = self.entries.iter().position(|e| e.path == path)?;
        let entry = self.entries.remove(idx);
        self.entries.push(entry);
        self.entries.last().map(|e| e.session.clone())
    }

    fn get(&self, path: &Path) -> Option<EngineSlot> {
        self.entries.iter().find(|e| e.path == path).map(|e| e.session.clone())
    }

    /// Drops entries before loading `path` so peak RAM and VRAM limits are never exceeded during load.
    fn evict_before_load(&mut self, path: &Path, incoming_uses_gpu: bool) {
        self.entries.retain(|e| e.path != path);
        if incoming_uses_gpu {
            while self.gpu_count() >= MAX_GPU_ENGINES {
                if let Some(idx) = self.entries.iter().position(|e| e.uses_gpu) {
                    self.entries.remove(idx);
                } else {
                    break;
                }
            }
        }
        while self.entries.len() >= MAX_LOADED_ENGINES {
            self.entries.remove(0);
        }
    }

    fn insert(&mut self, path: PathBuf, uses_gpu: bool, session: Box<dyn Session>) {
        debug_assert!(self.entries.len() < MAX_LOADED_ENGINES);
        debug_assert!(!uses_gpu || self.gpu_count() < MAX_GPU_ENGINES);
        self.entries.push(CachedEngine { path, uses_gpu, session: Arc::new(Mutex::new(session)) });
    }

    fn unload_paths(&mut self, paths: &[PathBuf]) {
        self.entries.retain(|e| !paths.iter().any(|p| p == &e.path));
    }

    fn configure_all(&mut self, cfg: &Config) {
        for e in &self.entries {
            live::engine(&e.session).configure(cfg);
        }
    }

    fn retain_referenced(&mut self, cfg: &Config, extra_global: Option<&Path>) {
        let keep = referenced_model_paths(cfg, extra_global);
        self.entries.retain(|e| keep.iter().any(|p| p == &e.path));
    }

    fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Canonical cache key for a model path so symlinks or `..` aliases share one engine entry.
/// Falls back to canonicalizing the parent directory + filename when the target itself was deleted while cached (52-M4).
fn model_cache_key(path: PathBuf) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(&path) {
        return c;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        if let Ok(cp) = std::fs::canonicalize(parent) {
            return cp.join(name);
        }
    }
    path
}

/// All model paths referenced by the global config, an active global fallback model, or (when profiles are enabled) any profile.
fn referenced_model_paths(cfg: &Config, extra_global: Option<&Path>) -> Vec<PathBuf> {
    let mut paths = vec![model_cache_key(cfg.model_path())];
    if let Some(extra) = extra_global {
        let extra = extra.to_path_buf();
        if !paths.contains(&extra) {
            paths.push(extra);
        }
    }
    if cfg.features.profiles {
        for p in &cfg.profiles {
            let raw = p.model.trim();
            if !raw.is_empty() {
                let path = model_cache_key(crate::config::expand_tilde(raw));
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
    }
    paths
}

/// Effective resolution of the global model under E6's CUDA fallback policy.
struct GlobalResolution {
    path: PathBuf,
    cfg: Config,
    uses_gpu: bool,
    problem: Option<String>,
    overlay_hint: Option<String>,
    status: Option<crate::engine::EngineStatus>,
}

fn resolve_global(backend: &dyn Backend, cfg: &Config, runtime_gpu_failure: Option<&str>) -> GlobalResolution {
    match backend.cuda_fallback_env() {
        Some(env) => match crate::engine::plan_global(&crate::core_options::engine(cfg), &env, runtime_gpu_failure) {
            crate::engine::GlobalPlan::Configured { status } => {
                if let Some(problem) = backend.problem(cfg) {
                    return GlobalResolution {
                        path: model_cache_key(cfg.model_path()),
                        cfg: cfg.clone(),
                        uses_gpu: backend.uses_gpu(cfg),
                        problem: Some(problem.clone()),
                        overlay_hint: None,
                        status: Some(crate::engine::EngineStatus {
                            engine: "Unavailable".into(),
                            fallback: false,
                            cuda_unavailable: false,
                            reason: problem,
                            model: cfg.model_path().display().to_string(),
                        }),
                    };
                }
                GlobalResolution {
                    path: model_cache_key(cfg.model_path()),
                    cfg: cfg.clone(),
                    uses_gpu: backend.uses_gpu(cfg),
                    problem: None,
                    overlay_hint: None,
                    status: Some(status),
                }
            }
            crate::engine::GlobalPlan::FallbackParakeet { path, status } => {
                let mut fb_cfg = cfg.with_model(&path.display().to_string());
                fb_cfg.parakeet_device = "cpu".into();
                if let Some(problem) = backend.problem(&fb_cfg) {
                    return GlobalResolution {
                        path: model_cache_key(path.clone()),
                        cfg: fb_cfg,
                        uses_gpu: false,
                        problem: Some(problem.clone()),
                        overlay_hint: None,
                        status: Some(crate::engine::EngineStatus {
                            engine: "Unavailable".into(),
                            fallback: false,
                            cuda_unavailable: true,
                            reason: problem,
                            model: path.display().to_string(),
                        }),
                    };
                }
                GlobalResolution { path: model_cache_key(path), cfg: fb_cfg, uses_gpu: false, problem: None, overlay_hint: None, status: Some(status) }
            }
            crate::engine::GlobalPlan::Unavailable { problem, overlay_hint, status } => GlobalResolution {
                path: model_cache_key(cfg.model_path()),
                cfg: cfg.clone(),
                uses_gpu: backend.uses_gpu(cfg),
                problem: Some(problem),
                overlay_hint,
                status: Some(status),
            },
        },
        None => GlobalResolution {
            path: model_cache_key(cfg.model_path()),
            cfg: cfg.clone(),
            uses_gpu: backend.uses_gpu(cfg),
            problem: backend.problem(cfg),
            overlay_hint: None,
            status: None,
        },
    }
}

/// Checks whether an explicit profile model override is runnable, applying the E5 + E6 rule that an explicit Whisper
/// profile model fails clearly without CUDA instead of silently falling back.
fn resolve_profile_problem(backend: &dyn Backend, target_cfg: &Config) -> Option<String> {
    if let Some(env) = backend.cuda_fallback_env() {
        if let Some(no_cuda) = crate::engine::check_profile_cuda(&target_cfg.model_path(), &env) {
            return Some(no_cuda);
        }
    }
    backend.problem(target_cfg)
}

struct ModelTarget {
    path: PathBuf,
    raw: String,
    profile: Option<String>,
}

impl ModelTarget {
    fn for_app(cfg: &Config, app: Option<&str>) -> ModelTarget {
        match crate::pipeline::profile::model(cfg, app) {
            Some((name, raw)) => ModelTarget { path: model_cache_key(crate::config::expand_tilde(raw)), raw: raw.to_string(), profile: Some(name.to_string()) },
            None => ModelTarget { path: model_cache_key(cfg.model_path()), raw: cfg.model.clone(), profile: None },
        }
    }

    fn config(&self, cfg: &Config) -> Config {
        if self.profile.is_some() {
            let mut profile = cfg.with_model(&self.raw);
            // A Whisper fallback and an explicit profile may share one cache entry.
            if !crate::models::is_parakeet_path(&cfg.model_path()) {
                profile.parakeet_device = "cpu".into();
            }
            profile
        } else {
            cfg.clone()
        }
    }

    fn missing_message(&self, problem: &str) -> String {
        let suffix = protocol::OPENING_MODEL_SETTINGS;
        match &self.profile {
            Some(name) => {
                let label = crate::models::display_name(&self.raw);
                format!("Profile \"{name}\" model \"{label}\": {problem}{suffix}")
            }
            None => format!("{problem}{suffix}"),
        }
    }

    fn load_error_text(&self, detail: &str) -> String {
        match &self.profile {
            Some(name) => {
                let label = crate::models::display_name(&self.raw);
                format!("Profile \"{name}\" model \"{label}\": cannot load model: {detail}{}", protocol::OPENING_MODEL_SETTINGS)
            }
            None => format!("cannot load model: {detail}"),
        }
    }
}

/// Snapshot of a model path's on-disk identity (size + mtime of a file, or sorted immediate entries of a directory).
/// Used so repeated attempts on an unchanged broken profile model fail immediately without evicting a working engine.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ModelFingerprint {
    File { len: u64, modified: Option<SystemTime> },
    Dir(Vec<(OsString, u64, Option<SystemTime>)>),
    Absent,
}

fn model_fingerprint(path: &Path) -> ModelFingerprint {
    let Ok(meta) = std::fs::metadata(path) else {
        return ModelFingerprint::Absent;
    };
    if meta.is_file() {
        return ModelFingerprint::File { len: meta.len(), modified: meta.modified().ok() };
    }
    if meta.is_dir() {
        let mut entries = Vec::new();
        if let Ok(rd) = std::fs::read_dir(path) {
            for entry in rd.flatten() {
                // The model loader follows links in custom model directories.
                if let Ok(m) = std::fs::metadata(entry.path()) {
                    entries.push((entry.file_name(), m.len(), m.modified().ok()));
                }
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        return ModelFingerprint::Dir(entries);
    }
    ModelFingerprint::Absent
}

// ---------------------------------------------------------------------------------------------------------------
// Engine-Thread

struct Worker {
    cache: EngineCache,
    /// Profile model paths that failed to load due to the model file itself, keyed by path with their on-disk
    /// fingerprint and error text, so repeated dictations in that profile fail immediately without evicting a working
    /// engine until the file or config changes. External/runtime failures (CUDA OOM, driver, ONNX Runtime, VAD) are
    /// never stored here.
    failed_profile_models: HashMap<PathBuf, (ModelFingerprint, String)>,
    /// Most recent failed `Work::Load(seq)` (sequence number, canonical configured global path, formatted error message,
    /// `model_missing` flag), used so a `Work::Begin` queued against that exact load does not attempt to load the same
    /// broken global model a second time.
    last_failed_load: Option<(u64, PathBuf, String, bool)>,
    /// Transient GPU load failure kept only while a usable Parakeet fallback is active (expires after `gpu_retry_after`, 52-S2).
    runtime_gpu_failure: Option<RuntimeGpuFailure>,
    /// The recording that runs on a core session now; `None` outside a session or after a model load error
    live: Option<Live>,
    /// Audio of the session that ended last, for a panic while its final text is prepared
    audio_ms: u64,
    /// Generation der laufenden Aufnahme; `None` = keine
    gen: Option<u64>,
    /// App-Name (`app_id`) der laufenden Sitzung
    app: Option<String>,
    core: Sender<Msg>,
    backend: Arc<dyn Backend>,
    cfg: Config,
    last_typed: LastTyped,
    ai_cancel: CancelFlag,
    /// Where AI rewriting goes: the socket of `dictate-text`, the program for AI rewriting (phase 1, block 8), or why not
    text: crate::text_tool::Target,
    /// The [`ai_notice`] that a dictation has already shown
    ai_notice_told: Option<String>,
}

/// The file with the settings of dictation for the configuration at `path`, if there is one.
fn source_of(path: Option<&Path>) -> Option<PathBuf> {
    Some(crate::config::ConfigSet::of(path?).dictation_file()).filter(|f| f.exists())
}

/// Why the AI settings are missing, for a user who has AI switched on.
fn ai_notice(cfg: &Config) -> Option<&String> {
    cfg.ai.off.as_ref().filter(|_| cfg.features.ai)
}

/// Readies a cached engine for a new session: nothing of the last one, the language of this one.
fn prime(slot: &EngineSlot, language: Option<&str>) {
    let mut engine = live::engine(slot);
    engine.reset();
    engine.set_language(language);
}

/// Outcome of [`Worker::load_global_engine`].
enum GlobalLoad {
    Loaded { path: PathBuf, status: Option<crate::engine::EngineStatus>, gpu_failure_update: Option<Option<RuntimeGpuFailure>> },
    Failed { msg: String, model_missing: bool, status: Option<crate::engine::EngineStatus>, gpu_failure_update: Option<Option<RuntimeGpuFailure>> },
}

/// A recording on a core session (phase 1, block 6): the capture feeds `feed`, the session runs on its own thread over
/// the engine of `model_path`, which it borrows from the cache.
struct Live {
    feed: Arc<Feed>,
    end: Arc<live::EndSlot>,
    /// Duration of the final pass (`live::Lent`)
    final_ms: Arc<std::sync::atomic::AtomicU64>,
    /// Resolved path of the engine of this session
    model_path: PathBuf,
}

/// How a session on the core ended, as [`Worker::conclude`] found it.
struct Concluded {
    end: Option<live::End>,
    /// The engine panicked: it is gone, and the cache was dropped
    panicked: bool,
    audio_ms: u64,
    /// Duration of the final pass
    final_ms: u64,
    model_path: PathBuf,
}

impl Worker {
    /// Starts the core session of generation `gen` over the prepared engine of `path` and lets the feed hand its audio
    /// over. The service keeps its own length limit in wall-clock time (`Core::main_deadline`), so the session gets none
    /// (`core_options::service_session`).
    fn go_live(&mut self, gen: u64, feed: Arc<Feed>, path: PathBuf, language: Option<String>) {
        let Some(slot) = self.cache.get(&path) else {
            feed.close();
            return;
        };
        let opts = crate::core_options::service_session(&self.cfg, language);
        let end = Arc::new(live::EndSlot::default());
        let sink = live::ServiceSink::new(gen, self.core.clone(), end.clone());
        let final_ms = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let lent = live::Lent { engine: slot, final_ms: final_ms.clone() };
        let session = dictate_core::session::Session::start_with(SessionId(gen), lent, &opts, Box::new(sink));
        feed.go_live(session);
        self.live = Some(Live { feed, end, final_ms, model_path: path });
    }

    /// Ends the running session with its text (`cancel` = without) and waits for its end. The capture stops feeding it.
    fn conclude(&mut self, cancel: bool) -> Option<Concluded> {
        let live = self.live.take()?;
        live.end.request();
        // `None` inside: the engine panicked and was dropped with the session's thread
        let back = live.feed.close().map(|session| if cancel { session.cancel() } else { session.finish() }.wait());
        let (end, notified) = live.end.take();
        let panicked = matches!(back, Some(None));
        let audio_ms = live.feed.audio_ms();
        self.audio_ms = audio_ms;
        if panicked {
            self.after_panic();
            if !notified {
                let _ = self.core.send(Msg::Panicked(live::panic_message()));
            }
        }
        if !panicked && self.cache.get(&live.model_path).is_some_and(|slot| live::engine(&slot).needs_reload()) {
            self.cache.unload_paths(std::slice::from_ref(&live.model_path));
            let _ = self.core.send(Msg::Discarded(live.model_path.clone()));
        }
        let final_ms = live.final_ms.load(Ordering::Relaxed);
        Some(Concluded { end, panicked, audio_ms, final_ms, model_path: live.model_path })
    }

    /// A session whose engine panicked by itself is concluded before any other work, so no later load reuses the
    /// engine (as when the engine thread itself panicked).
    fn reap(&mut self) {
        if self.live.as_ref().is_some_and(|l| l.end.panicked()) {
            self.conclude(true);
            // no cancel follows a panic: the recording is over for the engine thread too
            self.reset_counters();
        }
    }

    /// After a panic of an engine: drop every loaded engine and what was learnt about loads.
    fn after_panic(&mut self) {
        self.cache.clear();
        self.failed_profile_models.clear();
        self.last_failed_load = None;
        self.runtime_gpu_failure = None;
    }

    fn has_profile_models(&self) -> bool {
        self.cfg.features.profiles && self.cfg.profiles.iter().any(|p| !p.model.trim().is_empty())
    }

    fn failed_load_info(&self, pending_load: Option<u64>, path: &Path) -> Option<(String, bool)> {
        let seq = pending_load?;
        self.last_failed_load.as_ref().filter(|(s, p, _, _)| *s == seq && p == path).map(|(_, _, msg, mm)| (msg.clone(), *mm))
    }

    /// Loads or reuses the effective global model under E6's CUDA fallback policy.
    fn load_global_engine(&mut self) -> GlobalLoad {
        let res = resolve_global(self.backend.as_ref(), &self.cfg, active_gpu_failure(&self.runtime_gpu_failure));
        if self.cache.touch(&res.path).is_some() {
            let status = res.problem.is_none().then_some(res.status).flatten();
            return GlobalLoad::Loaded { path: res.path, status, gpu_failure_update: None };
        }
        if let Some(problem) = res.problem {
            if let Some(st) = &res.status {
                if st.cuda_unavailable {
                    warn!("speech engine: {} ({})", st.engine, st.reason);
                }
            }
            return GlobalLoad::Failed {
                msg: format!("{problem}{}", protocol::OPENING_MODEL_SETTINGS),
                model_missing: true,
                status: res.status,
                gpu_failure_update: None,
            };
        }
        self.cache.evict_before_load(&res.path, res.uses_gpu);
        let t = Instant::now();
        match self.backend.load(&res.cfg) {
            Ok(s) => {
                let is_fallback = res.status.as_ref().is_some_and(|st| st.fallback);
                let gpu_failure_update = if !is_fallback && self.runtime_gpu_failure.is_some() {
                    self.runtime_gpu_failure = None;
                    Some(None)
                } else {
                    None
                };
                #[cfg(feature = "onnx")]
                let res = {
                    let mut res = res;
                    if let Some(status) = res.status.as_mut().filter(|_| res.cfg.parakeet_device == "cuda" && crate::models::is_parakeet_path(&res.path)) {
                        crate::engine::update_device(status);
                        res.uses_gpu = crate::engine::using_cuda(&res.path);
                    }
                    res
                };
                match &res.status {
                    Some(st) if st.fallback => warn!("speech engine: {} ({}, loaded in {} ms)", st.engine, st.reason, t.elapsed().as_millis()),
                    Some(st) => info!("speech engine: {} ({}, loaded in {} ms)", st.engine, st.reason, t.elapsed().as_millis()),
                    None => info!("model loaded in {} ms", t.elapsed().as_millis()),
                }
                self.cache.insert(res.path.clone(), res.uses_gpu, s);
                if !is_fallback {
                    // R2-M4: release any unreferenced Parakeet fallback engine from RAM immediately once CUDA is back.
                    self.cache.retain_referenced(&self.cfg, None);
                }
                GlobalLoad::Loaded { path: res.path, status: res.status, gpu_failure_update }
            }
            Err(e) => {
                if let Some(failure) = crate::engine::cuda_failure(&e) {
                    if self.backend.cuda_fallback_env().is_some() {
                        let detail = failure.to_string();
                        let fb = resolve_global(self.backend.as_ref(), &self.cfg, Some(&detail));
                        if fb.problem.is_none() && fb.status.as_ref().is_some_and(|st| st.fallback) {
                            let delay = gpu_retry_delay(self.backend.gpu_retry_after(), 1);
                            let record = RuntimeGpuFailure { detail: detail.clone(), next_retry_at: Instant::now() + delay, failures: 1 };
                            if self.cache.touch(&fb.path).is_some() {
                                self.runtime_gpu_failure = Some(record.clone());
                                return GlobalLoad::Loaded { path: fb.path, status: fb.status, gpu_failure_update: Some(Some(record)) };
                            }
                            self.cache.evict_before_load(&fb.path, false);
                            let t2 = Instant::now();
                            match self.backend.load(&fb.cfg) {
                                Ok(s) => {
                                    self.runtime_gpu_failure = Some(record.clone());
                                    if let Some(st) = &fb.status {
                                        warn!("speech engine: {} ({}, loaded in {} ms)", st.engine, st.reason, t2.elapsed().as_millis());
                                    }
                                    self.cache.insert(fb.path.clone(), false, s);
                                    return GlobalLoad::Loaded { path: fb.path, status: fb.status, gpu_failure_update: Some(Some(record)) };
                                }
                                Err(fb_err) => {
                                    // 52-S2: without a working fallback, never pin the GPU failure so future attempts retry CUDA.
                                    self.runtime_gpu_failure = None;
                                    let reason = format!("{detail}; Parakeet fallback failed: {fb_err:#}");
                                    warn!("speech engine: Unavailable ({reason})");
                                    return GlobalLoad::Failed {
                                        msg: format!("cannot load model: {reason}"),
                                        model_missing: false,
                                        status: Some(crate::engine::EngineStatus {
                                            engine: "Unavailable".into(),
                                            fallback: false,
                                            cuda_unavailable: true,
                                            reason,
                                            model: fb.path.display().to_string(),
                                        }),
                                        gpu_failure_update: Some(None),
                                    };
                                }
                            }
                        } else if let Some(problem) = fb.problem {
                            // 52-S2: without a usable Parakeet fallback, do not store the GPU failure so the next start retries CUDA.
                            self.runtime_gpu_failure = None;
                            if let Some(st) = &fb.status {
                                warn!("speech engine: {} ({})", st.engine, st.reason);
                            }
                            return GlobalLoad::Failed {
                                msg: format!("{problem}{}", protocol::OPENING_MODEL_SETTINGS),
                                model_missing: true,
                                status: fb.status,
                                gpu_failure_update: Some(None),
                            };
                        }
                    }
                }
                let msg = format!("cannot load model: {e:#}");
                let status = res.status.map(|plan| crate::engine::EngineStatus { engine: "Unavailable".into(), fallback: false, reason: msg.clone(), ..plan });
                GlobalLoad::Failed { msg, model_missing: false, status, gpu_failure_update: None }
            }
        }
    }

    /// Prepares the model of recording `g` (`Work::Begin`): the global model under E6's fallback policy, or the model
    /// of the profile. Reports `SessionReady` or `SessionModelFailed` to the core thread; `Some` names the prepared engine
    /// and the language of the session.
    fn begin(&mut self, g: u64, app: CaptureApp, pending_load: Option<u64>) -> Option<(PathBuf, Option<String>)> {
        // On the default path (no profile models), if the queued `Work::Load` for this session already failed,
        // skip waiting for focus IPC and skip a duplicate load.
        if !self.has_profile_models() {
            let global_path = model_cache_key(self.cfg.model_path());
            if let Some((msg, model_missing)) = self.failed_load_info(pending_load, &global_path) {
                self.reset_counters();
                let _ = self.core.send(Msg::SessionModelFailed {
                    gen: g,
                    msg,
                    model_missing,
                    profile: None,
                    cache: self.cache.paths(),
                    engine_status: None,
                    runtime_gpu_failure: None,
                });
                return None;
            }
        }
        // The capture continues on its own thread and holds its audio in the feed until the session starts.
        let app = match app {
            CaptureApp::Unknown => None,
            CaptureApp::Known(app) => Some(app),
            CaptureApp::Pending(focus) => focus.recv_timeout(Duration::from_secs(2)).ok().flatten(),
        };
        self.reset_counters();
        self.gen = Some(g);
        self.app = app.clone();

        let target = ModelTarget::for_app(&self.cfg, app.as_deref());
        let lang = crate::pipeline::profile::language(&self.cfg, app.as_deref());

        // Global target (including profiles without their own `model` override): use E6 CUDA fallback policy.
        if target.profile.is_none() {
            let res = resolve_global(self.backend.as_ref(), &self.cfg, active_gpu_failure(&self.runtime_gpu_failure));
            // 52-M4: try the cached engine before checking `problem` so a loaded engine keeps working even if
            // its file disappears on disk, matching `Core::start_listening`.
            if let Some(s) = self.cache.touch(&res.path) {
                prime(&s, lang.as_deref());
                let engine_status = res.problem.is_none().then_some(res.status).flatten();
                let _ =
                    self.core.send(Msg::SessionReady { gen: g, used: res.path.clone(), cache: self.cache.paths(), engine_status, runtime_gpu_failure: None });
                return Some((res.path, lang));
            }
            if let Some((msg, model_missing)) = self.failed_load_info(pending_load, &target.path) {
                self.reset_counters();
                let _ = self.core.send(Msg::SessionModelFailed {
                    gen: g,
                    msg,
                    model_missing,
                    profile: None,
                    cache: self.cache.paths(),
                    engine_status: None,
                    runtime_gpu_failure: None,
                });
                return None;
            }
            if let Some(problem) = res.problem {
                if let Some(st) = &res.status {
                    if st.cuda_unavailable {
                        warn!("speech engine: {} ({})", st.engine, st.reason);
                    }
                }
                self.reset_counters();
                let _ = self.core.send(Msg::SessionModelFailed {
                    gen: g,
                    msg: target.missing_message(&problem),
                    model_missing: true,
                    profile: None,
                    cache: self.cache.paths(),
                    engine_status: res.status,
                    runtime_gpu_failure: None,
                });
                return None;
            }
            let _ = self.core.send(Msg::SessionLoading(g));
            match self.load_global_engine() {
                GlobalLoad::Loaded { path, status: engine_status, gpu_failure_update } => {
                    if let Some(s) = self.cache.get(&path) {
                        prime(&s, lang.as_deref());
                    }
                    let _ = self.core.send(Msg::SessionReady {
                        gen: g,
                        used: path.clone(),
                        cache: self.cache.paths(),
                        engine_status,
                        runtime_gpu_failure: gpu_failure_update,
                    });
                    return Some((path, lang));
                }
                GlobalLoad::Failed { msg, model_missing, status: engine_status, gpu_failure_update } => {
                    self.reset_counters();
                    let _ = self.core.send(Msg::SessionModelFailed {
                        gen: g,
                        msg,
                        model_missing,
                        profile: None,
                        cache: self.cache.paths(),
                        engine_status,
                        runtime_gpu_failure: gpu_failure_update,
                    });
                }
            }
            return None;
        }

        // Explicit profile model override (E5 + E6): never silently substitute another model.
        if let Some(s) = self.cache.touch(&target.path) {
            prime(&s, lang.as_deref());
            let _ = self.core.send(Msg::SessionReady {
                gen: g,
                used: target.path.clone(),
                cache: self.cache.paths(),
                engine_status: None,
                runtime_gpu_failure: None,
            });
            return Some((target.path, lang));
        }

        let target_cfg = target.config(&self.cfg);
        if let Some(problem) = resolve_profile_problem(self.backend.as_ref(), &target_cfg) {
            self.failed_profile_models.remove(&target.path);
            self.reset_counters();
            let _ = self.core.send(Msg::SessionModelFailed {
                gen: g,
                msg: target.missing_message(&problem),
                model_missing: true,
                profile: target.profile,
                cache: self.cache.paths(),
                engine_status: None,
                runtime_gpu_failure: None,
            });
            return None;
        }

        let profile_fp = {
            let fp = model_fingerprint(&target.path);
            if let Some((prev_fp, prev_err)) = self.failed_profile_models.get(&target.path) {
                if *prev_fp == fp {
                    let msg = target.load_error_text(prev_err);
                    self.reset_counters();
                    let _ = self.core.send(Msg::SessionModelFailed {
                        gen: g,
                        msg,
                        model_missing: true,
                        profile: target.profile,
                        cache: self.cache.paths(),
                        engine_status: None,
                        runtime_gpu_failure: None,
                    });
                    return None;
                }
                self.failed_profile_models.remove(&target.path);
            }
            fp
        };

        let _ = self.core.send(Msg::SessionLoading(g));
        let uses_gpu = self.backend.uses_gpu(&target_cfg);
        self.cache.evict_before_load(&target.path, uses_gpu);
        let t = Instant::now();
        match self.backend.load(&target_cfg) {
            Ok(mut s) => {
                info!("model loaded in {} ms", t.elapsed().as_millis());
                self.failed_profile_models.remove(&target.path);
                s.reset();
                s.set_language(lang.as_deref());
                self.cache.insert(target.path.clone(), uses_gpu, s);
                let _ = self.core.send(Msg::SessionReady {
                    gen: g,
                    used: target.path.clone(),
                    cache: self.cache.paths(),
                    engine_status: None,
                    runtime_gpu_failure: None,
                });
                Some((target.path, lang))
            }
            Err(e) => {
                let detail = if let Some(failure) = crate::engine::cuda_failure(&e) {
                    format!("{failure} (Whisper will not run on the CPU). Choose a Parakeet model or install dictate-cpu")
                } else {
                    format!("{e:#}")
                };
                let msg = target.load_error_text(&detail);
                if profile_fp != ModelFingerprint::Absent && crate::engine::is_model_file_error(&e) {
                    self.failed_profile_models.insert(target.path.clone(), (profile_fp, detail));
                }
                self.reset_counters();
                let _ = self.core.send(Msg::SessionModelFailed {
                    gen: g,
                    msg,
                    model_missing: true,
                    profile: target.profile,
                    cache: self.cache.paths(),
                    engine_status: None,
                    runtime_gpu_failure: None,
                });
                None
            }
        }
    }

    /// Verarbeitet einen Auftrag; `true` = beenden.
    fn handle(&mut self, w: Work) -> bool {
        self.reap();
        match w {
            Work::Quit => return true,
            Work::Load(seq) => {
                let configured_path = model_cache_key(self.cfg.model_path());
                match self.load_global_engine() {
                    GlobalLoad::Loaded { path, status: engine_status, gpu_failure_update } => {
                        self.last_failed_load = None;
                        let _ =
                            self.core.send(Msg::Loaded { result: Ok(path), cache: self.cache.paths(), engine_status, runtime_gpu_failure: gpu_failure_update });
                    }
                    GlobalLoad::Failed { msg, model_missing, status: engine_status, gpu_failure_update } => {
                        self.last_failed_load = Some((seq, configured_path, msg.clone(), model_missing));
                        let _ = self.core.send(Msg::Loaded {
                            result: Err((msg, model_missing)),
                            cache: self.cache.paths(),
                            engine_status,
                            runtime_gpu_failure: gpu_failure_update,
                        });
                    }
                }
            }
            Work::InstallCudaRecovery { gen, path, uses_gpu, mut session, status } => {
                // Apply any non-model config changes that arrived while the probe thread was loading.
                session.configure(&self.cfg);
                self.runtime_gpu_failure = None;
                // R2-M4 & 55-S3: drop unreferenced fallback FIRST so a cached profile engine survives recovery.
                self.cache.retain_referenced(&self.cfg, None);
                self.cache.evict_before_load(&path, uses_gpu);
                self.cache.insert(path.clone(), uses_gpu, session);
                let _ = self.core.send(Msg::CudaRecoveryInstalled { gen, path, cache: self.cache.paths(), engine_status: status });
            }
            Work::UpdateGpuFailure(val) => {
                self.runtime_gpu_failure = val;
            }
            Work::ClearGpuFailure => {
                self.runtime_gpu_failure = None;
            }
            Work::Unload => {
                // never during a recording (`Core::apply`, idle unloading); a session left over ends first
                self.conclude(true);
                self.cache.clear();
                self.failed_profile_models.clear();
                self.last_failed_load = None;
                self.runtime_gpu_failure = None;
                self.reset_counters();
            }
            Work::UnloadIdle(paths) => {
                if self.gen.is_none() {
                    self.cache.unload_paths(&paths);
                }
            }
            Work::Begin { gen: g, app, pending_load, feed } => {
                // a session left over from an earlier recording (its engine panicked, or nobody ended it) ends first
                if self.conclude(true).is_some() {
                    self.reset_counters();
                }
                match self.begin(g, app, pending_load) {
                    Some((path, language)) => self.go_live(g, feed, path, language),
                    None => drop(feed.close()),
                }
            }
            Work::Config(cfg) => {
                if reload_kind(&self.cfg, &cfg) == ReloadKind::Model {
                    self.runtime_gpu_failure = None;
                }
                let active_fail = active_gpu_failure(&self.runtime_gpu_failure);
                let effective_global = resolve_global(self.backend.as_ref(), &cfg, active_fail).path;
                self.cache.configure_all(&cfg);
                self.cache.retain_referenced(&cfg, Some(&effective_global));
                self.failed_profile_models.clear();
                self.last_failed_load = None;
                self.cfg = *cfg;
            }
            Work::Finish => {
                let app = self.app.take();
                let msg = match self.conclude(false) {
                    Some(Concluded { end: Some(live::End::Text(raw)), panicked: false, audio_ms, final_ms, model_path }) => {
                        // as before block 6: the final pass and the final stage, not the passes still running at the stop
                        let t = Instant::now();
                        let (text, keys, error) = self.postprocess(&raw, app.as_deref());
                        if let Some(e) = error {
                            let _ = self.core.send(Msg::Error(e));
                        }
                        let finalize_ms = final_ms + t.elapsed().as_millis() as u64;
                        FinalMsg { text, raw, keys, app, model_path: Some(model_path), cancelled: false, audio_ms, finalize_ms }
                    }
                    Some(c) => {
                        // The final pass failed, or the session ended by itself just before the stop. The sink's notice of
                        // the latter found the recording already ended (otherwise a cancel would have come instead of
                        // this finish), so the reason is reported here; a panic was reported by `conclude` or the sink.
                        if let Some(live::End::Aborted(
                            dictate_core::session::AbortReason::EngineFailed(m) | dictate_core::session::AbortReason::AudioLost(m),
                        )) = &c.end
                        {
                            if !c.panicked {
                                let _ = self.core.send(Msg::Error(m.clone()));
                            }
                        }
                        FinalMsg::cancelled(c.audio_ms, c.final_ms, (!c.panicked).then_some(c.model_path))
                    }
                    // the model never became ready
                    None => FinalMsg::cancelled(0, 0, None),
                };
                self.reset_counters();
                let _ = self.core.send(Msg::Final(msg));
            }
            Work::Cancel => {
                let (audio_ms, model_path) = match self.conclude(true) {
                    Some(c) => (c.audio_ms, (!c.panicked).then_some(c.model_path)),
                    None => (0, None),
                };
                self.reset_counters();
                let _ = self.core.send(Msg::Final(FinalMsg::cancelled(audio_ms, 0, model_path)));
            }
        }
        false
    }

    /// Nachbearbeitung zwischen `Streamer::finish` und dem `final`-Event (`crate::pipeline`). Läuft im
    /// Engine-Thread, der Kern bleibt währenddessen im Zustand `finalizing` und frei für Befehle. Liefert den
    /// fertigen Text (inklusive Leerzeichen am Ende) und die Tastennamen (X-Keysym-Namen), die danach gedrückt werden.
    /// `app` ist die `app_id` aus `start`. Den Verlauf schreibt der Kern.
    fn postprocess(&mut self, raw: &str, app: Option<&str>) -> (String, Vec<String>, Option<String>) {
        let last = self.last_typed.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut out = crate::pipeline::process_with(&self.cfg, raw, app, last.as_ref(), Some(&self.ai_cancel), &self.text);
        // without the AI settings no mode is left that would ask for a correction, so the first dictation says why, once
        let notice = ai_notice(&self.cfg).cloned();
        if notice.is_some() && notice != self.ai_notice_told && out.error.is_none() && !raw.trim().is_empty() {
            out.error = notice.clone();
            self.ai_notice_told = notice;
        }
        (out.text, out.keys, out.error)
    }

    fn reset_counters(&mut self) {
        self.gen = None;
        self.app = None;
    }
}

/// Message of a panic payload for the log and for clients: never a formatted one, it may quote dictated text
fn panic_text(p: &(dyn std::any::Any + Send)) -> &'static str {
    crate::panic_report::payload_text(p)
}

fn worker_main(
    rx: Receiver<Work>,
    core: Sender<Msg>,
    backend: Arc<dyn Backend>,
    cfg: Config,
    last_typed: LastTyped,
    ai_cancel: CancelFlag,
    text: crate::text_tool::Target,
) {
    let mut w = Worker {
        cache: EngineCache::new(),
        failed_profile_models: HashMap::new(),
        last_failed_load: None,
        runtime_gpu_failure: None,
        live: None,
        audio_ms: 0,
        gen: None,
        app: None,
        core,
        backend,
        cfg,
        last_typed,
        ai_cancel,
        text,
        ai_notice_told: None,
    };
    while let Ok(job) = rx.recv() {
        let ends_session = matches!(job, Work::Finish | Work::Cancel);
        let r = catch_unwind(AssertUnwindSafe(|| w.handle(job)));
        match r {
            Ok(true) => break,
            Ok(false) => {}
            Err(p) => {
                // Drop cached sessions and a running one; a waiting Finish/Cancel still receives its final event.
                let audio_ms = w.live.take().map_or(w.audio_ms, |l| {
                    drop(l.feed.close());
                    l.feed.audio_ms()
                });
                w.after_panic();
                w.reset_counters();
                let _ = w.core.send(Msg::Panicked(format!("engine thread panicked: {}", panic_text(p.as_ref()))));
                if ends_session {
                    let _ = w.core.send(Msg::Final(FinalMsg::cancelled(audio_ms, 0, None)));
                }
            }
        }
    }
    // Dropping `w.cache` releases all loaded engines.
}

// ---------------------------------------------------------------------------------------------------------------
// Kern

/// Messaufnahme für `meter`: Mikrofon nur für den Pegel.
struct Meter {
    /// Subscriber-Verbindung, die `meter` angefordert hat; schließt sie, endet die Messung
    owner: Option<u64>,
    expires: Instant,
    rec: Option<Box<dyn Send>>,
}

/// Waits of the daemon that tests shorten. Constructor parameters of [`run_at_path_with_timings`] instead of
/// process-wide statics (block 2 of the phase 1 plan); [`Timings::default`] are the values of the real service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timings {
    /// So lange läuft `meter` höchstens ohne erneutes `on`.
    pub meter_timeout: Duration,
    /// Erste Wartezeit, bevor ein gescheiterter Dauerstream (`features.preroll`) neu geöffnet wird; sie verdoppelt sich
    /// bis [`PREROLL_RETRY_MAX_MS`].
    pub preroll_retry: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Timings { meter_timeout: Duration::from_secs(60), preroll_retry: Duration::from_secs(1) }
    }
}
const PREROLL_RETRY_MAX_MS: u64 = 15_000;
/// Lebte ein Dauerstream so lange (ms), beginnt die Wartezeit nach einem Fehler wieder bei der ersten Stufe.
const PREROLL_HEALTHY_MS: u64 = 5_000;

/// Whether the active dictation session targets the global model, a profile-specific model, or a pending focus lookup.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RecModel {
    Global,
    Profile,
    Pending,
}

struct Core {
    #[cfg(feature = "onnx")]
    encoder_upgrade: Option<encoder::Upgrade>,
    /// Laufende Konfiguration (so, wie sie Modell und Engine-Thread gerade verwenden)
    cfg: Config,
    /// Während einer Sitzung eingegangene Konfiguration; gilt ab dem Ende der Sitzung
    pending: Option<Config>,
    config_path: Option<PathBuf>,
    /// The file that the settings in effect came from, `None` without one. When it is gone, neither the old `config.toml` nor the
    /// defaults are a substitute.
    source: Option<PathBuf>,
    /// Zuletzt gemeldete Overlay-Einstellungen
    overlay: OverlayCfg,
    /// Zuletzt gemeldete Terminal-Klassen (`actions.terminal_classes`, Event `terminals`)
    terminals: Vec<String>,
    rx: Receiver<Msg>,
    tx: Sender<Msg>,
    work: Sender<Work>,
    worker: Option<std::thread::JoinHandle<()>>,
    backend: Arc<dyn Backend>,
    audio: Arc<dyn AudioSource>,
    subs: Vec<Subscriber>,
    /// Loaded models mirrored from the worker with their last-used timestamp (for per-model idle unload)
    cached_models: Vec<(PathBuf, Instant)>,
    /// Number of background `Work::Load` requests in flight
    loads_inflight: u32,
    /// Monotonic sequence number of the latest `Work::Load` queued to the worker
    load_seq: u64,
    /// Recording generation whose model is currently loading inside `Work::Begin`
    session_loading: Option<u64>,
    /// Model target kind of the active session (prevents a global `Loaded(Err)` from cancelling a profile dictation)
    rec_model: RecModel,
    /// Global `Loaded(Err)` message deferred while a `RecModel::Pending` session awaits focus resolution
    pending_global_load_err: Option<(String, bool)>,
    /// Transient runtime GPU load failure kept while a usable Parakeet fallback is active (retried off-worker, R2-M1 / 55-S1)
    runtime_gpu_failure: Option<RuntimeGpuFailure>,
    /// Monotonic generation for background CUDA recovery probes; bumped when `runtime_gpu_failure` is reset
    cuda_retry_gen: u64,
    /// Whether an off-worker CUDA recovery probe or its installation into the worker cache is currently in flight
    cuda_retry_inflight: bool,
    /// Dedicated background probe thread handle (joined on finish/next probe/shutdown so no thread leaks)
    cuda_retry_thread: Option<std::thread::JoinHandle<()>>,
    /// Recovered CUDA session parked until an overlapping dictation finishes so the active engine is never dropped mid-session
    pending_cuda_recovery: Option<PendingCudaRecovery>,
    /// Latest runtime engine choice and reason reported by the worker (E6, exposed in `get_config`)
    runtime_engine_status: Option<crate::engine::EngineStatus>,
    recording: Option<Box<dyn Send>>,
    /// Capture adapter of the running recording (`live::Feed`); stops taking blocks when the recording ends
    feed: Option<Arc<Feed>>,
    /// Dauerstream mit Vorlauf-Puffer (`features.preroll`); `None` = aus oder gerade nicht offen
    standing: Option<Standing>,
    standing_gen: u64,
    /// Wann der Dauerstream seinen ersten Block las (für die Wartezeit nach einem Fehler)
    standing_up_since: Option<Instant>,
    /// Nächster Versuch, den Dauerstream zu öffnen, nachdem er scheiterte
    standing_retry: Option<Instant>,
    standing_backoff: Duration,
    /// Wartezeiten, die Tests verkürzen ([`Timings`])
    timings: Timings,
    rec_gen: u64,
    finalizing: bool,
    cancel_req: bool,
    pending_start: bool,
    /// App-Name für die nächste Sitzung (bei `start` während `finalizing`)
    pending_app: CaptureApp,
    /// Die laufende Aufnahme gehört einem Fenster: ihr final kommt in den Verlauf und gilt als getippt. Aus für eine
    /// Aufnahme der Befehlspalette (`Request::PaletteVoice`): kein Eingabetext der Palette wird gespeichert.
    rec_window: bool,
    /// Dasselbe für die aufgeschobene nächste Sitzung (`pending_start`)
    pending_window: bool,
    /// Ziel des gerade bearbeiteten `start`/`toggle` (nur während [`Core::command`] aus `PaletteVoice` falsch)
    next_window: bool,
    error: Option<String>,
    last_state: State,
    started: Option<Instant>,
    meter: Option<Meter>,
    meter_gen: u64,
    history: History,
    /// Nächster Zeitpunkt, an dem abgelaufene Einträge der Verlaufsdatei entfernt werden
    next_history_sweep: Instant,
    last_typed: LastTyped,
    ai_cancel: CancelFlag,
}

struct ModelMissing {
    msg: String,
    profile: Option<String>,
}

impl Core {
    fn state(&self) -> State {
        if self.finalizing {
            State::Finalizing
        } else if self.error.is_some() {
            State::Error
        } else if self.loads_inflight > 0 || self.session_loading.is_some() {
            State::Loading
        } else if self.recording.is_some() {
            State::Listening
        } else {
            State::Idle
        }
    }

    fn is_cached(&self, path: &Path) -> bool {
        self.cached_models.iter().any(|(p, _)| p == path)
    }

    fn has_profile_models(&self) -> bool {
        self.cfg.features.profiles && self.cfg.profiles.iter().any(|p| !p.model.trim().is_empty())
    }

    fn sync_cache(&mut self, paths: Vec<PathBuf>, touched: Option<&Path>, now: Instant) {
        let mut next = Vec::with_capacity(paths.len());
        for p in paths {
            let ts = if touched == Some(p.as_path()) { now } else { self.cached_models.iter().find(|(old, _)| old == &p).map_or(now, |(_, t)| *t) };
            next.push((p, ts));
        }
        self.cached_models = next;
    }

    fn touch_cached(&mut self, path: &Path, now: Instant) {
        if let Some((_, ts)) = self.cached_models.iter_mut().find(|(p, _)| p == path) {
            *ts = now;
        }
    }

    fn emit(&mut self, ev: &Event) {
        let line: Arc<str> = format!("{}\n", ev.to_json()).into();
        // Langsame oder tote Subscriber fliegen raus, der Kern blockiert nie
        self.subs.retain(|sub| match sub.lines.try_send(line.clone()) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                warn!("dropping slow subscriber {}", sub.id);
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        });
    }

    fn publish_state(&mut self) {
        let s = self.state();
        if s != self.last_state {
            self.last_state = s;
            self.emit(&Event::State { state: s });
        }
    }

    /// Läuft gerade eine Sitzung (Zuhören oder Finalisieren)? Dann wird eine neue Konfiguration aufgeschoben.
    fn busy(&self) -> bool {
        self.recording.is_some() || self.finalizing
    }

    /// Nächste Frist für Aufnahmelimit bzw. Entladen des Modells.
    fn main_deadline(&self) -> Option<Instant> {
        if self.finalizing {
            return None;
        }
        if self.recording.is_some() {
            let started = self.started?;
            return (self.cfg.max_listen_s > 0).then(|| started + Duration::from_secs(self.cfg.max_listen_s));
        }
        if self.cfg.idle_unload_s == 0 || self.loads_inflight > 0 || self.session_loading.is_some() || self.cuda_retry_inflight {
            return None;
        }
        let oldest = self.cached_models.iter().map(|(_, t)| *t).min()?;
        Some(oldest + Duration::from_secs(self.cfg.idle_unload_s))
    }

    /// Next time to probe CUDA recovery in the background while idle (R2-M1 / 55-S1).
    fn cuda_retry_deadline(&self) -> Option<Instant> {
        if self.busy() || self.loads_inflight > 0 || self.session_loading.is_some() || self.cuda_retry_inflight {
            return None;
        }
        // Respect MAX_GPU_ENGINES = 1: never load a second GPU engine concurrently if a GPU model is already cached.
        if self.cached_models.iter().any(|(p, _)| {
            #[cfg(feature = "onnx")]
            if crate::models::is_parakeet_path(p) {
                return crate::engine::using_cuda(p);
            }
            self.backend.uses_gpu(&self.cfg.with_model(&p.display().to_string()))
        }) {
            return None;
        }
        self.runtime_gpu_failure.as_ref().map(|f| f.next_retry_at)
    }

    fn join_cuda_retry_thread(&mut self) {
        if let Some(h) = self.cuda_retry_thread.take() {
            let _ = h.join();
        }
    }

    fn reset_cuda_retry(&mut self) {
        self.runtime_gpu_failure = None;
        self.cuda_retry_gen += 1;
        self.cuda_retry_inflight = false;
        self.pending_cuda_recovery = None;
    }

    fn install_cuda_recovery(&mut self, rec: PendingCudaRecovery) {
        let _ = self.work.send(Work::InstallCudaRecovery { gen: rec.gen, path: rec.path, uses_gpu: rec.uses_gpu, session: rec.session, status: rec.status });
    }

    /// Spawns a dedicated background thread to probe CUDA recovery off the worker thread (55-S1) and outside the
    /// engine cache so failed probes never stall dictations or evict cached fallback/profile engines (55-S3).
    fn start_cuda_retry(&mut self) {
        let Some(prev) = self.runtime_gpu_failure.clone() else { return };
        let res = resolve_global(self.backend.as_ref(), &self.cfg, None);
        if res.status.as_ref().is_some_and(|st| st.fallback) {
            self.reset_cuda_retry();
            self.runtime_engine_status = res.status;
            let _ = self.work.send(Work::ClearGpuFailure);
            return;
        }
        if self.is_cached(&res.path) {
            self.reset_cuda_retry();
            if res.problem.is_none() {
                self.runtime_engine_status = res.status;
            }
            let _ = self.work.send(Work::ClearGpuFailure);
            return;
        }
        if let Some(problem) = res.problem {
            // 55-M3: configured model or VAD is missing/unavailable (not a CUDA failure) — stop retrying and surface it.
            warn!("speech engine: background CUDA retry stopped because configured model is unavailable ({problem})");
            self.reset_cuda_retry();
            self.runtime_engine_status = res.status;
            let _ = self.work.send(Work::ClearGpuFailure);
            return;
        }

        self.join_cuda_retry_thread();
        self.cuda_retry_inflight = true;
        let gen = self.cuda_retry_gen;
        let backend = self.backend.clone();
        let tx = self.tx.clone();
        let load_cfg = res.cfg;
        let path = res.path;
        let uses_gpu = res.uses_gpu;
        let status = res.status;
        let prev_failures = prev.failures;
        let prev_detail = prev.detail.clone();

        let handle = std::thread::Builder::new().name("dictate-cuda-retry".into()).spawn(move || {
            let t = Instant::now();
            let outcome = match catch_unwind(AssertUnwindSafe(|| backend.load(&load_cfg))) {
                Ok(Ok(session)) => CudaProbeOutcome::Recovered { path, uses_gpu, session, status, elapsed_ms: t.elapsed().as_millis() },
                Ok(Err(e)) => {
                    if let Some(failure) = crate::engine::cuda_failure(&e) {
                        let failures = prev_failures.saturating_add(1);
                        let delay = gpu_retry_delay(backend.gpu_retry_after(), failures);
                        let detail = failure.to_string();
                        debug!("speech engine: background CUDA retry #{failures} failed (next retry in {} ms): {e:#}", delay.as_millis());
                        CudaProbeOutcome::CudaFailed(RuntimeGpuFailure { detail, next_retry_at: Instant::now() + delay, failures })
                    } else {
                        // 55-M3: non-CUDA error (e.g. corrupt ModelFileError) — end silent backoff and surface it.
                        let detail = format!("cannot load model: {e:#}");
                        warn!("speech engine: background CUDA retry stopped ({detail})");
                        CudaProbeOutcome::NonCudaFailed {
                            status: crate::engine::EngineStatus {
                                engine: "Unavailable".into(),
                                fallback: false,
                                cuda_unavailable: false,
                                reason: detail,
                                model: path.display().to_string(),
                            },
                        }
                    }
                }
                Err(p) => {
                    let failures = prev_failures.saturating_add(1);
                    let delay = gpu_retry_delay(backend.gpu_retry_after(), failures);
                    warn!("speech engine: background CUDA retry panicked: {}", panic_text(p.as_ref()));
                    CudaProbeOutcome::CudaFailed(RuntimeGpuFailure { detail: prev_detail, next_retry_at: Instant::now() + delay, failures })
                }
            };
            let _ = tx.send(Msg::CudaProbeFinished { gen, outcome });
        });
        match handle {
            Ok(h) => self.cuda_retry_thread = Some(h),
            Err(e) => {
                self.cuda_retry_inflight = false;
                warn!("speech engine: cannot spawn CUDA retry thread: {e}");
                let failures = prev.failures.saturating_add(1);
                let delay = gpu_retry_delay(self.backend.gpu_retry_after(), failures);
                self.runtime_gpu_failure = Some(RuntimeGpuFailure { detail: prev.detail, next_retry_at: Instant::now() + delay, failures });
            }
        }
    }

    /// Nächste Frist des Kerns: die der Sitzung bzw. des Leerlaufs oder das Ende der Pegelmessung.
    fn deadline(&self) -> Option<Instant> {
        let a = match (self.main_deadline(), self.meter.as_ref().map(|m| m.expires)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let a = match (a, self.standing_retry.filter(|_| self.cfg.features.preroll && !self.busy())) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let a = match (a, self.cuda_retry_deadline()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Some(a.map_or(self.next_history_sweep, |a| a.min(self.next_history_sweep)))
    }

    fn run(&mut self) {
        self.sync_standing();
        loop {
            let msg = match self.deadline() {
                Some(d) => match self.rx.recv_timeout(d.saturating_duration_since(Instant::now())) {
                    Ok(m) => m,
                    Err(RecvTimeoutError::Timeout) => {
                        let now = Instant::now();
                        if self.next_history_sweep <= now {
                            self.sweep_history();
                        }
                        if self.meter.as_ref().is_some_and(|m| m.expires <= now) {
                            debug!("meter timed out");
                            self.meter_off();
                        }
                        self.sync_standing();
                        if self.main_deadline().is_some_and(|d| d <= now) {
                            if self.recording.is_some() {
                                // Aufnahmelimit erreicht: wie `stop`, der Text wird finalisiert und gesendet
                                info!("listening for {} s, stopping automatically", self.cfg.max_listen_s);
                                self.end_listening(false);
                            } else {
                                let max_idle = Duration::from_secs(self.cfg.idle_unload_s);
                                let mut expired = Vec::new();
                                self.cached_models.retain(|(p, t)| {
                                    if now.saturating_duration_since(*t) >= max_idle {
                                        expired.push(p.clone());
                                        false
                                    } else {
                                        true
                                    }
                                });
                                if !expired.is_empty() {
                                    info!("idle for {} s, unloading {} model(s)", self.cfg.idle_unload_s, expired.len());
                                    if self.cached_models.is_empty() {
                                        self.reset_cuda_retry();
                                        self.runtime_engine_status = None;
                                        let _ = self.work.send(Work::Unload);
                                    } else {
                                        let _ = self.work.send(Work::UnloadIdle(expired));
                                    }
                                }
                            }
                        }
                        if self.cuda_retry_deadline().is_some_and(|d| d <= now) {
                            self.start_cuda_retry();
                        }
                        self.publish_state();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match self.rx.recv() {
                    Ok(m) => m,
                    Err(_) => break,
                },
            };
            if self.handle(msg) {
                break;
            }
            self.after_message();
            self.publish_state();
        }
        self.shutdown();
    }

    /// Nach jeder Nachricht: aufgeschobene Konfiguration übernehmen, wenn keine Sitzung mehr läuft, und die
    /// Messaufnahme dem Zustand anpassen.
    fn after_message(&mut self) {
        if !self.busy() {
            if let Some(cfg) = self.pending.take() {
                self.apply(cfg);
            }
            if self.loads_inflight == 0 {
                if let Some(rec) = self.pending_cuda_recovery.take() {
                    if rec.gen == self.cuda_retry_gen {
                        self.install_cuda_recovery(rec);
                    }
                }
            }
        }
        self.sync_meter();
        self.sync_standing();
    }

    fn shutdown(&mut self) {
        // Stop waiting for the optional rewrite. The worker still finishes local processing.
        self.ai_cancel.store(true, Ordering::Relaxed);
        self.meter = None;
        self.recording = None;
        self.standing = None;
        self.pending_cuda_recovery = None;
        self.join_cuda_retry_thread();
        let _ = self.work.send(Work::Quit);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        // Finish precedes Quit on the worker queue. After the join, deliver its result
        // without applying deferred settings or starting the next recording.
        if self.finalizing {
            if let Some(Msg::Final(f)) = self.rx.try_iter().find(|msg| matches!(msg, Msg::Final(_))) {
                self.publish_final(f);
            }
        }
        // The socket writers run on detached threads. Close all queues before
        // waiting for them to flush, with one shared socket timeout for slow readers.
        let deadline = Instant::now() + SOCKET_WRITE_TIMEOUT;
        let writers: Vec<_> = self.subs.drain(..).map(|sub| sub.drained).collect();
        for writer in writers {
            let _ = writer.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        }
    }

    /// Schickt einen `Load`-Auftrag an den Engine-Thread.
    fn request_load(&mut self) {
        self.load_seq += 1;
        let _ = self.work.send(Work::Load(self.load_seq));
        self.loads_inflight += 1;
    }

    fn global_resolution(&self) -> GlobalResolution {
        resolve_global(self.backend.as_ref(), &self.cfg, active_gpu_failure(&self.runtime_gpu_failure))
    }

    fn start_listening(&mut self, app: CaptureApp) -> std::result::Result<(), ModelMissing> {
        self.error = None;
        let next_gen = self.rec_gen + 1;
        let mut loading_now = false;
        let rec_model;
        if !self.has_profile_models() {
            // Default path (same as `main`): validate and queue `Work::Load` before `Work::Begin` so a cold
            // `window_start` starts loading immediately without waiting for the focus IPC reply.
            rec_model = RecModel::Global;
            let global = self.global_resolution();
            if !self.is_cached(&global.path) {
                if let Some(problem) = global.problem {
                    return Err(ModelMissing { msg: format!("{problem}{}", protocol::OPENING_MODEL_SETTINGS), profile: None });
                }
                if self.loads_inflight == 0 {
                    self.request_load();
                }
            }
        } else {
            match &app {
                CaptureApp::Known(a) => {
                    let target = ModelTarget::for_app(&self.cfg, Some(a.as_str()));
                    if target.profile.is_some() {
                        rec_model = RecModel::Profile;
                        if !self.is_cached(&target.path) {
                            let target_cfg = target.config(&self.cfg);
                            if let Some(problem) = resolve_profile_problem(self.backend.as_ref(), &target_cfg) {
                                return Err(ModelMissing { msg: target.missing_message(&problem), profile: target.profile });
                            }
                            loading_now = true;
                        }
                    } else {
                        rec_model = RecModel::Global;
                        let global = self.global_resolution();
                        if !self.is_cached(&global.path) {
                            if let Some(problem) = global.problem {
                                return Err(ModelMissing { msg: format!("{problem}{}", protocol::OPENING_MODEL_SETTINGS), profile: None });
                            }
                            if self.loads_inflight == 0 {
                                loading_now = true;
                            }
                        }
                    }
                }
                CaptureApp::Unknown => {
                    rec_model = RecModel::Global;
                    let global = self.global_resolution();
                    if !self.is_cached(&global.path) {
                        if let Some(problem) = global.problem {
                            return Err(ModelMissing { msg: format!("{problem}{}", protocol::OPENING_MODEL_SETTINGS), profile: None });
                        }
                        if self.loads_inflight == 0 {
                            loading_now = true;
                        }
                    }
                }
                CaptureApp::Pending(_) => {
                    rec_model = RecModel::Pending;
                    if self.cached_models.is_empty() && self.loads_inflight == 0 {
                        loading_now = true;
                    }
                }
            }
        }
        self.rec_gen = next_gen;
        self.rec_model = rec_model;
        self.pending_global_load_err = None;
        let gen = self.rec_gen;
        if loading_now {
            self.session_loading = Some(gen);
        }
        debug!(target: "dictate_capture", stage = "start_listening", gen);
        let tx = self.tx.clone();
        let mut meter = LevelMeter::default();
        let pending_load = (self.loads_inflight > 0).then_some(self.load_seq);
        // The capture adapter of this recording: it holds the audio until the engine thread has the model ready and
        // started the core session, then feeds the session (`live::Feed`)
        let feed = Feed::new(gen, self.tx.clone());
        self.feed = Some(feed.clone());
        let _ = self.work.send(Work::Begin { gen, app, pending_load, feed: feed.clone() });
        let head = feed.clone();
        let sink: crate::audio::Sink = Box::new(move |c: Capture| match c {
            Capture::Block(b) => {
                if let Some(l) = meter.push(&b) {
                    let _ = tx.send(Msg::Level(gen, l));
                }
                feed.push(b);
            }
            Capture::Opened(d) => {
                let _ = tx.send(Msg::AudioOpened(gen, d));
            }
            Capture::Failed(e) => {
                let _ = tx.send(Msg::AudioFailed(gen, e));
            }
            // Eine laufende Aufnahme geht auf der neuen Standardquelle weiter (wie ohne Vorlauf-Puffer); es gibt nichts zu tun
            Capture::SourceChanged => {}
        });
        self.started = Some(Instant::now());
        // Mit Vorlauf-Puffer läuft der Dauerstream weiter: sein Ring geht vor die Aufnahme (hinter `Begin`), danach
        // kommen die Blöcke wie sonst. Lebt der Strom nicht (Fehler, noch kein Block, letzter Block zu alt), öffnet der
        // Daemon wie bei ausgeschaltetem Puffer frisch und ersetzt den Dauerstream nach der Sitzung.
        let sink = match self.standing.as_ref() {
            Some(standing) => match standing.go_live(move |pre| head.push(pre), sink) {
                Ok(guard) => {
                    self.recording = Some(Box::new(guard) as Box<dyn Send>);
                    None
                }
                Err(sink) => Some(sink),
            },
            None => Some(sink),
        };
        if let Some(sink) = sink {
            // Erst die Diktat-Aufnahme öffnen, dann erst die Messaufnahme schließen (`sync_meter`): die Messung darf
            // den Start nie verzögern oder stören. Während des Zuhörens kommen die Pegel aus der Aufnahme. Mit
            // Vorlauf-Puffer öffnet der Rückfall mit geprüfter Quelle: ein Server, der die gewählte Quelle nicht kennt
            // oder den Stream verschiebt, legt einen gewöhnlichen Stream still auf ein anderes Mikrofon
            // (`pulse_capture`); der Rückfall scheitert dann mit einem Fehler, statt dorthin aufzunehmen.
            self.recording =
                Some(if self.cfg.features.preroll { self.audio.open_pinned(&self.cfg.source, sink) } else { self.audio.open(&self.cfg.source, sink) });
            if let Some(stale) = self.standing.take() {
                warn!("preroll: the always-open stream is not delivering audio, opening the microphone now and replacing it afterwards");
                self.standing_retry = None;
                drop(stale);
            }
        }
        self.sync_meter();
        Ok(())
    }

    /// Hält den Dauerstream des Vorlauf-Puffers im Soll: offen genau bei `features.preroll` und auf der gewählten Quelle,
    /// nie während einer Aufnahme (dort läuft er als deren Aufnahme). Nach einem Fehler öffnet er mit wachsender Wartezeit
    /// neu, ohne Fehlerzustand: ohne Dauerstream öffnet der Tastendruck das Mikrofon wie bei ausgeschaltetem Puffer.
    ///
    /// **Aus und Quelle gelten, sobald die Aufnahme zu Ende ist**, nicht erst nach dem Finalisieren: eine gespeicherte, aber
    /// aufgeschobene Konfiguration (`pending`) entscheidet dann über das Schließen, damit der Stream nicht weiter mithört,
    /// während die Erkennung noch rechnet. Neu geöffnet wird erst nach der Sitzung.
    fn sync_standing(&mut self) {
        if self.recording.is_some() {
            return;
        }
        let target = self.pending.as_ref().unwrap_or(&self.cfg);
        let (want, source) = (target.features.preroll, target.source.clone());
        if !want {
            self.standing = None;
            self.standing_retry = None;
            self.standing_up_since = None;
            return;
        }
        if self.standing.as_ref().is_some_and(|s| s.source() != source) {
            self.standing = None;
        }
        if self.busy() {
            return;
        }
        if self.standing.is_some() || self.standing_retry.is_some_and(|t| t > Instant::now()) {
            return;
        }
        self.standing_retry = None;
        self.standing_up_since = None;
        self.standing_gen += 1;
        let gen = self.standing_gen;
        let tx = self.tx.clone();
        debug!("preroll: opening the always-open stream");
        self.standing = Some(Standing::open(&*self.audio, &self.cfg.source, move |e| {
            let _ = tx.send(match e {
                StandingEvent::Opened => Msg::StandingOpened(gen),
                StandingEvent::Failed(e) => Msg::StandingFailed(gen, e),
            });
        }));
    }

    /// Der Dauerstream ist beendet: schließen und nach der Wartezeit neu öffnen.
    fn standing_failed(&mut self, e: &str) {
        let initial = self.timings.preroll_retry;
        if self.standing_up_since.is_some_and(|t| t.elapsed() >= Duration::from_millis(PREROLL_HEALTHY_MS)) {
            self.standing_backoff = initial;
        }
        let wait = self.standing_backoff.max(initial);
        // Nur der erste Fehler einer Reihe ist eine Warnung, die Wiederholungen füllen das Log nicht
        if wait == initial {
            warn!("preroll: the always-open microphone stream failed, retrying in {} ms: {e}", wait.as_millis());
        } else {
            debug!("preroll: the always-open microphone stream is still unavailable, retrying in {} ms: {e}", wait.as_millis());
        }
        self.standing_backoff = (wait * 2).min(Duration::from_millis(PREROLL_RETRY_MAX_MS).max(initial));
        self.standing_retry = Some(Instant::now() + wait);
        self.standing_up_since = None;
        self.standing = None;
    }

    /// Beendet die Aufnahme und schickt `Finish` oder `Cancel` an den Engine-Thread.
    fn end_listening(&mut self, cancel: bool) {
        // Drop waits at most 500 ms for the audio thread; after that it is detached, and the capture adapter drops its
        // blocks (the audio held while a model loads still reaches the session)
        self.recording = None;
        if let Some(feed) = self.feed.take() {
            feed.stop_intake();
        }
        self.finalizing = true;
        self.cancel_req = cancel;
        self.ai_cancel.store(false, Ordering::Relaxed);
        let _ = self.work.send(if cancel { Work::Cancel } else { Work::Finish });
    }

    fn command(&mut self, cmd: Cmd, app: CaptureApp) -> Reply {
        match cmd {
            Cmd::Status => Reply::ok(self.state()),
            Cmd::Shutdown => Reply::ok(self.state()),
            Cmd::Toggle => {
                if self.recording.is_some() || self.pending_start {
                    self.command(Cmd::Stop, CaptureApp::Unknown)
                } else {
                    self.command(Cmd::Start, app)
                }
            }
            Cmd::Start => {
                if self.finalizing {
                    // Nach dem final-Event nahtlos neu starten
                    self.pending_start = true;
                    self.pending_app = app;
                    self.pending_window = self.next_window;
                } else if self.recording.is_none() {
                    if let Err(ModelMissing { msg, profile }) = self.start_listening(app) {
                        let mut r = Reply::err(msg).with("model_missing", json!(true));
                        if let Some(p) = profile {
                            r = r.with("profile", json!(p));
                        }
                        return r;
                    }
                    self.rec_window = self.next_window;
                }
                Reply::ok(self.state_after_start())
            }
            Cmd::Stop | Cmd::Cancel => {
                let cancel = cmd == Cmd::Cancel;
                self.pending_start = false;
                self.pending_app = CaptureApp::Unknown;
                if self.recording.is_some() {
                    self.end_listening(cancel);
                } else if self.finalizing && cancel {
                    self.cancel_req = true;
                    // läuft gerade ein KI-Aufruf, muss der Engine-Thread nicht bis zum Timeout warten
                    self.ai_cancel.store(true, Ordering::Relaxed);
                }
                Reply::ok(self.state_after_start())
            }
        }
    }

    fn state_after_start(&self) -> State {
        self.state()
    }

    // --- Konfiguration -------------------------------------------------------------------------------------

    /// Die Konfiguration, die der User zuletzt gespeichert hat (auch wenn sie wegen einer Sitzung noch wartet).
    fn desired(&self) -> &Config {
        self.pending.as_ref().unwrap_or(&self.cfg)
    }

    fn get_config(&self) -> Reply {
        let desired = self.desired();
        // Show saved settings immediately, but the device stays with the current recording.
        let res = resolve_global(self.backend.as_ref(), &self.cfg, active_gpu_failure(&self.runtime_gpu_failure));
        let engine_status = match (&self.runtime_engine_status, &res.status) {
            // If a startup/runtime CUDA-unavailable status was recorded without Parakeet,
            // installing Parakeet on disk lets live resolution supersede it without a restart.
            // Keep non-CUDA load failures (e.g. corrupt ModelFileError) visible until reload.
            // A missing fallback names the configured Whisper model. If the fallback itself
            // failed to load, its files being present is no evidence of recovery.
            (Some(rt), Some(live)) if rt.engine == "Unavailable" && rt.cuda_unavailable && live.engine != "Unavailable" && rt.model != live.model => {
                Some(live.clone())
            }
            (Some(rt), _) => Some(rt.clone()),
            (None, live) => live.clone(),
        };
        let mut data = json!({
            "config": desired.to_json(),
            "path": self.config_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            "schema": SCHEMA,
            "model_ready": res.problem.is_none(),
        });
        if let Some(hint) = res.overlay_hint {
            data["model_hint"] = json!(hint);
        }
        if let Some(why) = &desired.ai.off {
            data["ai_off"] = json!(why);
        }
        if let Some(status) = engine_status {
            if status.engine == "Unavailable" && res.problem.is_none() {
                data["model_ready"] = json!(false);
                data["model_hint"] = json!("Speech model could not be loaded");
            }
            #[cfg(feature = "onnx")]
            let status = if self.cfg.parakeet_device == "cuda" && crate::models::is_parakeet_path(&self.cfg.model_path()) && status.engine != "Unavailable" {
                let mut status = status;
                self.backend.parakeet_status(&mut status);
                status
            } else {
                status
            };
            data["engine"] = json!(status);
            if desired.parakeet_device != self.cfg.parakeet_device || desired.model != self.cfg.model {
                data["engine"]["pending"] = json!(true);
            }
            #[cfg(feature = "onnx")]
            if status.engine == "Parakeet (CPU)" && (self.cfg.parakeet_device != "cuda" || !crate::models::is_parakeet_path(&self.cfg.model_path())) {
                let label = crate::engine::encoder_status(Path::new(&status.model));
                data["engine"]["reason"] = json!(format!("{} {label}", status.reason));
            }
        }
        #[cfg(feature = "onnx")]
        if let Some(upgrade) = &self.encoder_upgrade {
            let status = upgrade.status();
            if !status.is_null() {
                data["parakeet_upgrade"] = status;
            }
        }
        Reply::data(data)
    }

    fn config_error(e: &anyhow::Error) -> Reply {
        match e.downcast_ref::<crate::config::ConfigError>() {
            Some(ce) => Reply::field_err(ce.to_string(), ce.field.clone()),
            None => Reply::err(format!("{e:#}")),
        }
    }

    /// The refusal of a `reload` or, with `save`, of a `set_config` while the file that the settings came from is gone. Without
    /// the old `config.toml` a save is no loss: it writes all settings in effect.
    fn lost_source(&self, save: bool) -> Option<Reply> {
        let (source, path) = (self.source.as_ref()?, self.config_path.as_ref()?);
        let gone = std::fs::metadata(source).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        let way = match source == path {
            false => "Nothing read or saved. Put it back",
            true if save || crate::config::ConfigSet::of(path).dictation_file() != *path => return None,
            true => "The settings stay in effect. Put it back, save them in the settings window",
        };
        // after a restart the same rule as for every program: a file that a program has written is missed, not replaced
        let set = crate::config::ConfigSet::of(path);
        let restart = match set.dictation_is_lost() {
            Some(lock) => format!("or delete {} too and restart dictation to use {} again, with its old values", lock.display(), path.display()),
            None => "or restart dictation to start from the files that are there".into(),
        };
        gone.then(|| Reply::err(format!("{} is gone. {way}, {restart}", source.display())))
    }

    /// The refusal of a `set_config` whose `field` has changed since the client read it. The settings in effect hold the other change, so
    /// Revert in the window shows it. `read`: the file has just been read for that, with this answer of `reload`.
    fn changed_twice(&self, field: String, read: Option<&Reply>) -> Reply {
        let place = self.config_path.as_ref().map_or_else(|| "dictation".into(), |p| crate::config::ConfigSet::of(p).home_of(&field));
        let twice = crate::config::ChangedTwice { file: place, field };
        let read = match read {
            None => "",
            // `install` keeps the new settings until the session has ended
            Some(r) if r.extra.get("deferred") == Some(&Value::Bool(true)) => " The file takes effect after this dictation.",
            Some(_) => " The file is in effect now.",
        };
        let way = "Note your changes, then press Revert: it shows the new value and drops everything that you have not saved yet. Make your changes there";
        Reply::field_err(format!("{}: {twice}.{read} {way}", twice.field), twice.field)
    }

    /// `known`: the sections of `patch` as the client had read them ([`Request::SetConfig`]).
    fn set_config(&mut self, patch: Value, known: Option<Value>) -> Reply {
        if let Some(refusal) = self.lost_source(true) {
            return refusal;
        }
        // Schlüssel der obersten Ebene ersetzen die bisherigen ganz, fehlende bleiben wie sie sind
        let mut base = self.desired().to_json();
        let (Some(obj), Value::Object(p)) = (base.as_object_mut(), patch) else {
            return Reply::err("config must be an object");
        };
        // Alter Alias `trailing_space` in der Anfrage gilt nur, wenn sie `typing` nicht selbst mitbringt
        let legacy = (!p.contains_key("typing")).then(|| p.get("trailing_space").cloned()).flatten();
        for (k, v) in p {
            if k == "trailing_space" {
                continue;
            }
            let Some(before) = known.as_ref().and_then(|known| known.get(&k)) else {
                obj.insert(k, v);
                continue;
            };
            // only what the client has changed: something else may have changed the section since it read it
            let section = |v: Option<&Value>| Value::Object(v.map(|v| (k.clone(), v.clone())).into_iter().collect());
            match crate::config::merge_changes(&section(Some(before)), &section(Some(&v)), &section(obj.get(&k))) {
                Ok(Value::Object(merged)) => {
                    obj.remove(&k);
                    obj.extend(merged);
                }
                Ok(_) => {}
                Err(field) => return self.changed_twice(field, None),
            }
        }
        if let (Some(v), Some(Value::Object(t))) = (legacy, obj.get_mut("typing")) {
            t.insert("trailing_space".into(), v);
        }
        let mut new = match Config::from_request(base, Some(self.desired()), self.config_path.as_deref()) {
            Ok(c) => c,
            Err(e) => return Reply::field_err(e.to_string(), e.field),
        };
        if let Some(path) = &self.config_path {
            new = match new.save_changes(self.desired(), path) {
                Ok(c) => c,
                Err(e) if e.is::<crate::config::ConfigError>() => return Core::config_error(&e),
                Err(e) if e.is::<crate::config::ChangedTwice>() => {
                    let field = e.downcast_ref::<crate::config::ChangedTwice>().map(|twice| twice.field.clone()).unwrap_or_default();
                    // Only a client that says what it had read can ask again without replacing the other change: for it, the file takes
                    // effect as with every save, and Revert shows what stands there.
                    if known.as_ref().is_some_and(|known| known.get(field.split('.').next().unwrap_or_default()).is_some()) {
                        let read = self.reload();
                        return if read.ok { self.changed_twice(field, Some(&read)) } else { read };
                    }
                    let way =
                        "Restart dictation to use the file as it is (systemctl --user restart dictate), open the settings again and make your change there";
                    return Reply::field_err(format!("{field}: {e}. {way}"), field);
                }
                Err(e) => return Reply::err(format!("cannot write {}: {e:#}", crate::config::ConfigSet::of(path).dictation_file().display())),
            };
        }
        self.source = source_of(self.config_path.as_deref());
        let news = ai_notice(&new).filter(|n| ai_notice(self.desired()) != Some(n)).cloned();
        self.report_ai_off(news);
        self.install(new)
    }

    /// Tells the log and every client that AI is off because its settings are missing.
    fn report_ai_off(&mut self, notice: Option<String>) {
        if let Some(msg) = notice {
            warn!("{msg}");
            self.emit(&Event::Error { msg, model_missing: false, profile: None });
        }
    }

    fn reload(&mut self) -> Reply {
        let Some(path) = self.config_path.clone() else {
            return Reply::err("the daemon runs without a config file");
        };
        if let Some(refusal) = self.lost_source(false) {
            return refusal;
        }
        match Config::load_or_default(&path) {
            Ok(c) => {
                self.source = source_of(Some(&path));
                let off = c.ai.off.clone();
                self.report_ai_off(ai_notice(&c).cloned());
                let reply = self.install(c);
                match off {
                    Some(why) => reply.with("ai_off", json!(why)),
                    None => reply,
                }
            }
            Err(e) => Core::config_error(&e),
        }
    }

    /// Macht `new` zur Konfiguration: sofort, wenn keine Sitzung läuft, sonst nach ihrem Ende. Die Overlay-
    /// Einstellungen gehen in jedem Fall sofort an die Subscriber.
    fn install(&mut self, new: Config) -> Reply {
        let kind = reload_kind(&self.cfg, &new);
        self.publish_overlay(&new.overlay);
        self.publish_terminals(&new.actions.terminal_classes);
        let deferred = self.busy();
        if deferred {
            self.pending = Some(new);
        } else {
            self.pending = None;
            self.apply(new);
        }
        Reply::data(json!({"reload": kind.as_str(), "deferred": deferred}))
    }

    /// Meldet geänderte Terminal-Klassen an alle Subscriber (sofort, wie das Overlay: sie gelten beim Tippen).
    fn publish_terminals(&mut self, classes: &[String]) {
        if classes != self.terminals.as_slice() {
            self.terminals = classes.to_vec();
            let ev = Event::Terminals { classes: self.terminals.clone() };
            self.emit(&ev);
        }
    }

    /// Meldet geänderte Overlay-Einstellungen an alle Subscriber.
    fn publish_overlay(&mut self, o: &OverlayCfg) {
        if *o != self.overlay {
            self.overlay = o.clone();
            let ev = Event::Overlay { overlay: o.clone() };
            self.emit(&ev);
        }
    }

    /// Übernimmt `new` in den laufenden Betrieb (nur ohne Sitzung aufrufen).
    fn apply(&mut self, new: Config) {
        if new == self.cfg {
            return;
        }
        let kind = reload_kind(&self.cfg, &new);
        let source_changed = new.source != self.cfg.source;
        if source_changed || new.features.preroll != self.cfg.features.preroll {
            self.standing_retry = None;
            self.standing_backoff = self.timings.preroll_retry;
        }
        info!("config changed ({})", kind.as_str());
        let history_changed = new.history != self.cfg.history;
        self.cfg = new.clone();
        if history_changed {
            self.sweep_history();
        }
        let _ = self.work.send(Work::Config(Box::new(new)));
        // Vorlauf-Puffer ein-/ausschalten bzw. auf die neue Quelle umstellen (nie in einer Sitzung: `apply` läuft ohne)
        self.sync_standing();
        if kind == ReloadKind::Model {
            self.reset_cuda_retry();
            self.runtime_engine_status = None;
            if !self.cached_models.is_empty() || self.loads_inflight > 0 {
                // Release cached models (RAM and VRAM) first, then reload the effective global model if runnable.
                self.cached_models.clear();
                let _ = self.work.send(Work::Unload);
                if self.global_resolution().problem.is_none() {
                    self.request_load();
                }
            }
        } else {
            let effective_global = self.global_resolution().path;
            let keep = referenced_model_paths(&self.cfg, Some(&effective_global));
            self.cached_models.retain(|(p, _)| keep.iter().any(|k| k == p));
        }
        if source_changed {
            // Messaufnahme auf die neue Quelle umstellen
            if let Some(m) = self.meter.as_mut() {
                m.rec = None;
            }
        }
    }

    // --- Pegelmessung ----------------------------------------------------------------------------------------

    fn meter_request(&mut self, on: bool, owner: Option<u64>) -> Reply {
        if on {
            let expires = Instant::now() + self.timings.meter_timeout;
            match self.meter.as_mut() {
                Some(m) => {
                    m.expires = expires;
                    m.owner = owner;
                }
                None => self.meter = Some(Meter { owner, expires, rec: None }),
            }
            self.sync_meter();
        } else {
            self.meter_off();
        }
        Reply::ok(self.state())
    }

    fn meter_off(&mut self) {
        self.meter = None;
    }

    /// Das Mikrofon für die Messung ist offen, wenn `meter` an ist und keine Sitzung läuft.
    fn sync_meter(&mut self) {
        let want = !self.busy();
        let Some(m) = self.meter.as_mut() else { return };
        if !want {
            m.rec = None;
            return;
        }
        if m.rec.is_some() {
            return;
        }
        self.meter_gen += 1;
        let gen = self.meter_gen;
        let tx = self.tx.clone();
        let mut lm = LevelMeter::default();
        let sink = Box::new(move |c: Capture| match c {
            Capture::Block(b) => {
                if let Some(l) = lm.push(&b) {
                    let _ = tx.send(Msg::MeterLevel(gen, l));
                }
            }
            Capture::Failed(e) => {
                let _ = tx.send(Msg::MeterFailed(gen, e));
            }
            Capture::Opened(_) | Capture::SourceChanged => {}
        });
        m.rec = Some(self.audio.open(&self.cfg.source, sink));
    }

    // --- Verlauf ----------------------------------------------------------------------------------------

    fn publish_final(&mut self, f: FinalMsg) {
        let cancelled = f.cancelled || self.cancel_req;
        self.cancel_req = false;
        let (text, raw, keys) = if cancelled { (String::new(), String::new(), Vec::new()) } else { (f.text, f.raw, f.keys) };
        info!("final: {} chars, audio {} ms, finalize {} ms, cancelled={}", text.chars().count(), f.audio_ms, f.finalize_ms, cancelled);
        debug!("final: raw {} chars, {} keys", raw.chars().count(), keys.len());
        if !cancelled && self.rec_window {
            self.record_final(&text, &raw, &keys, f.app.as_deref());
        } else if !cancelled {
            info!("final belongs to the command palette: not in the history, not counted as typed");
        }
        self.emit(&Event::Final { text, cancelled, audio_ms: f.audio_ms, finalize_ms: f.finalize_ms, raw, keys });
    }

    /// Nach einem getippten Diktat: Länge für „rückgängig“ merken und (bei `features.history`) den Verlauf
    /// schreiben.
    fn record_final(&mut self, text: &str, raw: &str, keys: &[String], app: Option<&str>) {
        {
            let mut last = self.last_typed.lock().unwrap_or_else(|e| e.into_inner());
            if !keys.is_empty() {
                // „rückgängig“ hat das vorige Diktat gelöscht; ein zweites Mal geht nicht
                *last = None;
            } else if !text.is_empty() {
                *last = Some(Typed::new(text, app));
            }
        }
        let typed = text.trim_end_matches(' ');
        if self.cfg.features.history && !typed.trim().is_empty() {
            if let Err(e) = self.history.append(app, raw, typed, self.history_policy(), SystemTime::now()) {
                let msg = format!("cannot write history: {e:#}");
                warn!("{msg}");
                self.emit(&Event::Error { msg, model_missing: false, profile: None });
            }
        }
    }

    fn history_policy(&self) -> Policy {
        Policy { max_entries: self.cfg.history.max_entries, retention_days: self.cfg.history.retention_days }
    }

    /// Kürzt eine vorhandene Verlaufsdatei nach der Aufbewahrung (beim Start, bei geänderter Einstellung und stündlich).
    /// Das gilt auch bei ausgeschaltetem Verlauf: was einmal gespeichert wurde, bleibt nicht länger als `retention_days`.
    /// Legt nie eine Datei an; Fehler stehen ohne Inhalt im Log.
    fn sweep_history(&mut self) {
        self.next_history_sweep = Instant::now() + History::SWEEP_EVERY;
        if let Err(e) = self.history.prune(self.history_policy(), SystemTime::now()) {
            warn!("cannot trim the history: {e:#}");
        }
    }

    fn history_clear(&mut self) -> Reply {
        match self.history.clear() {
            Ok(()) => Reply::data(json!({})),
            Err(e) => Reply::err(format!("{e:#}")),
        }
    }

    fn request(&mut self, req: Request, owner: Option<u64>) -> Reply {
        match req {
            Request::Cmd(c) => self.command(c, CaptureApp::Unknown),
            Request::Start { app } => self.command(Cmd::Start, CaptureApp::Known(app)),
            Request::Toggle { app } => self.command(Cmd::Toggle, CaptureApp::Known(app)),
            Request::PaletteVoice { toggle, app } => {
                self.next_window = false;
                let r = self.command(if toggle { Cmd::Toggle } else { Cmd::Start }, app.map_or(CaptureApp::Unknown, CaptureApp::Known));
                self.next_window = true;
                r
            }
            Request::GetConfig => self.get_config(),
            Request::SetConfig { config, base } => self.set_config(config, base),
            Request::Reload => self.reload(),
            Request::History { limit, query } => {
                if !self.cfg.features.history {
                    return Reply::data(json!({"entries": []}));
                }
                match self.history.entries(&query, limit, self.history_policy(), SystemTime::now()) {
                    Ok(entries) => Reply::data(json!({"entries": entries})),
                    Err(e) => Reply::err(format!("{e:#}")),
                }
            }
            Request::HistoryDelete { id } => match self.history.delete(&id) {
                Ok(found) => Reply::data(json!({"deleted": found})),
                Err(e) => Reply::err(format!("{e:#}")),
            },
            Request::HistoryClear => self.history_clear(),
            Request::Meter { on } => self.meter_request(on, owner),
            // Diese Anfragen beantwortet die Verbindung selbst, ohne den Kern
            Request::Subscribe
            | Request::WindowCapture { .. }
            | Request::ListSources
            | Request::ListModels
            | Request::AiModels
            | Request::AiTest { .. }
            | Request::Commands
            | Request::ActGrab { .. }
            | Request::ActRun { .. }
            | Request::ActCancel { .. }
            | Request::ActResult { .. }
            | Request::ActClear
            | Request::PalResolve { .. }
            | Request::PalAsk { .. }
            | Request::PalChosen { .. }
            | Request::PalSourcesRefresh
            | Request::PalFrecencyClear
            | Request::DiagPlan { .. }
            | Request::DiagUnits
            | Request::DiagCollect { .. }
            | Request::DiagPreview { .. }
            | Request::DiagCheck { .. }
            | Request::DiagSend { .. }
            | Request::DiagCopy { .. }
            | Request::DiagCancel { .. }
            | Request::DiagClear
            | Request::DiagBootHint => Reply::err("internal: wrong handler"),
        }
    }

    /// Whether anything uses AI: dictation as it runs, or a tool whose switch stands in the files. A daemon without a file has
    /// only its own settings.
    fn uses_ai(&self) -> bool {
        let c = self.desired();
        c.features.ai
            || match &self.config_path {
                Some(p) => !crate::config::ConfigSet::of(p).ai_users(None).is_empty(),
                None => c.features.actions || c.diagnose.enabled,
            }
    }

    /// `true` = Kern beenden
    fn handle(&mut self, msg: Msg) -> bool {
        match msg {
            Msg::Quit => return true,
            Msg::AiCfg(tx) => {
                let _ = tx.send((self.desired().ai.clone(), self.uses_ai()));
            }
            Msg::WindowCapture { toggle, focus, reply } => {
                debug!(target: "dictate_capture", stage = "daemon_dispatch");
                let focus_pending = self.recording.is_none();
                let r = self.command(if toggle { Cmd::Toggle } else { Cmd::Start }, CaptureApp::Pending(focus));
                let _ = reply.send(r.with("focus_pending", json!(focus_pending)));
            }
            Msg::Req(req, owner, reply) => {
                if capture_request(&req) {
                    debug!(target: "dictate_capture", stage = "daemon_dispatch");
                }
                let shutdown = req == Request::Cmd(Cmd::Shutdown);
                let r = self.request(req, owner);
                let _ = reply.send(r);
                if shutdown {
                    return true;
                }
            }
            Msg::Subscribe(sub) => {
                let state: Arc<str> = format!("{}\n", Event::State { state: self.state() }.to_json()).into();
                let overlay: Arc<str> = format!("{}\n", Event::Overlay { overlay: self.overlay.clone() }.to_json()).into();
                let terminals: Arc<str> = format!("{}\n", Event::Terminals { classes: self.terminals.clone() }.to_json()).into();
                if sub.lines.try_send(state).is_ok() && sub.lines.try_send(overlay).is_ok() && sub.lines.try_send(terminals).is_ok() {
                    self.subs.push(sub);
                }
            }
            Msg::Unsub(id) => {
                self.subs.retain(|sub| sub.id != id);
                if self.meter.as_ref().is_some_and(|m| m.owner == Some(id)) {
                    self.meter_off();
                }
            }
            Msg::Level(gen, l) => {
                if gen == self.rec_gen && self.state() == State::Listening {
                    self.emit(&Event::Level { db: l.db, speech: l.speech });
                }
            }
            Msg::MeterLevel(gen, l) => {
                if gen == self.meter_gen && !self.busy() && self.meter.is_some() {
                    self.emit(&Event::Level { db: l.db, speech: l.speech });
                }
            }
            Msg::MeterFailed(gen, e) => {
                if gen == self.meter_gen && self.meter.is_some() {
                    self.meter_off();
                    self.emit(&Event::Error { msg: e, model_missing: false, profile: None });
                }
            }
            Msg::AudioOpened(gen, d) => {
                if gen == self.rec_gen {
                    let since = self.started.map(|t| t.elapsed().as_millis()).unwrap_or(0);
                    debug!("audio open: first block after {} ms ({} ms since start)", d.as_millis(), since);
                }
            }
            Msg::StandingOpened(gen) => {
                if gen == self.standing_gen && self.standing.is_some() {
                    self.standing_up_since = Some(Instant::now());
                }
            }
            Msg::StandingFailed(gen, e) => {
                if gen == self.standing_gen && self.standing.is_some() {
                    self.standing_failed(&e);
                }
            }
            Msg::AudioCut(gen, e) => {
                if gen == self.rec_gen && self.recording.is_some() {
                    warn!("{e}");
                    // The state does not become `error`: the session ends at the gap and its text is typed, so the
                    // dictation worked up to the cut. The client hears of the cut through the event only.
                    // No service-level test covers this arm: the re-check of block 6 found the path not reachable in
                    // practice, and the test harness cannot fill the session queue deterministically.
                    self.emit(&Event::Error { msg: e, model_missing: false, profile: None });
                    // the session already ends at the gap; stopping types its text
                    self.end_listening(false);
                }
            }
            Msg::AudioFailed(gen, e) => {
                if gen == self.rec_gen && self.recording.is_some() {
                    self.recording = None;
                    self.error = Some(e.clone());
                    // Sitzung verwerfen, ohne ein final zu verlangen
                    let _ = self.work.send(Work::Cancel);
                    self.finalizing = true;
                    self.cancel_req = true;
                    self.emit(&Event::Error { msg: e, model_missing: false, profile: None });
                }
            }
            Msg::Loaded { result, cache, engine_status, runtime_gpu_failure } => {
                self.loads_inflight = self.loads_inflight.saturating_sub(1);
                if let Some(st) = engine_status {
                    self.runtime_engine_status = Some(st);
                }
                if let Some(val) = runtime_gpu_failure {
                    self.runtime_gpu_failure = val;
                }
                match result {
                    Ok(path) => {
                        self.sync_cache(cache, Some(&path), Instant::now());
                    }
                    Err((e, model_missing)) => {
                        warn!("{e}");
                        self.sync_cache(cache, None, Instant::now());
                        if self.busy() {
                            match self.rec_model {
                                RecModel::Global => {
                                    if self.recording.is_some() {
                                        self.recording = None;
                                        self.session_loading = None;
                                        self.pending_start = false;
                                        self.pending_app = CaptureApp::Unknown;
                                        let _ = self.work.send(Work::Cancel);
                                        self.finalizing = true;
                                        self.cancel_req = true;
                                    } else if self.finalizing {
                                        self.cancel_req = true;
                                    }
                                    if !model_missing {
                                        self.error = Some(e.clone());
                                    }
                                    self.emit(&Event::Error { msg: e, model_missing, profile: None });
                                }
                                RecModel::Profile => {
                                    // Keep the running profile dictation alive; surface a distinct non-blocking notice (51-M2).
                                    self.emit(&Event::Error { msg: format_global_load_during_profile(&e), model_missing: false, profile: None });
                                }
                                RecModel::Pending => {
                                    // Focus has not resolved yet: defer until SessionReady (profile) or SessionModelFailed (global/profile).
                                    self.pending_global_load_err = Some((e, model_missing));
                                }
                            }
                        } else {
                            // 52-M1 / R2-M3: outside a dictation session (startup preload / background reload), send
                            // `model_missing: false` with a distinct non-dictation prefix so Settings does not open
                            // on its own and the overlay never displays "Dictation error: …".
                            let notice_msg = format_background_load_error(&e);
                            if !model_missing {
                                self.error = Some(notice_msg.clone());
                            }
                            self.emit(&Event::Error { msg: notice_msg, model_missing: false, profile: None });
                        }
                    }
                }
            }
            Msg::CudaProbeFinished { gen, outcome } => {
                self.join_cuda_retry_thread();
                if gen != self.cuda_retry_gen {
                    return false;
                }
                match outcome {
                    CudaProbeOutcome::CudaFailed(record) => {
                        self.cuda_retry_inflight = false;
                        self.runtime_gpu_failure = Some(record.clone());
                        let _ = self.work.send(Work::UpdateGpuFailure(Some(record)));
                    }
                    CudaProbeOutcome::NonCudaFailed { status } => {
                        self.reset_cuda_retry();
                        self.runtime_engine_status = Some(status);
                        let _ = self.work.send(Work::ClearGpuFailure);
                    }
                    CudaProbeOutcome::Recovered { path, uses_gpu, session, status, elapsed_ms } => {
                        match &status {
                            Some(st) => info!("speech engine: {} (CUDA recovered, loaded in {} ms)", st.engine, elapsed_ms),
                            None => info!("model loaded in {} ms (CUDA recovered)", elapsed_ms),
                        }
                        let rec = PendingCudaRecovery { gen, path, uses_gpu, session, status };
                        if self.busy() || self.loads_inflight > 0 {
                            self.pending_cuda_recovery = Some(rec);
                        } else {
                            self.install_cuda_recovery(rec);
                        }
                    }
                }
            }
            Msg::CudaRecoveryInstalled { gen, path, cache, engine_status } => {
                if gen != self.cuda_retry_gen {
                    return false;
                }
                self.cuda_retry_inflight = false;
                self.runtime_gpu_failure = None;
                self.sync_cache(cache, Some(&path), Instant::now());
                if let Some(st) = engine_status {
                    self.runtime_engine_status = Some(st);
                }
            }
            Msg::SessionLoading(gen) => {
                if gen == self.rec_gen && self.recording.is_some() {
                    self.session_loading = Some(gen);
                }
            }
            Msg::SessionReady { gen, used, cache, engine_status, runtime_gpu_failure } => {
                self.sync_cache(cache, Some(&used), Instant::now());
                if let Some(st) = engine_status {
                    self.runtime_engine_status = Some(st);
                }
                if let Some(val) = runtime_gpu_failure {
                    self.runtime_gpu_failure = val;
                }
                if self.session_loading == Some(gen) {
                    self.session_loading = None;
                }
                if gen == self.rec_gen {
                    if let Some((err, _model_missing)) = self.pending_global_load_err.take() {
                        // Session resolved to a working profile model; report a distinct non-blocking notice (51-M2).
                        self.emit(&Event::Error { msg: format_global_load_during_profile(&err), model_missing: false, profile: None });
                    }
                }
            }
            Msg::SessionModelFailed { gen, msg, model_missing, profile, cache, engine_status, runtime_gpu_failure } => {
                self.sync_cache(cache, None, Instant::now());
                if let Some(st) = engine_status {
                    self.runtime_engine_status = Some(st);
                }
                if let Some(val) = runtime_gpu_failure {
                    self.runtime_gpu_failure = val;
                }
                if self.session_loading == Some(gen) {
                    self.session_loading = None;
                }
                if gen == self.rec_gen {
                    let deferred_global = self.pending_global_load_err.take();
                    let suppress = self.cancel_req;
                    if !suppress {
                        warn!("{msg}");
                    }
                    if self.recording.is_some() {
                        self.recording = None;
                        self.pending_start = false;
                        self.pending_app = CaptureApp::Unknown;
                        let _ = self.work.send(Work::Cancel);
                        self.finalizing = true;
                        self.cancel_req = true;
                    } else if self.finalizing {
                        self.cancel_req = true;
                    }
                    if profile.is_none() && !model_missing && !suppress {
                        self.error = Some(msg.clone());
                    }
                    if !suppress {
                        let is_profile = profile.is_some();
                        self.emit(&Event::Error { msg, model_missing, profile });
                        // 51-M3: if focus resolved to a failing profile while a global load failure was deferred,
                        // surface the deferred global error too instead of dropping it silently.
                        if is_profile {
                            if let Some((global_err, global_missing)) = deferred_global {
                                let global_notice = global_err.trim_end_matches(protocol::OPENING_MODEL_SETTINGS).to_string();
                                if !global_missing {
                                    self.error = Some(global_notice.clone());
                                }
                                self.emit(&Event::Error { msg: global_notice, model_missing: false, profile: None });
                            }
                        }
                    }
                }
            }
            Msg::Partial(p) => {
                if self.recording.is_some() && !self.finalizing {
                    // Nie der Text, auch nicht mit DICTATE_DEBUG: nur die Zeichenzahlen
                    debug!("partial: {} + {} chars", p.stable.chars().count(), p.tail.chars().count());
                    self.emit(&Event::Partial { stable: p.stable, tail: p.tail });
                }
            }
            Msg::Discarded(path) => {
                self.cached_models.retain(|(cached, _)| cached != &path);
                if self.runtime_engine_status.as_ref().is_some_and(|status| model_cache_key(PathBuf::from(&status.model)) == path) {
                    self.runtime_engine_status = None;
                }
            }
            Msg::Final(f) => {
                self.finalizing = false;
                self.rec_model = RecModel::Global;
                self.pending_global_load_err = None;
                if let Some(path) = f.model_path.as_deref() {
                    self.touch_cached(path, Instant::now());
                }
                if self.session_loading == Some(self.rec_gen) {
                    self.session_loading = None;
                }
                self.publish_final(f);
                // Aufgeschobene Konfiguration gilt, bevor eine nahtlos folgende Sitzung startet
                if let Some(cfg) = self.pending.take() {
                    self.apply(cfg);
                }
                if std::mem::take(&mut self.pending_start) {
                    let app = std::mem::take(&mut self.pending_app);
                    match self.start_listening(app) {
                        Ok(()) => self.rec_window = self.pending_window,
                        Err(ModelMissing { msg, profile }) => self.emit(&Event::Error { msg, model_missing: true, profile }),
                    }
                }
            }
            Msg::Error(e) => {
                warn!("{e}");
                self.emit(&Event::Error { msg: e, model_missing: false, profile: None });
            }
            Msg::EngineFailed(e) => {
                if self.recording.is_some() {
                    self.recording = None;
                    self.error = Some(e.clone());
                    self.pending_start = false;
                    warn!("{e}");
                    let _ = self.work.send(Work::Cancel);
                    self.finalizing = true;
                    self.cancel_req = true;
                    self.emit(&Event::Error { msg: e, model_missing: false, profile: None });
                }
            }
            Msg::Panicked(e) => {
                warn!("{e}");
                self.cached_models.clear();
                self.loads_inflight = 0;
                self.session_loading = None;
                self.rec_model = RecModel::Global;
                self.pending_global_load_err = None;
                self.reset_cuda_retry();
                self.runtime_engine_status = None;
                self.recording = None;
                self.error = Some(e.clone());
                self.emit(&Event::Error { msg: e, model_missing: false, profile: None });
            }
        }
        false
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Socket

/// The directory of the socket, also of a bare file name (`.`): created with mode 0700, or an existing one that this user
/// owns and nobody else may enter ([`protocol::peer::private_dir`]; a directory that another user created first, or an
/// open one such as `/tmp`, is an error and never used).
fn ensure_dir(path: &Path) -> Result<()> {
    protocol::peer::private_dir(protocol::peer::parent_dir(path)).map_err(|e| anyhow!(e))
}

fn write_line(s: &mut UnixStream, line: &str) -> std::io::Result<()> {
    s.write_all(line.as_bytes())?;
    s.write_all(b"\n")?;
    s.flush()
}

/// Längste Anfragezeile (außer `set_config`); die Palette hält ihre kleinen Anfragen an dieselbe Grenze
/// (`dictate_palette::server::MAX_SMALL_LINE`, `tests/daemon_palette.rs` prüft beide)
pub const MAX_LINE: usize = 64 * 1024;
/// Längste `set_config`-Zeile (Vokabular und Modi können groß werden)
const MAX_SET_CONFIG_LINE: usize = 1024 * 1024;
/// Längste `act_grab`-Zeile: `actions.max_chars` (höchstens 30000 Zeichen) mit bis zu 4 Byte je Zeichen und
/// JSON-Maskierung; die inhaltliche Grenze prüft der Befehl selbst
const MAX_ACT_GRAB_LINE: usize = 256 * 1024;

enum Line {
    Eof,
    Text(String),
    /// Länger als erlaubt: der Rest der Zeile ist ungelesen, die Verbindung muss schließen
    TooLarge,
}

/// Liest eine Zeile mit Längenbegrenzung ([`MAX_SET_CONFIG_LINE`]; ob mehr als [`MAX_LINE`] zulässig ist, entscheidet
/// [`check_size`] nach dem Parsen).
fn read_limited_line(r: &mut BufReader<UnixStream>) -> std::io::Result<Line> {
    let mut buf = String::new();
    let n = r.by_ref().take(MAX_SET_CONFIG_LINE as u64 + 1).read_line(&mut buf)?;
    if n == 0 {
        return Ok(Line::Eof);
    }
    if !buf.ends_with('\n') && n > MAX_SET_CONFIG_LINE {
        dictate_guard::wipe(&mut buf);
        return Ok(Line::TooLarge);
    }
    let t = buf.trim();
    if t.len() == buf.len() {
        return Ok(Line::Text(buf));
    }
    // die Zeile kann eine Markierung sein (`act_grab`): den ungekürzten Puffer nicht unüberschrieben freigeben
    let mut out = String::with_capacity(t.len());
    out.push_str(t);
    dictate_guard::wipe(&mut buf);
    Ok(Line::Text(out))
}

/// Zeilen über [`MAX_LINE`] sind nur für `set_config`, `act_grab` (bis [`MAX_ACT_GRAB_LINE`]), `pal_resolve` und
/// `pal_ask` (bis [`MAX_PAL_RESOLVE_LINE`]) zulässig.
fn check_size(line: &str, req: &Request) -> bool {
    line.len() <= MAX_LINE
        || matches!(req, Request::SetConfig { .. })
        || (matches!(req, Request::ActGrab { .. }) && line.len() <= MAX_ACT_GRAB_LINE)
        || (matches!(req, Request::PalResolve { .. } | Request::PalAsk { .. }) && line.len() <= protocol::MAX_PAL_RESOLVE_LINE)
}

fn too_large() -> String {
    Reply::err("request too large").to_line()
}

/// Führt eine Anfrage aus. Was keinen Kernzustand braucht (Quellen, Modelle), beantwortet die Verbindung selbst,
/// damit der Kern nie auf Pulse oder die Platte wartet.
/// `lines` öffnet bei Bedarf einen Schreiber auf dieselbe Verbindung für Zwischenzeilen vor der Antwort (die `delta`-Zeilen
/// von `act_run`, der Fortschritt von `diag_collect`), `peer` eine Kopie der Verbindung, an der `pal_ask` und die
/// Weiterleitungen bemerken, dass der Client aufgelegt hat.
#[allow(clippy::too_many_arguments)]
fn execute(
    req: Request,
    owner: Option<u64>,
    core: &Sender<Msg>,
    audio: &dyn AudioSource,
    tools: &Tools,
    lines: &dyn Fn() -> Option<LineOut>,
    peer: &dyn Fn() -> Option<UnixStream>,
) -> Reply {
    match req {
        Request::ListSources => match audio.list_sources() {
            Ok(v) => Reply::data(json!({"sources": v})),
            Err(e) => Reply::err(e),
        },
        Request::ListModels => Reply::data(crate::models::list_json()),
        Request::Commands => Reply::data(json!({"commands": crate::pipeline::commands_table()})),
        // Forwarded to dictate-text (phase 1, block 8; transition release, plan section 2.4): the call runs on this
        // connection, the core only hands over the settings for the waiting time
        Request::AiModels => match ai_cfg(core) {
            Err(r) => r,
            Ok((cfg, _)) => {
                forward_text(&tools.text, &json!({"cmd": "ai_models"}), Duration::from_millis(cfg.timeout_ms.max(10_000)) + crate::text_tool::GRACE, peer)
            }
        },
        Request::AiTest { mode, text: mut input } => match ai_cfg(core) {
            Err(r) => r,
            // an older settings window sends the test whatever the switches say
            Ok((_, false)) => {
                dictate_guard::wipe(&mut input);
                Reply::err(crate::config::AI_OFF)
            }
            Ok((cfg, true)) => {
                let wait = crate::text_tool::rewrite_wait(&cfg, &mode);
                let mut req = json!({"cmd": "ai_test", "mode": mode, "text": input});
                let r = forward_text(&tools.text, &req, wait, peer);
                if let Some(Value::String(t)) = req.get_mut("text") {
                    dictate_guard::wipe(t);
                }
                r
            }
        },
        // Forwarded to dictate-actions (phase 1, block 9; transition release, plan section 2.4), line by line with the
        // `delta` lines of a streamed answer
        req @ (Request::ActGrab { .. } | Request::ActRun { .. } | Request::ActCancel { .. } | Request::ActResult { .. } | Request::ActClear) => {
            forward_actions(&tools.actions, &req, lines, peer, |_| {})
        }
        // Forwarded to dictate-palette (phase 1, block 10b-2; transition release, plan section 2.4): the call runs on this
        // connection, nothing of the request reaches a log
        req @ (Request::PalResolve { .. } | Request::PalAsk { .. } | Request::PalChosen { .. } | Request::PalSourcesRefresh | Request::PalFrecencyClear) => {
            forward_palette(&tools.palette, &req, peer, |_| {})
        }
        // Forwarded to dictate-diagnose (phase 1, block 11a; transition release, plan section 2.4), with the `progress`
        // lines of a collection; the daemon starts no probe and sees no more of a report than the line it passes on
        req @ (Request::DiagPlan { .. }
        | Request::DiagUnits
        | Request::DiagCollect { .. }
        | Request::DiagPreview { .. }
        | Request::DiagCheck { .. }
        | Request::DiagSend { .. }
        | Request::DiagCopy { .. }
        | Request::DiagCancel { .. }
        | Request::DiagClear
        | Request::DiagBootHint) => forward_diagnose(&tools.diagnose, &req, lines, peer, |_| {}),
        Request::Subscribe => Reply::err("already subscribed"),
        Request::WindowCapture { .. } => Reply::err("window capture needs its own connection"),
        req => {
            let (rtx, rrx) = mpsc::channel();
            if capture_request(&req) {
                debug!(target: "dictate_capture", stage = "daemon_ipc");
            }
            if core.send(Msg::Req(req, owner, rtx)).is_err() {
                return Reply::err("daemon is shutting down");
            }
            rrx.recv().unwrap_or_else(|_| Reply::err("daemon is shutting down"))
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Forwards to the separate programs

/// Schreibt eine Zeile (ohne `\n`) auf die Verbindung einer Anfrage, vor deren Antwort
type LineOut = Box<dyn FnMut(&str) -> std::io::Result<()> + Send>;

fn ai_cfg(core: &Sender<Msg>) -> Result<(crate::config::AiCfg, bool), Reply> {
    let (tx, rx) = mpsc::channel();
    if core.send(Msg::AiCfg(tx)).is_err() {
        return Err(Reply::err("daemon is shutting down"));
    }
    rx.recv().map_err(|_| Reply::err("daemon is shutting down"))
}

/// Sends a forwarded request to `dictate-text` and turns its reply into the daemon's reply: the fields of an answer, or
/// its error; a missing, refused or silent program gives the fixed text of [`crate::text_tool::Failure::message`]. If the
/// client hangs up meanwhile, the connection to the program is closed and the program cancels its call.
fn forward_text(target: &crate::text_tool::Target, req: &Value, wait: Duration, peer: &dyn Fn() -> Option<UnixStream>) -> Reply {
    let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
    let _watch = peer().and_then(|s| Watch::start(Some(s), cancel.clone(), None));
    match target.request(req, wait, Some(&cancel)) {
        Ok(v) => Reply::data(v),
        Err(e) => Reply::err(crate::text_tool::message(&e)),
    }
}

/// Sends a forwarded `act_*` request to `dictate-actions` and answers with its reply unchanged; the `delta` lines before the
/// reply of `act_run` go to the client as they come, through `lines` (on a subscriber connection between the events). A
/// missing, refused or silent program gives the fixed text of [`crate::actions_tool`]. If the client hangs up meanwhile,
/// the connection to the program is closed and the program cancels its call. The request and the relayed lines may hold
/// the selection or the answer: they are wiped after use.
fn forward_actions(
    target: &crate::tool::Target,
    req: &Request,
    lines: &dyn Fn() -> Option<LineOut>,
    peer: &dyn Fn() -> Option<UnixStream>,
    then: impl FnOnce(&Value),
) -> Reply {
    let wait = if matches!(req, Request::ActRun { .. }) { crate::actions_tool::RUN_WAIT } else { crate::actions_tool::WAIT };
    let Some(value) = crate::actions_tool::request_value(req) else { return Reply::err("internal: the request has no JSON form") };
    forward_value(&crate::actions_tool::TOOL, target, value, wait, Some((Intermediate::Delta, lines)), peer, then)
}

/// Sends a forwarded `pal_*` request to `dictate-palette` and answers with its reply unchanged. A missing, refused or
/// silent program gives the fixed text of [`crate::palette_tool`]. If the client hangs up meanwhile (a panel closed during
/// `pal_ask`), the connection to the program is closed and the program cancels its call. Input and context are wiped after
/// use, and nothing of them is logged.
fn forward_palette(target: &crate::tool::Target, req: &Request, peer: &dyn Fn() -> Option<UnixStream>, then: impl FnOnce(&Value)) -> Reply {
    let Some(value) = crate::palette_tool::request_value(req) else { return Reply::err("internal: the request has no JSON form") };
    forward_value(&crate::palette_tool::TOOL, target, value, crate::palette_tool::wait_for(req), None, peer, then)
}

/// Sends a forwarded `diag_*` request to `dictate-diagnose` and answers with its reply unchanged; the `progress` lines before
/// the reply of `diag_collect` and `diag_check` go to the client as they come. A missing, refused or silent program gives the
/// fixed text of [`crate::diagnose_tool`]. If the client hangs up meanwhile (a panel closed during a collection), the
/// connection to the program is closed and the program ends its probes. Requests and reports are wiped after use, and nothing
/// of them is logged.
fn forward_diagnose(
    target: &crate::tool::Target,
    req: &Request,
    lines: &dyn Fn() -> Option<LineOut>,
    peer: &dyn Fn() -> Option<UnixStream>,
    then: impl FnOnce(&Value),
) -> Reply {
    use crate::diagnose_tool as tool;
    let Some(value) = tool::request_value(req) else { return Reply::err("internal: the request has no JSON form") };
    forward_value(&tool::TOOL, target, value, tool::wait_for(req), tool::lines_of(req).map(|kind| (kind, lines)), peer, then)
}

/// The one forward of the programs (`lines`: the shape of the intermediate lines and their writer, for the requests that have
/// some; the palette never does, so it has none, review of 10b-2, N3): `value` is handed over and wiped when the call ends on every path
/// ([`crate::tool::Target::exchange_owned`]). `then` sees the wiped value afterwards (the tests look at it; the callers in
/// `execute` pass nothing).
fn forward_value(
    tool: &crate::tool::Tool,
    target: &crate::tool::Target,
    value: Value,
    wait: Duration,
    lines: Option<(Intermediate, &dyn Fn() -> Option<LineOut>)>,
    peer: &dyn Fn() -> Option<UnixStream>,
    then: impl FnOnce(&Value),
) -> Reply {
    let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
    let _watch = peer().and_then(|s| Watch::start(Some(s), cancel.clone(), None));
    let mut out = lines.and_then(|(_, open)| open());
    let mut relay = |l: &str| out.as_mut().is_none_or(|o| o(l).is_ok());
    // Without `lines` there is no relay: an intermediate line is the reply (and no reply: `ok` is missing, so `ok: false`)
    let relay: Option<Relay<'_>> = match lines {
        Some((kind, _)) => Some((kind, &mut relay)),
        None => None,
    };
    match target.exchange_owned(value, wait, Some(&cancel), relay, then) {
        Ok(reply) => tool_reply(reply),
        Err(e) => Reply::err(tool.message(&e)),
    }
}

/// The reply object of a program as the daemon's reply: `ok`, `error` and every other field as they came.
fn tool_reply(v: Value) -> Reply {
    let Value::Object(mut m) = v else { return Reply::err("internal: the answer of the program is no JSON object") };
    let ok = m.remove("ok") == Some(Value::Bool(true));
    let error = m.remove("error");
    let mut r =
        if ok { Reply::data(json!({})) } else { Reply::err(error.as_ref().and_then(Value::as_str).unwrap_or("the program answered without an error text")) };
    for (k, val) in m {
        r = r.with(&k, val);
    }
    r
}

/// Own connection: the opening reply precedes the app ID, so slow focus IPC cannot hold up Pulse.
fn window_capture(toggle: bool, reader: &mut BufReader<UnixStream>, out: &mut UnixStream, core: &Sender<Msg>) {
    debug!(target: "dictate_capture", stage = "daemon_ipc");
    let (focus_tx, focus) = mpsc::channel();
    let (reply, rx) = mpsc::channel();
    if core.send(Msg::WindowCapture { toggle, focus, reply }).is_err() {
        return;
    }
    let Ok(reply) = rx.recv() else { return };
    if write_line(out, &reply.to_line()).is_err() || !reply.ok || reply.extra.get("focus_pending") != Some(&Value::Bool(true)) {
        return;
    }
    // An abandoned or malformed connection resolves to the default profile.
    if reader.get_ref().set_read_timeout(Some(Duration::from_secs(2))).is_ok() {
        let mut line = String::new();
        if reader.take(MAX_LINE as u64).read_line(&mut line).is_ok() && line.ends_with('\n') {
            let app = serde_json::from_str::<Option<String>>(&line).ok().flatten();
            let _ = focus_tx.send(app.map(|app| app.trim().to_owned()).filter(|app| !app.is_empty()));
        }
    }
}

const SOCKET_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

#[allow(clippy::too_many_arguments)]
fn handle_conn(stream: UnixStream, core: Sender<Msg>, ids: Arc<AtomicU64>, audio: Arc<dyn AudioSource>, tools: Arc<Tools>) {
    let Ok(mut out) = stream.try_clone() else { return };
    let _ = out.set_write_timeout(Some(SOCKET_WRITE_TIMEOUT));
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = match read_limited_line(&mut reader) {
            Ok(Line::Text(l)) => l,
            Ok(Line::TooLarge) => {
                let _ = write_line(&mut out, &too_large());
                return;
            }
            _ => return,
        };
        if line.is_empty() {
            continue;
        }
        let parsed = Request::parse(&line);
        let fits = parsed.as_ref().map_or(true, |req| check_size(&line, req));
        // Zeilen können Markierungen enthalten (`act_grab`), Antworten Ergebnisse (`act_run`, `act_result`)
        dictate_guard::wipe(&mut line);
        let reply = match parsed {
            Err(e) => Reply::err(e),
            Ok(_) if !fits => {
                let _ = write_line(&mut out, &too_large());
                return;
            }
            Ok(Request::WindowCapture { toggle }) => {
                window_capture(toggle, &mut reader, &mut out, &core);
                return;
            }
            Ok(Request::Subscribe) => {
                subscribe(reader, out, core, ids.fetch_add(1, Ordering::Relaxed), audio, tools);
                return;
            }
            Ok(req) => {
                let lines = || -> Option<LineOut> {
                    let mut s = out.try_clone().ok()?;
                    Some(Box::new(move |l: &str| write_line(&mut s, l)))
                };
                let peer = || out.try_clone().ok();
                execute(req, None, &core, audio.as_ref(), &tools, &lines, &peer)
            }
        };
        let mut text = reply.to_line();
        let written = write_line(&mut out, &text);
        dictate_guard::wipe(&mut text);
        if written.is_err() {
            return;
        }
    }
}

/// Subscriber-Verbindung: Events laufen über den Schreib-Thread, Anfragen auf derselben Verbindung werden
/// weiter beantwortet (die Antwortzeile steht zwischen den Events). `meter` gehört dieser Verbindung: schließt
/// sie, endet die Pegelmessung.
#[allow(clippy::too_many_arguments)]
fn subscribe(mut reader: BufReader<UnixStream>, out: UnixStream, core: Sender<Msg>, id: u64, audio: Arc<dyn AudioSource>, tools: Arc<Tools>) {
    let (stx, srx) = mpsc::sync_channel::<Arc<str>>(256);
    let (done, drained) = mpsc::channel();
    if core.send(Msg::Subscribe(Subscriber { id, lines: stx, drained })).is_err() {
        return;
    }
    let out = Arc::new(Mutex::new(out));
    // Schreib-Thread: endet, wenn der Kern den Sender fallen lässt (Shutdown, langsamer Client) oder das Schreiben scheitert
    let wout = out.clone();
    std::thread::Builder::new()
        .name("dictate-sub".into())
        .spawn(move || {
            while let Ok(line) = srx.recv() {
                let Ok(mut o) = wout.lock() else { break };
                if o.write_all(line.as_bytes()).and_then(|_| o.flush()).is_err() {
                    break;
                }
            }
            if let Ok(o) = wout.lock() {
                let _ = o.shutdown(std::net::Shutdown::Both);
            }
            let _ = done.send(());
        })
        .expect("Subscriber-Thread starten");
    // Lesen bis EOF/Fehler (das Schließen durch den Schreib-Thread weckt uns ebenfalls)
    loop {
        let mut line = match read_limited_line(&mut reader) {
            Ok(Line::Text(l)) => l,
            Ok(Line::TooLarge) => {
                if let Ok(mut o) = out.lock() {
                    let _ = write_line(&mut o, &too_large());
                }
                break;
            }
            _ => break,
        };
        if line.is_empty() {
            continue;
        }
        let parsed = Request::parse(&line);
        let fits = parsed.as_ref().map_or(true, |req| check_size(&line, req));
        dictate_guard::wipe(&mut line);
        let reply = match parsed {
            Err(e) => Reply::err(e),
            Ok(_) if !fits => {
                if let Ok(mut o) = out.lock() {
                    let _ = write_line(&mut o, &too_large());
                }
                break;
            }
            Ok(req) => {
                // über denselben Schreiber wie Events und Antworten, zeilenweise unter der Sperre
                let lines = || -> Option<LineOut> {
                    let o = out.clone();
                    Some(Box::new(move |l: &str| {
                        let mut g = o.lock().map_err(|_| std::io::Error::other("connection writer poisoned"))?;
                        write_line(&mut g, l)
                    }))
                };
                let peer = || out.lock().ok()?.try_clone().ok();
                execute(req, Some(id), &core, audio.as_ref(), &tools, &lines, &peer)
            }
        };
        let Ok(mut o) = out.lock() else { break };
        let mut text = reply.to_line();
        let written = write_line(&mut o, &text);
        dictate_guard::wipe(&mut text);
        if written.is_err() {
            break;
        }
    }
    let _ = core.send(Msg::Unsub(id));
}

/// Daemon mit frei wählbarem Socket und Abhängigkeiten (Tests). Kehrt nach `shutdown` bzw. Signal zurück.
pub fn run_at(cfg: Config, sock: &Path, deps: Deps, handle_signals: bool) -> Result<()> {
    run_at_path(cfg, None, sock, deps, handle_signals)
}

/// Wie `run_at`, mit der Konfigurationsdatei für `set_config` (schreibt dorthin) und `reload` (liest von dort).
/// Ohne Pfad gilt `set_config` nur im Speicher.
pub fn run_at_path(cfg: Config, config_path: Option<PathBuf>, sock: &Path, deps: Deps, handle_signals: bool) -> Result<()> {
    run_at_path_with_timings(cfg, config_path, sock, deps, Timings::default(), handle_signals)
}

/// Wie [`run_at_path`], mit eigenen [`Timings`] (Tests verkürzen die Wartezeiten).
pub fn run_at_path_with_timings(cfg: Config, config_path: Option<PathBuf>, sock: &Path, deps: Deps, timings: Timings, handle_signals: bool) -> Result<()> {
    let tools = Tools::of(config_path.as_deref());
    run_with_tools(cfg, config_path, sock, deps, timings, tools, handle_signals)
}

/// Wie [`run_at_path_with_timings`], with the targets of the separate programs ([`Tools`]): the AI rewriting of a session
/// and the forwarded `ai_models` and `ai_test` go to `dictate-text`, the forwarded `act_*` requests to `dictate-actions`,
/// or nowhere ([`crate::tool::Target::Off`]). The other entry points take [`Tools::of`] the configuration file, read once
/// at start; tests pass sockets of their own.
#[allow(clippy::too_many_arguments)]
pub fn run_with_tools(cfg: Config, config_path: Option<PathBuf>, sock: &Path, deps: Deps, timings: Timings, tools: Tools, handle_signals: bool) -> Result<()> {
    serve(cfg, config_path, sock, deps, timings, tools, Startup::Injected { handle_signals })
}

fn serve(cfg: Config, config_path: Option<PathBuf>, sock: &Path, deps: Deps, timings: Timings, tools: Tools, startup: Startup) -> Result<()> {
    ensure_dir(sock)?;
    // Eine Instanz: Sperrdatei neben dem Socket, lebt so lange wie der Prozess
    let lock_path: PathBuf = sock.with_extension("lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(&lock_path)
        .with_context(|| format!("opening {}", lock_path.display()))?;
    if lock.try_lock().is_err() {
        bail!("another dictate daemon is already running ({})", sock.display());
    }
    // Wir halten die Sperre, ein vorhandener Socket ist also veraltet. Only a socket is removed (review of block 8, N2): a
    // file or a link at the path is an error, never deleted
    match std::fs::symlink_metadata(sock) {
        Ok(m) if m.file_type().is_socket() => {
            info!("removing stale socket {}", sock.display());
            std::fs::remove_file(sock).with_context(|| format!("removing stale socket {}", sock.display()))?;
        }
        Ok(_) => bail!("{} exists and is not a socket; it is not removed", sock.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("reading {}", sock.display())),
    }
    let listener = UnixListener::bind(sock).with_context(|| format!("binding {}", sock.display()))?;
    std::fs::set_permissions(sock, std::fs::Permissions::from_mode(0o600))?;

    #[cfg(feature = "onnx")]
    let encoder_upgrade = startup.upgrade();
    let (tx, rx) = mpsc::channel::<Msg>();
    let (wtx, wrx) = mpsc::channel::<Work>();
    let last_typed: LastTyped = Arc::new(Mutex::new(None));
    let ai_cancel: CancelFlag = Arc::new(AtomicBool::new(false));
    let worker = {
        let (core_tx, backend, cfg, lt, ac, ts) = (tx.clone(), deps.backend.clone(), cfg.clone(), last_typed.clone(), ai_cancel.clone(), tools.text.clone());
        std::thread::Builder::new().name("dictate-engine".into()).spawn(move || worker_main(wrx, core_tx, backend, cfg, lt, ac, ts))?
    };
    // Modell im Hintergrund vorladen, sobald Modell (bzw. E6-Parakeet-Rückfall) und Silero-VAD vorliegen
    let initial = resolve_global(deps.backend.as_ref(), &cfg, None);
    let preload = initial.problem.is_none();
    if let Some(status) = &initial.status {
        if status.fallback || status.cuda_unavailable {
            warn!("startup: {} ({})", status.engine, status.reason);
        } else {
            info!("startup: {} ({})", status.engine, status.reason);
        }
    }
    if preload {
        let _ = wtx.send(Work::Load(1));
    }

    let signals = if matches!(startup, Startup::Production | Startup::Injected { handle_signals: true }) {
        let mut sigs = signal_hook::iterator::Signals::new([signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT])?;
        let qtx = tx.clone();
        let handle = sigs.handle();
        let thread = std::thread::Builder::new().name("dictate-signals".into()).spawn(move || {
            if sigs.forever().next().is_some() {
                let _ = qtx.send(Msg::Quit);
            }
        })?;
        Some((handle, thread))
    } else {
        None
    };

    // Befehlspalette (Block 10b-2): `dictate-palette` hat einen eigenen Zustandsordner (`dictate-palette`, neben dem des
    // Daemons) und sieht den des Daemons nicht. Der Daemon zieht eine alte `frecency.json` (oder eine alte Häufigkeit unter
    // dem Namen `palette.json`, dem der Farbdatei von Noctalia) einmal dorthin und leert die alte Datei; er legt im Ordner
    // der Palette nur an und liest dort nichts (`frecency_migration`). Der Socket ist schon gebunden; ein Fehler hält den
    // Start nicht auf.
    if let Some((old, new)) =
        deps.history.parent().filter(|d| !d.as_os_str().is_empty()).and_then(|d| Some((d, crate::frecency_migration::palette_dir_for(d)?)))
    {
        if let Err(e) = crate::frecency_migration::migrate(old, &new) {
            tracing::warn!("palette: old frecency file not moved: {e:#}");
        }
    }
    let stopping = Arc::new(AtomicBool::new(false));
    let acceptor = {
        let (stopping, core_tx) = (stopping.clone(), tx.clone());
        let ids = Arc::new(AtomicU64::new(1));
        let audio = deps.audio.clone();
        let client_uid = deps.client_uid;
        let tools = Arc::new(tools);
        std::thread::Builder::new().name("dictate-accept".into()).spawn(move || {
            let mut failing = false;
            for conn in listener.incoming() {
                if stopping.load(Ordering::Relaxed) {
                    break;
                }
                let conn = match conn {
                    Ok(conn) => conn,
                    Err(e) => {
                        // one line for a row of errors
                        if !std::mem::replace(&mut failing, true) {
                            warn!("accept: {e}");
                        }
                        // Fehler wie EMFILE nicht in einer Dauerschleife wiederholen
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                };
                failing = false;
                // a client of another user gets only the refusal, before a line of it is read (re-check of block 8)
                if !protocol::peer::accept(&conn, client_uid) {
                    warn!("refused a connection of another user");
                    continue;
                }
                let (core_tx, ids, audio, tools) = (core_tx.clone(), ids.clone(), audio.clone(), tools.clone());
                let handled = std::thread::Builder::new().name("dictate-conn".into()).spawn(move || handle_conn(conn, core_tx, ids, audio, tools));
                if let Err(e) = handled {
                    warn!("no thread for a connection: {e}");
                }
            }
        })?
    };

    let mut core = Core {
        // Only the standalone service manages catalog downloads. Embedded and test
        // daemons with injected dependencies must never access the network.
        #[cfg(feature = "onnx")]
        encoder_upgrade,
        overlay: cfg.overlay.clone(),
        terminals: cfg.actions.terminal_classes.clone(),
        cfg,
        pending: None,
        source: source_of(config_path.as_deref()),
        config_path,
        rx,
        tx,
        work: wtx,
        worker: Some(worker),
        backend: deps.backend,
        audio: deps.audio,
        subs: Vec::new(),
        cached_models: Vec::new(),
        loads_inflight: u32::from(preload),
        load_seq: u64::from(preload),
        session_loading: None,
        rec_model: RecModel::Global,
        pending_global_load_err: None,
        runtime_gpu_failure: None,
        cuda_retry_gen: 0,
        cuda_retry_inflight: false,
        cuda_retry_thread: None,
        pending_cuda_recovery: None,
        runtime_engine_status: initial.status,
        recording: None,
        feed: None,
        standing: None,
        standing_gen: 0,
        standing_up_since: None,
        standing_retry: None,
        standing_backoff: timings.preroll_retry,
        timings,
        rec_gen: 0,
        finalizing: false,
        cancel_req: false,
        pending_start: false,
        pending_app: CaptureApp::Unknown,
        rec_window: true,
        pending_window: true,
        next_window: true,
        error: None,
        last_state: if preload { State::Loading } else { State::Idle },
        started: None,
        meter: None,
        meter_gen: 0,
        history: History::new(deps.history),
        next_history_sweep: Instant::now() + History::SWEEP_EVERY,
        last_typed,
        ai_cancel,
    };
    if let Some(why) = ai_notice(&core.cfg) {
        warn!("{why}");
    }
    info!("daemon ready on {}", sock.display());
    core.sweep_history();
    core.run();
    if let Some((handle, thread)) = signals {
        handle.close();
        let _ = thread.join();
    }

    // Aufräumen: Accept-Thread wecken, Socket entfernen
    stopping.store(true, Ordering::Relaxed);
    let _ = UnixStream::connect(sock);
    let _ = acceptor.join();
    let _ = std::fs::remove_file(sock);
    let _ = std::fs::remove_file(&lock_path);
    drop(lock);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{session_with, Arc, Config, Engine, Mutex, Result};

    /// Review of 10a, N1 (block 10b-2): every caller that forwards a request wipes its own `Value` on both target paths and
    /// on every way out, and a test reads the value after the call.
    mod forwards {
        use super::super::{forward_actions, forward_diagnose, forward_palette, LineOut};
        use crate::protocol::{Request, SessionEnv, Source};
        use crate::tool::{Failure, Target};
        use dictate_guard::SecretText;
        use serde_json::{json, Value};
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::fs::DirBuilderExt;
        use std::os::unix::net::UnixListener;
        use std::path::PathBuf;
        use std::sync::{Arc, Mutex};

        struct Dir(PathBuf);
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        /// A program that answers its first connection with `reply`, and the line it received.
        fn program(tag: &str, reply: &'static str) -> (PathBuf, Dir, std::thread::JoinHandle<String>) {
            let dir = std::env::temp_dir().join(format!("dictate-forward-test-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            let guard = Dir(dir.clone());
            let sock = dir.join("p.sock");
            let l = UnixListener::bind(&sock).unwrap();
            let t = std::thread::spawn(move || {
                let (s, _) = l.accept().unwrap();
                let mut line = String::new();
                BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
                let _ = writeln!(&s, "{reply}");
                line
            });
            (sock, guard, t)
        }

        fn no_lines() -> Option<LineOut> {
            None
        }

        fn no_peer() -> Option<std::os::unix::net::UnixStream> {
            None
        }

        /// The five palette requests with a string in every field the request has
        fn palette_requests() -> Vec<(Request, Value)> {
            let env = SessionEnv {
                path: Some("/geheim/bin".into()),
                desktop: Some("geheim".into()),
                data_dirs: Some("/geheim/share".into()),
                data_home: Some("/geheim/home".into()),
            };
            let ctx = r#"{"windows":[{"id":4,"title":"geheim titel"}],"focus":4}"#;
            vec![
                (
                    Request::PalResolve { input: SecretText::new("geheim eingabe".into()), context: Some(SecretText::new(ctx.into())), env: env.clone() },
                    json!({"cmd": "", "input": "", "context": {"windows": [{"id": 4, "title": ""}], "focus": 4}, "path": "", "desktop": "", "data_dirs": "", "data_home": ""}),
                ),
                (
                    Request::PalAsk { input: SecretText::new("geheim eingabe".into()), context: Some(SecretText::new(ctx.into())), env },
                    json!({"cmd": "", "input": "", "context": {"windows": [{"id": 4, "title": ""}], "focus": 4}, "path": "", "desktop": "", "data_dirs": "", "data_home": ""}),
                ),
                (Request::PalChosen { intent: "launch_app".into(), target_id: "geheim.desktop".into() }, json!({"cmd": "", "intent": "", "target_id": ""})),
                (Request::PalSourcesRefresh, json!({"cmd": ""})),
                (Request::PalFrecencyClear, json!({"cmd": ""})),
            ]
        }

        fn run_palette(target: &Target, req: &Request) -> (crate::protocol::Reply, Option<Value>) {
            let after = Arc::new(Mutex::new(None));
            let seen = after.clone();
            let r = forward_palette(target, req, &no_peer, move |v| *seen.lock().unwrap() = Some(v.clone()));
            let after = after.lock().unwrap().clone();
            (r, after)
        }

        /// Both paths, a reply: the program of the session gets the request with `config`, the caller's own socket gets it
        /// as it is, and in both cases the caller's value holds no string after the call.
        #[test]
        fn the_palette_forward_wipes_its_request_on_both_target_paths() {
            for (i, (req, wiped)) in palette_requests().into_iter().enumerate() {
                for session in [false, true] {
                    let (sock, _dir, t) = program(&format!("pal-{i}-{session}"), r#"{"ok":true}"#);
                    let target = if session { Target::Session { sock, config: PathBuf::from("/tmp/dictate-config.toml") } } else { Target::Socket(sock) };
                    let (r, after) = run_palette(&target, &req);
                    let received: Value = serde_json::from_str(t.join().unwrap().trim()).unwrap();
                    assert!(r.ok, "{req:?}");
                    assert_eq!(received.get("config").is_some(), session, "{i} {session}");
                    assert_eq!(after.expect("then ran"), wiped, "request {i}, session path {session}");
                }
            }
        }

        /// And on the ways out that are no reply: no program, an `ok: false` answer, a target that sends nothing.
        #[test]
        fn the_palette_forward_wipes_its_request_when_the_call_fails() {
            for (i, (req, wiped)) in palette_requests().into_iter().enumerate() {
                for session in [false, true] {
                    let dir = std::env::temp_dir().join(format!("dictate-forward-test-{}-none-{i}-{session}", std::process::id()));
                    let _ = std::fs::remove_dir_all(&dir);
                    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
                    let _guard = Dir(dir.clone());
                    let sock = dir.join("none.sock");
                    let target = if session { Target::Session { sock, config: PathBuf::from("/tmp/dictate-config.toml") } } else { Target::Socket(sock) };
                    let (r, after) = run_palette(&target, &req);
                    assert!(!r.ok);
                    assert_eq!(r.error.as_deref(), Some(crate::palette_tool::MISSING));
                    assert_eq!(after.expect("then ran"), wiped, "missing program, request {i}, session path {session}");

                    let (sock, _d, t) = program(&format!("pal-no-{i}-{session}"), r#"{"ok":false,"error":"nope"}"#);
                    let target = if session { Target::Session { sock, config: PathBuf::from("/tmp/dictate-config.toml") } } else { Target::Socket(sock) };
                    let (r, after) = run_palette(&target, &req);
                    t.join().unwrap();
                    assert!(!r.ok);
                    assert_eq!(after.expect("then ran"), wiped, "refused, request {i}, session path {session}");
                }
                let (r, after) = run_palette(&Target::Off(Failure::Missing), &req);
                assert!(!r.ok);
                assert_eq!(after.expect("then ran"), wiped, "no target, request {i}");
            }
        }

        /// Review of 10b-2, N3: the palette never streams, so the forward passes no relay. A `delta` line of a misbehaving
        /// program is the reply (without `ok`, so `ok: false`) and never reaches the client as a line of its own; the
        /// request is wiped as always.
        #[test]
        fn an_intermediate_line_of_the_palette_is_its_reply_and_ends_as_a_failure() {
            for session in [false, true] {
                let (sock, _dir, t) = program(&format!("pal-delta-{session}"), r#"{"delta":"a piece"}"#);
                let target = if session { Target::Session { sock, config: PathBuf::from("/tmp/dictate-config.toml") } } else { Target::Socket(sock) };
                let req = Request::PalSourcesRefresh;
                let (r, after) = run_palette(&target, &req);
                t.join().unwrap();
                assert!(!r.ok, "session path {session}");
                assert_eq!(r.error.as_deref(), Some("the program answered without an error text"));
                assert_eq!(after.expect("then ran"), json!({"cmd": ""}));
            }
        }

        /// The caller that forwards the text actions wipes its value as well (the line of `req.to_line()` is gone: the
        /// program receives the request as `serde_json` writes the value).
        #[test]
        fn the_actions_forward_wipes_its_request_on_both_target_paths() {
            let req = Request::ActGrab { text: SecretText::new("geheim text".into()), app: Some("geheim-app".into()), source: Source::Clipboard };
            for session in [false, true] {
                let (sock, _dir, t) = program(&format!("act-{session}"), r#"{"ok":true}"#);
                let target = if session { Target::Session { sock, config: PathBuf::from("/tmp/dictate-config.toml") } } else { Target::Socket(sock) };
                let after = Arc::new(Mutex::new(None));
                let seen = after.clone();
                let r = forward_actions(&target, &req, &no_lines, &no_peer, move |v| *seen.lock().unwrap() = Some(v.clone()));
                let received: Value = serde_json::from_str(t.join().unwrap().trim()).unwrap();
                assert!(r.ok);
                assert_eq!(received["text"], "geheim text");
                assert_eq!(after.lock().unwrap().clone().expect("then ran"), json!({"cmd": "", "text": "", "app": "", "source": ""}), "session path {session}");
            }
        }

        /// The diagnosis (block 11a): the user's own words, names of units and containers and the checks are wiped on both
        /// target paths, with a reply and without a program.
        #[test]
        fn the_diagnosis_forward_wipes_its_request_on_both_target_paths() {
            let s = |t: &str| Some(t.to_string());
            let requests = [
                (
                    Request::DiagCollect { profile: "unit".into(), unit: s("geheim.service"), container: s("geheim"), skip: vec![1] },
                    json!({"cmd": "", "profile": "", "unit": "", "container": "", "skip": [1]}),
                ),
                (
                    Request::DiagPreview { id: "3".into(), deselected: Some(vec!["S2".into()]), symptom: Some(SecretText::new("geheim worte".into())) },
                    json!({"cmd": "", "id": "", "deselected": [""], "symptom": ""}),
                ),
                (
                    Request::DiagCheck { id: "3".into(), checks: vec![json!({"probe": "unit_status", "unit": "geheim"})], network: false },
                    json!({"cmd": "", "id": "", "checks": [{"probe": "", "unit": ""}], "network": false}),
                ),
                (Request::DiagSend { id: "3".into(), preview: 2 }, json!({"cmd": "", "id": "", "preview": 2})),
            ];
            for (i, (req, wiped)) in requests.into_iter().enumerate() {
                for (session, running) in [(false, true), (true, true), (false, false), (true, false)] {
                    let (sock, _dir, t) = program(&format!("diag-{i}-{session}-{running}"), r#"{"ok":true}"#);
                    let sock = if running { sock } else { sock.with_file_name("none.sock") };
                    let target = if session { Target::Session { sock, config: PathBuf::from("/tmp/dictate-config.toml") } } else { Target::Socket(sock) };
                    let after = Arc::new(Mutex::new(None));
                    let seen = after.clone();
                    let r = forward_diagnose(&target, &req, &no_lines, &no_peer, move |v| *seen.lock().unwrap() = Some(v.clone()));
                    if running {
                        let received: Value = serde_json::from_str(t.join().unwrap().trim()).unwrap();
                        assert!(r.ok && received.get("config").is_some() == session, "{i} {session}: {r:?}");
                    } else {
                        assert_eq!(r.error.as_deref(), Some(crate::diagnose_tool::MISSING));
                    }
                    assert_eq!(after.lock().unwrap().clone().expect("then ran"), wiped, "request {i}, session {session}, running {running}");
                }
            }
        }

        /// Only `progress` lines reach the client of a collection, and only for the two requests that have some; a line of
        /// another shape ends the request with an error and is not passed on.
        #[test]
        fn the_diagnosis_forward_relays_progress_and_nothing_else() {
            let collect = Request::DiagCollect { profile: "now".into(), unit: None, container: None, skip: vec![] };
            let run = |tag: &str, req: &Request, reply: &'static str| {
                let (sock, _dir, t) = program(tag, reply);
                let got = Arc::new(Mutex::new(Vec::<String>::new()));
                let lines = || -> Option<LineOut> {
                    let got = got.clone();
                    Some(Box::new(move |l: &str| {
                        got.lock().unwrap().push(l.to_string());
                        Ok(())
                    }))
                };
                let r = forward_diagnose(&Target::Socket(sock), req, &lines, &no_peer, |_| {});
                t.join().unwrap();
                let got = got.lock().unwrap().clone();
                (r, got)
            };
            let (r, got) = run("prog-ok", &collect, "{ \"progress\" : {\"n\":1} }\n{\"ok\":true,\"id\":\"1\"}");
            assert!(r.ok && r.extra["id"] == "1", "{r:?}");
            assert_eq!(got, [r#"{"progress":{"n":1}}"#]);
            for (tag, bad) in [
                ("prog-delta", "{\"delta\":\"geheim\"}\n{\"ok\":true}"),
                ("prog-event", "{\"event\":\"final\",\"text\":\"geheim\"}\n{\"ok\":true}"),
                ("prog-more", "{\"progress\":{},\"event\":\"geheim\"}\n{\"ok\":true}"),
            ] {
                let (r, got) = run(tag, &collect, bad);
                assert!(!r.ok && got.is_empty(), "{tag}: {r:?} {got:?}");
                assert_eq!(r.error.as_deref(), Some("dictate-diagnose: the program sent a line that is neither progress nor a reply"));
            }
            let (r, got) = run("prog-none", &Request::DiagClear, "{\"progress\":{\"n\":1}}\n{\"ok\":true}");
            assert!(!r.ok && got.is_empty(), "{r:?} {got:?}");
        }
    }

    #[cfg(feature = "onnx")]
    #[test]
    fn injected_daemon_with_signals_never_starts_an_upgrade() {
        use super::*;
        struct Mock;
        impl Backend for Mock {
            fn problem(&self, _: &Config) -> Option<String> {
                Some("no model".into())
            }
            fn load(&self, _: &Config) -> Result<Box<dyn Session>> {
                unreachable!()
            }
        }
        impl AudioSource for Mock {
            fn open(&self, _: &str, _: crate::audio::Sink) -> Box<dyn Send> {
                unreachable!()
            }
        }
        let dir = crate::test_dir::TestDir::new("mock-upgrade");
        // Let the daemon create its private socket directory regardless of the test runner's umask.
        let sock = dir.join("run/control.sock");
        let deps = Deps { backend: Arc::new(Mock), audio: Arc::new(Mock), history: dir.join("history.jsonl"), client_uid: protocol::peer::own_uid() };
        let path = sock.clone();
        let daemon = std::thread::spawn(move || run_at(Config::default(), &path, deps, true));
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut client = loop {
            let error = match UnixStream::connect(&sock) {
                Ok(stream) => break stream,
                Err(error) => error,
            };
            if daemon.is_finished() {
                daemon.join().unwrap().expect("daemon startup failed");
                panic!("daemon exited before accepting a client");
            }
            assert!(Instant::now() < deadline, "connecting to test daemon: {error}");
            std::thread::sleep(Duration::from_millis(10));
        };
        client.write_all(b"{\"cmd\":\"shutdown\"}\n").unwrap();
        daemon.join().unwrap().unwrap();
        assert_eq!(UPGRADE_CALLS.load(Ordering::Relaxed), 0);
    }

    /// Attrappe: zeichnet Prompts, Sprachen und Aufrufe auf, die sie über den Trait erreichen
    #[derive(Default)]
    struct Seen {
        prompts: Vec<String>,
        languages: Vec<Option<String>>,
        warmups: usize,
    }

    struct FakeEngine {
        caps: crate::engine::Capabilities,
        seen: Arc<Mutex<Seen>>,
    }

    impl Engine for FakeEngine {
        fn capabilities(&self) -> crate::engine::Capabilities {
            self.caps
        }
        fn decode_partial(&mut self, _: &[f32], o: &crate::engine::DecodeOpts) -> Result<Vec<crate::engine::Segment>> {
            let mut s = self.seen.lock().unwrap();
            s.prompts.push(o.prompt.to_string());
            Ok(vec![crate::engine::Segment { text: " hallo".into(), t0_ms: 0, t1_ms: 0, no_speech_prob: 0.0 }])
        }
        fn decode_final(&mut self, pcm: &[f32], o: &crate::engine::DecodeOpts) -> Result<Vec<crate::engine::Segment>> {
            self.decode_partial(pcm, o)
        }
        fn speech_ranges(&mut self, pcm: &[f32]) -> Result<Vec<std::ops::Range<usize>>> {
            if pcm.iter().any(|x| *x != 0.0) {
                Ok(std::iter::once(0..pcm.len()).collect())
            } else {
                Ok(Vec::new())
            }
        }
        fn set_language(&mut self, lang: Option<&str>) {
            self.seen.lock().unwrap().languages.push(lang.map(str::to_string));
        }
        fn warmup(&mut self) -> Result<()> {
            self.seen.lock().unwrap().warmups += 1;
            Ok(())
        }
    }

    fn run_fake(caps: crate::engine::Capabilities) -> (String, Arc<Mutex<Seen>>) {
        let seen = Arc::new(Mutex::new(Seen::default()));
        let cfg = Config { initial_prompt: "Hinweis".into(), ..Config::default() };
        let engine = Box::new(FakeEngine { caps, seen: seen.clone() });
        let mut session = session_with(engine, &cfg).unwrap();
        session.set_language(Some("en"));
        let tone: Vec<f32> = (0..16_000 * 2).map(|i| 0.1 * (i as f32 * 0.2).sin()).collect();
        session.push(&tone);
        let text = session.finish().unwrap();
        (text, seen)
    }

    /// Die echte Session (Streamer + Engine) läuft ohne Modell gegen den Trait und beachtet die Fähigkeiten.
    #[test]
    fn session_runs_against_the_engine_trait_and_respects_capabilities() {
        use crate::engine::Capabilities;
        let full = Capabilities { vocabulary_prompt: true, language_hint: true, preview_window: None, warmup: true };
        let (text, seen) = run_fake(full);
        assert!(text.contains("hallo"), "{text}");
        let s = seen.lock().unwrap();
        assert_eq!(s.warmups, 1);
        assert_eq!(s.languages, [Some("en".to_string())]);
        assert!(s.prompts.iter().any(|p| p.contains("Hinweis")), "{:?}", s.prompts);
        drop(s);

        let bare = Capabilities { vocabulary_prompt: false, language_hint: false, preview_window: None, warmup: false };
        let (text, seen) = run_fake(bare);
        assert!(text.contains("hallo"), "{text}");
        let s = seen.lock().unwrap();
        assert_eq!(s.warmups, 0);
        assert!(s.languages.is_empty());
        assert!(!s.prompts.is_empty() && s.prompts.iter().all(|p| p.is_empty()), "{:?}", s.prompts);
    }

    #[test]
    fn engine_cache_enforces_memory_and_vram_limits_before_loading() {
        use super::{EngineCache, Session, MAX_GPU_ENGINES, MAX_LOADED_ENGINES};
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct TrackedSession {
            gpu: bool,
            live_total: Arc<AtomicUsize>,
            live_gpu: Arc<AtomicUsize>,
            drops: Arc<Mutex<Vec<PathBuf>>>,
            path: PathBuf,
        }
        impl Drop for TrackedSession {
            fn drop(&mut self) {
                self.live_total.fetch_sub(1, Ordering::SeqCst);
                if self.gpu {
                    self.live_gpu.fetch_sub(1, Ordering::SeqCst);
                }
                self.drops.lock().unwrap().push(self.path.clone());
            }
        }
        impl Session for TrackedSession {
            fn push(&mut self, _: &[f32]) {}
            fn due(&self) -> bool {
                false
            }
            fn tick(&mut self) -> Result<Option<crate::stream::Partial>> {
                Ok(None)
            }
            fn finish(&mut self) -> Result<String> {
                Ok(String::new())
            }
            fn reset(&mut self) {}
        }

        let live_total = Arc::new(AtomicUsize::new(0));
        let live_gpu = Arc::new(AtomicUsize::new(0));
        let peak_total = Arc::new(AtomicUsize::new(0));
        let peak_gpu = Arc::new(AtomicUsize::new(0));
        let drops = Arc::new(Mutex::new(Vec::new()));
        let mut cache = EngineCache::new();

        let load_into = |cache: &mut EngineCache, name: &str, gpu: bool| {
            let path = PathBuf::from(name);
            cache.evict_before_load(&path, gpu);
            // Assert invariants BEFORE allocating the new engine.
            assert!(live_total.load(Ordering::SeqCst) < MAX_LOADED_ENGINES);
            if gpu {
                assert!(live_gpu.load(Ordering::SeqCst) < MAX_GPU_ENGINES);
            }
            let total = live_total.fetch_add(1, Ordering::SeqCst) + 1;
            peak_total.fetch_max(total, Ordering::SeqCst);
            if gpu {
                let g = live_gpu.fetch_add(1, Ordering::SeqCst) + 1;
                peak_gpu.fetch_max(g, Ordering::SeqCst);
            }
            cache.insert(
                path.clone(),
                gpu,
                Box::new(TrackedSession { gpu, live_total: live_total.clone(), live_gpu: live_gpu.clone(), drops: drops.clone(), path }),
            );
        };

        // 1. GPU + CPU stay resident together (2 total, 1 GPU).
        load_into(&mut cache, "/m/whisper-a.bin", true);
        load_into(&mut cache, "/m/parakeet-cpu", false);
        assert_eq!(cache.paths(), vec![PathBuf::from("/m/whisper-a.bin"), PathBuf::from("/m/parakeet-cpu")]);
        assert!(drops.lock().unwrap().is_empty());

        // 2. Loading a second GPU model evicts the existing GPU model BEFORE load, keeping the CPU model resident.
        load_into(&mut cache, "/m/whisper-b.bin", true);
        assert_eq!(*drops.lock().unwrap(), vec![PathBuf::from("/m/whisper-a.bin")]);
        assert_eq!(cache.paths(), vec![PathBuf::from("/m/parakeet-cpu"), PathBuf::from("/m/whisper-b.bin")]);

        // 3. Touching parakeet-cpu makes it MRU, so loading another CPU model evicts whisper-b (LRU).
        assert!(cache.touch(&PathBuf::from("/m/parakeet-cpu")).is_some());
        load_into(&mut cache, "/m/parakeet-2", false);
        assert_eq!(*drops.lock().unwrap(), vec![PathBuf::from("/m/whisper-a.bin"), PathBuf::from("/m/whisper-b.bin")]);
        assert_eq!(cache.paths(), vec![PathBuf::from("/m/parakeet-cpu"), PathBuf::from("/m/parakeet-2")]);

        // 4. Peak counts never exceeded limits at any point (including during load).
        assert_eq!(peak_total.load(Ordering::SeqCst), MAX_LOADED_ENGINES);
        assert_eq!(peak_gpu.load(Ordering::SeqCst), MAX_GPU_ENGINES);

        cache.clear();
        assert_eq!(live_total.load(Ordering::SeqCst), 0);
        assert_eq!(live_gpu.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn gpu_retry_delay_backs_off_exponentially_and_caps() {
        use std::time::Duration;
        let base = Duration::from_secs(60);
        assert_eq!(super::gpu_retry_delay(base, 1), Duration::from_secs(60));
        assert_eq!(super::gpu_retry_delay(base, 2), Duration::from_secs(120));
        assert_eq!(super::gpu_retry_delay(base, 3), Duration::from_secs(240));
        assert_eq!(super::gpu_retry_delay(base, 4), Duration::from_secs(480));
        assert_eq!(super::gpu_retry_delay(base, 5), Duration::from_secs(600));
        assert_eq!(super::gpu_retry_delay(base, 20), Duration::from_secs(600));
    }

    #[test]
    fn regression_linked_vocabulary_repair_changes_fingerprint() {
        let dir = crate::test_dir::TestDir::new("linked-vocab");
        let model = dir.join("model");
        let file = dir.join("words");
        std::fs::create_dir(&model).unwrap();
        std::fs::write(&file, "bad").unwrap();
        std::os::unix::fs::symlink(&file, model.join("vocab.txt")).unwrap();
        let before = super::model_fingerprint(&model);
        std::fs::write(&file, "fixed").unwrap();
        assert_ne!(before, super::model_fingerprint(&model));
    }
}
