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

#[cfg(feature = "onnx")]
mod parakeet;
mod whisper;

use crate::config::Config;
use anyhow::Result;
use std::ops::Range;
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

pub(super) fn model_file_err(msg: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(ModelFileError(msg.into()))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub text: String,
    pub t0_ms: i64,
    pub t1_ms: i64,
    pub no_speech_prob: f32,
}

/// Parameter eines Durchlaufs. `audio_ctx` und `beam_size` sind Begriffe von Whisper; Engines, die sie nicht
/// kennen, ignorieren sie.
#[derive(Debug, Clone)]
pub struct DecodeOpts<'a> {
    /// Encoder-Kontext in Frames (1500 = volle 30 s); kleiner = schneller, nur für Zwischenstände.
    pub audio_ctx: Option<i32>,
    /// 1 = Greedy, >1 = Beam Search
    pub beam_size: usize,
    /// Vokabular-Prompt; wirkt nur bei `Capabilities::vocabulary_prompt` (siehe [`Capabilities::prompt`])
    pub prompt: &'a str,
}

/// Was eine Engine kann und braucht.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// Die Engine wertet einen Prompt (Vokabular-Begriffe, Ende des festgeschriebenen Texts) aus.
    pub vocabulary_prompt: bool,
    /// Die Engine nimmt eine feste Sprache (Konfiguration, Profil) entgegen; sonst erkennt sie die Sprache selbst.
    pub language_hint: bool,
    /// Größte Audiolänge, die eine Vorschau je Durchlauf neu berechnen darf (`None` = keine Grenze). Mit `Some`
    /// rechnet `stream.rs` nur das letzte Fenster neu und hält den Text davor fest (`PLAN-features.md` 3.1); die
    /// Engine liefert dann in `decode_partial` ein Segment je Wort mit Zeiten, deren Texte das Leerzeichen am
    /// Wortanfang selbst tragen (der Aufrufer setzt sie unverändert zusammen).
    pub preview_window: Option<Duration>,
    /// Der erste Durchlauf ist deutlich langsamer als die folgenden, [`warm_up`] lohnt nach dem Laden.
    pub warmup: bool,
}

impl Capabilities {
    /// Der Prompt für diese Engine: leer, wenn sie keinen auswertet.
    pub fn prompt<'a>(&self, prompt: &'a str) -> &'a str {
        if self.vocabulary_prompt {
            prompt
        } else {
            ""
        }
    }
}

/// Capabilities of the Whisper engine.
pub const WHISPER_CAPABILITIES: Capabilities = Capabilities { vocabulary_prompt: true, language_hint: true, preview_window: None, warmup: true };

/// Capabilities of the Parakeet ONNX engine (CPU, automatic language detection, no prompt hint, 2 s preview window).
pub const PARAKEET_CAPABILITIES: Capabilities =
    Capabilities { vocabulary_prompt: false, language_hint: false, preview_window: Some(Duration::from_secs(2)), warmup: true };

/// Capabilities for a catalog/runtime engine kind.
pub const fn capabilities_for_engine(engine: crate::models::Engine) -> Capabilities {
    match engine {
        crate::models::Engine::Parakeet => PARAKEET_CAPABILITIES,
        crate::models::Engine::Whisper | crate::models::Engine::SileroVad => WHISPER_CAPABILITIES,
    }
}

/// Capabilities inferred from a model path without loading the engine (used by Settings and daemon checks).
pub fn capabilities_for_path(path: &std::path::Path) -> Capabilities {
    capabilities_for_engine(crate::models::engine_for_path(path))
}

/// Eine Erkennungs-Engine. Aufrufe brauchen `&mut self`; es läuft höchstens ein Durchlauf gleichzeitig. Drop gibt
/// Modell und Speicher (bei CUDA den VRAM) frei.
pub trait Engine: Send {
    fn capabilities(&self) -> Capabilities;
    /// Zwischenstand einer laufenden Phrase: ein Segment ohne Zeitstempel, ohne Temperatur-Fallback und mit einer
    /// Obergrenze für die Länge nach Audiolänge (jeder Fallback ist ein weiterer kompletter Lauf, im Test bis 2,7 s
    /// statt 150 ms; Wiederholungsschleifen dürfen den Takt nicht sprengen).
    fn decode_partial(&mut self, pcm: &[f32], opts: &DecodeOpts) -> Result<Vec<Segment>>;
    /// Endgültiger Durchlauf über eine abgeschlossene Phrase.
    fn decode_final(&mut self, pcm: &[f32], opts: &DecodeOpts) -> Result<Vec<Segment>>;
    /// Sprachabschnitte als Sample-Bereiche (16 kHz) laut Silero-VAD
    fn speech_ranges(&mut self, pcm: &[f32]) -> Result<Vec<Range<usize>>>;
    /// Sprache für die folgenden Durchläufe (`None` = aus der Konfiguration); nur für Engines mit
    /// `Capabilities::language_hint`, der Aufrufer fragt das vorher ab.
    fn set_language(&mut self, _lang: Option<&str>) {}
    /// Ein kurzer Durchlauf über Stille, der den langsamen ersten Lauf vorwegnimmt (nur sinnvoll mit
    /// `Capabilities::warmup`, Aufruf über [`warm_up`]).
    fn warmup(&mut self) -> Result<()> {
        let warm = vec![0.0f32; 16_000];
        self.decode_partial(&warm, &DecodeOpts { audio_ctx: None, beam_size: 1, prompt: "" })?;
        self.speech_ranges(&warm)?;
        Ok(())
    }
}

/// Lädt die Engine der Konfiguration. Einzige Stelle, die einen konkreten Typ nennt.
///
/// Gewählt wird nach `model`: Dateien für Whisper, Ordner für Parakeet (Feature `onnx`).
pub fn load(cfg: &Config) -> Result<Box<dyn Engine>> {
    let path = cfg.model_path();
    if path.is_dir() {
        #[cfg(feature = "onnx")]
        return Ok(Box::new(parakeet::ParakeetEngine::load(cfg)?));
        #[cfg(not(feature = "onnx"))]
        anyhow::bail!("{}", crate::config::no_onnx_message());
    }
    if cfg!(all(feature = "onnx", not(feature = "cuda"))) && path == crate::models::parakeet_int8_path() {
        return Err(model_file_err(format!(
            "Parakeet model folder not found: {}. Download {} on the Model page in dictate-settings.",
            path.display(),
            crate::models::PARAKEET_INT8_ID
        )));
    }
    Ok(Box::new(whisper::WhisperEngine::load(cfg)?))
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

/// Ganze Aufnahme in einem Durchlauf (`dictate transcribe` ohne `--stream`): Vokabular-Prompt aus der Konfiguration,
/// soweit die Engine ihn auswertet.
pub fn decode_batch(engine: &mut dyn Engine, cfg: &Config, pcm: &[f32], audio_ctx: Option<i32>) -> Result<Vec<Segment>> {
    let prompt = crate::pipeline::vocabulary::prompt_base(cfg);
    let opts = DecodeOpts { audio_ctx, beam_size: cfg.final_beam_size, prompt: engine.capabilities().prompt(&prompt) };
    engine.decode_final(pcm, &opts)
}

#[cfg(test)]
mod tests {
    #[test]
    fn model_file_requires_a_nonempty_regular_file() {
        let dir = std::env::temp_dir().join(format!("dictate-model-file-{}", std::process::id()));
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
        std::fs::remove_dir_all(dir).unwrap();
    }

    use super::*;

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
        assert_eq!(capabilities_for_engine(crate::models::Engine::Whisper), WHISPER_CAPABILITIES);
        assert_eq!(capabilities_for_engine(crate::models::Engine::Parakeet), PARAKEET_CAPABILITIES);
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

    #[test]
    fn batch_prompt_follows_the_capabilities() {
        let cfg = Config { initial_prompt: "Hinweis".into(), ..Config::default() };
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
        let dir = std::env::temp_dir().join(format!("dictate-engine-onnx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = Config { model: dir.display().to_string(), ..Config::default() };
        let error = load(&cfg).err().expect("a folder cannot load without the ONNX engine").to_string();
        assert!(error.contains("no ONNX support") && error.contains("Whisper"), "{error}");
        assert!(!error.contains("Silero VAD is missing"), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
