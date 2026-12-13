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

//! Whisper-Adapter (whisper.cpp über whisper-rs, CUDA) mit Silero-VAD. Einziges Modul mit `whisper_rs`.
//!
//! `WhisperEngine` ist `Send` (alle Teile sind es), aber nicht `Sync`: Aufrufe brauchen `&mut self`, es läuft
//! immer höchstens ein Durchlauf gleichzeitig. Zustand und VAD-Kontext werden einmal beim Laden
//! angelegt und wiederverwendet. Drop gibt Modell, Zustand und VRAM frei.

use super::{Capabilities, DecodeOpts, Engine, Segment};
use crate::config::Config;
use anyhow::{anyhow, bail, Context, Result};
use std::io::Read;
use std::ops::Range;
use std::path::Path;
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState, WhisperVadContext, WhisperVadContextParams, WhisperVadParams,
};

/// GGML binary magic checked first by whisper.cpp (`GGML_FILE_MAGIC` in `ggml.h`).
const GGML_FILE_MAGIC: u32 = 0x6767_6d6c;
/// Magic (`u32`) plus the 11 `i32` header hyperparameters read by `whisper_model_load`.
const WHISPER_HEADER_BYTES: usize = 4 + 11 * 4;

#[cfg(feature = "cuda")]
extern "C" {
    fn ggml_backend_cuda_get_device_count() -> std::ffi::c_int;
}

/// Number of usable CUDA devices reported by whisper.cpp's ggml-cuda backend (`0` when no GPU is visible, e.g. with
/// `CUDA_VISIBLE_DEVICES=`, a missing driver, or the CI stub library).
#[cfg(feature = "cuda")]
pub(super) fn cuda_device_count() -> usize {
    whisper_rs::install_logging_hooks();
    // SAFETY: `ggml_backend_cuda_get_device_count` takes no pointers and initializes a C++ static via
    // `cudaGetDeviceCount`, returning 0 cleanly on any CUDA initialization error (`ggml-cuda.cu`).
    let n = unsafe { ggml_backend_cuda_get_device_count() };
    n.max(0) as usize
}

/// Verifies the GGML magic and hyperparameter header before invoking whisper.cpp so corrupt or wrong-format files fail
/// cleanly as a [`super::ModelFileError`] without risking C-side asserts or blaming GPU/runtime failures on the file.
fn validate_whisper_header(path: &Path) -> Result<()> {
    let mut file = std::fs::File::open(path).map_err(|e| super::model_file_err(format!("reading model file {}: {e}", path.display())))?;
    let mut buf = [0u8; WHISPER_HEADER_BYTES];
    file.read_exact(&mut buf).map_err(|_| super::model_file_err(format!("invalid Whisper model file (truncated header): {}", path.display())))?;
    let magic = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if magic != GGML_FILE_MAGIC {
        return Err(super::model_file_err(format!("invalid Whisper model file (bad GGML magic): {}", path.display())));
    }
    let hparam = |idx: usize| -> i32 {
        let off = 4 + idx * 4;
        i32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    };
    let (n_vocab, n_audio_ctx, n_audio_state, n_audio_head, n_audio_layer) = (hparam(0), hparam(1), hparam(2), hparam(3), hparam(4));
    let (n_text_ctx, n_text_state, n_text_head, n_text_layer, n_mels, ftype) = (hparam(5), hparam(6), hparam(7), hparam(8), hparam(9), hparam(10));
    if n_vocab <= 0
        || n_audio_ctx <= 0
        || n_audio_state <= 0
        || n_audio_head <= 0
        || n_audio_layer <= 0
        || n_text_ctx <= 0
        || n_text_state != n_audio_state
        || n_text_head <= 0
        || n_text_layer <= 0
        || n_mels <= 0
        || ftype < 0
    {
        return Err(super::model_file_err(format!("invalid Whisper model file (corrupt header): {}", path.display())));
    }
    Ok(())
}

pub(super) const CAPABILITIES: Capabilities = super::WHISPER_CAPABILITIES;

/// Silero-VAD über whisper.cpp (CPU, 1 Thread). Eigene Struktur, damit auch Engines ohne Whisper (Parakeet, E3) dieselbe
/// Sprachabgrenzung bekommen; `whisper_rs` bleibt in diesem Modul.
pub(super) struct SileroVad {
    ctx: WhisperVadContext,
}

impl SileroVad {
    pub(super) fn load(cfg: &Config) -> Result<SileroVad> {
        // whisper.cpp/ggml-Logs über tracing (target whisper_rs::*), nicht auf stderr
        whisper_rs::install_logging_hooks();
        let vad_model = cfg.vad_model_path();
        if !vad_model.is_file() {
            bail!("VAD model not found: {}", vad_model.display());
        }
        let mut vp = WhisperVadContextParams::new();
        vp.set_n_threads(1);
        // CPU, 1 Thread: Silero ist sequentiell, mehr Threads kosten nur (4 Threads: 156 ms, 1 Thread: 48 ms
        // für 10 s). Auf der GPU stürzt der VAD-Kontext ab (SIGABRT, 22.10.2026).
        vp.set_use_gpu(false);
        let ctx = WhisperVadContext::new(vad_model.to_str().context("VAD model path is not UTF-8")?, vp)
            .map_err(|e| anyhow!("loading VAD model {}: {e}", vad_model.display()))?;
        Ok(SileroVad { ctx })
    }

    pub(super) fn ranges(&mut self, pcm: &[f32]) -> Result<Vec<Range<usize>>> {
        if pcm.is_empty() {
            return Ok(Vec::new());
        }
        let mut params = WhisperVadParams::new();
        // Schwelle und Pausen wie im Vortest (Silero-Defaults, kurze Pausen zusammenhalten)
        params.set_threshold(0.5);
        // A single short word can contain much less than 250 ms of voiced audio.
        params.set_min_speech_duration(100);
        params.set_min_silence_duration(100);
        params.set_speech_pad(30);
        let segs = self.ctx.segments_from_samples(params, pcm).map_err(|e| anyhow!("VAD failed: {e}"))?;
        let mut out = Vec::new();
        for s in segs {
            // Zentisekunden -> Samples bei 16 kHz
            let a = ((s.start * 160.0) as usize).min(pcm.len());
            let b = ((s.end * 160.0) as usize).min(pcm.len());
            if b > a {
                out.push(a..b);
            }
        }
        Ok(out)
    }
}

pub struct WhisperEngine {
    // Reihenfolge = Drop-Reihenfolge: erst Zustand und VAD, dann der Kontext
    state: WhisperState,
    vad: SileroVad,
    _ctx: WhisperContext,
    language: String,
    /// Sprache dieser Sitzung (Profil), sonst `language`
    session_language: Option<String>,
    threads: i32,
}

impl WhisperEngine {
    pub fn load(cfg: &Config) -> Result<WhisperEngine> {
        // whisper.cpp/ggml-Logs über tracing (target whisper_rs::*), nicht auf stderr
        whisper_rs::install_logging_hooks();
        let model = cfg.model_path();
        super::validate_model_file(&model)?;
        validate_whisper_header(&model)?;
        // Fehlt das VAD-Modell, meldet das vor dem Laden des (großen) Whisper-Modells
        if !cfg.vad_model_path().is_file() {
            bail!("VAD model not found: {}", cfg.vad_model_path().display());
        }
        // E6: in a CUDA build, never let whisper.cpp silently fall back to CPU Whisper (RTF 4.3).
        #[cfg(feature = "cuda")]
        if cuda_device_count() == 0 {
            return Err(super::cuda_load_err(super::CudaFailure::NoDevice));
        }
        let ctx = WhisperContext::new_with_params(&model, WhisperContextParameters::default()).map_err(|e| {
            let msg = format!("loading model {}: {e}", model.display());
            #[cfg(feature = "cuda")]
            {
                super::cuda_load_err(super::CudaFailure::LoadFailed(msg))
            }
            #[cfg(not(feature = "cuda"))]
            {
                anyhow!("{msg}")
            }
        })?;
        let state = ctx.create_state().map_err(|e| {
            let msg = format!("creating whisper state: {e}");
            #[cfg(feature = "cuda")]
            {
                super::cuda_load_err(super::CudaFailure::LoadFailed(msg))
            }
            #[cfg(not(feature = "cuda"))]
            {
                anyhow!("{msg}")
            }
        })?;
        let vad = SileroVad::load(cfg)?;
        Ok(WhisperEngine { state, vad, _ctx: ctx, language: cfg.language.clone(), session_language: None, threads: cfg.threads.max(1) as i32 })
    }
}

impl WhisperEngine {
    fn run(&mut self, pcm: &[f32], opts: &DecodeOpts, single_segment: bool) -> Result<Vec<Segment>> {
        if pcm.is_empty() {
            return Ok(Vec::new());
        }
        let strategy = if opts.beam_size > 1 {
            SamplingStrategy::BeamSearch { beam_size: opts.beam_size as i32, patience: -1.0 }
        } else {
            SamplingStrategy::Greedy { best_of: 1 }
        };
        let mut p = FullParams::new(strategy);
        p.set_n_threads(self.threads);
        p.set_language(Some(self.session_language.as_deref().unwrap_or(&self.language)));
        p.set_translate(false);
        p.set_no_context(true);
        p.set_single_segment(single_segment);
        p.set_print_special(false);
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_timestamps(false);
        p.set_suppress_blank(true);
        p.set_suppress_nst(true);
        if let Some(c) = opts.audio_ctx {
            p.set_audio_ctx(c);
        }
        if !opts.prompt.is_empty() {
            p.set_initial_prompt(opts.prompt);
        }
        if single_segment {
            p.set_temperature_inc(0.0);
            // ~3 Wörter/s, deutsche Komposita brauchen bis zu 4 Tokens pro Wort
            p.set_max_tokens((pcm.len() / 16000 * 12 + 24) as i32);
        }
        self.state.full(p, pcm).map_err(|e| anyhow!("whisper_full failed: {e}"))?;
        let mut out = Vec::new();
        for seg in self.state.as_iter() {
            let text = seg.to_str_lossy().map_err(|e| anyhow!("segment text: {e}"))?.into_owned();
            out.push(Segment {
                text,
                // whisper liefert Zentisekunden
                t0_ms: seg.start_timestamp() * 10,
                t1_ms: seg.end_timestamp() * 10,
                no_speech_prob: seg.no_speech_probability(),
            });
        }
        Ok(out)
    }
}

impl Engine for WhisperEngine {
    fn capabilities(&self) -> Capabilities {
        CAPABILITIES
    }

    fn decode_partial(&mut self, pcm: &[f32], opts: &DecodeOpts) -> Result<Vec<Segment>> {
        self.run(pcm, opts, true)
    }

    fn decode_final(&mut self, pcm: &[f32], opts: &DecodeOpts) -> Result<Vec<Segment>> {
        self.run(pcm, opts, false)
    }

    fn speech_ranges(&mut self, pcm: &[f32]) -> Result<Vec<Range<usize>>> {
        self.vad.ranges(pcm)
    }

    fn set_language(&mut self, lang: Option<&str>) {
        self.session_language = lang.map(str::to_string);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_header() -> Vec<u8> {
        let mut bytes = Vec::with_capacity(WHISPER_HEADER_BYTES);
        bytes.extend_from_slice(&GGML_FILE_MAGIC.to_le_bytes());
        for v in [51866i32, 1500, 1280, 20, 32, 448, 1280, 20, 4, 128, 8] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn whisper_header_check_classifies_file_vs_external_errors() {
        let dir = std::env::temp_dir().join(format!("dictate-whisper-hdr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let model = dir.join("model.bin");

        // Corrupt/non-GGML file -> ModelFileError.
        std::fs::write(&model, b"not a ggml file at all, just text padded past 48 bytes......").unwrap();
        let err = validate_whisper_header(&model).unwrap_err();
        assert!(super::super::is_model_file_error(&err), "{err:#}");

        // Truncated header -> ModelFileError.
        std::fs::write(&model, GGML_FILE_MAGIC.to_le_bytes()).unwrap();
        let err = validate_whisper_header(&model).unwrap_err();
        assert!(super::super::is_model_file_error(&err), "{err:#}");

        // Valid header passes header validation; missing VAD fails as an external (non-model-file) error.
        std::fs::write(&model, valid_header()).unwrap();
        validate_whisper_header(&model).unwrap();
        let cfg = Config { model: model.display().to_string(), vad_model: dir.join("missing-vad.bin").display().to_string(), ..Config::default() };
        let err = WhisperEngine::load(&cfg).err().expect("missing VAD must fail");
        assert!(err.to_string().contains("VAD model not found"), "{err:#}");
        assert!(!super::super::is_model_file_error(&err), "missing VAD is outside the model file");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
