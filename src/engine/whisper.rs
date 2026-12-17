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

use super::{Capabilities, DecodeOpts, Engine, EngineOptions, Segment};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashSet;
use std::ffi::{c_char, c_void, CStr};
use std::io::{BufReader, Read, Seek};
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState, WhisperVadContext, WhisperVadContextParams, WhisperVadParams,
};

/// GGML binary magic checked first by whisper.cpp (`GGML_FILE_MAGIC` in `ggml.h`).
const GGML_FILE_MAGIC: u32 = 0x6767_6d6c;
/// Magic (`u32`) plus the 11 `i32` header hyperparameters read by `whisper_model_load`.
const WHISPER_HEADER_BYTES: usize = 4 + 11 * 4;
/// `GGML_QNT_VERSION_FACTOR` from `ggml.h`.
const GGML_QNT_VERSION_FACTOR: i32 = 1000;
/// `GGML_TYPE_COUNT` from `ggml.h` (`0..40`).
const GGML_TYPE_COUNT: i32 = 40;
/// Upper bound on a single Whisper tensor name or vocab token read during structural validation.
const MAX_TENSOR_NAME_LEN: i32 = 1024;
const MAX_VOCAB_ENTRIES: i32 = 1_000_000;
/// Free VRAM headroom required above the model file size (KV cache, compute buffers, CUDA context; 55-S2).
const CUDA_VRAM_COMPUTE_MARGIN_BYTES: u64 = 512 * 1024 * 1024;

extern "C" {
    fn ggml_blck_size(t: std::ffi::c_int) -> i64;
    fn ggml_type_size(t: std::ffi::c_int) -> usize;
    #[cfg(feature = "cuda")]
    fn ggml_backend_cuda_get_device_count() -> std::ffi::c_int;
    #[cfg(feature = "cuda")]
    fn cudaMemGetInfo(free: *mut usize, total: *mut usize) -> std::ffi::c_int;
}

static WHISPER_LOG_INIT: Once = Once::new();
static WHISPER_LOAD_LOCK: Mutex<()> = Mutex::new(());
static WHISPER_WATCHING: AtomicBool = AtomicBool::new(false);
static WHISPER_GPU_FALLBACK_SEEN: AtomicBool = AtomicBool::new(false);
static WHISPER_FILE_ERR_SEEN: AtomicBool = AtomicBool::new(false);

fn whisper_cpu_fallback_logged(line: &str) -> bool {
    line.contains("whisper_backend_init_gpu: no GPU found") || line.contains("whisper_backend_init_gpu: failed to initialize")
}

fn whisper_model_file_error_logged(line: &str) -> bool {
    line.contains("in model file") || line.contains("from model file") || line.contains("invalid model")
}

unsafe extern "C" fn whisper_log_trampoline(level: u32, text: *const c_char, _user_data: *mut c_void) {
    if text.is_null() {
        return;
    }
    let line = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    let trimmed = line.trim();
    if WHISPER_WATCHING.load(Ordering::Acquire) {
        if whisper_cpu_fallback_logged(trimmed) {
            WHISPER_GPU_FALLBACK_SEEN.store(true, Ordering::Release);
        }
        if whisper_model_file_error_logged(trimmed) {
            WHISPER_FILE_ERR_SEEN.store(true, Ordering::Release);
        }
    }
    // GGML_LOG_LEVEL_NONE = 0, DEBUG = 1, INFO = 2, WARN = 3, ERROR = 4, CONT = 5.
    // Only INFO, WARN and ERROR reach the log. whisper.cpp prints dictated text at DEBUG level: with `WHISPER_DEBUG`, which
    // whisper-rs-sys defines in every build with debug assertions, it logs the prompt tokens (the end of the text committed
    // so far, "prompt[3] = …") and each decoded token ("… result_len = 4 'word'", "beam search: … token = …"), and
    // `DICTATE_DEBUG` or `DICTATE_LOG=debug` would write them to the journal. Levels 0 and 5 (no level, continuation of the
    // previous line) are dropped with them, because a continuation can belong to such a line. The watchers above have seen
    // every line already.
    match level {
        4 => tracing::error!(target: "whisper_rs::whisper_logging_hook", "{trimmed}"),
        3 => tracing::warn!(target: "whisper_rs::whisper_logging_hook", "{trimmed}"),
        2 => tracing::info!(target: "whisper_rs::whisper_logging_hook", "{trimmed}"),
        _ => {}
    }
}

/// Routes whisper.cpp and GGML logs through `tracing` (never to stderr) and monitors GPU backend fallback and model
/// file errors during `WhisperContext::new_with_params` and `WhisperContext::create_state` (52-S1, 52-M2, R2-M2).
fn install_logging_hooks() {
    WHISPER_LOG_INIT.call_once(|| {
        whisper_rs::install_logging_hooks();
        // SAFETY: `whisper_log_trampoline` has the exact `ggml_log_callback` signature and lives for `'static`.
        unsafe {
            whisper_rs::set_log_callback(Some(whisper_log_trampoline), std::ptr::null_mut());
        }
    });
}

/// Number of usable CUDA devices reported by whisper.cpp's ggml-cuda backend (`0` when no GPU is visible, e.g. with
/// `CUDA_VISIBLE_DEVICES=`, a missing driver, or the CI stub library).
#[cfg(feature = "cuda")]
pub(super) fn cuda_device_count() -> usize {
    install_logging_hooks();
    // SAFETY: `ggml_backend_cuda_get_device_count` takes no pointers and initializes a C++ static via
    // `cudaGetDeviceCount`, returning 0 cleanly on any CUDA initialization error (`ggml-cuda.cu`).
    let n = unsafe { ggml_backend_cuda_get_device_count() };
    n.max(0) as usize
}

/// Queries free VRAM on the current CUDA device via `libcudart::cudaMemGetInfo`, returning an error code instead of
/// aborting on failure (unlike `ggml_backend_cuda_get_device_memory`, which calls `CUDA_CHECK`; 55-S2).
#[cfg(feature = "cuda")]
fn cuda_free_vram_bytes() -> std::result::Result<u64, i32> {
    let mut free: usize = 0;
    let mut total: usize = 0;
    // SAFETY: valid pointers to stack `usize` (`size_t`) variables; `cudaMemGetInfo` returns 0 on success.
    let err = unsafe { cudaMemGetInfo(&mut free, &mut total) };
    if err == 0 {
        Ok(free as u64)
    } else {
        Err(err)
    }
}

/// Checks whether the GPU has enough free VRAM for `model_bytes` plus [`CUDA_VRAM_COMPUTE_MARGIN_BYTES`] (55-S2).
/// Prevents whisper.cpp from hitting `GGML_ASSERT` / SIGABRT when weight allocation fails on low VRAM.
#[cfg_attr(not(feature = "cuda"), allow(dead_code))]
fn check_cuda_vram(model_bytes: u64, free_bytes: std::result::Result<u64, i32>) -> Result<()> {
    let free = free_bytes.map_err(|code| super::cuda_load_err(super::CudaFailure::LoadFailed(format!("CUDA memory query failed (error {code})"))))?;
    let required = model_bytes.saturating_add(CUDA_VRAM_COMPUTE_MARGIN_BYTES);
    if free < required {
        return Err(super::cuda_load_err(super::CudaFailure::LoadFailed(format!(
            "insufficient free GPU VRAM ({} MiB free, need at least {} MiB)",
            free / (1024 * 1024),
            required.div_ceil(1024 * 1024),
        ))));
    }
    Ok(())
}

fn read_exact_pos<R: Read>(r: &mut R, pos: &mut u64, buf: &mut [u8], path: &Path, what: &str) -> Result<()> {
    r.read_exact(buf).map_err(|_| super::model_file_err(format!("invalid Whisper model file ({what}): {}", path.display())))?;
    *pos += buf.len() as u64;
    Ok(())
}

fn read_i32<R: Read>(r: &mut R, pos: &mut u64, path: &Path, what: &str) -> Result<i32> {
    let mut b = [0u8; 4];
    read_exact_pos(r, pos, &mut b, path, what)?;
    Ok(i32::from_le_bytes(b))
}

fn read_u32<R: Read>(r: &mut R, pos: &mut u64, path: &Path, what: &str) -> Result<u32> {
    let mut b = [0u8; 4];
    read_exact_pos(r, pos, &mut b, path, what)?;
    Ok(u32::from_le_bytes(b))
}

fn skip_bytes<R: Read + Seek>(r: &mut BufReader<R>, pos: &mut u64, file_len: u64, n: u64, path: &Path, what: &str) -> Result<()> {
    let end = pos
        .checked_add(n)
        .filter(|&end| end <= file_len)
        .ok_or_else(|| super::model_file_err(format!("invalid Whisper model file ({what}): {}", path.display())))?;
    let mut remaining = n;
    while remaining > 0 {
        let step = remaining.min(i64::MAX as u64) as i64;
        r.seek_relative(step).map_err(|_| super::model_file_err(format!("invalid Whisper model file ({what}): {}", path.display())))?;
        remaining -= step as u64;
    }
    *pos = end;
    Ok(())
}

/// Valid `ggml_ftype` values accepted by `ggml_ftype_to_ggml_type` in whisper.cpp without asserting.
fn is_valid_ggml_ftype(base_ftype: i32) -> bool {
    matches!(base_ftype, 0..=3 | 7..=25)
}

/// Structurally validates a Whisper GGML file from header through mel filters, vocabulary, and every tensor record up
/// to EOF (52-S1, 51-M1). Corrupt, truncated, or inconsistent files fail cleanly as [`super::ModelFileError`] before
/// whisper.cpp touches the GPU, so broken files are never misclassified as CUDA failures and are remembered by
/// fingerprint.
fn validate_whisper_file(path: &Path) -> Result<()> {
    let file = std::fs::File::open(path).map_err(|e| super::model_file_err(format!("reading model file {}: {e}", path.display())))?;
    let file_len = file.metadata().map_err(|e| super::model_file_err(format!("reading model file {}: {e}", path.display())))?.len();
    let mut r = BufReader::new(file);
    let mut pos = 0u64;

    let mut hdr = [0u8; WHISPER_HEADER_BYTES];
    read_exact_pos(&mut r, &mut pos, &mut hdr, path, "truncated header")?;
    let magic = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    if magic != GGML_FILE_MAGIC {
        return Err(super::model_file_err(format!("invalid Whisper model file (bad GGML magic): {}", path.display())));
    }
    let hparam = |idx: usize| -> i32 {
        let off = 4 + idx * 4;
        i32::from_le_bytes([hdr[off], hdr[off + 1], hdr[off + 2], hdr[off + 3]])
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
        || !is_valid_ggml_ftype(ftype % GGML_QNT_VERSION_FACTOR)
    {
        return Err(super::model_file_err(format!("invalid Whisper model file (corrupt header): {}", path.display())));
    }

    // Exact tensor count built by `whisper_model_load` (7 encoder + 15/enc_layer + 4 decoder + 24/dec_layer).
    let expected_tensors = (n_audio_layer as u64)
        .checked_mul(15)
        .and_then(|v| (n_text_layer as u64).checked_mul(24).and_then(|d| v.checked_add(d)))
        .and_then(|v| v.checked_add(11))
        .ok_or_else(|| super::model_file_err(format!("invalid Whisper model file (corrupt layer counts): {}", path.display())))?;

    // Mel filters: n_mel, n_fft, then n_mel * n_fft f32 weights.
    let mel_n_mel = read_i32(&mut r, &mut pos, path, "truncated mel filter header")?;
    let mel_n_fft = read_i32(&mut r, &mut pos, path, "truncated mel filter header")?;
    if mel_n_mel <= 0 || mel_n_fft <= 0 || mel_n_mel != n_mels {
        return Err(super::model_file_err(format!("invalid Whisper model file (corrupt mel filters): {}", path.display())));
    }
    let mel_bytes = (mel_n_mel as u64)
        .checked_mul(mel_n_fft as u64)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| super::model_file_err(format!("invalid Whisper model file (corrupt mel filter size): {}", path.display())))?;
    skip_bytes(&mut r, &mut pos, file_len, mel_bytes, path, "truncated mel filters")?;

    // Vocabulary: n_vocab_file followed by length-prefixed token strings (len may be 0).
    let n_vocab_file = read_i32(&mut r, &mut pos, path, "truncated vocabulary header")?;
    if !(0..=MAX_VOCAB_ENTRIES).contains(&n_vocab_file) {
        return Err(super::model_file_err(format!("invalid Whisper model file (corrupt vocabulary size): {}", path.display())));
    }
    for _ in 0..n_vocab_file {
        let len = read_u32(&mut r, &mut pos, path, "truncated vocabulary entry")?;
        skip_bytes(&mut r, &mut pos, file_len, len as u64, path, "truncated vocabulary entry")?;
    }

    // Walk all tensor records up to EOF (cheap seeks over weight payloads).
    let mut seen_names = HashSet::with_capacity(expected_tensors.min(4096) as usize);
    let mut name_buf = Vec::new();
    while pos < file_len {
        let n_dims = read_i32(&mut r, &mut pos, path, "truncated tensor header")?;
        let name_len = read_i32(&mut r, &mut pos, path, "truncated tensor header")?;
        let ttype = read_i32(&mut r, &mut pos, path, "truncated tensor header")?;
        if !(1..=4).contains(&n_dims) || !(1..=MAX_TENSOR_NAME_LEN).contains(&name_len) || !(0..GGML_TYPE_COUNT).contains(&ttype) {
            return Err(super::model_file_err(format!("invalid Whisper model file (corrupt tensor header): {}", path.display())));
        }
        // SAFETY: `ttype` is bounds-checked to `0..GGML_TYPE_COUNT` before indexing GGML's static type table.
        let (blck_size, type_size) = unsafe { (ggml_blck_size(ttype), ggml_type_size(ttype)) };
        if blck_size <= 0 || type_size == 0 {
            return Err(super::model_file_err(format!("invalid Whisper model file (unsupported tensor type {ttype}): {}", path.display())));
        }

        let mut dims = [1u64; 4];
        for dim in dims.iter_mut().take(n_dims as usize) {
            let d = read_i32(&mut r, &mut pos, path, "truncated tensor dimensions")?;
            if d <= 0 {
                return Err(super::model_file_err(format!("invalid Whisper model file (corrupt tensor dimensions): {}", path.display())));
            }
            *dim = d as u64;
        }
        let blck = blck_size as u64;
        if dims[0] % blck != 0 {
            return Err(super::model_file_err(format!("invalid Whisper model file (misaligned tensor dimensions): {}", path.display())));
        }
        let nbytes = (dims[0] / blck)
            .checked_mul(type_size as u64)
            .and_then(|v| v.checked_mul(dims[1]))
            .and_then(|v| v.checked_mul(dims[2]))
            .and_then(|v| v.checked_mul(dims[3]))
            .ok_or_else(|| super::model_file_err(format!("invalid Whisper model file (tensor size overflow): {}", path.display())))?;

        name_buf.resize(name_len as usize, 0);
        read_exact_pos(&mut r, &mut pos, &mut name_buf, path, "truncated tensor name")?;
        let name = std::str::from_utf8(&name_buf)
            .map_err(|_| super::model_file_err(format!("invalid Whisper model file (non-UTF-8 tensor name): {}", path.display())))?;
        if !(name.starts_with("encoder.") || name.starts_with("decoder.")) || !seen_names.insert(name.to_string()) {
            return Err(super::model_file_err(format!("invalid Whisper model file (unexpected tensor '{name}'): {}", path.display())));
        }
        if seen_names.len() as u64 > expected_tensors {
            return Err(super::model_file_err(format!("invalid Whisper model file (too many tensors): {}", path.display())));
        }

        skip_bytes(&mut r, &mut pos, file_len, nbytes, path, "truncated tensor data")?;
    }

    if seen_names.len() as u64 != expected_tensors {
        return Err(super::model_file_err(format!(
            "invalid Whisper model file (incomplete tensors: got {}, expected {}): {}",
            seen_names.len(),
            expected_tensors,
            path.display()
        )));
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
    pub(super) fn load(opts: &EngineOptions) -> Result<SileroVad> {
        // whisper.cpp/ggml-Logs über tracing (target whisper_rs::*), nicht auf stderr
        install_logging_hooks();
        let vad_model = &opts.vad_model_path;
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

/// Runs `load_ctx` and `create_state` under `WHISPER_LOAD_LOCK` while monitoring whisper.cpp log output for silent
/// GPU-to-CPU backend fallback (52-M2, R2-M2) and model-file errors (52-S1).
fn init_whisper_with_watch<C, S, E1, E2>(
    model: &Path,
    cuda_build: bool,
    load_ctx: impl FnOnce() -> std::result::Result<C, E1>,
    create_state: impl FnOnce(&C) -> std::result::Result<S, E2>,
) -> Result<(C, S)>
where
    E1: std::fmt::Display,
    E2: std::fmt::Display,
{
    struct WatchReset;
    impl Drop for WatchReset {
        fn drop(&mut self) {
            WHISPER_WATCHING.store(false, Ordering::Release);
        }
    }
    enum InitErr {
        Ctx(String),
        State(String),
        GpuFallback,
    }

    let _guard = WHISPER_LOAD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    WHISPER_GPU_FALLBACK_SEEN.store(false, Ordering::Release);
    WHISPER_FILE_ERR_SEEN.store(false, Ordering::Release);
    WHISPER_WATCHING.store(true, Ordering::Release);
    let reset = WatchReset;

    let res = (|| {
        let ctx = load_ctx().map_err(|e| InitErr::Ctx(format!("loading model {}: {e}", model.display())))?;
        if cuda_build && WHISPER_GPU_FALLBACK_SEEN.load(Ordering::Acquire) {
            drop(ctx);
            return Err(InitErr::GpuFallback);
        }
        let state = create_state(&ctx).map_err(|e| InitErr::State(format!("creating whisper state: {e}")))?;
        if cuda_build && WHISPER_GPU_FALLBACK_SEEN.load(Ordering::Acquire) {
            drop(state);
            drop(ctx);
            return Err(InitErr::GpuFallback);
        }
        Ok((ctx, state))
    })();

    drop(reset);
    let file_err_seen = WHISPER_FILE_ERR_SEEN.load(Ordering::Acquire);
    drop(_guard);

    match res {
        Ok(pair) => Ok(pair),
        Err(InitErr::GpuFallback) => Err(super::cuda_load_err(super::CudaFailure::LoadFailed("whisper.cpp GPU backend failed to initialize".into()))),
        Err(InitErr::Ctx(msg)) => {
            if file_err_seen {
                return Err(super::model_file_err(msg));
            }
            if cuda_build {
                return Err(super::cuda_load_err(super::CudaFailure::LoadFailed(msg)));
            }
            Err(anyhow!("{msg}"))
        }
        Err(InitErr::State(msg)) => {
            if cuda_build {
                return Err(super::cuda_load_err(super::CudaFailure::LoadFailed(msg)));
            }
            Err(anyhow!("{msg}"))
        }
    }
}

impl WhisperEngine {
    pub fn load(opts: &EngineOptions) -> Result<WhisperEngine> {
        // whisper.cpp/ggml-Logs über tracing (target whisper_rs::*), nicht auf stderr
        install_logging_hooks();
        let model = opts.model_path.clone();
        super::validate_model_file(&model)?;
        validate_whisper_file(&model)?;
        // Fehlt das VAD-Modell, meldet das vor dem Laden des (großen) Whisper-Modells
        if !opts.vad_model_path.is_file() {
            bail!("VAD model not found: {}", opts.vad_model_path.display());
        }
        // E6: in a CUDA build, never let whisper.cpp silently fall back to CPU Whisper (RTF 4.3), and gate on free
        // VRAM before touching whisper.cpp so weight allocation OOM cannot abort via GGML_ASSERT (55-S2).
        #[cfg(feature = "cuda")]
        {
            if cuda_device_count() == 0 {
                return Err(super::cuda_load_err(super::CudaFailure::NoDevice));
            }
            let model_bytes = std::fs::metadata(&model).map(|m| m.len()).unwrap_or(0);
            check_cuda_vram(model_bytes, cuda_free_vram_bytes())?;
        }
        let (ctx, state) = init_whisper_with_watch(
            &model,
            cfg!(feature = "cuda"),
            || WhisperContext::new_with_params(&model, WhisperContextParameters::default()),
            |ctx| ctx.create_state(),
        )?;
        let vad = SileroVad::load(opts)?;
        Ok(WhisperEngine { state, vad, _ctx: ctx, language: opts.language.clone(), session_language: None, threads: opts.threads.max(1) as i32 })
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

    fn warmup(&mut self) -> Result<()> {
        let warm = vec![0.0f32; 16_000];
        // Only Whisper's GPU decode pass counts as a CUDA load failure; Silero VAD runs on the CPU (52-S1).
        let res = self.decode_partial(&warm, &DecodeOpts { audio_ctx: None, beam_size: 1, prompt: "" });
        #[cfg(feature = "cuda")]
        let res = res.map_err(|e| super::cuda_load_err(super::CudaFailure::LoadFailed(format!("warming up Whisper on GPU: {e:#}"))));
        res?;
        self.speech_ranges(&warm)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::sync::Arc;

    const MARKER: &str = "DICTATE-PRIVACY-MARKER-7f3a";

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Capture {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Sends `line` through the real callback at `level` and returns what the log of this thread received
    fn logged(level: u32, line: &str) -> String {
        let cap = Capture::default();
        let writer = cap.clone();
        let sub = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_ansi(false).with_writer(move || writer.clone()).finish();
        let text = CString::new(line).unwrap();
        tracing::subscriber::with_default(sub, || unsafe { whisper_log_trampoline(level, text.as_ptr(), std::ptr::null_mut()) });
        let out = String::from_utf8_lossy(&cap.0.lock().unwrap()).to_string();
        out
    }

    /// whisper.cpp built with `WHISPER_DEBUG` (every debug build of whisper-rs-sys) logs decoded tokens as text at DEBUG level
    #[test]
    fn native_debug_lines_with_decoded_text_never_reach_the_log() {
        let lines = [
            format!("whisper_full_with_state: prompt[3] = \u{2581}{MARKER}-prompt\n"),
            format!(
                "whisper_full_with_state: id =   2, decoder = 0, token =    420, p =  0.912, ts =        [?],  0.000, result_len =    4 '{MARKER}-token'\n"
            ),
            format!("whisper_full_with_state: beam search: decoder 1: from decoder 0: token = {MARKER}-beam, plog = -0.1, sum_logprobs = -0.4\n"),
        ];
        // DEBUG (1), no level (0) and continuation (5), also under the filter of `DICTATE_DEBUG`/`DICTATE_LOG=trace`
        for level in [0, 1, 5] {
            for line in &lines {
                let out = logged(level, line);
                assert!(out.is_empty(), "level {level} reached the log: {out}");
            }
        }
        // Unknown levels from a newer ggml are not logged either
        assert!(logged(9, &lines[0]).is_empty());
    }

    #[test]
    fn native_info_warn_and_error_lines_still_reach_the_log() {
        for (level, name) in [(2, "INFO"), (3, "WARN"), (4, "ERROR")] {
            let out = logged(level, "whisper_init_state: kv self size = 2.9 MB\n");
            assert!(out.contains(name) && out.contains("kv self size"), "level {level}: {out}");
        }
    }

    /// Builds a minimal structurally complete Whisper GGML file (`n_audio_layer = 1`, `n_text_layer = 1` -> 50 F32
    /// tensors, 1x1 mel filter, 1 vocab token). Used to verify structural checks without large weights.
    fn synthetic_whisper_ggml() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&GGML_FILE_MAGIC.to_le_bytes());
        // n_vocab, n_audio_ctx, n_audio_state, n_audio_head, n_audio_layer,
        // n_text_ctx, n_text_state, n_text_head, n_text_layer, n_mels, ftype (ALL_F32 = 0)
        for v in [10i32, 4, 4, 1, 1, 4, 4, 1, 1, 2, 0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        // Mel filters: n_mel = 2, n_fft = 2 -> 4 f32s (16 bytes).
        out.extend_from_slice(&2i32.to_le_bytes());
        out.extend_from_slice(&2i32.to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        // Vocab: 1 token ("a") + 1 empty token (multilingual models have empty tokens).
        out.extend_from_slice(&2i32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.push(b'a');
        out.extend_from_slice(&0u32.to_le_bytes());
        // 11 + 15*1 + 24*1 = 50 minimal F32 tensors (shape [4], 16 bytes each).
        for i in 0..50 {
            let name = if i < 22 { format!("encoder.t{i}") } else { format!("decoder.t{i}") };
            out.extend_from_slice(&1i32.to_le_bytes()); // n_dims = 1
            out.extend_from_slice(&(name.len() as i32).to_le_bytes());
            out.extend_from_slice(&0i32.to_le_bytes()); // GGML_TYPE_F32
            out.extend_from_slice(&4i32.to_le_bytes()); // ne[0] = 4
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&[0u8; 16]);
        }
        out
    }

    #[test]
    fn whisper_structural_check_classifies_broken_files_vs_external_errors() {
        let dir = std::env::temp_dir().join(format!("dictate-whisper-struct-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let model = dir.join("model.bin");

        // 1. Corrupt/non-GGML file -> ModelFileError.
        std::fs::write(&model, b"not a ggml file at all, just text padded past 48 bytes......").unwrap();
        let err = validate_whisper_file(&model).unwrap_err();
        assert!(super::super::is_model_file_error(&err), "{err:#}");

        // 2. Truncated header -> ModelFileError.
        std::fs::write(&model, GGML_FILE_MAGIC.to_le_bytes()).unwrap();
        let err = validate_whisper_file(&model).unwrap_err();
        assert!(super::super::is_model_file_error(&err), "{err:#}");

        // 3. Valid header, truncated body (52-S1 / 51-M1): MUST be ModelFileError, NEVER CudaLoadError.
        let complete = synthetic_whisper_ggml();
        // Truncate right inside the last tensor payload.
        std::fs::write(&model, &complete[..complete.len() - 8]).unwrap();
        let err = validate_whisper_file(&model).unwrap_err();
        assert!(super::super::is_model_file_error(&err), "truncated tensor body must be ModelFileError: {err:#}");
        assert!(super::super::cuda_failure(&err).is_none(), "truncated body must never look like CUDA failure: {err:#}");

        // Truncate immediately after the 48-byte header (valid header, missing body).
        std::fs::write(&model, &complete[..WHISPER_HEADER_BYTES]).unwrap();
        let cfg = EngineOptions { model_path: model.clone(), vad_model_path: dir.join("missing-vad.bin"), threads: 4, language: "de".into() };
        let err = WhisperEngine::load(&cfg).err().expect("header-only file must fail");
        assert!(super::super::is_model_file_error(&err), "header-only file must fail as ModelFileError: {err:#}");
        assert!(super::super::cuda_failure(&err).is_none(), "header-only file must never look like CUDA failure: {err:#}");

        // 4. Structurally sound GGML file passes validation; missing VAD fails as an external (non-file, non-CUDA) error.
        std::fs::write(&model, &complete).unwrap();
        validate_whisper_file(&model).unwrap();
        let err = WhisperEngine::load(&cfg).err().expect("missing VAD must fail");
        assert!(err.to_string().contains("VAD model not found"), "{err:#}");
        assert!(!super::super::is_model_file_error(&err), "missing VAD is outside the model file");
        assert!(super::super::cuda_failure(&err).is_none(), "missing VAD is not a CUDA failure");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn whisper_log_hook_detects_cpu_fallback_and_model_file_errors() {
        assert!(whisper_cpu_fallback_logged("whisper_backend_init_gpu: no GPU found"));
        assert!(whisper_cpu_fallback_logged("whisper_backend_init_gpu: failed to initialize CUDA0 backend"));
        assert!(!whisper_cpu_fallback_logged("whisper_backend_init_gpu: using CUDA0 backend"));

        assert!(whisper_model_file_error_logged("whisper_model_load: unknown tensor 'foo' in model file"));
        assert!(whisper_model_file_error_logged("whisper_model_load: ERROR not all tensors loaded from model file"));
        assert!(whisper_model_file_error_logged("whisper_model_load: invalid model (bad ftype value 99)"));
        assert!(!whisper_model_file_error_logged("ggml_backend_cuda_buffer_type_alloc_buffer: failed to allocate"));
    }

    #[test]
    fn whisper_log_watch_catches_cpu_fallback_during_create_state() {
        let model = Path::new("/tmp/model.bin");
        // Context init succeeds on GPU, then `whisper_init_state` logs a silent GPU->CPU fallback (R2-M2).
        let err = init_whisper_with_watch(
            model,
            true,
            || Ok::<_, &str>(()),
            |_| {
                let line = c"whisper_backend_init_gpu: failed to initialize CUDA0 backend\n";
                unsafe { whisper_log_trampoline(4, line.as_ptr(), std::ptr::null_mut()) };
                Ok::<_, &str>(())
            },
        )
        .unwrap_err();
        assert!(matches!(super::super::cuda_failure(&err), Some(super::super::CudaFailure::LoadFailed(_))), "expected CudaFailure::LoadFailed, got {err:#}");
        assert!(!WHISPER_WATCHING.load(Ordering::Acquire), "watch must turn off after init");

        // In a non-CUDA build, the same log line during `create_state` is accepted.
        init_whisper_with_watch(
            model,
            false,
            || Ok::<_, &str>(()),
            |_| {
                let line = c"whisper_backend_init_gpu: no GPU found\n";
                unsafe { whisper_log_trampoline(2, line.as_ptr(), std::ptr::null_mut()) };
                Ok::<_, &str>(())
            },
        )
        .unwrap();
    }

    #[test]
    fn cuda_vram_gate_rejects_short_vram_and_query_errors() {
        let model_bytes = 574 * 1024 * 1024; // ~574 MiB (large-v3-turbo-q5_0)
                                             // Below model + 512 MiB compute margin -> CudaFailure::LoadFailed (never reaches whisper.cpp).
        let low = check_cuda_vram(model_bytes, Ok(900 * 1024 * 1024)).unwrap_err();
        assert!(
            matches!(super::super::cuda_failure(&low), Some(super::super::CudaFailure::LoadFailed(m)) if m.contains("insufficient free GPU VRAM")),
            "{low:#}"
        );
        // CUDA runtime error -> CudaFailure::LoadFailed (no abort).
        let qerr = check_cuda_vram(model_bytes, Err(2)).unwrap_err();
        assert!(matches!(super::super::cuda_failure(&qerr), Some(super::super::CudaFailure::LoadFailed(m)) if m.contains("error 2")), "{qerr:#}");
        // Sufficient free VRAM -> passes.
        check_cuda_vram(model_bytes, Ok(1200 * 1024 * 1024)).unwrap();
    }
}
