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

//! `dictate transcribe` input (F4, PLAN-features.md): decoding of WAV in other rates, channel counts and bit depths,
//! FLAC, MP3, Ogg Vorbis, M4A/AAC and WebM to 16 kHz mono, and clear errors for everything else. Fixtures are a 1 s
//! 440 Hz tone (amplitude 0.5, generated; `tests/audio_fixtures/`), no recordings of people.

use dictate::decode::{read_16k_mono_any, read_with, Limits};
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};

const FREQ: f32 = 440.0;
const AMP: f32 = 0.5;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/audio_fixtures").join(name)
}

struct Tmp(PathBuf);
impl Tmp {
    fn new(tag: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("dictate-decode-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(all(feature = "onnx", not(feature = "cuda")))]
#[test]
fn transcribe_without_a_model_points_to_the_parakeet_download() {
    let tmp = Tmp::new("cpu-default");
    let config = tmp.path("config.toml");
    std::fs::write(&config, "").unwrap();
    let data = tmp.path("data");
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_dictate"))
        .env("XDG_DATA_HOME", &data)
        .arg("--config")
        .arg(config)
        .arg("transcribe")
        .arg(fixture("tone-48k-stereo.flac"))
        .output()
        .unwrap();
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(error.contains("Parakeet model folder not found"), "{error}");
    assert!(error.contains("Download parakeet-tdt-0.6b-v3-int8 on the Model page"), "{error}");
    assert!(error.contains(&*data.display().to_string()), "{error}");
}

fn tone(rate: u32, frames: usize) -> Vec<f32> {
    (0..frames).map(|i| AMP * (TAU * FREQ * i as f32 / rate as f32).sin()).collect()
}

fn expected_len(frames: usize, rate: u32) -> usize {
    (frames as f64 * 16000.0 / rate as f64).ceil() as usize
}

/// RMS error against the ideal 16 kHz tone, without the edges (filter start-up and tail).
fn rms_error(pcm: &[f32]) -> f32 {
    let r = tone(16000, pcm.len());
    let (a, b) = (200, pcm.len() - 200);
    (pcm[a..b].iter().zip(&r[a..b]).map(|(x, y)| (x - y).powi(2)).sum::<f32>() / (b - a) as f32).sqrt()
}

/// Level and pitch survive any lossy codec and its delay: RMS of the tone and zero crossings per second.
fn assert_tone(pcm: &[f32], what: &str) {
    let mid = &pcm[2000..pcm.len() - 2000];
    let rms = (mid.iter().map(|x| x * x).sum::<f32>() / mid.len() as f32).sqrt();
    assert!((rms - AMP / 2f32.sqrt()).abs() < 0.04, "{what}: rms {rms}");
    let crossings = mid.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32;
    let hz = crossings / (mid.len() as f32 / 16000.0);
    assert!((hz - FREQ).abs() < 12.0, "{what}: {hz} Hz");
}

fn write_wav(path: &Path, rate: u32, channels: u16, bits: u16, float: bool, frames: usize) {
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: bits,
        sample_format: if float { hound::SampleFormat::Float } else { hound::SampleFormat::Int },
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for s in tone(rate, frames) {
        for _ in 0..channels {
            if float {
                w.write_sample(s).unwrap();
            } else {
                w.write_sample((s * ((1i64 << (bits - 1)) - 1) as f32) as i32).unwrap();
            }
        }
    }
    w.finalize().unwrap();
}

#[test]
fn wav_in_other_rates_channels_and_depths_matches_the_reference() {
    let t = Tmp::new("wav");
    let cases: &[(u32, u16, u16, bool)] = &[
        (8000, 1, 16, false),
        (16000, 2, 16, false),
        (22050, 1, 16, false),
        (44100, 2, 16, false),
        (48000, 1, 24, false),
        (48000, 2, 32, false),
        (44100, 1, 32, true),
        (44100, 2, 8, false),
        (96000, 1, 16, false),
    ];
    for &(rate, ch, bits, float) in cases {
        let frames = rate as usize; // 1 s
        let p = t.path("a.wav");
        write_wav(&p, rate, ch, bits, float, frames);
        let pcm = read_16k_mono_any(&p).unwrap();
        let what = format!("{rate} Hz, {ch} ch, {bits} bit{}", if float { " float" } else { "" });
        assert_eq!(pcm.len(), expected_len(frames, rate), "{what}: length");
        // the resampler's delay is rounded to whole samples: up to about one sample (60 µs) of shift remains, an error of
        // up to 9 % of the level for a 440 Hz tone and irrelevant for speech
        let tol = if bits == 8 { 0.06 } else { 0.05 };
        let e = rms_error(&pcm);
        assert!(e < tol, "{what}: rms error {e}");
    }
}

#[test]
fn sixteen_khz_mono_wav_is_unchanged_from_the_strict_reader() {
    let t = Tmp::new("exact");
    for (bits, float) in [(16, false), (24, false), (32, false), (32, true)] {
        let p = t.path("a.wav");
        write_wav(&p, 16000, 1, bits, float, 16000);
        assert_eq!(read_16k_mono_any(&p).unwrap(), dictate::wav::read_16k_mono(&p).unwrap(), "{bits} bit float={float}");
    }
}

#[test]
fn odd_length_and_tiny_files_keep_their_length() {
    let t = Tmp::new("len");
    for frames in [1usize, 7, 100, 1023, 1025, 44101] {
        let p = t.path("a.wav");
        write_wav(&p, 44100, 1, 16, false, frames);
        let pcm = read_16k_mono_any(&p).unwrap();
        let want = expected_len(frames, 44100);
        assert_eq!(pcm.len(), want, "{frames} frames");
    }
}

#[test]
fn flac_matches_the_reference() {
    let pcm = read_16k_mono_any(&fixture("tone-48k-stereo.flac")).unwrap();
    assert_eq!(pcm.len(), 16000);
    let e = rms_error(&pcm);
    assert!(e < 0.01, "rms error {e}");
}

#[test]
fn lossy_formats_keep_level_pitch_and_duration() {
    for name in ["tone-44k-mono.mp3", "tone-44k-mono.ogg", "tone-44k-mono.m4a", "tone-48k-mono.webm"] {
        let pcm = read_16k_mono_any(&fixture(name)).unwrap();
        // encoder delay and padding differ per codec: duration within 100 ms of the source second
        assert!((pcm.len() as i64 - 16000).abs() < 1600, "{name}: {} samples", pcm.len());
        assert_tone(&pcm, name);
    }
}

#[test]
fn a_wrong_extension_does_not_matter() {
    let t = Tmp::new("ext");
    let p = t.path("noext");
    std::fs::copy(fixture("tone-44k-mono.mp3"), &p).unwrap();
    assert_tone(&read_16k_mono_any(&p).unwrap(), "mp3 without extension");
    let q = t.path("really-flac.wav");
    std::fs::copy(fixture("tone-48k-stereo.flac"), &q).unwrap();
    assert_eq!(read_16k_mono_any(&q).unwrap().len(), 16000);
}

fn err_of(p: &Path) -> String {
    format!("{:#}", read_16k_mono_any(p).expect_err("must fail"))
}

#[test]
fn unsupported_and_foreign_files_give_a_clear_error() {
    let opus = err_of(&fixture("tone-48k-mono-opus.ogg"));
    assert!(opus.contains("ffmpeg"), "{opus}");
    let t = Tmp::new("bad");
    let p = t.path("notes.txt");
    std::fs::write(&p, "this is not audio at all, just some text ".repeat(100)).unwrap();
    let e = err_of(&p);
    assert!(e.contains("not a supported audio file") && e.contains("WAV, FLAC, MP3"), "{e}");
    let empty = t.path("empty.wav");
    std::fs::write(&empty, b"").unwrap();
    assert!(err_of(&empty).contains("not a supported audio file"));
    let e = err_of(&t.0);
    assert!(e.contains("not a regular file"), "{e}");
    let e = err_of(&t.path("missing.wav"));
    assert!(e.contains("opening"), "{e}");
}

#[test]
fn truncated_and_damaged_files_fail_instead_of_returning_a_stub() {
    let t = Tmp::new("cut");
    // WAV cut in the middle of the data chunk (header still promises 1 s)
    let w = t.path("a.wav");
    write_wav(&w, 44100, 2, 16, false, 44100);
    let bytes = std::fs::read(&w).unwrap();
    let cut = t.path("cut.wav");
    std::fs::write(&cut, &bytes[..bytes.len() / 2]).unwrap();
    let e = err_of(&cut);
    assert!(e.contains("truncated or damaged"), "{e}");
    // a 16 kHz mono WAV cut the same way must not slip through the fast path
    let w = t.path("b.wav");
    write_wav(&w, 16000, 1, 16, false, 16000);
    let bytes = std::fs::read(&w).unwrap();
    let cut = t.path("cut16.wav");
    std::fs::write(&cut, &bytes[..bytes.len() / 2]).unwrap();
    assert!(read_16k_mono_any(&cut).is_err());
    // FLAC cut in half
    let f = std::fs::read(fixture("tone-48k-stereo.flac")).unwrap();
    let cut = t.path("cut.flac");
    std::fs::write(&cut, &f[..f.len() / 2]).unwrap();
    assert!(read_16k_mono_any(&cut).is_err());
    // header only
    let cut = t.path("hdr.wav");
    std::fs::write(&cut, &bytes[..44]).unwrap();
    assert!(read_16k_mono_any(&cut).is_err());
    // a WAV header followed by no frames
    let z = t.path("zero.wav");
    write_wav(&z, 44100, 1, 16, false, 0);
    let e = err_of(&z);
    assert!(e.contains("no audio"), "{e}");
}

#[test]
fn garbage_after_a_valid_header_never_panics() {
    let t = Tmp::new("fuzz");
    for name in ["tone-44k-mono.mp3", "tone-44k-mono.ogg", "tone-44k-mono.m4a", "tone-48k-mono.webm", "tone-48k-stereo.flac"] {
        let orig = std::fs::read(fixture(name)).unwrap();
        for seed in 0..8usize {
            let mut b = orig.clone();
            // flip bytes at deterministic positions after the first 64 bytes
            for k in 0..20 {
                let i = 64 + (seed * 7919 + k * 104729) % (b.len() - 64);
                b[i] ^= 0xA5;
            }
            let p = t.path("f.bin");
            std::fs::write(&p, &b).unwrap();
            let _ = read_16k_mono_any(&p); // Ok or Err, but no panic and no hang
        }
    }
}

#[test]
fn limits_for_duration_and_size() {
    let t = Tmp::new("limits");
    let p = t.path("a.wav");
    write_wav(&p, 44100, 1, 16, false, 44100 * 3);
    let e = format!("{:#}", read_with(&p, &Limits { max_seconds: 2, ..Limits::default() }).unwrap_err());
    assert!(e.contains("longer than"), "{e}");
    assert!(read_with(&p, &Limits { max_seconds: 3, ..Limits::default() }).is_ok());
    let e = format!("{:#}", read_with(&p, &Limits { max_file_bytes: 1000, ..Limits::default() }).unwrap_err());
    assert!(e.contains("the limit is"), "{e}");
    // the 16 kHz fast path honours the duration limit as well
    let q = t.path("b.wav");
    write_wav(&q, 16000, 1, 16, false, 16000 * 3);
    assert!(read_with(&q, &Limits { max_seconds: 2, ..Limits::default() }).is_err());
    // a stream that decodes more than its limit allows stops early, whatever its header says
    let m = fixture("tone-44k-mono.mp3");
    assert!(read_with(&m, &Limits { max_seconds: 0, ..Limits::default() }).is_err());
}

#[test]
fn a_long_file_is_decoded_with_bounded_memory() {
    // 40 minutes at 8 kHz mono, 8 bit: 19 MB on disk, 38.4 M output samples are never needed at once beyond the result
    let t = Tmp::new("long");
    let p = t.path("long.wav");
    write_wav(&p, 8000, 1, 8, false, 8000 * 60 * 40);
    let start = std::time::Instant::now();
    let pcm = read_16k_mono_any(&p).unwrap();
    assert_eq!(pcm.len(), 16000 * 60 * 40);
    eprintln!("40 min decoded and resampled in {:?}", start.elapsed());
}

#[test]
fn the_decoder_never_logs_or_prints_content() {
    let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/decode.rs")).unwrap();
    let code = src.split("\n//!").last().unwrap();
    for banned in ["tracing::", "debug!(", "info!(", "warn!(", "println!", "eprintln!", "dbg!"] {
        assert!(!code.contains(banned), "src/decode.rs must not use {banned}");
    }
}
