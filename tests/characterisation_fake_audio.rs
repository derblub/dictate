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

//! Characterisation of one dictation run on fake audio (phase 1, block 1): the audio comes from a fixture file of
//! `tests/audio_fixtures/` (a generated 440 Hz tone, decoded to 16 kHz mono and played in 20-ms blocks by a finite audio
//! source), the engine is the mock session of `daemon_common`, and the daemon is the real one. The run records the event
//! order and the final text as the fixture `tests/fixtures/characterisation/fake-audio-run.json`; block 4 feeds the same
//! audio through the new core session and compares it with this fixture.
//!
//! Refresh the fixture with `CHARACTERISATION_UPDATE=1 cargo test --release --test characterisation_fake_audio -- --test-threads=1`
//! (the scenarios write one file, so they must not run in parallel then).
//!
//! Scenarios: a normal stop, a cancel, an audio source that fails to open, and the automatic stop at `max_listen_s`.
//!
//! What is normalised (and therefore not pinned): `level` and `partial` events (their number and interleaving depend on how
//! the blocks reach the engine thread; the test only checks that partials rise and levels are finite), `db`, `audio_ms` and
//! `finalize_ms` (timings). Pinned: the order of the state events, the error text, the final text, raw text and keys of the
//! final event (it names the number of samples the engine received), and that the microphone is closed afterwards. A stop
//! after the whole fixture was handed over names all 16000 samples; a cancel after 4800 samples gives no text.
mod characterisation_common;
mod daemon_common;

use anyhow::Result;
use characterisation_common::*;
use daemon_common::*;
use dictate::audio::{AudioSource, Capture, Sink};
use dictate::config::Config;
use dictate::protocol::{Event, State};
use serde_json::{json, Value};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Samples of the fixture: one second at 16 kHz. The mock session ticks every 1600 samples, so ten partials follow.
const SAMPLES: usize = 16_000;
const BLOCK: usize = 320;

fn fixture_pcm() -> Vec<f32> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/audio_fixtures/tone-48k-stereo.flac");
    let pcm = dictate::decode::read_16k_mono_any(&path).expect("fixture decodes");
    assert_eq!(pcm.len(), SAMPLES, "the fixture is one second long");
    pcm
}

/// Plays the fixture once in 20-ms blocks, then stays open and silent until it is dropped (like a microphone that goes
/// on without sound). With `fail` the open fails like a missing source.
struct FixtureAudio {
    pcm: Arc<Vec<f32>>,
    fail: bool,
    open_recordings: Arc<AtomicUsize>,
    /// Samples handed to the daemon so far (a block counts after the daemon's sink returned, so it is queued for the engine)
    sent: Arc<AtomicUsize>,
}

struct Playing {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    open: Arc<AtomicUsize>,
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.open.fetch_sub(1, Ordering::SeqCst);
    }
}

impl AudioSource for FixtureAudio {
    fn open(&self, _source: &str, mut sink: Sink) -> Box<dyn Send> {
        self.open_recordings.fetch_add(1, Ordering::SeqCst);
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, pcm, fail, sent) = (stop.clone(), self.pcm.clone(), self.fail, self.sent.clone());
        let thread = std::thread::spawn(move || {
            if fail {
                sink(Capture::Failed("cannot open audio source 'fixture'".into()));
                return;
            }
            sink(Capture::Opened(Duration::from_millis(1)));
            for block in pcm.chunks(BLOCK) {
                if stop2.load(Ordering::SeqCst) {
                    return;
                }
                sink(Capture::Block(block.to_vec()));
                sent.fetch_add(block.len(), Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(2));
            }
            while !stop2.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        Box::new(Playing { stop, thread: Some(thread), open: self.open_recordings.clone() })
    }
}

struct Daemon {
    sock: PathBuf,
    dir: PathBuf,
    open_recordings: Arc<AtomicUsize>,
    sent: Arc<AtomicUsize>,
    handle: Option<std::thread::JoinHandle<Result<()>>>,
}

impl Daemon {
    fn start(cfg: Config, fail: bool) -> Daemon {
        let dir = temp_dir();
        let sock = dir.join("run/control.sock");
        let ctl = Arc::new(Ctl::default());
        let open_recordings = Arc::new(AtomicUsize::new(0));
        let sent = Arc::new(AtomicUsize::new(0));
        let deps = dictate::daemon::Deps {
            backend: Arc::new(MockBackend(ctl)),
            audio: Arc::new(FixtureAudio { pcm: Arc::new(fixture_pcm()), fail, open_recordings: open_recordings.clone(), sent: sent.clone() }),
            history: dir.join("state/dictate/history.jsonl"),
            act_ttl: dictate::actions::store::TTL,
            palette_env: None,
            diagnose: dictate::diagnose::service::DiagDeps::unavailable(),
            client_uid: dictate::protocol::peer::own_uid(),
        };
        let s2 = sock.clone();
        let handle = std::thread::spawn(move || dictate::daemon::run_at_path(cfg, None, &s2, deps, false));
        let t = Instant::now();
        while UnixStream::connect(&sock).is_err() {
            assert!(t.elapsed() < Duration::from_secs(5), "daemon did not come up");
            std::thread::sleep(Duration::from_millis(5));
        }
        Daemon { sock, dir, open_recordings, sent, handle: Some(handle) }
    }

    fn cmd(&self, name: &str) -> String {
        raw_cmd(&self.sock, name)
    }

    /// Waits until the audio source has handed `n` samples to the daemon. The daemon queues a block for the engine before the
    /// sink returns, and a stop queues behind it, so the final text of a stop after `n` samples names exactly `n` samples.
    fn wait_sent(&self, n: usize) {
        let t = Instant::now();
        while self.sent.load(Ordering::SeqCst) < n {
            assert!(t.elapsed() < Duration::from_secs(5), "only {} of {n} samples sent", self.sent.load(Ordering::SeqCst));
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_state(&self, want: &str) {
        let t = Instant::now();
        loop {
            let r: Value = serde_json::from_str(&self.cmd("status")).unwrap();
            if r["state"] == want {
                return;
            }
            assert!(t.elapsed() < Duration::from_secs(5), "state {want} not reached, now {}", r["state"]);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.cmd("shutdown");
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Reads events until `stop_at` matches; returns them all.
fn read_until(sub: &mut Sub, stop_at: impl Fn(&Event) -> bool) -> Vec<Event> {
    sub.until(stop_at)
}

/// Normalises a list of events: state events as `state:<name>`, errors with their text, the final event without timings.
/// Partials and levels are checked but not written: the partials must count up from the first tick without a gap (how many
/// ticks run depends on how the blocks arrive at the engine thread, which varies with the load of the machine), levels
/// must be finite.
fn normalise(events: &[Event]) -> Value {
    let mut out: Vec<Value> = Vec::new();
    let mut partials: Vec<String> = Vec::new();
    for e in events {
        match e {
            Event::Partial { stable, tail } => {
                assert_eq!(tail, "Rest");
                partials.push(stable.clone());
                // Ticks may coalesce, so the numbers only have to rise: the text of the mock names the tick
                let numbers: Vec<usize> = partials.iter().map(|p| p.trim_start_matches("Wort").parse().unwrap()).collect();
                assert!(numbers.windows(2).all(|w| w[0] < w[1]), "partials rise: {partials:?}");
            }
            Event::Level { db, .. } => assert!(db.is_finite()),
            Event::State { state } => out.push(json!(format!("state:{}", state.name()))),
            Event::Error { msg, model_missing, profile } => out.push(json!({"error": msg, "model_missing": model_missing, "profile": profile})),
            Event::Final { text, cancelled, raw, keys, .. } => out.push(json!({"final": {"text": text, "raw": raw, "cancelled": cancelled, "keys": keys}})),
            other => panic!("unexpected {other:?}"),
        }
    }
    Value::Array(out)
}

fn idle_daemon(cfg: Config, fail: bool) -> (Daemon, Sub) {
    let d = Daemon::start(cfg, fail);
    d.wait_state("idle");
    let mut s = Sub::connect(&d.sock);
    s.until_state(State::Idle);
    // overlay and terminals follow the state event
    assert!(matches!(s.next().unwrap(), Event::Overlay { .. }));
    assert!(matches!(s.next().unwrap(), Event::Terminals { .. }));
    (d, s)
}

fn quiet() -> Config {
    quick_cfg()
}

/// The audio of the fixture, stopped after the tenth tick: listening, ten partials, finalizing, the final text of the mock
/// session (it names the samples it received: all of them), idle; the microphone is closed.
#[test]
fn scenario_stop_after_the_whole_fixture() {
    let (d, mut s) = idle_daemon(quiet(), false);
    assert_eq!(d.cmd("start"), r#"{"ok":true,"state":"listening"}"#);
    d.wait_sent(SAMPLES);
    assert_eq!(d.cmd("stop"), r#"{"ok":true,"state":"finalizing"}"#);
    let events = read_until(&mut s, |e| matches!(e, Event::State { state: State::Idle }));
    let got = normalise(&events);
    assert_eq!(d.open_recordings.load(Ordering::SeqCst), 0, "microphone closed");
    golden_scenario("stop", got);
}

/// Cancelled while listening: no text, `cancelled` true, back to idle.
#[test]
fn scenario_cancel_while_listening() {
    let (d, mut s) = idle_daemon(quiet(), false);
    d.cmd("start");
    d.wait_sent(4800);
    assert_eq!(d.cmd("cancel"), r#"{"ok":true,"state":"finalizing"}"#);
    let events = read_until(&mut s, |e| matches!(e, Event::State { state: State::Idle }));
    let got = normalise(&events);
    assert_eq!(d.open_recordings.load(Ordering::SeqCst), 0, "microphone closed");
    golden_scenario("cancel", got);
}

/// The audio source fails to open: the error event with its text, a cancelled final event, then the error state (the
/// state stays `error` until the next start).
#[test]
fn scenario_audio_source_fails_to_open() {
    let (d, mut s) = idle_daemon(quiet(), true);
    d.cmd("start");
    let events = read_until(&mut s, |e| matches!(e, Event::State { state: State::Error }));
    let got = normalise(&events);
    golden_scenario("audio-open-failure", got);
}

/// `max_listen_s` ends a recording by itself with the whole text, like a stop.
#[test]
fn scenario_automatic_stop_at_max_listen() {
    let (d, mut s) = idle_daemon(Config { max_listen_s: 1, ..quiet() }, false);
    d.cmd("start");
    let events = read_until(&mut s, |e| matches!(e, Event::State { state: State::Idle }));
    let got = normalise(&events);
    assert_eq!(d.open_recordings.load(Ordering::SeqCst), 0, "microphone closed");
    golden_scenario("max-listen", got);
}

/// All four scenarios land in one fixture; each test checks its own entry.
fn golden_scenario(name: &str, got: Value) {
    let path = fixture_dir().join("fake-audio-run.json");
    let update = std::env::var_os("CHARACTERISATION_UPDATE").is_some_and(|v| v == "1");
    let mut all: serde_json::Map<String, Value> = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    all.insert(
        "input".into(),
        json!({"file": "tests/audio_fixtures/tone-48k-stereo.flac", "samples": SAMPLES, "block_samples": BLOCK, "engine": "mock session of tests/daemon_common (ticks every 1600 samples)"}),
    );
    if update {
        all.insert(name.into(), got);
        std::fs::write(&path, serde_json::to_string_pretty(&Value::Object(all)).unwrap() + "\n").unwrap();
        return;
    }
    assert_eq!(all.get(name), Some(&got), "scenario {name} differs from {}", path.display());
}
