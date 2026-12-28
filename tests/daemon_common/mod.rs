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

//! Gemeinsame Testhilfen: Mock-Session (ohne GPU), Mock-Audio, Daemon-Harness und Event-Leser.
#![allow(dead_code)]

use anyhow::Result;
use dictate::audio::{AudioSource, Capture};
use dictate::config::Config;
use dictate::daemon::{run_with_tools, Backend, Deps, Session, Timings, Tools};
use dictate::protocol::{Event, State};
use dictate::stream::Partial;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Steuerung und Zähler für die Attrappen.
#[derive(Default)]
pub struct Ctl {
    /// The configuration file of a daemon with one, in place of a new one in its own directory
    pub config_path: Mutex<Option<PathBuf>>,
    pub load_delay_ms: AtomicU64,
    pub load_fail: AtomicBool,
    pub model_missing: AtomicBool,
    pub tick_panic: AtomicBool,
    pub partial_bytes: AtomicUsize,
    pub audio_fail: AtomicBool,
    pub loads: AtomicUsize,
    /// Total `Backend::load` invocations (including failed ones)
    pub load_attempts: AtomicUsize,
    pub unloads: AtomicUsize,
    pub needs_reload: AtomicBool,
    pub opens: AtomicUsize,
    /// Wie viele `open` über `open_pinned` kamen (geprüfte Quelle, Rückfall mit Vorlauf-Puffer)
    pub pinned_opens: AtomicUsize,
    pub live_recordings: AtomicUsize,
    pub resets: AtomicUsize,
    /// `tick` schlägt fehl
    pub tick_fail: AtomicBool,
    /// Der Audio-Thread hängt (wie ein blockierendes `read`), bis `release_hang` gesetzt ist, und schickt dann
    /// einen riesigen Block
    pub hang_read: AtomicBool,
    pub release_hang: AtomicBool,
    /// Echtzeit-Takt: 160 Proben (10 ms) alle 10 ms statt 320 Proben alle 2 ms (ein Vorlauf-Puffer sieht sonst einen Rückstau)
    pub realtime_audio: AtomicBool,
    /// Quelle jedes `open` in der Reihenfolge der Aufrufe
    pub opened_sources: Mutex<Vec<String>>,
    /// `finish` braucht so lange (ms), eine langsame Erkennung beim Finalisieren
    pub finish_delay_ms: AtomicU64,
    /// Text, den `finish` liefert (Standard: „Grüße samples=N“)
    pub finish_text: Mutex<Option<String>>,
    /// Bestätigter Text jedes Zwischenstands (Standard: „WortN“ bzw. `partial_bytes`)
    pub partial_text: Mutex<Option<String>>,
    /// `finish` stürzt mit dieser Meldung ab (zur Laufzeit gebaut, wie `panic!("… {text}")`)
    pub finish_panic: Mutex<Option<String>>,
    /// Zuletzt per `set_language` gesetzte Sprache (`Some(None)` = Konfiguration)
    pub language: Mutex<Option<Option<String>>>,
    /// Life of the selection of the text actions in ms; 0 = `dictate_actions::store::TTL` (only with
    /// [`Harness::start_actions`])
    pub act_ttl_ms: AtomicU64,
    /// Programmumgebung der Befehlspalette (eigene Verzeichnisse statt der des Test-Prozesses; nur mit
    /// [`Harness::start_palette`])
    pub palette_env: Mutex<Option<dictate_palette::sources::DesktopEnv>>,
    /// Dateien im Zustandsordner der Palette (`state/dictate-palette/<Name>`), angelegt vor dem Start des Daemons (die
    /// Wahl `Target wins` der Übernahme einer alten Häufigkeit)
    pub palette_state_files: Mutex<Vec<(String, String)>>,
    /// Symbolische Links im Zustandsordner der Palette (Name, Ziel), vor dem Start des Daemons angelegt: ein kompromittiertes
    /// Programm, das einen Link legt
    pub palette_state_links: Mutex<Vec<(String, PathBuf)>>,
    /// Diagnose: Fixture-Kontext, Identität, eigene Sperre, Lebensdauer; `None` = ohne Proben (`DiagDeps::unavailable`),
    /// nie gegen das echte System (nur mit [`Harness::start_diagnose`])
    pub diag: Mutex<Option<dictate_diagnose::service::DiagDeps>>,
    /// Dateien im Zustandsordner (`state/dictate/<Name>`, neben `history.jsonl`), angelegt vor dem Start des Daemons
    pub state_files: Mutex<Vec<(String, String)>>,
    /// Ohne das Programm `dictate-text`: sein Socket fehlt (phase 1, block 8)
    pub no_text_tool: AtomicBool,
    /// The daemon sends nothing to `dictate-text` and names this case (`text_tool::Target::Off`; the program still runs)
    pub text_off: Mutex<Option<dictate::text_tool::Failure>>,
    /// The daemon reaches `dictate-text` as the program of the session (`text_tool::Target::Session`, as without
    /// `DICTATE_TEXT_SOCKET`): `Some(true)` names the file the program reads in every request, `Some(false)` another file
    /// (review of block 9a, N5). `None`: an instance of its own (`Target::Socket`, as with `DICTATE_TEXT_SOCKET`)
    pub text_session: Mutex<Option<bool>>,
    /// Per-model tracking for E5 multi-engine cache tests
    pub loaded_models: Mutex<Vec<PathBuf>>,
    pub unloaded_models: Mutex<Vec<PathBuf>>,
    pub finished_models: Mutex<Vec<PathBuf>>,
    /// Total PCM samples emitted by each completed `MockAudio` recording (recorded on Drop after join)
    pub sent_samples: Mutex<Vec<usize>>,
    pub live_sessions: AtomicUsize,
    pub peak_sessions: AtomicUsize,
    pub live_gpu_sessions: AtomicUsize,
    pub peak_gpu_sessions: AtomicUsize,
    /// If set, only paths in this list report `uses_gpu = true` (independent of build features)
    pub gpu_models: Mutex<Option<Vec<PathBuf>>>,
    /// Specific model paths that report missing in `Backend::problem`
    pub missing_models: Mutex<Vec<PathBuf>>,
    /// Specific model paths that fail in `Backend::load` with a [`dictate::engine::ModelFileError`]
    pub fail_load_models: Mutex<Vec<PathBuf>>,
    /// Specific model paths that fail in `Backend::load` for a reason outside the file (e.g. CUDA OOM / runtime)
    pub fail_runtime_models: Mutex<Vec<PathBuf>>,
    /// Specific model paths that fail in `Backend::load` with a [`dictate::engine::CudaLoadError`] (E6 GPU load failure)
    pub fail_cuda_models: Mutex<Vec<PathBuf>>,
    /// Optional E6 CUDA/ONNX environment override (`None` keeps legacy mock behavior untouched)
    pub cuda_fallback_env: Mutex<Option<dictate::engine::CudaFallbackEnv>>,
    /// Optional override for the 60 s transient CUDA failure retry cooldown (52-S2)
    pub gpu_retry_after: Mutex<Option<Duration>>,
}

pub struct MockBackend(pub Arc<Ctl>);

struct MockSession {
    ctl: Arc<Ctl>,
    model_path: PathBuf,
    gpu: bool,
    samples: usize,
    since_tick: usize,
    ticks: usize,
}

impl Backend for MockBackend {
    #[cfg(feature = "onnx")]
    fn parakeet_status(&self, status: &mut dictate::engine::EngineStatus) {
        if self.0.live_gpu_sessions.load(Ordering::SeqCst) != 0 {
            status.engine = "Parakeet (CUDA)".into();
            status.reason = "NVIDIA runs the fp32 encoder.".into();
        }
    }
    fn load(&self, cfg: &Config) -> Result<Box<dyn Session>> {
        self.0.load_attempts.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(self.0.load_delay_ms.load(Ordering::SeqCst)));
        let path = cfg.model_path();
        if self.0.load_fail.load(Ordering::SeqCst) {
            anyhow::bail!("mock load failure");
        }
        if self.0.fail_load_models.lock().unwrap().contains(&path) {
            return Err(anyhow::Error::new(dictate::engine::ModelFileError("mock corrupt model file".into())));
        }
        if self.0.fail_runtime_models.lock().unwrap().contains(&path) {
            anyhow::bail!("CUDA out of memory");
        }
        if self.0.fail_cuda_models.lock().unwrap().contains(&path) {
            return Err(anyhow::Error::new(dictate::engine::CudaLoadError(dictate::engine::CudaFailure::LoadFailed("CUDA out of memory".into()))));
        }
        let gpu = self.uses_gpu(cfg);
        let total = self.0.live_sessions.fetch_add(1, Ordering::SeqCst) + 1;
        self.0.peak_sessions.fetch_max(total, Ordering::SeqCst);
        if gpu {
            let g = self.0.live_gpu_sessions.fetch_add(1, Ordering::SeqCst) + 1;
            self.0.peak_gpu_sessions.fetch_max(g, Ordering::SeqCst);
        }
        self.0.loads.fetch_add(1, Ordering::SeqCst);
        self.0.loaded_models.lock().unwrap().push(path.clone());
        Ok(Box::new(MockSession { ctl: self.0.clone(), model_path: path, gpu, samples: 0, since_tick: 0, ticks: 0 }))
    }

    fn problem(&self, cfg: &Config) -> Option<String> {
        let missing = self.0.model_missing.load(Ordering::SeqCst) || self.0.missing_models.lock().unwrap().contains(&cfg.model_path());
        missing.then(|| "Speech model or Silero VAD is missing".into())
    }

    fn uses_gpu(&self, cfg: &Config) -> bool {
        if let Some(list) = self.0.gpu_models.lock().unwrap().as_ref() {
            list.contains(&cfg.model_path())
        } else if let Some(env) = self.0.cuda_fallback_env.lock().unwrap().as_ref() {
            dictate::models::uses_gpu_for(&cfg.model_path(), env.cuda_build, cfg.parakeet_device == "cuda")
        } else {
            dictate::models::uses_gpu(&cfg.model_path(), cfg.parakeet_device == "cuda")
        }
    }

    fn cuda_fallback_env(&self) -> Option<dictate::engine::CudaFallbackEnv> {
        self.0.cuda_fallback_env.lock().unwrap().clone()
    }

    fn gpu_retry_after(&self) -> Duration {
        self.0.gpu_retry_after.lock().unwrap().unwrap_or(Duration::from_secs(60))
    }
}

impl Drop for MockSession {
    fn drop(&mut self) {
        self.ctl.unloads.fetch_add(1, Ordering::SeqCst);
        self.ctl.live_sessions.fetch_sub(1, Ordering::SeqCst);
        if self.gpu {
            self.ctl.live_gpu_sessions.fetch_sub(1, Ordering::SeqCst);
        }
        self.ctl.unloaded_models.lock().unwrap().push(self.model_path.clone());
    }
}

impl Session for MockSession {
    fn needs_reload(&self) -> bool {
        self.ctl.needs_reload.load(Ordering::SeqCst)
    }
    fn push(&mut self, pcm: &[f32]) {
        self.samples += pcm.len();
        self.since_tick += pcm.len();
    }
    fn due(&self) -> bool {
        self.since_tick >= 1600
    }
    fn tick(&mut self) -> Result<Option<Partial>> {
        assert!(!self.ctl.tick_panic.load(Ordering::SeqCst), "mock tick panic");
        if self.ctl.tick_fail.load(Ordering::SeqCst) {
            anyhow::bail!("mock tick failure");
        }
        self.since_tick = 0;
        self.ticks += 1;
        let n = self.ctl.partial_bytes.load(Ordering::SeqCst);
        let stable = match self.ctl.partial_text.lock().unwrap().clone() {
            Some(t) => t,
            None if n > 0 => "x".repeat(n),
            None => format!("Wort{}", self.ticks),
        };
        Ok(Some(Partial { stable, tail: "Rest".into() }))
    }
    fn finish(&mut self) -> Result<String> {
        std::thread::sleep(Duration::from_millis(self.ctl.finish_delay_ms.load(Ordering::SeqCst)));
        self.ctl.finished_models.lock().unwrap().push(self.model_path.clone());
        // erst die Sperre freigeben, dann abstürzen: sonst ist sie danach vergiftet
        let crash = self.ctl.finish_panic.lock().unwrap().clone();
        if let Some(why) = crash {
            panic!("mock finish failed on {why}");
        }
        match self.ctl.finish_text.lock().unwrap().clone() {
            Some(t) => Ok(t),
            None => Ok(format!("Grüße samples={}", self.samples)),
        }
    }
    fn set_language(&mut self, lang: Option<&str>) {
        *self.ctl.language.lock().unwrap() = Some(lang.map(str::to_string));
    }
    fn reset(&mut self) {
        self.ctl.resets.fetch_add(1, Ordering::SeqCst);
        self.samples = 0;
        self.since_tick = 0;
        self.ticks = 0;
    }
}

/// Liefert alle 2 ms einen 20-ms-Block (10x Echtzeit), bis die Aufnahme gedroppt wird.
pub struct MockAudio(pub Arc<Ctl>);

struct MockRec {
    stop: Arc<AtomicBool>,
    h: Option<JoinHandle<()>>,
    sent: Arc<AtomicUsize>,
    ctl: Arc<Ctl>,
}

impl Drop for MockRec {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.h.take() {
            // wie die echte Aufnahme: höchstens kurz warten, dann abkoppeln
            dictate::audio::join_with_timeout(h, dictate::audio::JOIN_TIMEOUT);
        }
        self.ctl.sent_samples.lock().unwrap().push(self.sent.load(Ordering::SeqCst));
        self.ctl.live_recordings.fetch_sub(1, Ordering::SeqCst);
    }
}

impl AudioSource for MockAudio {
    fn list_sources(&self) -> Result<Vec<dictate::audio::SourceInfo>, String> {
        Ok(vec![
            dictate::audio::SourceInfo { name: "alsa_input.mock".into(), description: "Mock Microphone".into(), default: true },
            dictate::audio::SourceInfo { name: "alsa_input.other".into(), description: "Other Input".into(), default: false },
        ])
    }

    fn open_pinned(&self, source: &str, sink: Box<dyn FnMut(Capture) + Send>) -> Box<dyn Send> {
        self.0.pinned_opens.fetch_add(1, Ordering::SeqCst);
        self.open(source, sink)
    }

    fn open(&self, source: &str, mut sink: Box<dyn FnMut(Capture) + Send>) -> Box<dyn Send> {
        let ctl = self.0.clone();
        ctl.opened_sources.lock().unwrap().push(source.to_string());
        ctl.opens.fetch_add(1, Ordering::SeqCst);
        ctl.live_recordings.fetch_add(1, Ordering::SeqCst);
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let sent = Arc::new(AtomicUsize::new(0));
        let sent2 = sent.clone();
        let fail = ctl.audio_fail.load(Ordering::SeqCst);
        let ctl2 = ctl.clone();
        let h = std::thread::spawn(move || {
            if fail {
                sink(Capture::Failed("cannot open audio source 'mock'".into()));
                return;
            }
            sink(Capture::Opened(Duration::from_millis(1)));
            let mut i = 0usize;
            while !stop2.load(Ordering::SeqCst) {
                if ctl2.hang_read.load(Ordering::SeqCst) {
                    while !ctl2.release_hang.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    // veralteter Block einer früheren Sitzung
                    sent2.fetch_add(1_000_000, Ordering::SeqCst);
                    sink(Capture::Block(vec![0.1; 1_000_000]));
                    return;
                }
                let (n, pause) = if ctl2.realtime_audio.load(Ordering::SeqCst) { (160, 10) } else { (320, 2) };
                let b: Vec<f32> = (0..n).map(|k| 0.1 * ((i + k) as f32 * 0.3).sin()).collect();
                i += n;
                sent2.fetch_add(n, Ordering::SeqCst);
                sink(Capture::Block(b));
                std::thread::sleep(Duration::from_millis(pause));
            }
        });
        Box::new(MockRec { stop, h: Some(h), sent, ctl })
    }
}

pub struct Harness {
    pub sock: PathBuf,
    pub dir: TempDir,
    /// Konfigurationsdatei des Daemons (nur bei `start_with_file`)
    pub cfg_path: Option<PathBuf>,
    pub ctl: Arc<Ctl>,
    /// Socket von `dictate-text` (privat im Testordner; fehlt mit `Ctl::no_text_tool`)
    pub text_sock: PathBuf,
    /// Socket of `dictate-actions` (private in the test directory; it only exists with [`Harness::start_actions`])
    pub actions_sock: PathBuf,
    /// Socket of `dictate-palette` (private in the test directory; it only exists with [`Harness::start_palette`])
    pub palette_sock: PathBuf,
    /// Socket of `dictate-diagnose` (private in the test directory; it only exists with [`Harness::start_diagnose`])
    pub diagnose_sock: PathBuf,
    handle: Option<JoinHandle<Result<()>>>,
    /// `dictate-text` im selben Prozess, nur über seinen Socket erreicht; liest `[ai]` aus `text/config.toml`, dem
    /// Abschnitt der Konfiguration beim Start (der Daemon schreibt `set_config` nicht dorthin)
    text: Option<dictate_text::server::Running>,
    /// `dictate-actions` in the same process, only reached through its socket; it reads the configuration file of the
    /// daemon in every request, as the program of the session does (phase 1, block 9)
    actions: Option<dictate_actions::server::Running>,
    /// `dictate-palette` in the same process, only reached through its socket; it reads the configuration file of the daemon
    /// in every request and writes `state/dictate-palette/frecency.json` (phase 1, block 10b-2)
    palette: Option<dictate_palette::server::Running>,
    /// `dictate-diagnose` in the same process, only reached through its socket; it reads the configuration file of the daemon
    /// in every request (phase 1, block 11a)
    diagnose: Option<dictate_diagnose::server::Running>,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A test directory of mode 0700: the daemon binds a socket only in a private directory (review of block 9a, N1). The
/// guard removes it with everything in it when it drops (phase 1, block 9c).
pub fn temp_dir() -> TempDir {
    let d = std::env::temp_dir().join(format!("dictate-test-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::SeqCst)));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&d).unwrap();
    TempDir(d)
}

/// A directory of a test under the temporary directory, removed with everything in it when the guard drops: at the end
/// of the test, and also when the test fails or panics, because unwinding drops it. A process killed by a signal or an
/// abort leaves it behind. Keep the guard in a variable for as long as the directory is used: `temp_dir().join(..)`
/// drops it at the end of that statement and the directory is gone.
#[must_use = "the directory is removed when the guard drops"]
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An API key file (mode `mode`, an invented key) for the tests of the AI clients. The files are fixtures that never
/// change, so there is one per test program and mode under the target directory, written anew in every run, instead of a
/// directory per test under the temporary directory (phase 1, block 9c).
pub fn key_file(mode: u32) -> String {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("dictate-keys-{}", env!("CARGO_CRATE_NAME")));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let p = dir.join(format!("key-{mode:o}"));
    // written under a name of its own and renamed, so that a test reading the file never sees it half written
    let tmp = dir.join(format!("key-{mode:o}.{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&tmp, "sk-secret-123\n").unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode)).unwrap();
    std::fs::rename(&tmp, &p).unwrap();
    p.display().to_string()
}

/// The separate program that runs beside the daemon (`dictate-text` always does), with a configuration file of the daemon.
#[derive(Clone, Copy, PartialEq, Eq)]
enum With {
    Nothing,
    Actions,
    Palette,
    Diagnose,
}

impl Harness {
    pub fn start(cfg: Config) -> Harness {
        Harness::start_with(cfg, Arc::new(Ctl::default()))
    }

    pub fn start_with(cfg: Config, ctl: Arc<Ctl>) -> Harness {
        Harness::start_full(cfg, ctl, false, Timings::default())
    }

    /// Wie `start_with`, mit eigenen Wartezeiten des Daemons (`meter`, Dauerstream).
    pub fn start_timed(cfg: Config, ctl: Arc<Ctl>, timings: Timings) -> Harness {
        Harness::start_full(cfg, ctl, false, timings)
    }

    /// Daemon mit Konfigurationsdatei (leer, in einem Temp-Verzeichnis), damit `set_config` und `reload` schreiben bzw. lesen.
    pub fn start_with_file(cfg: Config) -> Harness {
        Harness::start_full(cfg, Arc::new(Ctl::default()), true, Timings::default())
    }

    /// A daemon as it starts in the session: with the settings that stand at `base`.
    pub fn start_at(base: &Path) -> Harness {
        let ctl = Ctl { config_path: Mutex::new(Some(base.into())), ..Ctl::default() };
        Harness::start_with_file_ctl(Config::load(Some(base)).unwrap(), Arc::new(ctl))
    }

    /// Wie `start_with_file`, mit eigener Steuerung.
    pub fn start_with_file_ctl(cfg: Config, ctl: Arc<Ctl>) -> Harness {
        Harness::start_full(cfg, ctl, true, Timings::default())
    }

    /// A daemon with a configuration file (`cfg` in its file form) and the program `dictate-actions`, which reads that
    /// file: the text actions and the palette's question go there, as in a session (phase 1, block 9).
    pub fn start_actions(cfg: Config) -> Harness {
        Harness::start_actions_with(cfg, Arc::new(Ctl::default()))
    }

    /// Like [`Harness::start_actions`], with a control of its own.
    pub fn start_actions_with(cfg: Config, ctl: Arc<Ctl>) -> Harness {
        Harness::start_tools(cfg, ctl, true, Timings::default(), With::Actions)
    }

    /// A daemon with a configuration file (`cfg` in its file form) and the program `dictate-palette`, which reads that file
    /// and keeps its counts in `state/dictate-palette/`: the `pal_*` requests go there, directly over [`Harness::palette_sock`]
    /// or through the forward of the daemon (phase 1, block 10b-2).
    pub fn start_palette(cfg: Config, ctl: Arc<Ctl>) -> Harness {
        Harness::start_tools(cfg, ctl, true, Timings::default(), With::Palette)
    }

    /// A daemon with a configuration file (`cfg` in its file form) and the program `dictate-diagnose`, which reads that file
    /// and runs its probes in the context of [`Ctl::diag`]: the `diag_*` requests go there, directly over
    /// [`Harness::diagnose_sock`] or through the forward of the daemon (phase 1, block 11a).
    pub fn start_diagnose(cfg: Config, ctl: Arc<Ctl>) -> Harness {
        Harness::start_tools(cfg, ctl, true, Timings::default(), With::Diagnose)
    }

    pub fn start_full(cfg: Config, ctl: Arc<Ctl>, with_file: bool, timings: Timings) -> Harness {
        Harness::start_tools(cfg, ctl, with_file, timings, With::Nothing)
    }

    fn start_tools(cfg: Config, ctl: Arc<Ctl>, with_file: bool, timings: Timings, with: With) -> Harness {
        let dir = temp_dir();
        let cfg_path = with_file.then(|| ctl.config_path.lock().unwrap().clone().unwrap_or_else(|| dir.join("cfg/config.toml")));
        let cp = cfg_path.clone();
        let sock = dir.join("run/control.sock");
        for (name, content) in ctl.state_files.lock().unwrap().iter() {
            std::fs::create_dir_all(dir.join("state/dictate")).unwrap();
            std::fs::write(dir.join("state/dictate").join(name), content).unwrap();
        }
        let deps = Deps {
            backend: Arc::new(MockBackend(ctl.clone())),
            audio: Arc::new(MockAudio(ctl.clone())),
            history: dir.join("state/dictate/history.jsonl"),
            client_uid: dictate::protocol::peer::own_uid(),
        };
        // its own runtime directory: `run/` belongs to the daemon, which creates it with mode 0700 itself
        for (name, content) in ctl.palette_state_files.lock().unwrap().iter() {
            std::fs::create_dir_all(dir.join("state/dictate-palette")).unwrap();
            std::fs::write(dir.join("state/dictate-palette").join(name), content).unwrap();
        }
        for (name, target) in ctl.palette_state_links.lock().unwrap().iter() {
            std::fs::create_dir_all(dir.join("state/dictate-palette")).unwrap();
            std::os::unix::fs::symlink(target, dir.join("state/dictate-palette").join(name)).unwrap();
        }
        let text_sock = dir.join("text-run/dictate-text.sock");
        std::fs::DirBuilder::new().mode(0o700).create(text_sock.parent().unwrap()).unwrap();
        let text_cfg = dir.join("text/config.toml");
        let text = (!ctl.no_text_tool.load(Ordering::SeqCst)).then(|| {
            let text_cfg = text_cfg.clone();
            std::fs::create_dir_all(text_cfg.parent().unwrap()).unwrap();
            // only the section [ai], in its file form, and the switches: the rest of a test configuration may be invalid on purpose
            let mut ai = serde_json::to_value(&cfg.ai).unwrap();
            let removed: Vec<&str> = dictate::config::BUILTIN_MODES.iter().map(|(n, _)| *n).filter(|n| !cfg.ai.modes.contains_key(*n)).collect();
            ai["removed_modes"] = serde_json::json!(removed);
            let features = serde_json::json!({ "ai": cfg.features.ai, "actions": cfg.features.actions });
            let switches = serde_json::json!({ "ai": ai, "features": features, "diagnose": { "enabled": cfg.diagnose.enabled } });
            std::fs::write(&text_cfg, toml::to_string(&switches).unwrap()).unwrap();
            dictate_text::server::Running::start(&text_sock, dictate_text::server::Options::new(text_cfg)).unwrap()
        });
        let target = match (ctl.text_off.lock().unwrap().clone(), *ctl.text_session.lock().unwrap()) {
            (Some(f), _) => dictate::text_tool::Target::Off(f),
            // the daemon names its file canonical, as `text_tool::target` does
            (None, Some(true)) => dictate::text_tool::Target::Session { sock: text_sock.clone(), config: std::fs::canonicalize(&text_cfg).unwrap() },
            (None, Some(false)) => {
                let other = dir.join("other/config.toml");
                std::fs::create_dir_all(other.parent().unwrap()).unwrap();
                std::fs::write(&other, "").unwrap();
                dictate::text_tool::Target::Session { sock: text_sock.clone(), config: other }
            }
            (None, None) => dictate::text_tool::Target::Socket(text_sock.clone()),
        };
        // without `start_actions` the socket stays missing: a forwarded `act_*` request finds no program
        let actions_sock = dir.join("actions-run/dictate-actions.sock");
        std::fs::DirBuilder::new().mode(0o700).create(actions_sock.parent().unwrap()).unwrap();
        if let (true, Some(path)) = (with != With::Nothing, &cfg_path) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, cfg.render_toml("").unwrap()).unwrap();
        }
        let (actions, actions_target) = match (with == With::Actions, &cfg_path) {
            (true, Some(path)) => {
                let ttl = match ctl.act_ttl_ms.load(Ordering::SeqCst) {
                    0 => dictate_actions::store::TTL,
                    ms => Duration::from_millis(ms),
                };
                let opts = dictate_actions::server::Options { ttl, ..dictate_actions::server::Options::new(path.clone()) };
                let running = dictate_actions::server::Running::start(&actions_sock, opts).unwrap();
                // the daemon names its file canonical, as `Tool::target` does
                let config = std::fs::canonicalize(path).unwrap();
                (Some(running), dictate::tool::Target::Session { sock: actions_sock.clone(), config })
            }
            _ => (None, dictate::tool::Target::Socket(actions_sock.clone())),
        };
        // without `start_palette` the socket stays missing: a forwarded `pal_*` request finds no program
        let palette_sock = dir.join("palette-run/dictate-palette.sock");
        std::fs::DirBuilder::new().mode(0o700).create(palette_sock.parent().unwrap()).unwrap();
        let (palette, palette_target) = match (with == With::Palette, &cfg_path) {
            (true, Some(path)) => {
                let mut opts = dictate_palette::server::Options::new(path.clone(), dir.join("state/dictate-palette"));
                opts.desktop = ctl.palette_env.lock().unwrap().clone();
                let running = dictate_palette::server::Running::start(&palette_sock, opts).unwrap();
                // the daemon names its file canonical, as `Tool::target` does
                let config = std::fs::canonicalize(path).unwrap();
                (Some(running), dictate::tool::Target::Session { sock: palette_sock.clone(), config })
            }
            _ => (None, dictate::tool::Target::Socket(palette_sock.clone())),
        };
        // without `start_diagnose` the socket stays missing: a forwarded `diag_*` request finds no program
        let diagnose_sock = dir.join("diagnose-run/dictate-diagnose.sock");
        std::fs::DirBuilder::new().mode(0o700).create(diagnose_sock.parent().unwrap()).unwrap();
        let (diagnose, diagnose_target) = match (with == With::Diagnose, &cfg_path) {
            (true, Some(path)) => {
                // never `DiagDeps::system`: a test without a fixture of its own has no probes at all
                let deps = ctl.diag.lock().unwrap().clone().unwrap_or_else(dictate_diagnose::service::DiagDeps::unavailable);
                let opts = dictate_diagnose::server::Options::new(path.clone(), deps);
                let running = dictate_diagnose::server::Running::start(&diagnose_sock, opts).unwrap();
                // the daemon names its file canonical, as `Tool::target` does
                let config = std::fs::canonicalize(path).unwrap();
                (Some(running), dictate::tool::Target::Session { sock: diagnose_sock.clone(), config })
            }
            _ => (None, dictate::tool::Target::Socket(diagnose_sock.clone())),
        };
        let tools = Tools { text: target, actions: actions_target, palette: palette_target, diagnose: diagnose_target };
        let s2 = sock.clone();
        let handle = std::thread::spawn(move || run_with_tools(cfg, cp, &s2, deps, timings, tools, false));
        let t = Instant::now();
        while UnixStream::connect(&sock).is_err() {
            assert!(t.elapsed() < Duration::from_secs(5), "daemon did not come up");
            std::thread::sleep(Duration::from_millis(5));
        }
        Harness { sock, dir, cfg_path, ctl, text_sock, actions_sock, palette_sock, diagnose_sock, handle: Some(handle), text, actions, palette, diagnose }
    }

    /// Verlaufsdatei dieses Daemons
    pub fn history_path(&self) -> PathBuf {
        self.dir.join("state/dictate/history.jsonl")
    }

    /// Roher Befehl, liefert die Antwortzeile.
    pub fn cmd(&self, name: &str) -> String {
        raw_cmd(&self.sock, name)
    }

    /// Beliebige Anfrage als JSON-Zeile; liefert die geparste Antwort.
    pub fn req(&self, line: &str) -> serde_json::Value {
        let mut s = UnixStream::connect(&self.sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        writeln!(s, "{line}").unwrap();
        let mut out = String::new();
        BufReader::new(s).read_line(&mut out).unwrap();
        serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("bad reply {out:?}: {e}"))
    }

    /// Wartet, bis `pred` auf dem Zähler/Zustand zutrifft.
    pub fn wait_until(&self, what: &str, pred: impl Fn() -> bool) {
        let t = Instant::now();
        while !pred() {
            assert!(t.elapsed() < Duration::from_secs(5), "timeout waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn state(&self) -> String {
        let r: serde_json::Value = serde_json::from_str(&self.cmd("status")).unwrap();
        r["state"].as_str().unwrap().to_string()
    }

    pub fn wait_state(&self, want: &str) {
        let t = Instant::now();
        while self.state() != want {
            assert!(t.elapsed() < Duration::from_secs(5), "state {want} not reached, now {}", self.state());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn subscribe(&self) -> Sub {
        Sub::connect(&self.sock)
    }

    /// Wartet, bis `run_at` zurückgekehrt ist.
    pub fn join(&mut self) -> Result<()> {
        self.handle.take().unwrap().join().unwrap()
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if self.handle.is_some() {
            let _ = raw_cmd(&self.sock, "shutdown");
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
        // before the directory goes: the server wakes its accept loop with a connection to its socket
        drop(self.text.take());
        drop(self.actions.take());
        drop(self.palette.take());
        drop(self.diagnose.take());
        // the directory goes with the guard `dir`, after this
    }
}

pub fn raw_cmd(sock: &std::path::Path, name: &str) -> String {
    let mut s = UnixStream::connect(sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    writeln!(s, "{{\"cmd\":\"{name}\"}}").unwrap();
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).unwrap();
    line.trim().to_string()
}

pub struct Sub {
    r: BufReader<UnixStream>,
}

impl Sub {
    pub fn connect(sock: &std::path::Path) -> Sub {
        let mut s = UnixStream::connect(sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        writeln!(s, "{{\"cmd\":\"subscribe\"}}").unwrap();
        Sub { r: BufReader::new(s) }
    }

    pub fn next_line(&mut self) -> Option<String> {
        let mut l = String::new();
        match self.r.read_line(&mut l) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(l.trim().to_string()),
        }
    }

    pub fn next(&mut self) -> Option<Event> {
        self.next_line().map(|l| serde_json::from_str(&l).unwrap())
    }

    /// Liest Events, bis `pred` passt; liefert alle gelesenen (ohne Level-Rauschen: alle).
    pub fn until(&mut self, pred: impl Fn(&Event) -> bool) -> Vec<Event> {
        let mut v = Vec::new();
        while let Some(e) = self.next() {
            let hit = pred(&e);
            v.push(e);
            if hit {
                return v;
            }
        }
        panic!("event not seen, got {v:?}");
    }

    /// Schickt eine Anfrage über diese (Subscriber-)Verbindung.
    pub fn send(&mut self, line: &str) {
        writeln!(self.r.get_mut(), "{line}").unwrap();
    }

    /// Liest Zeilen, bis eine mit `"ok"` kommt (Antwort auf eine Anfrage auf dieser Verbindung).
    pub fn reply(&mut self) -> serde_json::Value {
        loop {
            let l = self.next_line().expect("connection closed before the reply");
            let v: serde_json::Value = serde_json::from_str(&l).unwrap();
            if v.get("ok").is_some() {
                return v;
            }
        }
    }

    pub fn until_state(&mut self, s: State) -> Vec<Event> {
        self.until(|e| matches!(e, Event::State { state } if *state == s))
    }
}

pub fn quick_cfg() -> Config {
    Config { idle_unload_s: 0, ..Config::default() }
}
