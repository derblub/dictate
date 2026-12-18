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

//! The core session against the recorded fixtures of block 1 (phase 1, blocks 4 and 6 of `PLAN-phase-1-core-split.md`).
//!
//! Since block 6 the service runs on the core session, so the old daemon path no longer exists to compare against: the
//! bare core session and the service (which drives it) are each compared with the recorded fixture, and where no fixture
//! exists (every preview pass fails) with each other. Both get the fixtures of block 1: the audio of
//! `tests/audio_fixtures/tone-48k-stereo.flac` (one second, decoded to 16 kHz mono, in 20-ms blocks) and the scenarios
//! of `tests/fixtures/characterisation/fake-audio-run.json` (stop after the whole fixture, cancel after 4800 samples, an
//! audio source that fails to open, the automatic stop at `max_listen_s`). Both use the same mock recogniser, the mock
//! session of `tests/daemon_common` (it ticks every 1600 samples and names the samples it received in its final text):
//! the service loads it through its `Backend`, the bare session gets it through the `Transcriber` seam. A fifth scenario
//! lets every preview pass fail; it has no fixture, and since service and bare session run the same core code, comparing
//! them there has no independent reference: it only checks that the service maps the core's events to its messages.
//!
//! What is compared, in a common form: the end of the session and the failed passes before it, in order. Mapping:
//!
//! | daemon                                                          | core                                   |
//! |-----------------------------------------------------------------|----------------------------------------|
//! | `final` with `cancelled: false`, its `raw` text                 | `Final` with that text                 |
//! | `final` with `cancelled: true`, no `error` before it            | `Aborted(Cancelled)`                   |
//! | `error` "transcription …" right before a cancelled `final`      | `Aborted(EngineFailed(message))`       |
//! | any other `error` right before a cancelled `final`              | `Aborted(AudioLost(message))`          |
//! | an `error` before that (the session goes on)                    | `PassFailed(message)`                  |
//!
//! The `text` of the daemon's `final` (with the trailing space) comes from the local final stage, which is not part of
//! the core; the core's `Final` is the daemon's `raw`. State events exist only in the daemon. Partials and levels are not
//! compared (their number depends on how the blocks reach the recogniser thread); in both paths the partials must rise
//! and levels must be finite. Repeated identical failed passes count once (the one-second backoff is wall-clock time).
//!
//! Limits: in the failed-open scenario the test itself ends the core session with the daemon's message
//! (`Session::audio_lost`), so only the mapping is compared there. The bare session counts `max_listen_s` in audio, the
//! service in wall-clock time (it gives its session no limit of its own); they agree because fixture and limit are both
//! one second; that the core cuts the audio at the limit is checked by the unit test `the_length_limit_ends_like_a_stop`
//! in `crates/dictate-core/src/session.rs`. The number of failed passes is not
//! compared (see above).
mod characterisation_common;
mod daemon_common;

use anyhow::Result;
use characterisation_common::fixture_dir;
use daemon_common::{quick_cfg, raw_cmd, temp_dir, Ctl, MockBackend, Sub};
use dictate::audio::{AudioSource, Capture, Sink};
use dictate::config::Config;
use dictate::daemon::Backend;
use dictate::protocol::{Event, State};
use dictate::stream::Partial;
use dictate_core::session::{AbortReason, AudioBlock, Event as CoreEvent, FeedError, Session, SessionId, Transcriber};
use serde_json::{json, Value};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const SAMPLES: usize = 16_000;
const BLOCK: usize = 320;
const AUDIO_ERROR: &str = "cannot open audio source 'fixture'";

#[derive(Clone, Copy, Debug)]
enum Scenario {
    Stop,
    Cancel,
    AudioOpenFailure,
    MaxListen,
    /// Not in the fixture: every preview pass fails, then a stop after the whole fixture
    PassFailure,
}

impl Scenario {
    fn fixture_name(self) -> Option<&'static str> {
        match self {
            Scenario::Stop => Some("stop"),
            Scenario::Cancel => Some("cancel"),
            Scenario::AudioOpenFailure => Some("audio-open-failure"),
            Scenario::MaxListen => Some("max-listen"),
            Scenario::PassFailure => None,
        }
    }

    fn config(self) -> Config {
        match self {
            Scenario::MaxListen => Config { max_listen_s: 1, ..quick_cfg() },
            _ => quick_cfg(),
        }
    }

    fn ctl(self) -> Arc<Ctl> {
        let ctl = Arc::new(Ctl::default());
        if matches!(self, Scenario::PassFailure) {
            ctl.tick_fail.store(true, Ordering::SeqCst);
        }
        ctl
    }
}

fn fixture_pcm() -> Vec<f32> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/audio_fixtures/tone-48k-stereo.flac");
    let pcm = dictate::decode::read_16k_mono_any(&path).expect("fixture decodes");
    assert_eq!(pcm.len(), SAMPLES, "the fixture is one second long");
    pcm
}

// ---------------------------------------------------------------------------------------------------------------
// Common form

/// What the daemon says about the end of a session: an `error` or a `final`.
enum Said {
    Error(String),
    Final { cancelled: bool, raw: String },
}

/// The common form of a daemon run (live events or the recorded fixture), see the table at the top.
fn common_from_daemon(said: &[Said]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for s in said {
        match s {
            Said::Error(msg) => errors.push(msg.clone()),
            Said::Final { cancelled: false, raw } => {
                out.extend(errors.drain(..).map(|m| json!({"pass_failed": m})));
                out.push(json!({"final": raw}));
            }
            Said::Final { cancelled: true, .. } => {
                let reason = match errors.pop() {
                    None => json!({"aborted": "cancelled"}),
                    Some(m) if m.starts_with("transcription") => json!({"aborted": "engine_failed", "message": m}),
                    Some(m) => json!({"aborted": "audio_lost", "message": m}),
                };
                out.extend(errors.drain(..).map(|m| json!({"pass_failed": m})));
                out.push(reason);
            }
        }
    }
    dedup_passes(out)
}

fn common_from_core(events: &[CoreEvent], session: SessionId) -> Vec<Value> {
    let mut out = Vec::new();
    let mut partials: Vec<String> = Vec::new();
    let mut ended = false;
    for e in events {
        assert_eq!(e.session(), session, "every event names the session");
        assert!(!ended, "no event after the end of the session: {e:?}");
        match e {
            CoreEvent::Level { rms_db, .. } => assert!(rms_db.is_finite()),
            CoreEvent::Partial { stable, tail, .. } => {
                assert_eq!(tail, "Rest");
                partials.push(stable.clone());
                check_rising(&partials);
            }
            CoreEvent::PassFailed { message, .. } => out.push(json!({"pass_failed": message})),
            CoreEvent::Final { text, .. } => {
                out.push(json!({"final": text}));
                ended = true;
            }
            CoreEvent::Aborted { reason, .. } => {
                out.push(match reason {
                    AbortReason::Cancelled => json!({"aborted": "cancelled"}),
                    AbortReason::EngineFailed(m) => json!({"aborted": "engine_failed", "message": m}),
                    AbortReason::AudioLost(m) => json!({"aborted": "audio_lost", "message": m}),
                });
                ended = true;
            }
        }
    }
    assert!(ended, "the session ended: {events:?}");
    dedup_passes(out)
}

fn dedup_passes(mut v: Vec<Value>) -> Vec<Value> {
    v.dedup_by(|a, b| a.get("pass_failed").is_some() && a == b);
    v
}

/// The mock names its tick in the partial text (`WortN`); ticks may coalesce, so the numbers only have to rise.
fn check_rising(partials: &[String]) {
    let numbers: Vec<usize> = partials.iter().map(|p| p.trim_start_matches("Wort").parse().unwrap()).collect();
    assert!(numbers.windows(2).all(|w| w[0] < w[1]), "partials rise: {partials:?}");
}

/// The recorded fixture of block 1 in the common form.
fn common_from_fixture(name: &str) -> Vec<Value> {
    let path = fixture_dir().join("fake-audio-run.json");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let said: Vec<Said> = all[name]
        .as_array()
        .unwrap_or_else(|| panic!("scenario {name} in {}", path.display()))
        .iter()
        .filter_map(|item| {
            if let Some(msg) = item.get("error") {
                Some(Said::Error(msg.as_str().unwrap().to_string()))
            } else {
                item.get("final").map(|f| Said::Final { cancelled: f["cancelled"].as_bool().unwrap(), raw: f["raw"].as_str().unwrap().to_string() })
            }
        })
        .collect();
    common_from_daemon(&said)
}

// ---------------------------------------------------------------------------------------------------------------
// Old path: the daemon with the mock session, the fixture played by a finite audio source (as in
// tests/characterisation_fake_audio.rs)

struct FixtureAudio {
    pcm: Arc<Vec<f32>>,
    fail: bool,
    open_recordings: Arc<AtomicUsize>,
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
                sink(Capture::Failed(AUDIO_ERROR.into()));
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
    fn start(cfg: Config, ctl: Arc<Ctl>, fail: bool) -> Daemon {
        let dir = temp_dir();
        let sock = dir.join("run/control.sock");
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

/// Runs the scenario through the daemon and returns what it said about the end of the session.
fn daemon_run(scenario: Scenario) -> Vec<Said> {
    let fail = matches!(scenario, Scenario::AudioOpenFailure);
    let d = Daemon::start(scenario.config(), scenario.ctl(), fail);
    d.wait_state("idle");
    let mut sub = Sub::connect(&d.sock);
    sub.until_state(State::Idle);
    assert!(matches!(sub.next().unwrap(), Event::Overlay { .. }));
    assert!(matches!(sub.next().unwrap(), Event::Terminals { .. }));
    d.cmd("start");
    match scenario {
        Scenario::Stop | Scenario::PassFailure => {
            d.wait_sent(SAMPLES);
            assert_eq!(d.cmd("stop"), r#"{"ok":true,"state":"finalizing"}"#);
        }
        Scenario::Cancel => {
            d.wait_sent(4800);
            assert_eq!(d.cmd("cancel"), r#"{"ok":true,"state":"finalizing"}"#);
        }
        Scenario::AudioOpenFailure | Scenario::MaxListen => {}
    }
    let last = if fail { State::Error } else { State::Idle };
    let events = sub.until(|e| matches!(e, Event::State { state } if *state == last));
    if !fail {
        assert_eq!(d.open_recordings.load(Ordering::SeqCst), 0, "microphone closed");
    }
    let mut partials = Vec::new();
    let mut said = Vec::new();
    for e in events {
        match e {
            Event::Partial { stable, tail } => {
                assert_eq!(tail, "Rest");
                partials.push(stable);
                check_rising(&partials);
            }
            Event::Level { db, .. } => assert!(db.is_finite()),
            Event::Error { msg, .. } => said.push(Said::Error(msg)),
            Event::Final { cancelled, raw, .. } => said.push(Said::Final { cancelled, raw }),
            Event::State { .. } => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    said
}

// ---------------------------------------------------------------------------------------------------------------
// New path: the core session over the same mock session

/// The daemon's mock session behind the core's seam.
struct Mock(Box<dyn dictate::daemon::Session>);

impl Transcriber for Mock {
    fn push(&mut self, pcm: &[f32]) {
        self.0.push(pcm)
    }
    fn due(&self) -> bool {
        self.0.due()
    }
    fn tick(&mut self) -> anyhow::Result<Option<Partial>> {
        self.0.tick()
    }
    fn finish(&mut self) -> anyhow::Result<String> {
        self.0.finish()
    }
    fn reset(&mut self) {
        self.0.reset()
    }
    fn overrun(&self) -> bool {
        self.0.overrun()
    }
    fn set_language(&mut self, lang: Option<&str>) {
        self.0.set_language(lang)
    }
}

fn core_run(scenario: Scenario) -> (Vec<CoreEvent>, SessionId) {
    let cfg = scenario.config();
    let mock = MockBackend(scenario.ctl()).load(&cfg).expect("the mock loads");
    let opts = dictate::core_options::session(&cfg);
    let (tx, rx) = mpsc::channel();
    let id = SessionId(7);
    let session = Session::start_with(id, Mock(mock), &opts, Box::new(move |e: CoreEvent| drop(tx.send(e))));
    let feed = |session: &Session<Mock>, upto: usize| -> Result<(), FeedError> {
        for block in fixture_pcm()[..upto].chunks(BLOCK) {
            session.feed(AudioBlock { session: id, samples: block.into() })?;
        }
        Ok(())
    };
    let ending = match scenario {
        Scenario::Stop | Scenario::PassFailure => {
            feed(&session, SAMPLES).expect("the queue takes the fixture");
            session.finish()
        }
        Scenario::Cancel => {
            feed(&session, 4800).expect("the queue takes the blocks");
            session.cancel()
        }
        Scenario::AudioOpenFailure => session.audio_lost(AUDIO_ERROR),
        Scenario::MaxListen => {
            // the session ends by itself after one second of audio; a later block may find it ended
            let _ = feed(&session, SAMPLES);
            let t = Instant::now();
            while !rx_has_end(&session) {
                assert!(t.elapsed() < Duration::from_secs(5), "no automatic stop");
                std::thread::sleep(Duration::from_millis(2));
            }
            session.finish()
        }
    };
    assert!(ending.wait().is_some(), "the mock comes back");
    (rx.try_iter().collect(), id)
}

/// Has the session ended by itself? A block is refused then.
fn rx_has_end(session: &Session<Mock>) -> bool {
    session.feed(AudioBlock { session: session.id(), samples: Box::new([]) }) == Err(FeedError::Ended)
}

fn compare(scenario: Scenario) {
    let (events, id) = core_run(scenario);
    let core = common_from_core(&events, id);
    let daemon = common_from_daemon(&daemon_run(scenario));
    match scenario.fixture_name() {
        Some(name) => {
            let fixture = common_from_fixture(name);
            assert_eq!(core, fixture, "core session against the fixture of block 1 ({name})");
            assert_eq!(daemon, fixture, "service on the core session against the fixture of block 1 ({name})");
        }
        None => assert_eq!(daemon, core, "service against the bare core session ({scenario:?})"),
    }
}

#[test]
fn stop_after_the_whole_fixture() {
    compare(Scenario::Stop);
}

#[test]
fn cancel_while_listening() {
    compare(Scenario::Cancel);
}

#[test]
fn audio_source_fails_to_open() {
    compare(Scenario::AudioOpenFailure);
}

#[test]
fn automatic_stop_at_max_listen() {
    compare(Scenario::MaxListen);
}

#[test]
fn every_preview_pass_fails() {
    compare(Scenario::PassFailure);
}
