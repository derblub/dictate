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

//! `dictate bench <model>`: benchmarks a speech model on user-supplied recordings (E7, `PLAN-features.md`).
//!
//! Measures load time, warm-up time, final-pass latency and RTF per file, live-preview latency on a growing phrase
//! (250 ms step, 1–15 s; respecting `Capabilities::preview_window` by default, or uncapped with `--no-preview-cap`),
//! pooled and per-clip CER/WER with explicit normalization, and peak RAM / VRAM. Never logs or prints reference or
//! transcript wording.

use crate::config::Config;
use crate::engine::{self, DecodeOpts, Engine};
use crate::models::{self, CatalogEntry, Engine as CatalogEngine, Languages};
use crate::stream::RATE;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Top-level JSON format version for `dictate bench` (`--json` and `--list --json`).
pub const BENCH_SCHEMA_VERSION: u32 = 1;

/// Polling interval for per-PID `nvidia-smi` VRAM sampling (fixed checkpoints still run after load, warm-up, final pass, and finish).
const VRAM_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Step size of the growing-phrase live-preview simulation (dictate's live tick interval).
pub const LIVE_STEP_MS: u64 = 250;
const LIVE_STEP_SAMPLES: usize = (RATE as u64 * LIVE_STEP_MS / 1000) as usize; // 4000
const LIVE_MIN_SAMPLES: usize = RATE; // 1.0 s
const LIVE_MAX_SAMPLES: usize = RATE * 15; // 15.0 s

/// Human-readable description of the CER/WER normalization applied to both reference and hypothesis.
pub const NORMALIZATION_DESC: &str =
    "lowercase, hyphens/dashes to spaces, strip other punctuation (keep Unicode letters and digits), collapse whitespace; WER on words, CER on normalized characters";

/// Supported audio extensions scanned in a benchmark folder (preferring `.wav` if multiple share a stem).
const AUDIO_EXTENSIONS: &[&str] = &["wav", "flac", "mp3", "ogg", "m4a", "aac", "webm", "mkv"];

/// Resolved model target for `dictate bench <model>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedModel {
    pub spec: String,
    pub catalog_id: Option<String>,
    pub path: PathBuf,
}

/// Resolves a `<model>` argument: catalog ID, explicit file/folder path, or filename inside `models_dir`.
pub fn resolve_model_in(spec: &str, models_dir: &Path) -> Result<ResolvedModel> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        bail!("model name or path must not be empty; run `dictate bench --list` to see catalog models");
    }
    if let Some(entry) = models::find(trimmed) {
        if entry.engine == CatalogEngine::SileroVad {
            bail!("'{}' is the Silero VAD model, not a speech recognition model; run `dictate bench --list` to see speech models", entry.id);
        }
        return Ok(ResolvedModel { spec: trimmed.into(), catalog_id: Some(entry.id.into()), path: models::entry_path_in(entry, models_dir) });
    }
    let expanded = crate::config::expand_tilde(trimmed);
    let path = if expanded.exists() {
        expanded
    } else {
        let in_dir = models_dir.join(trimmed);
        if in_dir.exists() {
            in_dir
        } else {
            expanded
        }
    };
    let catalog_id =
        models::CATALOG.iter().find(|e| e.engine != CatalogEngine::SileroVad && models::entry_path_in(e, models_dir) == path).map(|e| e.id.to_string());
    Ok(ResolvedModel { spec: trimmed.into(), catalog_id, path })
}

/// One row of `dictate bench --list`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CatalogRow {
    pub id: String,
    pub engine: String,
    pub status: String,
    pub installed: bool,
    pub available: bool,
    pub path: String,
    pub disk_bytes: u64,
    pub ram_mib: Option<u32>,
    pub vram_mib: Option<u32>,
    pub languages: String,
    pub license: String,
    pub attribution: String,
    pub note: String,
}

/// Validates a `<model>` argument before checking `--dir` or decoding audio: accepts known speech catalog IDs
/// (even if not yet downloaded) and existing local paths; rejects empty specs, Silero VAD, and unknown non-existent names.
pub fn validate_model_spec_in(spec: &str, models_dir: &Path) -> Result<ResolvedModel> {
    let resolved = resolve_model_in(spec, models_dir)?;
    if resolved.catalog_id.is_none() && !resolved.path.exists() {
        bail!(
            "unknown model '{}' (not a catalog ID and '{}' does not exist); run `dictate bench --list` to see catalog models",
            resolved.spec,
            resolved.path.display()
        );
    }
    Ok(resolved)
}

/// Returns `true` if a dictate daemon is actively listening on `sock` (opens and immediately closes the connection
/// without sending any request).
pub fn daemon_socket_active(sock: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(sock).is_ok()
}

/// Output of `dictate bench --list`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CatalogListing {
    pub schema: u32,
    pub models_dir: String,
    pub silero_vad_installed: bool,
    pub models: Vec<CatalogRow>,
}

fn engine_label(engine: CatalogEngine, cuda: bool) -> &'static str {
    match engine {
        CatalogEngine::Whisper if cuda => "Whisper (CUDA)",
        CatalogEngine::Whisper => "Whisper (CPU)",
        CatalogEngine::Parakeet if cuda => "Parakeet (CPU/CUDA)",
        CatalogEngine::Parakeet => "Parakeet (CPU)",
        CatalogEngine::SileroVad => "Silero VAD",
    }
}

fn languages_label(languages: Languages) -> String {
    match languages {
        Languages::Multilingual => "multilingual".into(),
        Languages::Listed(list) => format!("{} languages", list.len()),
        Languages::Independent => "language-independent".into(),
    }
}

/// Collects catalog speech models with their local install and build availability status.
pub fn list_catalog_in(models_dir: &Path, onnx: bool, cuda: bool) -> CatalogListing {
    let vad = models::default_vad_entry();
    let silero_vad_installed = models::is_entry_installed_in(vad, models_dir);
    let models = models::CATALOG.iter().filter(|e| e.engine != CatalogEngine::SileroVad).map(|entry| catalog_row(entry, models_dir, onnx, cuda)).collect();
    CatalogListing { schema: BENCH_SCHEMA_VERSION, models_dir: models_dir.display().to_string(), silero_vad_installed, models }
}

fn catalog_row(entry: &CatalogEntry, models_dir: &Path, onnx: bool, cuda: bool) -> CatalogRow {
    let available = models::engine_unavailable(entry.engine, onnx).is_none();
    let installed = models::is_entry_installed_in(entry, models_dir);
    let status = if !available {
        "unavailable (no ONNX)".into()
    } else if installed {
        "installed".into()
    } else {
        "not installed".into()
    };
    CatalogRow {
        id: entry.id.into(),
        engine: engine_label(entry.engine, cuda).into(),
        status,
        installed,
        available,
        path: models::entry_path_in(entry, models_dir).display().to_string(),
        disk_bytes: entry.disk_bytes(),
        ram_mib: entry.expected_ram_mib(),
        vram_mib: if cuda { entry.vram_mib } else { None },
        languages: languages_label(entry.languages),
        license: entry.license.into(),
        attribution: entry.attribution.into(),
        note: entry.note.into(),
    }
}

/// Formats `dictate bench --list` as a human-readable table.
pub fn format_catalog_table(listing: &CatalogListing) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Catalog models (directory: {})", listing.models_dir);
    let _ = writeln!(out);
    let _ = writeln!(out, "{:<26} {:<15} {:<22} {:>8} {:>9} {:>9}  LICENSE", "ID", "ENGINE", "STATUS", "DISK", "RAM", "VRAM");
    let _ = writeln!(out, "{}", "-".repeat(104));
    for m in &listing.models {
        let disk = format!("{:.0} MB", m.disk_bytes as f64 / 1_000_000.0);
        let ram = m.ram_mib.map_or_else(|| "-".into(), |v| format!("{v} MiB"));
        let vram = m.vram_mib.map_or_else(|| "-".into(), |v| format!("{v} MiB"));
        let _ = writeln!(out, "{:<26} {:<15} {:<22} {:>8} {:>9} {:>9}  {}", m.id, m.engine, m.status, disk, ram, vram, m.license);
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "Silero VAD ({}): {}", models::SILERO_VAD_ID, if listing.silero_vad_installed { "installed" } else { "not installed" });
    out
}

/// One decoded benchmark clip (and optional reference transcript read from `<id>.txt`).
///
/// Deliberately omits `Debug` on the reference text so clip wording can never leak through debug formatting.
pub struct BenchClip {
    pub id: String,
    pub pcm: Vec<f32>,
    reference: Option<String>,
}

impl BenchClip {
    pub fn new(id: impl Into<String>, pcm: Vec<f32>, reference: Option<String>) -> Self {
        let reference = reference.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        Self { id: id.into(), pcm, reference }
    }

    pub fn has_reference(&self) -> bool {
        self.reference.is_some()
    }
}

fn audio_ext_rank(path: &Path) -> Option<usize> {
    let ext = path.extension()?.to_str()?;
    AUDIO_EXTENSIONS.iter().position(|candidate| ext.eq_ignore_ascii_case(candidate))
}

/// Decoded clips loaded from a benchmark folder, plus count of `<id>.txt` files without a matching audio file.
pub struct LoadedClips {
    pub clips: Vec<BenchClip>,
    pub unmatched_txt: usize,
}

/// Loads all audio clips (`<id>.wav` or other supported formats) and optional `<id>.txt` references from `dir`.
pub fn load_clips_from_dir(dir: &Path) -> Result<LoadedClips> {
    if !dir.exists() {
        bail!("benchmark directory does not exist: {}", dir.display());
    }
    if !dir.is_dir() {
        bail!("benchmark path is not a directory: {}", dir.display());
    }
    let mut by_id: BTreeMap<String, (usize, PathBuf)> = BTreeMap::new();
    let mut txt_by_id: BTreeMap<String, PathBuf> = BTreeMap::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading directory {}", dir.display()))? {
        let entry = entry.with_context(|| format!("reading entry in {}", dir.display()))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if ext.eq_ignore_ascii_case("txt") {
                // Prefer exact lowercase `.txt` if both `.txt` and `.TXT` exist on a case-sensitive filesystem.
                let prefer = ext == "txt" || !txt_by_id.contains_key(stem);
                if prefer {
                    txt_by_id.insert(stem.to_string(), path);
                }
                continue;
            }
        }
        let Some(rank) = audio_ext_rank(&path) else { continue };
        let replace = by_id.get(stem).is_none_or(|(prev_rank, _)| rank < *prev_rank);
        if replace {
            by_id.insert(stem.to_string(), (rank, path));
        }
    }
    if by_id.is_empty() {
        bail!("no audio files found in {} (expected <id>.wav files and optional <id>.txt references)", dir.display());
    }
    let unmatched_txt = txt_by_id.keys().filter(|stem| !by_id.contains_key(*stem)).count();
    let mut clips = Vec::with_capacity(by_id.len());
    for (id, (_, audio_path)) in by_id {
        let pcm = crate::decode::read_16k_mono_any(&audio_path).with_context(|| format!("decoding {}", audio_path.display()))?;
        if pcm.is_empty() {
            bail!("audio file is empty: {}", audio_path.display());
        }
        let reference = if let Some(txt_path) = txt_by_id.get(&id) {
            Some(std::fs::read_to_string(txt_path).with_context(|| format!("reading reference {}", txt_path.display()))?)
        } else {
            None
        };
        clips.push(BenchClip::new(id, pcm, reference));
    }
    Ok(LoadedClips { clips, unmatched_txt })
}

/// Normalizes text for CER/WER comparison: lowercase, hyphens/dashes to spaces, drop all other punctuation (preserving
/// Unicode letters and digits), collapse whitespace.
pub fn normalize_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if c.is_whitespace() || matches!(c, '-' | '\u{2010}'..='\u{2015}') {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Levenshtein edit distance over slices of arbitrary comparable tokens (characters or words).
pub fn edit_distance<T: PartialEq>(a: &[T], b: &[T]) -> usize {
    let mut dp: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = dp[0];
        dp[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = dp[j + 1];
            let cost = usize::from(ca != cb);
            dp[j + 1] = (prev + cost).min(dp[j + 1] + 1).min(dp[j] + 1);
            prev = cur;
        }
    }
    dp[b.len()]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScoreCounts {
    pub char_errors: usize,
    pub ref_chars: usize,
    pub word_errors: usize,
    pub ref_words: usize,
}

/// Computes normalized character and word edit counts between `reference` and `hypothesis`.
pub fn score_pair(reference: &str, hypothesis: &str) -> ScoreCounts {
    let nr = normalize_text(reference);
    let nh = normalize_text(hypothesis);
    let r_chars: Vec<char> = nr.chars().collect();
    let h_chars: Vec<char> = nh.chars().collect();
    let r_words: Vec<&str> = nr.split_whitespace().collect();
    let h_words: Vec<&str> = nh.split_whitespace().collect();
    ScoreCounts {
        char_errors: edit_distance(&r_chars, &h_chars),
        ref_chars: r_chars.len(),
        word_errors: edit_distance(&r_words, &h_words),
        ref_words: r_words.len(),
    }
}

/// Linear-interpolation percentile matching `numpy.percentile` (`p` in `0.0..=100.0`).
pub fn percentile_linear(values: &[f64], p: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut s = values.to_vec();
    s.sort_by(f64::total_cmp);
    if s.len() == 1 {
        return s[0];
    }
    let pos = (p.clamp(0.0, 100.0) / 100.0) * (s.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    s[lo] + (s[hi] - s[lo]) * (pos - lo as f64)
}

fn parse_proc_status_mib(status: &str, field: &str) -> Option<f64> {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix(field) {
            let kib: f64 = rest.trim().trim_end_matches("kB").trim().parse().ok()?;
            return Some(kib / 1024.0);
        }
    }
    None
}

/// Parses `VmHWM:` (in KiB) from `/proc/self/status` text into MiB.
pub fn parse_vm_hwm_mib(status: &str) -> Option<f64> {
    parse_proc_status_mib(status, "VmHWM:")
}

/// Parses `VmRSS:` (in KiB) from `/proc/self/status` text into MiB.
pub fn parse_vm_rss_mib(status: &str) -> Option<f64> {
    parse_proc_status_mib(status, "VmRSS:")
}

fn read_vm_hwm_mib() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    parse_vm_hwm_mib(&status)
}

fn read_vm_rss_mib() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    parse_vm_rss_mib(&status)
}

/// Parses `nvidia-smi --query-compute-apps=pid,used_gpu_memory --format=csv,noheader,nounits` output for `pid`.
pub fn parse_nvidia_smi_pid_mib(output: &str, pid: u32) -> Option<u64> {
    let mut total: u64 = 0;
    let mut found = false;
    for line in output.lines() {
        let mut parts = line.split(',');
        let Some(p_str) = parts.next() else { continue };
        let Some(m_str) = parts.next() else { continue };
        let Ok(row_pid) = p_str.trim().parse::<u32>() else { continue };
        if row_pid != pid {
            continue;
        }
        if let Ok(mib) = m_str.trim().parse::<u64>() {
            total = total.saturating_add(mib);
            found = true;
        }
    }
    found.then_some(total)
}

fn query_nvidia_smi_pid_mib(pid: u32) -> Option<u64> {
    let out = Command::new("nvidia-smi").args(["--query-compute-apps=pid,used_gpu_memory", "--format=csv,noheader,nounits"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_nvidia_smi_pid_mib(&text, pid)
}

/// Disk size of a model file or folder in bytes.
pub fn disk_bytes_on_disk(path: &Path) -> u64 {
    let Ok(meta) = std::fs::metadata(path) else { return 0 };
    if meta.is_file() {
        return meta.len();
    }
    if meta.is_dir() {
        let Ok(rd) = std::fs::read_dir(path) else { return 0 };
        return rd.flatten().filter_map(|e| e.metadata().ok().filter(|m| m.is_file()).map(|m| m.len())).sum();
    }
    0
}

/// Peak RAM / VRAM sampler interface (injectable so dummy-engine tests never spawn `nvidia-smi`).
pub trait MemoryProbe {
    fn sample_after_load(&mut self);
    fn sample_checkpoint(&mut self);
    fn finish(self: Box<Self>) -> MemorySummary;
}

/// Linux `/proc/self/status` (`VmRSS` baseline / after-load, `VmHWM` peak) plus optional per-PID `nvidia-smi` VRAM polling for GPU engines.
pub struct ProcessMemoryProbe {
    uses_gpu: bool,
    pid: u32,
    ram_baseline_mib: Option<f64>,
    ram_after_load_mib: Option<f64>,
    vram_peak: Arc<AtomicU64>,
    vram_seen: Arc<AtomicBool>,
    stop_tx: Option<mpsc::Sender<()>>,
    sampler: Option<JoinHandle<()>>,
}

impl ProcessMemoryProbe {
    pub fn start(uses_gpu: bool) -> Self {
        let pid = std::process::id();
        let ram_baseline_mib = read_vm_rss_mib();
        let vram_peak = Arc::new(AtomicU64::new(0));
        let vram_seen = Arc::new(AtomicBool::new(false));
        let (stop_tx, sampler) = if uses_gpu {
            let (tx, rx) = mpsc::channel::<()>();
            let (vp, vs) = (vram_peak.clone(), vram_seen.clone());
            let h = std::thread::Builder::new()
                .name("dictate-bench-vram".into())
                .spawn(move || loop {
                    if let Some(mib) = query_nvidia_smi_pid_mib(pid) {
                        vp.fetch_max(mib, Ordering::Relaxed);
                        vs.store(true, Ordering::Relaxed);
                    }
                    match rx.recv_timeout(VRAM_POLL_INTERVAL) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                })
                .ok();
            (Some(tx), h)
        } else {
            (None, None)
        };
        Self { uses_gpu, pid, ram_baseline_mib, ram_after_load_mib: None, vram_peak, vram_seen, stop_tx, sampler }
    }

    fn poll_vram_now(&self) {
        if self.uses_gpu {
            if let Some(mib) = query_nvidia_smi_pid_mib(self.pid) {
                self.vram_peak.fetch_max(mib, Ordering::Relaxed);
                self.vram_seen.store(true, Ordering::Relaxed);
            }
        }
    }
}

impl MemoryProbe for ProcessMemoryProbe {
    fn sample_after_load(&mut self) {
        // 56-M1: record resident set (VmRSS) right after load, rather than cumulative peak (VmHWM).
        self.ram_after_load_mib = read_vm_rss_mib();
        self.poll_vram_now();
    }

    fn sample_checkpoint(&mut self) {
        self.poll_vram_now();
    }

    fn finish(mut self: Box<Self>) -> MemorySummary {
        self.poll_vram_now();
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(h) = self.sampler.take() {
            let _ = h.join();
        }
        let ram_peak_mib = read_vm_hwm_mib();
        let ram_delta_mib = match (ram_peak_mib, self.ram_baseline_mib) {
            (Some(peak), Some(base)) => Some((peak - base).max(0.0)),
            _ => None,
        };
        let vram_peak_mib = if !self.uses_gpu {
            Some(0)
        } else if self.vram_seen.load(Ordering::Relaxed) {
            Some(self.vram_peak.load(Ordering::Relaxed))
        } else {
            None
        };
        MemorySummary { ram_baseline_mib: self.ram_baseline_mib, ram_after_load_mib: self.ram_after_load_mib, ram_peak_mib, ram_delta_mib, vram_peak_mib }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    pub spec: String,
    pub catalog_id: Option<String>,
    pub path: String,
    pub engine: String,
    pub disk_bytes: u64,
    pub preview_window_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchConfigSummary {
    pub threads: usize,
    pub language: Option<String>,
    pub final_beam_size: usize,
    pub preview_cap_applied: bool,
    pub preview_cap_ms: Option<u64>,
    pub source_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TimingSummary {
    pub load_ms: f64,
    pub warmup_ms: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MemorySummary {
    pub ram_baseline_mib: Option<f64>,
    pub ram_after_load_mib: Option<f64>,
    pub ram_peak_mib: Option<f64>,
    pub ram_delta_mib: Option<f64>,
    pub vram_peak_mib: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FinalSummary {
    pub clips: usize,
    pub audio_total_s: f64,
    pub total_ms: f64,
    pub mean_ms: f64,
    pub median_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
    pub rtf_total: f64,
    pub rtf_mean: f64,
    pub rtf_p95: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewBand {
    pub label: String,
    pub passes: usize,
    pub median_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub max_ms: Option<f64>,
    pub within_250ms_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LivePreviewSummary {
    pub tick_ms: u64,
    pub max_phrase_s: f64,
    pub passes: usize,
    pub cap_applied: bool,
    pub window_ms: Option<u64>,
    pub all: PreviewBand,
    pub bands: Vec<PreviewBand>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AccuracySummary {
    pub scored_clips: usize,
    pub cer: f64,
    pub wer: f64,
    pub char_errors: usize,
    pub ref_chars: usize,
    pub word_errors: usize,
    pub ref_words: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClipResult {
    pub id: String,
    pub audio_s: f64,
    pub final_ms: f64,
    pub rtf: f64,
    pub has_reference: bool,
    pub cer: Option<f64>,
    pub wer: Option<f64>,
    pub char_errors: Option<usize>,
    pub ref_chars: Option<usize>,
    pub word_errors: Option<usize>,
    pub ref_words: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchReport {
    pub schema: u32,
    pub model: ModelInfo,
    pub config: BenchConfigSummary,
    pub timing: TimingSummary,
    pub memory: MemorySummary,
    pub final_pass: FinalSummary,
    pub live_preview: LivePreviewSummary,
    pub accuracy: Option<AccuracySummary>,
    pub normalization: &'static str,
    pub unmatched_txt: usize,
    pub clips: Vec<ClipResult>,
}

/// Options controlling a benchmark run.
#[derive(Debug, Clone, Default)]
pub struct BenchRunOpts {
    pub no_preview_cap: bool,
    pub source_dir: Option<PathBuf>,
    pub unmatched_txt: usize,
}

/// Builds the growing-phrase audio buffer (up to 15 s): prefers the longest single clip when it reaches 15 s,
/// otherwise concatenates clips in order up to 15 s.
fn build_live_phrase(clips: &[BenchClip]) -> Vec<f32> {
    if let Some(longest) = clips.iter().max_by_key(|c| c.pcm.len()) {
        if longest.pcm.len() >= LIVE_MAX_SAMPLES {
            return longest.pcm[..LIVE_MAX_SAMPLES].to_vec();
        }
    }
    let mut out = Vec::with_capacity(LIVE_MAX_SAMPLES);
    for clip in clips {
        let take = (LIVE_MAX_SAMPLES - out.len()).min(clip.pcm.len());
        out.extend_from_slice(&clip.pcm[..take]);
        if out.len() >= LIVE_MAX_SAMPLES {
            break;
        }
    }
    out
}

fn summarize_band(label: &str, ms: &[f64]) -> PreviewBand {
    let passes = ms.len();
    if passes == 0 {
        return PreviewBand { label: label.into(), passes: 0, median_ms: None, p95_ms: None, max_ms: None, within_250ms_pct: None };
    }
    let within = 100.0 * ms.iter().filter(|&&v| v <= LIVE_STEP_MS as f64).count() as f64 / passes as f64;
    PreviewBand {
        label: label.into(),
        passes,
        median_ms: Some(percentile_linear(ms, 50.0)),
        p95_ms: Some(percentile_linear(ms, 95.0)),
        max_ms: Some(ms.iter().copied().fold(0.0_f64, f64::max)),
        within_250ms_pct: Some(within),
    }
}

/// Runs the full benchmark against an injected engine loader (loads the engine exactly once).
/// The loader returns `(engine, engine_label)`.
pub fn run_with_loader<F>(
    load_engine: F,
    cfg: &Config,
    mut model: ModelInfo,
    clips: &[BenchClip],
    opts: &BenchRunOpts,
    mut mem: Box<dyn MemoryProbe>,
) -> Result<BenchReport>
where
    F: FnOnce() -> Result<(Box<dyn Engine>, String)>,
{
    if clips.is_empty() {
        bail!("no audio clips provided for benchmark");
    }

    let t_load = Instant::now();
    let (mut engine, engine_label) = load_engine()?;
    let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;
    model.engine = engine_label;
    mem.sample_after_load();

    let caps = engine.capabilities();
    model.preview_window_ms = caps.preview_window.map(|d| d.as_millis() as u64);

    let t_warm = Instant::now();
    engine::warm_up(engine.as_mut())?;
    let warmup_ms = t_warm.elapsed().as_secs_f64() * 1000.0;
    #[cfg(feature = "onnx")]
    if model.engine == "Parakeet (CPU)" {
        let _ = write!(model.engine, " · {}", engine::encoder_status(Path::new(&model.path)));
    }
    mem.sample_checkpoint();

    // 1. Final pass per clip (no file I/O inside the timer; never log or retain transcripts).
    let mut clip_results = Vec::with_capacity(clips.len());
    let mut final_ms_all = Vec::with_capacity(clips.len());
    let mut rtf_all = Vec::with_capacity(clips.len());
    let mut audio_total_s = 0.0_f64;
    let mut total_ms = 0.0_f64;
    let mut scored_clips = 0usize;
    let mut total_char_err = 0usize;
    let mut total_ref_chars = 0usize;
    let mut total_word_err = 0usize;
    let mut total_ref_words = 0usize;

    for clip in clips {
        let audio_s = clip.pcm.len() as f64 / RATE as f64;
        let t = Instant::now();
        // Built inside the timer, as `decode_batch` did before it took options: the prompt string is part of the pass.
        let decode_options = crate::core_options::decode(cfg);
        let segs = engine::decode_batch(engine.as_mut(), &decode_options, &clip.pcm, None)?;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let rtf = if audio_s > 0.0 { (ms / 1000.0) / audio_s } else { 0.0 };

        audio_total_s += audio_s;
        total_ms += ms;
        final_ms_all.push(ms);
        rtf_all.push(rtf);

        let (has_reference, cer, wer, char_errors, ref_chars, word_errors, ref_words) = if let Some(ref_text) = clip.reference.as_deref() {
            let hyp = segs.iter().map(|s| s.text.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
            let sc = score_pair(ref_text, &hyp);
            drop(hyp);
            scored_clips += 1;
            total_char_err += sc.char_errors;
            total_ref_chars += sc.ref_chars;
            total_word_err += sc.word_errors;
            total_ref_words += sc.ref_words;
            let c = if sc.ref_chars > 0 { sc.char_errors as f64 / sc.ref_chars as f64 } else { 0.0 };
            let w = if sc.ref_words > 0 { sc.word_errors as f64 / sc.ref_words as f64 } else { 0.0 };
            (true, Some(c), Some(w), Some(sc.char_errors), Some(sc.ref_chars), Some(sc.word_errors), Some(sc.ref_words))
        } else {
            drop(segs);
            (false, None, None, None, None, None, None)
        };

        tracing::info!(clip = %clip.id, audio_s = format_args!("{audio_s:.2}"), final_ms = format_args!("{ms:.1}"), has_reference, "bench final pass");

        clip_results.push(ClipResult {
            id: clip.id.clone(),
            audio_s,
            final_ms: ms,
            rtf,
            has_reference,
            cer,
            wer,
            char_errors,
            ref_chars,
            word_errors,
            ref_words,
        });
    }
    mem.sample_checkpoint();

    // 2. Live preview with growing phrase (250 ms step, 1.0..=15.0 s).
    let phrase = build_live_phrase(clips);
    let preview_window = (!opts.no_preview_cap).then_some(caps.preview_window).flatten();
    let cap_samples = preview_window.map(|d| (d.as_secs_f64() * RATE as f64).round() as usize).filter(|&n| n > 0);
    let prompt_base = crate::pipeline::vocabulary::prompt_base(cfg);
    let prompt = caps.prompt(&prompt_base);

    let mut passes: Vec<(f64, f64)> = Vec::new();
    let mut len = LIVE_MIN_SAMPLES;
    while len <= phrase.len() && len <= LIVE_MAX_SAMPLES {
        let slice = match cap_samples {
            Some(win) if len > win => &phrase[len - win..len],
            _ => &phrase[..len],
        };
        let frames = slice.len().div_ceil(320) as i32 + 64;
        let d_opts = DecodeOpts { audio_ctx: Some(frames.clamp(384, 1500)), beam_size: 1, prompt };
        let t = Instant::now();
        let segs = engine.decode_partial(slice, &d_opts)?;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        drop(segs);
        passes.push((len as f64 / RATE as f64, ms));
        len += LIVE_STEP_SAMPLES;
    }

    // Finish memory sampling while the engine is still resident so peak VRAM reflects loaded weights.
    #[cfg(feature = "onnx")]
    if model.engine == "Parakeet (CUDA)" && !engine::using_cuda(Path::new(&model.path)) {
        bail!("Parakeet switched to the CPU during the benchmark");
    }
    let memory = mem.finish();
    drop(engine);

    let all_live_ms: Vec<f64> = passes.iter().map(|&(_, ms)| ms).collect();
    let band_defs = [("1-2 s", 1.0_f64, 2.0_f64), ("2-4 s", 2.0, 4.0), ("4-8 s", 4.0, 8.0), ("8-15 s", 8.0, 15.01)];
    let bands: Vec<PreviewBand> = band_defs
        .iter()
        .filter_map(|&(label, lo, hi)| {
            let xs: Vec<f64> = passes.iter().filter(|&&(s, _)| s >= lo && s < hi).map(|&(_, ms)| ms).collect();
            (!xs.is_empty()).then(|| summarize_band(label, &xs))
        })
        .collect();
    let max_phrase_s = passes.last().map_or(0.0, |&(s, _)| s);

    let final_pass = FinalSummary {
        clips: clips.len(),
        audio_total_s,
        total_ms,
        mean_ms: total_ms / clips.len() as f64,
        median_ms: percentile_linear(&final_ms_all, 50.0),
        p95_ms: percentile_linear(&final_ms_all, 95.0),
        max_ms: final_ms_all.iter().copied().fold(0.0_f64, f64::max),
        rtf_total: if audio_total_s > 0.0 { (total_ms / 1000.0) / audio_total_s } else { 0.0 },
        rtf_mean: rtf_all.iter().sum::<f64>() / rtf_all.len() as f64,
        rtf_p95: percentile_linear(&rtf_all, 95.0),
    };

    let accuracy = (scored_clips > 0).then(|| AccuracySummary {
        scored_clips,
        cer: if total_ref_chars > 0 { total_char_err as f64 / total_ref_chars as f64 } else { 0.0 },
        wer: if total_ref_words > 0 { total_word_err as f64 / total_ref_words as f64 } else { 0.0 },
        char_errors: total_char_err,
        ref_chars: total_ref_chars,
        word_errors: total_word_err,
        ref_words: total_ref_words,
    });

    let live_preview = LivePreviewSummary {
        tick_ms: LIVE_STEP_MS,
        max_phrase_s,
        passes: passes.len(),
        cap_applied: cap_samples.is_some(),
        window_ms: preview_window.map(|d| d.as_millis() as u64),
        all: summarize_band("all", &all_live_ms),
        bands,
    };

    let config = BenchConfigSummary {
        threads: cfg.threads.max(1),
        language: caps.language_hint.then(|| cfg.language.clone()),
        final_beam_size: cfg.final_beam_size,
        preview_cap_applied: cap_samples.is_some(),
        preview_cap_ms: preview_window.map(|d| d.as_millis() as u64),
        source_dir: opts.source_dir.as_ref().map(|p| p.display().to_string()),
    };

    tracing::info!(
        engine = %model.engine,
        load_ms = format_args!("{load_ms:.1}"),
        warmup_ms = format_args!("{warmup_ms:.1}"),
        clips = clips.len(),
        scored_clips,
        live_passes = live_preview.passes,
        "bench complete"
    );

    Ok(BenchReport {
        schema: BENCH_SCHEMA_VERSION,
        model,
        config,
        timing: TimingSummary { load_ms, warmup_ms },
        memory,
        final_pass,
        live_preview,
        accuracy,
        normalization: NORMALIZATION_DESC,
        unmatched_txt: opts.unmatched_txt,
        clips: clip_results,
    })
}

/// Short help text printed when `dictate bench <model>` is invoked without `--dir` (exits with code 2).
pub fn missing_dir_help(model_spec: &str) -> String {
    let model = if model_spec.trim().is_empty() { "<model>" } else { model_spec.trim() };
    format!(
        "dictate bench needs a folder of your own recordings (--dir <folder>).\n\
         Record 3 to 5 of your own sentences as <id>.wav with the spoken text in <id>.txt (optional; without .txt, only latency is measured), then run:\n\
         \x20 dictate bench {model} --dir <folder>"
    )
}

/// Runs `dictate bench <model>` against the real speech engine (loads once, automatic CUDA fallback always off).
pub fn run(cfg: &Config, model_spec: &str, dir: &Path, no_preview_cap: bool) -> Result<BenchReport> {
    let resolved = validate_model_spec_in(model_spec, &models::models_dir())?;
    let loaded_clips = load_clips_from_dir(dir)?;
    let bench_cfg = cfg.with_model(&resolved.path.display().to_string());
    let uses_gpu = models::uses_gpu(&resolved.path, cfg.parakeet_device == "cuda");
    if uses_gpu && crate::protocol::socket_path().is_ok_and(|s| daemon_socket_active(&s)) {
        eprintln!(
            "dictate bench: note: the dictate daemon is running; bench loads its own copy of the model into VRAM (with large models and little free VRAM, stop the daemon or let it unload first)."
        );
    }
    let probe = Box::new(ProcessMemoryProbe::start(uses_gpu));
    let disk_bytes = disk_bytes_on_disk(&resolved.path);

    // Load once without silent CUDA->Parakeet fallback so bench always measures the requested model.
    let loader_cfg = bench_cfg.clone();
    let opts = BenchRunOpts { no_preview_cap, source_dir: Some(dir.to_path_buf()), unmatched_txt: loaded_clips.unmatched_txt };
    let model = ModelInfo {
        spec: resolved.spec,
        catalog_id: resolved.catalog_id,
        path: resolved.path.display().to_string(),
        engine: String::new(),
        disk_bytes,
        preview_window_ms: None,
    };
    run_with_loader(
        || {
            let loaded = engine::load_with_fallback(&crate::core_options::engine(&loader_cfg), false)?;
            Ok((loaded.engine, loaded.status.engine))
        },
        &bench_cfg,
        model,
        &loaded_clips.clips,
        &opts,
        probe,
    )
}

/// Formats a [`BenchReport`] as a human-readable summary and per-clip table (never includes clip wording).
pub fn format_table(r: &BenchReport) -> String {
    let mut out = String::new();
    let model_name = r.model.catalog_id.as_deref().unwrap_or(&r.model.spec);
    let _ = writeln!(out, "Model:   {} ({})", model_name, r.model.engine);
    let _ = writeln!(out, "Path:    {} ({:.0} MB on disk)", r.model.path, r.model.disk_bytes as f64 / 1_000_000.0);
    let lang = r.config.language.as_deref().unwrap_or("auto (language hint not used)");
    let preview_mode = match (r.live_preview.cap_applied, r.model.preview_window_ms) {
        (true, Some(ms)) => format!("capped at {:.1} s (engine preview_window)", ms as f64 / 1000.0),
        (false, Some(ms)) => format!("uncapped (--no-preview-cap; engine preview_window is {:.1} s)", ms as f64 / 1000.0),
        _ => "uncapped (no preview_window cap)".into(),
    };
    let _ = writeln!(out, "Config:  threads={}, language={}, final_beam={}, live_preview={}", r.config.threads, lang, r.config.final_beam_size, preview_mode);
    let scored = r.accuracy.as_ref().map_or(0, |a| a.scored_clips);
    let unmatched_note = if r.unmatched_txt > 0 { format!(", {} .txt without matching audio skipped", r.unmatched_txt) } else { String::new() };
    let _ =
        writeln!(out, "Clips:   {} total ({} with .txt references{}), {:.1} s audio", r.final_pass.clips, scored, unmatched_note, r.final_pass.audio_total_s);
    let _ = writeln!(out);

    let _ = writeln!(out, "Summary");
    let _ = writeln!(out, "{}", "-".repeat(74));
    let _ = writeln!(out, "{:<24} {:.0} ms ({:.2} s)", "Load time", r.timing.load_ms, r.timing.load_ms / 1000.0);
    let _ = writeln!(out, "{:<24} {:.0} ms ({:.2} s)", "Warm-up time", r.timing.warmup_ms, r.timing.warmup_ms / 1000.0);
    let ram_str = match (r.memory.ram_peak_mib, r.memory.ram_delta_mib, r.memory.ram_baseline_mib, r.memory.ram_after_load_mib) {
        (Some(peak), Some(delta), Some(base), Some(after)) => {
            format!("{peak:.0} MiB peak (+{delta:.0} MiB over {base:.0} MiB baseline, {after:.0} MiB RSS after load)")
        }
        (Some(peak), _, _, Some(after)) => format!("{peak:.0} MiB peak ({after:.0} MiB RSS after load)"),
        (Some(peak), _, _, None) => format!("{peak:.0} MiB peak"),
        _ => "n/a".into(),
    };
    let vram_str = r.memory.vram_peak_mib.map_or_else(|| "n/a".into(), |v| format!("{v} MiB peak"));
    let _ = writeln!(out, "{:<24} {}", "RAM (VmHWM / VmRSS)", ram_str);
    let _ = writeln!(out, "{:<24} {}", "VRAM (own PID)", vram_str);
    let _ = writeln!(
        out,
        "{:<24} mean {:.0} ms | median {:.0} ms | p95 {:.0} ms | max {:.0} ms",
        "Final pass", r.final_pass.mean_ms, r.final_pass.median_ms, r.final_pass.p95_ms, r.final_pass.max_ms
    );
    let _ =
        writeln!(out, "{:<24} total {:.3} | mean {:.3} | p95 {:.3}", "RTF (time/audio)", r.final_pass.rtf_total, r.final_pass.rtf_mean, r.final_pass.rtf_p95);
    match &r.accuracy {
        Some(acc) => {
            let _ = writeln!(out, "{:<24} {:.1} % ({}/{})", "WER (pooled)", acc.wer * 100.0, acc.word_errors, acc.ref_words);
            let _ = writeln!(out, "{:<24} {:.1} % ({}/{})", "CER (pooled)", acc.cer * 100.0, acc.char_errors, acc.ref_chars);
            let _ = writeln!(out, "{:<24} {}", "Normalization", r.normalization);
        }
        None => {
            let _ = writeln!(out, "{:<24} n/a (latency only; no .txt reference files)", "WER / CER");
        }
    }

    let _ = writeln!(out);
    let _ = writeln!(out, "Live preview (growing phrase, {} ms tick, up to {:.2} s, {})", r.live_preview.tick_ms, r.live_preview.max_phrase_s, preview_mode);
    let _ = writeln!(out, "{:<10} {:>7} {:>10} {:>10} {:>10} {:>10}", "BAND", "PASSES", "MEDIAN", "P95", "MAX", "<=250ms");
    let _ = writeln!(out, "{}", "-".repeat(62));
    for b in r.live_preview.bands.iter().chain(std::iter::once(&r.live_preview.all)) {
        if b.passes == 0 && b.label != "all" {
            continue;
        }
        let fmt_ms = |v: Option<f64>| v.map_or_else(|| "n/a".into(), |x| format!("{x:.0} ms"));
        let fmt_pct = |v: Option<f64>| v.map_or_else(|| "n/a".into(), |x| format!("{x:.0} %"));
        let _ = writeln!(
            out,
            "{:<10} {:>7} {:>10} {:>10} {:>10} {:>10}",
            b.label,
            b.passes,
            fmt_ms(b.median_ms),
            fmt_ms(b.p95_ms),
            fmt_ms(b.max_ms),
            fmt_pct(b.within_250ms_pct)
        );
    }

    let _ = writeln!(out);
    let _ = writeln!(out, "Per clip");
    let _ = writeln!(out, "{:<14} {:>8} {:>10} {:>7} {:>9} {:>9}", "CLIP", "AUDIO", "FINAL", "RTF", "WER", "CER");
    let _ = writeln!(out, "{}", "-".repeat(62));
    for c in &r.clips {
        let wer = c.wer.map_or_else(|| "-".into(), |v| format!("{:.1} %", v * 100.0));
        let cer = c.cer.map_or_else(|| "-".into(), |v| format!("{:.1} %", v * 100.0));
        let _ = writeln!(out, "{:<14} {:>6.2} s {:>7.0} ms {:>7.3} {:>9} {:>9}", c.id, c.audio_s, c.final_ms, c.rtf, wer, cer);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Capabilities, Segment};
    use crate::test_dir::TestDir;
    use std::sync::atomic::AtomicUsize;

    struct FakeProbe(MemorySummary);
    impl MemoryProbe for FakeProbe {
        fn sample_after_load(&mut self) {}
        fn sample_checkpoint(&mut self) {}
        fn finish(self: Box<Self>) -> MemorySummary {
            self.0
        }
    }

    struct DummyEngine {
        caps: Capabilities,
        responses: Vec<String>,
        final_idx: usize,
        partial_lens: Arc<std::sync::Mutex<Vec<usize>>>,
        warmups: Arc<AtomicUsize>,
    }

    impl Engine for DummyEngine {
        fn capabilities(&self) -> Capabilities {
            self.caps
        }
        fn decode_partial(&mut self, pcm: &[f32], _opts: &DecodeOpts) -> Result<Vec<Segment>> {
            self.partial_lens.lock().unwrap().push(pcm.len());
            Ok(vec![Segment { text: "SECRET_PARTIAL_WORDING".into(), t0_ms: 0, t1_ms: 0, no_speech_prob: 0.0 }])
        }
        fn decode_final(&mut self, _pcm: &[f32], _opts: &DecodeOpts) -> Result<Vec<Segment>> {
            let text = self.responses.get(self.final_idx).cloned().unwrap_or_default();
            self.final_idx += 1;
            Ok(vec![Segment { text, t0_ms: 0, t1_ms: 0, no_speech_prob: 0.0 }])
        }
        fn speech_ranges(&mut self, _pcm: &[f32]) -> Result<Vec<std::ops::Range<usize>>> {
            Ok(Vec::new())
        }
        fn warmup(&mut self) -> Result<()> {
            self.warmups.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn normalization_and_cer_wer_scoring() {
        assert_eq!(normalize_text("Feature-Flag, Frau Müller!"), "feature flag frau müller");
        assert_eq!(normalize_text("  A—B   test_1  "), "a b test1");

        let exact = score_pair("Größere Änderungen, Frau Müller.", "größere änderungen frau müller");
        assert_eq!(exact.char_errors, 0);
        assert_eq!(exact.word_errors, 0);
        assert_eq!(exact.ref_words, 4);

        let one_sub = score_pair("Hallo Welt", "Hallo Wald");
        assert_eq!(one_sub.word_errors, 1);
        assert_eq!(one_sub.ref_words, 2);
        assert_eq!(one_sub.char_errors, 2); // e->a, t->d
        assert_eq!(one_sub.ref_chars, 10);
    }

    #[test]
    fn parsers_handle_proc_status_and_nvidia_smi() {
        let status = "Name:\tdictate\nVmPeak:\t2048000 kB\nVmHWM:\t723968 kB\nVmRSS:\t700416 kB\n";
        assert!((parse_vm_hwm_mib(status).unwrap() - 707.0).abs() < 0.01);
        assert!((parse_vm_rss_mib(status).unwrap() - 684.0).abs() < 0.01);
        assert_eq!(parse_vm_hwm_mib("Name:\tdictate\n"), None);
        assert_eq!(parse_vm_rss_mib("Name:\tdictate\n"), None);

        let smi = "2748, 8\n12345, 1152\n99999, 500\n";
        assert_eq!(parse_nvidia_smi_pid_mib(smi, 12345), Some(1152));
        assert_eq!(parse_nvidia_smi_pid_mib(smi, 4242), None);
    }

    #[test]
    fn resolve_model_and_list_catalog() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-bench-catalog-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();

        let r = validate_model_spec_in("large-v3-turbo-q5_0", &dir).unwrap();
        assert_eq!(r.catalog_id.as_deref(), Some("large-v3-turbo-q5_0"));
        assert_eq!(r.path, dir.join("ggml-large-v3-turbo-q5_0.bin"));

        let p = validate_model_spec_in(models::PARAKEET_INT8_ID, &dir).unwrap();
        assert_eq!(p.catalog_id.as_deref(), Some(models::PARAKEET_INT8_ID));
        assert_eq!(p.path, dir.join(models::PARAKEET_INT8_ID));

        // 56-M6(1): Silero VAD and unknown non-existent model names fail validation before `--dir` check.
        assert!(validate_model_spec_in(models::SILERO_VAD_ID, &dir).is_err());
        let err = validate_model_spec_in("nonexistent-typo", &dir).unwrap_err().to_string();
        assert!(err.contains("unknown model"), "unexpected error: {err}");

        // Existing local model file passes validation even when not in catalog.
        let local = dir.join("custom.bin");
        std::fs::write(&local, b"x").unwrap();
        assert!(validate_model_spec_in(local.to_str().unwrap(), &dir).is_ok());

        let listing = list_catalog_in(&dir, true, true);
        assert_eq!(listing.schema, BENCH_SCHEMA_VERSION);
        assert!(listing.models.iter().any(|m| m.id == "large-v3-turbo-q5_0"));
        assert!(listing.models.iter().any(|m| m.id == models::PARAKEET_INT8_ID));
        assert!(!listing.models.iter().any(|m| m.id == models::SILERO_VAD_ID));
        let table = format_catalog_table(&listing);
        assert!(table.contains("large-v3-turbo-q5_0") && table.contains(models::PARAKEET_INT8_ID));

        // 56-M4: daemon socket probe detects an active listener cleanly without sending commands.
        let sock = dir.join("control.sock");
        assert!(!daemon_socket_active(&sock));
        let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        assert!(daemon_socket_active(&sock));
    }

    #[test]
    fn bench_loads_once_respects_preview_window_and_never_emits_wording() {
        let loads = Arc::new(AtomicUsize::new(0));
        let warmups = Arc::new(AtomicUsize::new(0));
        let partial_lens = Arc::new(std::sync::Mutex::new(Vec::new()));

        let clips = vec![
            BenchClip::new("c01", vec![0.0; RATE * 3], Some("SecretAlpha SecretBeta".into())),
            BenchClip::new("c02", vec![0.0; RATE * 16], Some("SecretGamma SecretDelta".into())),
        ];
        let model = ModelInfo {
            spec: "dummy".into(),
            catalog_id: None,
            path: "/tmp/dummy".into(),
            engine: "Dummy (CPU)".into(),
            disk_bytes: 1_000_000,
            preview_window_ms: None,
        };
        let cfg = Config::default();

        // 1. Default mode with preview_window = Some(2 s): live preview slices capped at 2 s (32_000 samples).
        let loads_c = loads.clone();
        let warmups_c = warmups.clone();
        let lens_c = partial_lens.clone();
        let rep_capped = run_with_loader(
            || {
                loads_c.fetch_add(1, Ordering::SeqCst);
                Ok((
                    Box::new(DummyEngine {
                        caps: Capabilities { vocabulary_prompt: false, language_hint: false, preview_window: Some(Duration::from_secs(2)), warmup: true },
                        responses: vec!["SecretAlpha SecretBeta".into(), "SecretGamma WrongWord".into()],
                        final_idx: 0,
                        partial_lens: lens_c,
                        warmups: warmups_c,
                    }),
                    "Dummy (CPU)".into(),
                ))
            },
            &cfg,
            model.clone(),
            &clips,
            &BenchRunOpts { no_preview_cap: false, source_dir: None, unmatched_txt: 2 },
            Box::new(FakeProbe(MemorySummary {
                ram_baseline_mib: Some(100.0),
                ram_after_load_mib: Some(400.0),
                ram_peak_mib: Some(512.0),
                ram_delta_mib: Some(412.0),
                vram_peak_mib: Some(0),
            })),
        )
        .unwrap();

        assert_eq!(rep_capped.schema, BENCH_SCHEMA_VERSION);
        assert_eq!(rep_capped.unmatched_txt, 2);
        assert_eq!(loads.load(Ordering::SeqCst), 1, "engine must load exactly once");
        assert_eq!(warmups.load(Ordering::SeqCst), 1);
        assert_eq!(rep_capped.live_preview.passes, 57); // 1.00 ..= 15.00 s in 250 ms steps
        assert!(rep_capped.live_preview.cap_applied);
        assert_eq!(rep_capped.live_preview.window_ms, Some(2000));
        assert!(rep_capped.live_preview.all.median_ms.is_some());
        assert_eq!(*partial_lens.lock().unwrap().iter().max().unwrap(), RATE * 2);

        let acc = rep_capped.accuracy.as_ref().unwrap();
        assert_eq!(acc.scored_clips, 2);
        assert_eq!(acc.ref_words, 4);
        assert_eq!(acc.word_errors, 1);
        assert!((acc.wer - 0.25).abs() < 1e-9);

        // Neither table nor JSON ever leaks reference or transcript wording.
        let table = format_table(&rep_capped);
        let json = serde_json::to_string(&rep_capped).unwrap();
        for forbidden in ["SecretAlpha", "SecretBeta", "SecretGamma", "SecretDelta", "WrongWord", "SECRET_PARTIAL_WORDING"] {
            assert!(!table.contains(forbidden), "table leaked {forbidden}: {table}");
            assert!(!json.contains(forbidden), "json leaked {forbidden}: {json}");
        }
        assert!(table.contains("capped at 2.0 s"), "{table}");
        assert!(table.contains(NORMALIZATION_DESC), "{table}");
        assert!(table.contains("+412 MiB over 100 MiB baseline, 400 MiB RSS after load"), "{table}");
        assert!(table.contains("2 .txt without matching audio skipped"), "{table}");
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["schema"], BENCH_SCHEMA_VERSION);
        assert_eq!(parsed["unmatched_txt"], 2);

        // 2. --no-preview-cap passes the uncapped growing prefix up to 15 s (240_000 samples).
        let uncapped_lens = Arc::new(std::sync::Mutex::new(Vec::new()));
        let rep_uncapped = run_with_loader(
            || {
                Ok((
                    Box::new(DummyEngine {
                        caps: Capabilities { vocabulary_prompt: false, language_hint: false, preview_window: Some(Duration::from_secs(2)), warmup: false },
                        responses: vec!["ok".into(), "ok".into()],
                        final_idx: 0,
                        partial_lens: uncapped_lens.clone(),
                        warmups: Arc::new(AtomicUsize::new(0)),
                    }),
                    "Dummy (CPU)".into(),
                ))
            },
            &cfg,
            model.clone(),
            &[BenchClip::new("a", vec![0.0; RATE * 16], None)],
            &BenchRunOpts { no_preview_cap: true, source_dir: None, unmatched_txt: 0 },
            Box::new(FakeProbe(MemorySummary {
                ram_baseline_mib: Some(80.0),
                ram_after_load_mib: Some(400.0),
                ram_peak_mib: Some(500.0),
                ram_delta_mib: Some(420.0),
                vram_peak_mib: Some(0),
            })),
        )
        .unwrap();
        assert!(!rep_uncapped.live_preview.cap_applied);
        assert_eq!(rep_uncapped.live_preview.window_ms, None);
        assert!(rep_uncapped.accuracy.is_none(), "clips without .txt must be latency-only");
        assert_eq!(*uncapped_lens.lock().unwrap().iter().max().unwrap(), RATE * 15);

        // 3. 56-M6(4): total audio < 1 s produces 0 live-preview passes and prints `n/a` (not `0 ms 0 %`).
        let rep_short = run_with_loader(
            || {
                Ok((
                    Box::new(DummyEngine {
                        caps: Capabilities { vocabulary_prompt: false, language_hint: false, preview_window: None, warmup: false },
                        responses: vec!["ok".into()],
                        final_idx: 0,
                        partial_lens: Arc::new(std::sync::Mutex::new(Vec::new())),
                        warmups: Arc::new(AtomicUsize::new(0)),
                    }),
                    "Dummy (CPU)".into(),
                ))
            },
            &cfg,
            model,
            &[BenchClip::new("short", vec![0.0; RATE / 2], None)],
            &BenchRunOpts::default(),
            Box::new(FakeProbe(MemorySummary {
                ram_baseline_mib: Some(50.0),
                ram_after_load_mib: Some(100.0),
                ram_peak_mib: Some(120.0),
                ram_delta_mib: Some(70.0),
                vram_peak_mib: Some(0),
            })),
        )
        .unwrap();
        assert_eq!(rep_short.live_preview.passes, 0);
        assert!(rep_short.live_preview.all.median_ms.is_none());
        assert!(rep_short.live_preview.all.within_250ms_pct.is_none());
        let short_table = format_table(&rep_short);
        let all_line = short_table.lines().find(|l| l.starts_with("all ")).expect("all band line");
        assert!(all_line.contains("n/a") && !all_line.contains("0 ms") && !all_line.contains("0 %"), "unexpected line: {all_line}");
    }
}
