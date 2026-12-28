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

//! Erkennungs-Engines hinter einem Trait (E1, `PLAN-features.md`).
//!
//! `Streamer`, Daemon, `simulate` und `transcribe` kennen nur [`Engine`]; welche Engine geladen wird, entscheidet
//! allein [`load`]. Eine Engine hat keinen Zustand zwischen zwei Aufrufen, der Aufrufer ist der Einzige, der
//! Phrasen, Prompt und Festschreiben verwaltet. Was eine Engine kann, sagt [`Capabilities`]: Der Aufrufer gibt
//! Vokabular-Prompt und Sprachhinweis nur an Engines weiter, die sie auswerten.

/// The model catalogue lives in the leaf crate `dictate-models` (phase 1, block 7); the old path stays.
pub use dictate_models as models;
#[cfg(feature = "onnx")]
mod parakeet;
#[cfg(feature = "onnx")]
pub use parakeet::{encoder_status, initial_encoder, update_device, using_cuda};
mod whisper;
// the guard of the test directories, shared by the tests of every crate (only for tests, std only)
#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;

use anyhow::Result;
/// The engine trait, its decode options and capabilities live in `dictate-core` (phase 1, block 4); the old names stay.
pub use dictate_core::recognizer::{Capabilities, DecodeOpts, Recognizer as Engine};
/// Engines return [`Segment`]s; the type lives in the core (`crate::segment`).
pub use dictate_core::segment::Segment;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Failure caused by the speech model file or folder itself (missing, empty, unreadable, invalid header/format/vocab).
/// Only errors carrying this cause are remembered by the daemon's fingerprint cache; external or transient failures
/// (CUDA out of memory, driver, ONNX Runtime, VAD, warmup) are never pinned to the model file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFileError(pub String);

impl std::fmt::Display for ModelFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ModelFileError {}

/// Whether `err` was caused by the speech model file or folder itself rather than an external/runtime failure.
pub fn is_model_file_error(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| cause.is::<ModelFileError>())
}

pub(crate) fn model_file_err(msg: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(ModelFileError(msg.into()))
}

/// Reason a CUDA build (`feature = "cuda"`) could not run Whisper on a GPU (E6, `PLAN-features.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CudaFailure {
    /// No usable CUDA GPU was detected (`CUDA_VISIBLE_DEVICES=`, no NVIDIA card, or missing/incompatible driver).
    NoDevice,
    /// A CUDA GPU was detected, but loading or initializing Whisper on the GPU failed.
    LoadFailed(String),
}

impl std::fmt::Display for CudaFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CudaFailure::NoDevice => f.write_str("No CUDA GPU found"),
            CudaFailure::LoadFailed(detail) => write!(f, "CUDA GPU load failed ({detail})"),
        }
    }
}

/// Typed error marking a CUDA unavailability or GPU load failure so callers can trigger E6 fallback without
/// confusing GPU failures with corrupt model files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CudaLoadError(pub CudaFailure);

impl std::fmt::Display for CudaLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for CudaLoadError {}

/// Extracts a [`CudaFailure`] from an error chain, if present.
pub fn cuda_failure(err: &anyhow::Error) -> Option<&CudaFailure> {
    err.chain().find_map(|cause| cause.downcast_ref::<CudaLoadError>().map(|e| &e.0))
}

pub(crate) fn cuda_load_err(failure: CudaFailure) -> anyhow::Error {
    anyhow::Error::new(CudaLoadError(failure))
}

/// Whether a usable CUDA device is visible to whisper.cpp in this process (`false` in builds without `cuda`).
pub fn cuda_device_present() -> bool {
    #[cfg(feature = "cuda")]
    {
        whisper::cuda_device_count() > 0
    }
    #[cfg(not(feature = "cuda"))]
    {
        false
    }
}

/// Whether a value of `DICTATE_NO_FALLBACK` disables automatic CUDA-to-Parakeet fallback (any non-empty value except
/// `"0"` or `"false"`, case-insensitive). Set by measurement harnesses (`scripts/check.sh` `speech` / `gpu`) so
/// Whisper benchmarks never silently run on Parakeet (52-M6). The engine reads no environment: `main` reads the
/// variable once and passes `allow_fallback` down.
pub fn fallback_disabled_by(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        let t = v.trim();
        !t.is_empty() && t != "0" && !t.eq_ignore_ascii_case("false")
    })
}

/// What an engine needs to load: model and Silero VAD paths, CPU threads and the language hint. The caller builds it
/// from its configuration (`crate::core_options::engine`); the engine reads no configuration file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineOptions {
    pub parakeet_cuda: bool,
    /// Whisper model file or Parakeet model folder
    pub model_path: PathBuf,
    /// Silero VAD model file (always required: the VAD is never switched off)
    pub vad_model_path: PathBuf,
    /// CPU threads (at least 1)
    pub threads: usize,
    /// Language hint (`"de"`, `"auto"`, …); only engines with `Capabilities::language_hint` use it
    pub language: String,
}

impl EngineOptions {
    /// Whisper recovery must never try CUDA again through Parakeet.
    fn cpu_fallback(&self, model_path: PathBuf) -> EngineOptions {
        EngineOptions { model_path, parakeet_cuda: false, ..self.clone() }
    }
}

/// Options of a decode over a whole recording ([`decode_batch`], `dictate transcribe` without `--stream`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeOptions {
    /// 1 = greedy, >1 = beam search
    pub beam_size: usize,
    /// Fixed prompt part (initial prompt and vocabulary terms, `pipeline::vocabulary::prompt_base`)
    pub prompt: String,
}

/// Build capabilities and runtime GPU visibility used by E6 fallback planning (injectable in tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CudaFallbackEnv {
    pub cuda_build: bool,
    pub onnx_build: bool,
    pub cuda_available: bool,
    pub parakeet_path: PathBuf,
    /// When `false` (`DICTATE_NO_FALLBACK` or `--no-fallback`), refuse automatic Parakeet fallback and fail clearly.
    pub allow_fallback: bool,
}

impl CudaFallbackEnv {
    /// Real environment for this binary: only probes CUDA when built with the `cuda` feature (`dictate-cpu` never
    /// searches for a GPU).
    pub fn real(allow_fallback: bool) -> Self {
        let cuda_build = cfg!(feature = "cuda");
        let cuda_available = if cuda_build { cuda_device_present() } else { false };
        CudaFallbackEnv { cuda_build, onnx_build: cfg!(feature = "onnx"), cuda_available, parakeet_path: models::parakeet_int8_path(), allow_fallback }
    }
}

/// Active speech engine choice and reason reported in `get_config`, Settings › Model, and daemon logs (E6).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EngineStatus {
    /// Active engine and device, or an idle/unavailable status.
    pub engine: String,
    /// True when a requested CUDA engine fell back to Parakeet on the CPU.
    pub fallback: bool,
    /// True when CUDA is unavailable or failed in a CUDA build (whether or not Parakeet fallback succeeded).
    pub cuda_unavailable: bool,
    /// Concise English reason shown in Settings and logs (never contains dictated text).
    pub reason: String,
    /// Effective model path currently selected (e.g. Parakeet folder while fallback is active).
    pub model: String,
}

/// Result of E6 planning for the global speech model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlobalPlan {
    /// Run the configured model directly.
    Configured { status: EngineStatus },
    /// CUDA unavailable or failed in a CUDA build: run Parakeet int8 on the CPU without changing `config.toml`.
    FallbackParakeet { path: PathBuf, status: EngineStatus },
    /// Cannot start recognition: missing files, unavailable engine, or no CUDA without a usable Parakeet fallback.
    Unavailable {
        /// Daemon error message (without the `OPENING_MODEL_SETTINGS` suffix).
        problem: String,
        /// Optional concise startup hint for `dictate-ui`'s clickable overlay banner (`None` = standard E3a hint).
        overlay_hint: Option<String>,
        status: EngineStatus,
    },
}

/// Plans how the global speech model should run given build features, GPU availability, and any prior GPU load failure.
///
/// Rules (E6, `PLAN-features.md`):
/// - `dictate-cpu` (`onnx` without `cuda`) uses Parakeet directly without searching for a GPU.
/// - A CUDA build (`cuda`) never silently falls back to Whisper on the CPU (RTF 4.3). When no CUDA GPU is found (or
///   GPU loading failed), it selects Parakeet int8 (CPU) if ONNX is compiled in and Parakeet int8 + Silero VAD are
///   installed; otherwise it returns a clear message pointing to `dictate-cpu` and Settings › Model.
pub fn plan_global(opts: &EngineOptions, env: &CudaFallbackEnv, runtime_gpu_failure: Option<&str>) -> GlobalPlan {
    let configured_path = opts.model_path.clone();
    let vad_path = opts.vad_model_path.clone();
    let configured_str = configured_path.display().to_string();

    if models::is_parakeet_path(&configured_path) {
        if let Some(problem) = models::configured_problem(&configured_path, &vad_path, env.onnx_build) {
            let msg = problem.message();
            return GlobalPlan::Unavailable {
                problem: msg.clone(),
                overlay_hint: None,
                status: EngineStatus { engine: "Unavailable".into(), fallback: false, cuda_unavailable: false, reason: msg, model: configured_str },
            };
        }
        if opts.parakeet_cuda {
            return GlobalPlan::Configured {
                status: EngineStatus {
                    engine: "Parakeet (idle)".into(),
                    fallback: false,
                    cuda_unavailable: false,
                    reason: "The device is checked when the model loads.".into(),
                    model: configured_str,
                },
            };
        }
        let reason = if !env.cuda_build && env.onnx_build && configured_path == env.parakeet_path {
            "Default CPU engine (dictate-cpu)."
        } else {
            "Configured Parakeet model (CPU)."
        };
        return GlobalPlan::Configured {
            status: EngineStatus { engine: "Parakeet (CPU)".into(), fallback: false, cuda_unavailable: false, reason: reason.into(), model: configured_str },
        };
    }

    if !env.cuda_build {
        if let Some(problem) = models::configured_problem(&configured_path, &vad_path, env.onnx_build) {
            let msg = problem.message();
            return GlobalPlan::Unavailable {
                problem: msg.clone(),
                overlay_hint: None,
                status: EngineStatus { engine: "Unavailable".into(), fallback: false, cuda_unavailable: false, reason: msg, model: configured_str },
            };
        }
        return GlobalPlan::Configured {
            status: EngineStatus {
                engine: "Whisper (CPU)".into(),
                fallback: false,
                cuda_unavailable: false,
                reason: "Configured Whisper model (CPU build).".into(),
                model: configured_str,
            },
        };
    }

    let cuda_cause = if !env.cuda_available {
        Some(("No CUDA GPU found".to_string(), true))
    } else {
        runtime_gpu_failure.map(|detail| (format!("CUDA GPU load failed ({detail})"), false))
    };

    let Some((cause, is_no_device)) = cuda_cause else {
        if let Some(problem) = models::configured_problem(&configured_path, &vad_path, env.onnx_build) {
            let msg = problem.message();
            return GlobalPlan::Unavailable {
                problem: msg.clone(),
                overlay_hint: None,
                status: EngineStatus { engine: "Unavailable".into(), fallback: false, cuda_unavailable: false, reason: msg, model: configured_str },
            };
        }
        return GlobalPlan::Configured {
            status: EngineStatus {
                engine: "Whisper (CUDA)".into(),
                fallback: false,
                cuda_unavailable: false,
                reason: "Configured Whisper model on CUDA.".into(),
                model: configured_str,
            },
        };
    };

    let restart_hint = if is_no_device { " Restart dictate after fixing the driver." } else { "" };

    if !env.allow_fallback {
        let problem = format!(
            "{cause} (Whisper will not run on the CPU, and automatic Parakeet fallback is disabled via DICTATE_NO_FALLBACK / --no-fallback).{restart_hint}"
        );
        return GlobalPlan::Unavailable {
            problem: problem.clone(),
            overlay_hint: Some(format!("{cause} · Automatic fallback disabled")),
            status: EngineStatus { engine: "Unavailable".into(), fallback: false, cuda_unavailable: true, reason: problem, model: configured_str },
        };
    }

    if env.onnx_build && models::configured_problem(&env.parakeet_path, &vad_path, true).is_none() {
        let reason = if is_no_device {
            format!("{cause}; fell back to Parakeet (CPU). Restart dictate after fixing the driver to resume CUDA.")
        } else {
            format!("{cause}; fell back to Parakeet (CPU) temporarily (CUDA will be retried automatically).")
        };
        return GlobalPlan::FallbackParakeet {
            path: env.parakeet_path.clone(),
            status: EngineStatus {
                engine: "Parakeet (CPU)".into(),
                fallback: true,
                cuda_unavailable: true,
                reason,
                model: env.parakeet_path.display().to_string(),
            },
        };
    }

    let (problem, overlay_hint, reason) = if !env.onnx_build {
        (
            format!(
                "{cause} (Whisper will not run on the CPU) and this build has no ONNX support. Install dictate-cpu or a build with ONNX support and download {} in Settings › Model",
                models::PARAKEET_INT8_ID
            ),
            format!("{cause} · Install dictate-cpu (Parakeet CPU) or open Settings › Model"),
            format!(
                "{cause} (Whisper will not run on the CPU) and this build has no ONNX support. Install dictate-cpu or a build with ONNX support.{restart_hint}"
            ),
        )
    } else if models::parakeet_folder_present(&env.parakeet_path) {
        (
            format!("{cause} (Whisper will not run on the CPU); Parakeet fallback needs Silero VAD. Download it in Settings › Model or install dictate-cpu"),
            format!("{cause} · Click or press Mod+E to download Silero VAD for Parakeet (CPU)"),
            format!("{cause}; Parakeet fallback needs Silero VAD. Download it on this page or install dictate-cpu.{restart_hint}"),
        )
    } else {
        (
            format!("{cause} (Whisper will not run on the CPU). Download {} in Settings › Model, or install dictate-cpu", models::PARAKEET_INT8_ID),
            format!("{cause} · Click or press Mod+E to download Parakeet (CPU) or install dictate-cpu"),
            format!("{cause} (Whisper will not run on the CPU). Download {} on this page, or install dictate-cpu.{restart_hint}", models::PARAKEET_INT8_ID),
        )
    };

    GlobalPlan::Unavailable {
        problem,
        overlay_hint: Some(overlay_hint),
        status: EngineStatus { engine: "Unavailable".into(), fallback: false, cuda_unavailable: true, reason, model: configured_str },
    }
}

/// E5 + E6 rule for an explicit profile model override: if a profile explicitly chooses a Whisper model in a CUDA build
/// and no CUDA GPU is available, fail clearly instead of silently substituting Parakeet or CPU Whisper.
pub fn check_profile_cuda(model_path: &Path, env: &CudaFallbackEnv) -> Option<String> {
    if env.cuda_build && !env.cuda_available && !models::is_parakeet_path(model_path) {
        Some("No CUDA GPU found (Whisper will not run on the CPU). Choose a Parakeet model or install dictate-cpu".into())
    } else {
        None
    }
}

/// Capabilities of the Whisper engine.
pub const WHISPER_CAPABILITIES: Capabilities = Capabilities {
    vocabulary_prompt: models::WHISPER_ACCEPTS.vocabulary_prompt,
    language_hint: models::WHISPER_ACCEPTS.language_hint,
    preview_window: None,
    warmup: true,
};

/// Capabilities of the Parakeet ONNX engine (CPU, automatic language detection, no prompt hint, 2 s preview window).
pub const PARAKEET_CAPABILITIES: Capabilities = Capabilities {
    vocabulary_prompt: models::PARAKEET_ACCEPTS.vocabulary_prompt,
    language_hint: models::PARAKEET_ACCEPTS.language_hint,
    preview_window: Some(Duration::from_secs(2)),
    warmup: true,
};

/// Capabilities for a catalog/runtime engine kind.
pub const fn capabilities_for_engine(engine: models::Engine) -> Capabilities {
    match engine {
        models::Engine::Parakeet => PARAKEET_CAPABILITIES,
        models::Engine::Whisper | models::Engine::SileroVad => WHISPER_CAPABILITIES,
    }
}

/// Capabilities inferred from a model path without loading the engine (used by Settings and daemon checks).
pub fn capabilities_for_path(path: &std::path::Path) -> Capabilities {
    capabilities_for_engine(models::engine_for_path(path))
}

/// Lädt die Engine der Konfiguration. Einzige Stelle, die einen konkreten Typ nennt.
///
/// Gewählt wird nach `model`: Dateien für Whisper, Ordner für Parakeet (Feature `onnx`).
pub fn load(opts: &EngineOptions) -> Result<Box<dyn Engine>> {
    load_configured(opts, true)
}

fn load_configured(opts: &EngineOptions, _allow_fallback: bool) -> Result<Box<dyn Engine>> {
    let path = &opts.model_path;
    if path.is_dir() {
        #[cfg(feature = "onnx")]
        return Ok(Box::new(parakeet::ParakeetEngine::load(opts, _allow_fallback)?));
        #[cfg(not(feature = "onnx"))]
        anyhow::bail!("{}", models::no_onnx_message());
    }
    if cfg!(all(feature = "onnx", not(feature = "cuda"))) && *path == models::parakeet_int8_path() {
        return Err(model_file_err(format!(
            "Parakeet model folder not found: {}. Download {} on the Model page in dictate-settings.",
            path.display(),
            models::PARAKEET_INT8_ID
        )));
    }
    Ok(Box::new(whisper::WhisperEngine::load(opts)?))
}

/// Engine together with the [`EngineStatus`] describing which backend was selected and why (E6).
pub struct LoadedEngine {
    pub engine: Box<dyn Engine>,
    pub status: EngineStatus,
}

/// Loads the configured global engine using the E6 CUDA fallback policy (used by CLI `transcribe` / `--stream` and
/// `bench`). `allow_fallback` is `false` with `--no-fallback` or `DICTATE_NO_FALLBACK` (read by `main`, 52-M6).
pub fn load_with_fallback(opts: &EngineOptions, allow_fallback: bool) -> Result<LoadedEngine> {
    let env = CudaFallbackEnv::real(allow_fallback);
    match plan_global(opts, &env, None) {
        GlobalPlan::Unavailable { problem, status, .. } => {
            if status.cuda_unavailable || models::model_engine_problem(&opts.model_path, env.onnx_build).is_some() {
                anyhow::bail!("{problem}");
            }
            // Keep the detailed path-specific CLI errors from `load` (e.g. missing Parakeet folder or VAD path).
            let engine = load(opts)?;
            Ok(LoadedEngine { engine, status })
        }
        GlobalPlan::FallbackParakeet { path, status } => {
            tracing::warn!("speech engine: {} ({})", status.engine, status.reason);
            let engine = load(&opts.cpu_fallback(path))?;
            Ok(LoadedEngine { engine, status })
        }
        GlobalPlan::Configured { status } => match load_configured(opts, allow_fallback) {
            Ok(engine) => {
                #[cfg(feature = "onnx")]
                let status = if opts.parakeet_cuda && models::is_parakeet_path(&opts.model_path) {
                    let mut status = status;
                    update_device(&mut status);
                    if !allow_fallback && status.fallback {
                        anyhow::bail!("{}", status.reason);
                    }
                    status
                } else {
                    status
                };
                tracing::info!("speech engine: {} ({})", status.engine, status.reason);
                Ok(LoadedEngine { engine, status })
            }
            Err(err) => {
                if let Some(failure) = cuda_failure(&err) {
                    let detail = failure.to_string();
                    match plan_global(opts, &env, Some(&detail)) {
                        GlobalPlan::FallbackParakeet { path, status } => {
                            tracing::warn!("speech engine: {} ({})", status.engine, status.reason);
                            let engine = load(&opts.cpu_fallback(path))?;
                            return Ok(LoadedEngine { engine, status });
                        }
                        GlobalPlan::Unavailable { problem, .. } => anyhow::bail!("{problem}"),
                        GlobalPlan::Configured { .. } => {}
                    }
                }
                Err(err)
            }
        },
    }
}

/// Prüft eine ausgewählte lokale Modelldatei vor dem Laden in die Engine.
fn validate_model_file(path: &std::path::Path) -> Result<()> {
    let metadata = std::fs::metadata(path).map_err(|error| model_file_err(format!("reading model file {}: {error}", path.display())))?;
    if !metadata.is_file() {
        return Err(model_file_err(format!("not a regular model file: {}", path.display())));
    }
    if metadata.len() == 0 {
        return Err(model_file_err(format!("empty model file: {}", path.display())));
    }
    Ok(())
}

/// Wärmt die Engine auf, wenn sie das braucht.
pub fn warm_up(engine: &mut dyn Engine) -> Result<()> {
    if engine.capabilities().warmup {
        engine.warmup()?;
    }
    Ok(())
}

/// Ganze Aufnahme in einem Durchlauf (`dictate transcribe` ohne `--stream`): Vokabular-Prompt aus den Optionen,
/// soweit die Engine ihn auswertet.
pub fn decode_batch(engine: &mut dyn Engine, options: &DecodeOptions, pcm: &[f32], audio_ctx: Option<i32>) -> Result<Vec<Segment>> {
    let opts = DecodeOpts { audio_ctx, beam_size: options.beam_size, prompt: engine.capabilities().prompt(&options.prompt) };
    engine.decode_final(pcm, &opts)
}

#[cfg(test)]
mod tests {
    use crate::test_dir::TestDir;
    #[test]
    fn model_file_requires_a_nonempty_regular_file() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-model-file-{}", std::process::id())));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("custom.bin");
        let missing = super::validate_model_file(&file).unwrap_err();
        assert!(super::is_model_file_error(&missing));
        let not_file = super::validate_model_file(&dir).unwrap_err();
        assert!(not_file.to_string().contains("not a regular model file") && super::is_model_file_error(&not_file));
        std::fs::write(&file, []).unwrap();
        let empty = super::validate_model_file(&file).unwrap_err();
        assert!(empty.to_string().contains("empty model file") && super::is_model_file_error(&empty));
        std::fs::write(&file, b"fixture").unwrap();
        super::validate_model_file(&file).unwrap();
        assert!(!super::is_model_file_error(&anyhow::anyhow!("CUDA out of memory")));
    }

    use super::*;
    use std::ops::Range;

    /// Zeichnet auf, was eine Engine zu sehen bekommt
    #[derive(Default)]
    struct Fake {
        caps: Option<Capabilities>,
        prompts: Vec<String>,
        calls: Vec<&'static str>,
        language: Option<String>,
    }

    fn caps(vocabulary_prompt: bool, language_hint: bool, warmup: bool) -> Capabilities {
        Capabilities { vocabulary_prompt, language_hint, preview_window: None, warmup }
    }

    impl Engine for Fake {
        fn capabilities(&self) -> Capabilities {
            self.caps.unwrap_or(caps(true, true, true))
        }
        fn decode_partial(&mut self, _: &[f32], opts: &DecodeOpts) -> Result<Vec<Segment>> {
            self.calls.push("partial");
            self.prompts.push(opts.prompt.to_string());
            Ok(Vec::new())
        }
        fn decode_final(&mut self, _: &[f32], opts: &DecodeOpts) -> Result<Vec<Segment>> {
            self.calls.push("final");
            self.prompts.push(opts.prompt.to_string());
            Ok(vec![Segment { text: " ok".into(), t0_ms: 0, t1_ms: 0, no_speech_prob: 0.0 }])
        }
        fn speech_ranges(&mut self, _: &[f32]) -> Result<Vec<Range<usize>>> {
            self.calls.push("vad");
            Ok(Vec::new())
        }
        fn set_language(&mut self, lang: Option<&str>) {
            self.language = lang.map(str::to_string);
        }
    }

    #[test]
    fn engine_is_send() {
        fn assert_send<T: Send + ?Sized>() {}
        assert_send::<dyn Engine>();
        assert_send::<whisper::WhisperEngine>();
        #[cfg(feature = "onnx")]
        assert_send::<parakeet::ParakeetEngine>();
    }

    #[test]
    fn whisper_capabilities() {
        // Whisper wertet Prompt und Sprache aus, hat keine Vorschau-Grenze und einen langsamen ersten Lauf
        assert_eq!(whisper::CAPABILITIES, caps(true, true, true));
        assert_eq!(whisper::CAPABILITIES, WHISPER_CAPABILITIES);
        assert_eq!(whisper::CAPABILITIES.preview_window, None);
        assert_eq!(capabilities_for_engine(models::Engine::Whisper), WHISPER_CAPABILITIES);
        assert_eq!(capabilities_for_engine(models::Engine::Parakeet), PARAKEET_CAPABILITIES);
        assert_eq!(
            PARAKEET_CAPABILITIES,
            Capabilities { vocabulary_prompt: false, language_hint: false, preview_window: Some(Duration::from_secs(2)), warmup: true }
        );
        #[cfg(feature = "onnx")]
        assert_eq!(parakeet::CAPABILITIES, PARAKEET_CAPABILITIES);
    }

    #[test]
    fn capabilities_gate_the_prompt() {
        assert_eq!(caps(true, true, true).prompt("Kubernetes"), "Kubernetes");
        assert_eq!(caps(false, true, true).prompt("Kubernetes"), "");
    }

    #[test]
    fn warm_up_runs_only_when_wanted() {
        let mut e = Fake::default();
        warm_up(&mut e).unwrap();
        assert_eq!(e.calls, ["partial", "vad"]);
        let mut e = Fake { caps: Some(caps(true, true, false)), ..Fake::default() };
        warm_up(&mut e).unwrap();
        assert!(e.calls.is_empty());
    }

    /// Options as the default configuration builds them, with the given model and VAD paths.
    fn test_options(model: &std::path::Path, vad: &std::path::Path) -> EngineOptions {
        EngineOptions { parakeet_cuda: false, model_path: model.to_path_buf(), vad_model_path: vad.to_path_buf(), threads: 4, language: "de".into() }
    }

    #[test]
    fn batch_prompt_follows_the_capabilities() {
        let cfg = DecodeOptions { beam_size: 1, prompt: "Hinweis".into() };
        let mut e = Fake::default();
        decode_batch(&mut e, &cfg, &[0.0; 16_000], None).unwrap();
        assert!(e.prompts[0].contains("Hinweis"), "{:?}", e.prompts);
        let mut e = Fake { caps: Some(caps(false, false, false)), ..Fake::default() };
        let segs = decode_batch(&mut e, &cfg, &[0.0; 16_000], None).unwrap();
        assert_eq!(e.prompts, [""]);
        assert_eq!(e.calls, ["final"]);
        assert_eq!(segs.len(), 1);
    }

    #[cfg(not(feature = "onnx"))]
    #[test]
    fn loading_a_parakeet_folder_without_onnx_names_the_cause() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-engine-onnx-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = test_options(&dir, &dir.join("ggml-silero-v5.1.2.bin"));
        let error = load(&cfg).err().expect("a folder cannot load without the ONNX engine").to_string();
        assert!(error.contains("no ONNX support") && error.contains("Whisper"), "{error}");
        assert!(!error.contains("Silero VAD is missing"), "{error}");
    }

    #[test]
    fn plan_global_covers_cuda_fallback_dictate_cpu_and_errors() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-e6-plan-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        let whisper = dir.join("ggml-large-v3-turbo-q5_0.bin");
        let vad = dir.join("ggml-silero-v5.1.2.bin");
        let parakeet = dir.join("parakeet-tdt-0.6b-v3-int8");
        std::fs::write(&whisper, b"whisper").unwrap();
        std::fs::write(&vad, b"vad").unwrap();

        let install_parakeet = || {
            std::fs::create_dir_all(&parakeet).unwrap();
            for name in ["nemo128.onnx", "encoder-model.int8.onnx", "decoder_joint-model.int8.onnx", "vocab.txt"] {
                std::fs::write(parakeet.join(name), b"x").unwrap();
            }
        };

        let cfg_whisper = test_options(&whisper, &vad);

        // 1. CUDA build with GPU available: Whisper (CUDA) unchanged.
        let env_gpu = CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: true, parakeet_path: parakeet.clone(), allow_fallback: true };
        match plan_global(&cfg_whisper, &env_gpu, None) {
            GlobalPlan::Configured { status } => {
                assert_eq!(status.engine, "Whisper (CUDA)");
                assert!(!status.fallback && !status.cuda_unavailable);
            }
            other => panic!("expected Configured, got {other:?}"),
        }

        // 2. CUDA build, no GPU, ONNX enabled, Parakeet NOT installed: clear message naming dictate-cpu, model, and restart.
        let env_no_gpu = CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: false, parakeet_path: parakeet.clone(), allow_fallback: true };
        match plan_global(&cfg_whisper, &env_no_gpu, None) {
            GlobalPlan::Unavailable { problem, overlay_hint, status } => {
                assert!(problem.contains("No CUDA GPU found") && problem.contains("dictate-cpu") && problem.contains(models::PARAKEET_INT8_ID), "{problem}");
                assert!(overlay_hint.as_deref().is_some_and(|h| h.contains("No CUDA GPU found") && h.contains("dictate-cpu")));
                assert_eq!(status.engine, "Unavailable");
                assert!(status.cuda_unavailable && !status.fallback);
                assert!(status.reason.contains("Restart dictate after fixing the driver"), "{}", status.reason);
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // 3. CUDA build, no GPU, ONNX disabled: clear message naming dictate-cpu and no ONNX support.
        let env_no_onnx = CudaFallbackEnv { cuda_build: true, onnx_build: false, cuda_available: false, parakeet_path: parakeet.clone(), allow_fallback: true };
        match plan_global(&cfg_whisper, &env_no_onnx, None) {
            GlobalPlan::Unavailable { problem, overlay_hint, status } => {
                assert!(problem.contains("No CUDA GPU found") && problem.contains("no ONNX support") && problem.contains("dictate-cpu"), "{problem}");
                assert!(overlay_hint.as_deref().is_some_and(|h| h.contains("dictate-cpu")));
                assert!(status.cuda_unavailable);
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }

        // 4. CUDA build, no GPU, ONNX enabled, Parakeet installed: automatic fallback to Parakeet (CPU).
        install_parakeet();
        match plan_global(&cfg_whisper, &env_no_gpu, None) {
            GlobalPlan::FallbackParakeet { path, status } => {
                assert_eq!(path, parakeet);
                assert_eq!(status.engine, "Parakeet (CPU)");
                assert!(status.fallback && status.cuda_unavailable);
                assert!(status.reason.contains("No CUDA GPU found"), "{}", status.reason);
                assert!(status.reason.contains("Restart dictate after fixing the driver"), "{}", status.reason);
            }
            other => panic!("expected FallbackParakeet, got {other:?}"),
        }

        // 4b. With `allow_fallback == false` (`DICTATE_NO_FALLBACK` / `--no-fallback`), refuse silent Parakeet fallback (52-M6).
        let env_no_fb = CudaFallbackEnv { allow_fallback: false, ..env_no_gpu.clone() };
        match plan_global(&cfg_whisper, &env_no_fb, None) {
            GlobalPlan::Unavailable { problem, status, .. } => {
                assert!(problem.contains("DICTATE_NO_FALLBACK"), "{problem}");
                assert_eq!(status.engine, "Unavailable");
                assert!(status.cuda_unavailable && !status.fallback);
            }
            other => panic!("expected Unavailable when fallback disabled, got {other:?}"),
        }

        // 5. CUDA build, GPU present but GPU load failed: falls back to Parakeet (CPU) temporarily.
        match plan_global(&cfg_whisper, &env_gpu, Some("CUDA out of memory")) {
            GlobalPlan::FallbackParakeet { path, status } => {
                assert_eq!(path, parakeet);
                assert_eq!(status.engine, "Parakeet (CPU)");
                assert!(status.fallback && status.cuda_unavailable);
                assert!(status.reason.contains("CUDA out of memory"), "{}", status.reason);
                assert!(status.reason.contains("retried automatically"), "{}", status.reason);
            }
            other => panic!("expected FallbackParakeet on GPU load failure, got {other:?}"),
        }

        // 6. Explicit Whisper profile override when no CUDA GPU is available: rejected (E5 no-silent-fallback).
        assert!(check_profile_cuda(&whisper, &env_no_gpu).is_some_and(|m| m.contains("No CUDA GPU found") && m.contains("dictate-cpu")));
        assert!(check_profile_cuda(&parakeet, &env_no_gpu).is_none());
        assert!(check_profile_cuda(&whisper, &env_gpu).is_none());

        // 7. `dictate-cpu` (ONNX without CUDA): starts with Parakeet directly, never falls back or flags cuda_unavailable.
        let env_cpu_pkg = CudaFallbackEnv { cuda_build: false, onnx_build: true, cuda_available: false, parakeet_path: parakeet.clone(), allow_fallback: true };
        let cfg_parakeet = test_options(&parakeet, &vad);
        match plan_global(&cfg_parakeet, &env_cpu_pkg, None) {
            GlobalPlan::Configured { status } => {
                assert_eq!(status.engine, "Parakeet (CPU)");
                assert!(!status.fallback && !status.cuda_unavailable);
                assert!(status.reason.contains("dictate-cpu"), "{}", status.reason);
            }
            other => panic!("expected Configured for dictate-cpu, got {other:?}"),
        }
    }
}
