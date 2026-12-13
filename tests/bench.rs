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

//! E7 tests for `dictate bench`: dummy engine with TRACE log capture proving clip wording never reaches the log,
//! folder loading with/without `.txt` references, and CLI `--list` / error handling.

use anyhow::Result;
use dictate::bench::{self, BenchRunOpts, MemoryProbe, MemorySummary, ModelInfo};
use dictate::config::Config;
use dictate::engine::{Capabilities, DecodeOpts, Engine, Segment};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn temp_dir(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!("dictate-bench-test-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write_wav(path: &Path, secs: usize) {
    let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for i in 0..(secs * 16_000) {
        let s = ((i as f32 * 0.05).sin() * 2000.0) as i16;
        w.write_sample(s).unwrap();
    }
    w.finalize().unwrap();
}

#[derive(Clone, Default)]
struct LogSink(Arc<Mutex<Vec<u8>>>);

impl Write for LogSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct StubProbe;
impl MemoryProbe for StubProbe {
    fn sample_after_load(&mut self) {}
    fn sample_checkpoint(&mut self) {}
    fn finish(self: Box<Self>) -> MemorySummary {
        MemorySummary {
            ram_baseline_mib: Some(40.0),
            ram_after_load_mib: Some(256.0),
            ram_peak_mib: Some(300.0),
            ram_delta_mib: Some(260.0),
            vram_peak_mib: Some(0),
        }
    }
}

struct DummyEngine {
    responses: Vec<String>,
    idx: usize,
}

impl Engine for DummyEngine {
    fn capabilities(&self) -> Capabilities {
        Capabilities { vocabulary_prompt: true, language_hint: true, preview_window: None, warmup: true }
    }
    fn decode_partial(&mut self, _pcm: &[f32], _opts: &DecodeOpts) -> Result<Vec<Segment>> {
        Ok(vec![Segment { text: "qqPartialMarkerText".into(), t0_ms: 0, t1_ms: 0, no_speech_prob: 0.0 }])
    }
    fn decode_final(&mut self, _pcm: &[f32], _opts: &DecodeOpts) -> Result<Vec<Segment>> {
        let text = self.responses.get(self.idx).cloned().unwrap_or_default();
        self.idx += 1;
        Ok(vec![Segment { text, t0_ms: 0, t1_ms: 0, no_speech_prob: 0.0 }])
    }
    fn speech_ranges(&mut self, _pcm: &[f32]) -> Result<Vec<std::ops::Range<usize>>> {
        Ok(Vec::new())
    }
}

/// Loads clips from a real folder (`<id>.wav` + optional `<id>.txt`) and captures tracing output at TRACE level to
/// prove that neither reference texts nor recognized transcripts ever appear in logs, table, or JSON output.
#[test]
fn bench_from_dir_never_logs_file_wording_at_trace_level() {
    let dir = temp_dir("trace");
    write_wav(&dir.join("s01.wav"), 2);
    std::fs::write(dir.join("s01.txt"), "qqRefAlpha qqRefBeta.\n").unwrap();
    write_wav(&dir.join("s02.wav"), 3);
    // Orphaned .txt without matching audio must be counted (56-M6) without leaking its filename or content.
    std::fs::write(dir.join("qqOrphanStem.txt"), "qqOrphanContent\n").unwrap();
    // s02 intentionally has no .txt -> latency-only for this clip while s01 is scored.

    let loaded = bench::load_clips_from_dir(&dir).unwrap();
    assert_eq!(loaded.clips.len(), 2);
    assert_eq!(loaded.unmatched_txt, 1);
    assert!(loaded.clips[0].has_reference());
    assert!(!loaded.clips[1].has_reference());

    let sink = LogSink::default();
    let sink_writer = sink.clone();
    let subscriber = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_ansi(false).with_writer(move || sink_writer.clone()).finish();

    let loads = Arc::new(AtomicUsize::new(0));
    let loads_c = loads.clone();
    let report = tracing::subscriber::with_default(subscriber, || {
        bench::run_with_loader(
            || {
                loads_c.fetch_add(1, Ordering::SeqCst);
                Ok((Box::new(DummyEngine { responses: vec!["qqRefAlpha qqHypWrong".into(), "qqUnscoredTranscript".into()], idx: 0 }), "Dummy (CPU)".into()))
            },
            &Config::default(),
            ModelInfo {
                spec: "dummy".into(),
                catalog_id: None,
                path: "/tmp/dummy.bin".into(),
                engine: String::new(),
                disk_bytes: 123_456,
                preview_window_ms: None,
            },
            &loaded.clips,
            &BenchRunOpts { no_preview_cap: false, source_dir: Some(dir.clone()), unmatched_txt: loaded.unmatched_txt },
            Box::new(StubProbe),
        )
    })
    .unwrap();

    assert_eq!(report.schema, bench::BENCH_SCHEMA_VERSION);
    assert_eq!(report.unmatched_txt, 1);
    assert_eq!(loads.load(Ordering::SeqCst), 1, "model must be loaded once");
    assert_eq!(report.clips.len(), 2);
    let acc = report.accuracy.as_ref().unwrap();
    assert_eq!(acc.scored_clips, 1);
    assert_eq!(acc.word_errors, 1);
    assert_eq!(acc.ref_words, 2);
    // Combined audio is 5 s (2 s + 3 s) -> 1.00 ..= 5.00 s in 250 ms steps = 17 live preview passes.
    assert_eq!(report.live_preview.passes, 17);

    let logs = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
    let table = bench::format_table(&report);
    let json = serde_json::to_string_pretty(&report).unwrap();

    assert!(logs.contains("bench final pass"), "expected structured bench log lines, got: {logs}");
    assert!(table.contains("1 .txt without matching audio skipped"), "{table}");
    for marker in ["qqRefAlpha", "qqRefBeta", "qqHypWrong", "qqUnscoredTranscript", "qqPartialMarkerText", "qqOrphanStem", "qqOrphanContent"] {
        assert!(!logs.contains(marker), "TRACE log leaked {marker}: {logs}");
        assert!(!table.contains(marker), "table leaked {marker}: {table}");
        assert!(!json.contains(marker), "JSON leaked {marker}: {json}");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_bench_list_and_validation() {
    let tmp = temp_dir("cli");
    let data = tmp.join("data");
    let cfg_path = tmp.join("config.toml");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(&cfg_path, "").unwrap();

    // 1. `dictate bench --list` prints catalog models as a table.
    let out = Command::new(env!("CARGO_BIN_EXE_dictate"))
        .args(["--config", cfg_path.to_str().unwrap(), "bench", "--list"])
        .env("XDG_DATA_HOME", &data)
        .output()
        .unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("large-v3-turbo-q5_0") && stdout.contains(dictate::models::PARAKEET_INT8_ID), "{stdout}");

    // 2. `dictate bench --list --json` prints valid JSON listing all speech catalog models.
    let out_json = Command::new(env!("CARGO_BIN_EXE_dictate"))
        .args(["--config", cfg_path.to_str().unwrap(), "bench", "--list", "--json"])
        .env("XDG_DATA_HOME", &data)
        .output()
        .unwrap();
    assert!(out_json.status.success(), "stderr: {}", String::from_utf8_lossy(&out_json.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out_json.stdout).unwrap();
    assert_eq!(v["schema"], bench::BENCH_SCHEMA_VERSION, "expected top-level schema version: {v}");
    let models = v["models"].as_array().unwrap();
    assert!(models.iter().any(|m| m["id"] == "large-v3-turbo-q5_0"), "{v}");
    assert!(models.iter().any(|m| m["id"] == dictate::models::PARAKEET_INT8_ID), "{v}");
    assert!(!models.iter().any(|m| m["id"] == dictate::models::SILERO_VAD_ID), "{v}");

    // 2b. `dictate bench typo` fails with exit code 1 ("unknown model") before checking missing `--dir` (56-M6).
    let out_typo = Command::new(env!("CARGO_BIN_EXE_dictate"))
        .args(["--config", cfg_path.to_str().unwrap(), "bench", "typo-model"])
        .env("XDG_DATA_HOME", &data)
        .output()
        .unwrap();
    assert_eq!(out_typo.status.code(), Some(1), "expected exit code 1 for unknown model, got {:?}", out_typo.status);
    let typo_err = String::from_utf8_lossy(&out_typo.stderr);
    assert!(typo_err.contains("unknown model") && !typo_err.contains("Record 3 to 5"), "unexpected stderr: {typo_err}");

    // 3. `dictate bench <model>` without `--dir` exits with code 2 and prints short folder setup instructions.
    let out_nodir = Command::new(env!("CARGO_BIN_EXE_dictate"))
        .args(["--config", cfg_path.to_str().unwrap(), "bench", "large-v3-turbo-q5_0"])
        .env("XDG_DATA_HOME", &data)
        .output()
        .unwrap();
    assert_eq!(out_nodir.status.code(), Some(2), "expected exit code 2 without --dir, got {:?}", out_nodir.status);
    let stderr = String::from_utf8_lossy(&out_nodir.stderr);
    assert!(
        stderr.contains("3 to 5")
            && stderr.contains("<id>.wav")
            && stderr.contains("<id>.txt")
            && stderr.contains("dictate bench large-v3-turbo-q5_0 --dir <folder>"),
        "unexpected missing --dir guidance: {stderr}"
    );

    // 3b. `dictate bench --help` documents how to prepare the recordings folder.
    let out_help = Command::new(env!("CARGO_BIN_EXE_dictate")).args(["bench", "--help"]).output().unwrap();
    assert!(out_help.status.success());
    let help = String::from_utf8_lossy(&out_help.stdout);
    assert!(help.contains("3 to 5") && help.contains("<id>.wav") && help.contains("<id>.txt"), "help missing folder guidance: {help}");

    // 4. Latency-only folder (`<id>.wav` without `<id>.txt`) loads cleanly via `load_clips_from_dir`.
    let wav_dir = tmp.join("wavs");
    std::fs::create_dir_all(&wav_dir).unwrap();
    write_wav(&wav_dir.join("clip1.wav"), 1);
    let loaded = bench::load_clips_from_dir(&wav_dir).unwrap();
    assert_eq!(loaded.clips.len(), 1);
    assert_eq!(loaded.unmatched_txt, 0);
    assert!(!loaded.clips[0].has_reference());

    // Keep Duration imported cleanly if needed later.
    let _ = Duration::from_millis(0);
    let _ = std::fs::remove_dir_all(&tmp);
}
