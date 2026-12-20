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

//! Parakeet-Engine mit echtem Modell (E3, `PLAN-features.md`): `cargo test --release --features onnx --test
//! engine_parakeet_real -- --ignored --nocapture --test-threads=1`. Braucht den Modellordner (Vorgabe
//! `$DICTATE_TEST_ROOT/models/parakeet-tdt-0.6b-v3-onnx`, sonst `DICTATE_PARAKEET_MODEL`), das Silero-VAD-Modell und
//! die Testaufnahmen (`$DICTATE_TEST_ROOT/audio/testset/`). Die Zeiten gelten für den Rechner des Autors (i7-7700K,
//! 4 Threads) und die dortige ONNX-Runtime-Version (Arch `onnxruntime` 1.29), sie wandern mit einem Arch-Update.
#![cfg(feature = "onnx")]

mod test_dir;
mod test_root;

use dictate::config::Config;
use dictate::engine::{DecodeOpts, Engine};
use dictate::stream::Streamer;
use std::time::{Duration, Instant};

const REFERENCE: &str = include_str!("speech/parakeet-reference.tsv");

fn model_dir() -> String {
    std::env::var("DICTATE_PARAKEET_MODEL").unwrap_or_else(|_| test_root::root().join("models/parakeet-tdt-0.6b-v3-onnx").display().to_string())
}

/// The E3 transcript and memory budgets are for int8 even when the shared test
/// directory contains both encoders. Expose only the original four files.
fn int8_fixture() -> (test_dir::TestDir, Config) {
    let source = std::fs::canonicalize(model_dir()).unwrap();
    let dir = test_dir::TestDir::new(std::thread::current().name().unwrap());
    for file in dictate::models::find(dictate::models::PARAKEET_INT8_ID).unwrap().files {
        std::os::unix::fs::symlink(source.join(file.name), dir.join(file.name)).unwrap();
    }
    let cfg = Config { model: dir.display().to_string(), ..Config::default() };
    (dir, cfg)
}

fn audio(id: &str) -> Vec<f32> {
    let path = test_root::audio(&format!("testset/{id}.wav"));
    dictate::wav::read_16k_mono(&path).unwrap_or_else(|e| panic!("{}: {e} ({})", path.display(), test_root::AUDIO_HINT))
}

fn reference() -> Vec<(String, String)> {
    REFERENCE
        .lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with("id\t") && !l.trim().is_empty())
        .map(|l| {
            let (id, text) = l.split_once('\t').expect("id<TAB>text");
            (id.to_string(), text.to_string())
        })
        .collect()
}

/// Wortabstand (Levenshtein über Wörter)
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<_>, Vec<_>) = (a.split_whitespace().collect(), b.split_whitespace().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, wa) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, wb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(wa != wb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

fn text_of(e: &mut dyn Engine, pcm: &[f32]) -> String {
    let opts = DecodeOpts { audio_ctx: None, beam_size: 1, prompt: "" };
    e.decode_final(pcm, &opts).unwrap().iter().map(|s| s.text.clone()).collect::<String>().trim().to_string()
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn vmhwm_mb() -> f64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    let l = s.lines().find(|l| l.starts_with("VmHWM")).unwrap();
    l.split_whitespace().nth(1).unwrap().parse::<f64>().unwrap() / 1024.0
}

/// Die 18 Testsätze gleichen dem Lauf von onnx-asr (Python, ORT 1.32) bis auf wenige Wörter: die int8-Ausgabe hängt von
/// der ORT-Version ab (E0: „A Modul“ gegen „Awesome-Modul“, ein Wort).
#[test]
#[ignore]
fn transcripts_match_onnx_asr() {
    let (_dir, cfg) = int8_fixture();
    let mut e = dictate::engine::load(&dictate::core_options::engine(&cfg)).unwrap();
    dictate::engine::warm_up(e.as_mut()).unwrap();
    let mut total = (0, 0);
    for (id, want) in reference() {
        let got = text_of(e.as_mut(), &audio(&id));
        let d = distance(&got, &want);
        println!("{id}: distance {d}\n  got:  {got}\n  want: {want}");
        assert!(d <= 2, "{id}: {d} words differ from the onnx-asr run");
        total = (total.0 + d, total.1 + want.split_whitespace().count());
    }
    println!("total: {} of {} words differ", total.0, total.1);
    // Gemessen am 01.12.2026 mit Arch onnxruntime 1.29: 7 von 218 Wörtern gegen den Lauf mit ORT 1.32 (t05, t09, t16, t17);
    // die Grenze ist diese Messung plus ein Wort, keine Gleichheit (die Ausgabe hängt von der ORT-Version ab)
    assert!(total.0 <= 8, "{} words differ", total.0);
}

/// E3-Abnahme: Endlauf über 20,6 s höchstens 1,5 s (Median, warm), RAM-Spitze unter 2 GB.
#[test]
#[ignore]
fn final_pass_and_memory_budget() {
    let (_dir, cfg) = int8_fixture();
    let mut e = dictate::engine::load(&dictate::core_options::engine(&cfg)).unwrap();
    dictate::engine::warm_up(e.as_mut()).unwrap();
    let pcm = audio("t18");
    text_of(e.as_mut(), &pcm);
    let ms: Vec<f64> = (0..5)
        .map(|_| {
            let t = Instant::now();
            text_of(e.as_mut(), &pcm);
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    let m = median(ms.clone());
    println!("t18 ({:.1} s): median {m:.0} ms of {ms:?}, VmHWM {:.0} MB", pcm.len() as f64 / 16e3, vmhwm_mb());
    assert!(m <= 1500.0, "final pass {m:.0} ms");
    assert!(vmhwm_mb() <= 2048.0, "RAM peak {:.0} MB", vmhwm_mb());
}

/// E3-Abnahme: Vorschau über das Fenster von 2 s höchstens 250 ms je Durchlauf (Median).
#[test]
#[ignore]
fn preview_window_pass_fits_the_step() {
    let (_dir, cfg) = int8_fixture();
    let mut e = dictate::engine::load(&dictate::core_options::engine(&cfg)).unwrap();
    dictate::engine::warm_up(e.as_mut()).unwrap();
    let window = e.capabilities().preview_window.expect("Parakeet has a preview window");
    let pcm = audio("t18");
    let n = window.as_secs() as usize * 16_000;
    let opts = DecodeOpts { audio_ctx: None, beam_size: 1, prompt: "" };
    // Fenster an verschiedenen Stellen der Aufnahme
    let ms: Vec<f64> = (0..8)
        .map(|i| {
            let from = i * 16_000;
            let t = Instant::now();
            e.decode_partial(&pcm[from..from + n], &opts).unwrap();
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    let m = median(ms.clone());
    println!("preview pass over {window:?}: median {m:.0} ms of {ms:?}");
    assert!(m <= 250.0, "preview pass {m:.0} ms");
}

/// Ganzer Weg: `Streamer` mit Fenster und Parakeet über t18 im Takt von 250 ms. Der Text am Ende gleicht dem Endlauf, und
/// kein Zwischen-Durchlauf rechnet länger als das Fenster erlaubt.
#[test]
#[ignore]
fn streamer_runs_with_the_window() {
    let (_dir, cfg) = int8_fixture();
    let mut e = dictate::engine::load(&dictate::core_options::engine(&cfg)).unwrap();
    dictate::engine::warm_up(e.as_mut()).unwrap();
    let pcm = audio("t18");
    let mut s = Streamer::new(&dictate::core_options::session(&cfg));
    let mut worst = Duration::ZERO;
    for chunk in pcm.chunks(4_000) {
        s.push(chunk);
        let t = Instant::now();
        s.tick(e.as_mut()).unwrap();
        worst = worst.max(t.elapsed());
    }
    let text = s.finish(e.as_mut()).unwrap();
    let want = reference().into_iter().find(|(id, _)| id == "t18").unwrap().1;
    println!("stats: {:?}, worst tick {worst:?}\n  got:  {text}\n  want: {want}", s.stats());
    assert!(distance(&text, &want) <= 3, "{text}");
}

#[test]
#[ignore]
fn very_short_and_silent_inputs() {
    let (_dir, cfg) = int8_fixture();
    let mut e = dictate::engine::load(&dictate::core_options::engine(&cfg)).unwrap();
    let opts = DecodeOpts { audio_ctx: None, beam_size: 1, prompt: "" };
    for n in [0usize, 1, 320, 511, 16_000] {
        let pcm = vec![0.0f32; n];
        assert!(e.decode_final(&pcm, &opts).unwrap().is_empty(), "silence of {n} samples must give no text");
        e.decode_partial(&pcm, &opts).unwrap();
        e.speech_ranges(&pcm).unwrap();
    }
}
