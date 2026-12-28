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

//! Vorlauf-Puffer gegen einen echten Pulse-/PipeWire-Server, ohne GPU und ohne Modell (Attrappe als Engine):
//! `cargo test --release --test daemon_preroll_pulse -- --ignored --nocapture --test-threads=1`
//!
//! **Ein eigener Server nur mit virtuellen Geräten** (`pulse_common::private_server`: eigener `pipewire`, `wireplumber` im
//! Profil `policy`, `pipewire-pulse`, eigener Laufzeitordner, kein D-Bus des Users). Der Test kann kein echtes Mikrofon
//! berühren, auch wenn der Server einen Stream verschiebt oder auf die Standardquelle zurückfällt; der Server bricht ab, wenn er
//! ein anderes als ein virtuelles Gerät kennt. Jeder Test prüft die **Zahl der Aufnahme-Streams und ihre Quelle** auf dem
//! Server, nicht nur, dass „irgendein Stream dieses Prozesses“ existiert. Es gibt keinen Tap auf dem Dauerstream und keine WAV.
//!
//! Gemessen am 03.12.2026 mit PipeWire 1.6.12 (Grundlage von `src/pulse_capture.rs`): ein Stream auf einer Quelle, die es nicht
//! gibt, landet still auf der Standardquelle (auch mit `DONT_MOVE`); verschwindet das Gerät unter einem Stream ohne
//! `DONT_MOVE`, wird er verschoben; mit `DONT_MOVE` endet er, und `move-source-output` wird verweigert.

mod daemon_common;
mod pulse_common;
mod test_root;

use daemon_common::{temp_dir, Ctl, MockBackend, Sub};
use dictate::audio::PulseSource;
use dictate::config::Config;
use dictate::daemon::{run_at_path_with_timings, Deps, Timings};
use dictate::protocol::{Event, State};
use pulse_common::private_server::{PrivateServer, SourceOutput};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());

struct LogWriter;

impl Write for LogWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        LOG.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Das Log des Prozesses auf jeder Stufe mitschneiden (auch `dictate_capture` und `dictate_capture_levels`).
fn capture_logs() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let sub = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_ansi(false).with_writer(|| LogWriter).finish();
        tracing::subscriber::set_global_default(sub).expect("kein anderer Subscriber in diesem Test-Binary");
    });
}

fn log() -> String {
    String::from_utf8_lossy(&LOG.lock().unwrap()).to_string()
}

fn wait(what: &str, secs: u64, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(secs), "timeout waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Der Daemon mit Attrappe als Engine und echtem Pulse-Zugriff; Drop beendet ihn und räumt auf.
struct Daemon {
    sock: PathBuf,
    /// the directory goes with its guard, after the `Drop` of this struct ran
    _dir: daemon_common::TempDir,
    handle: Option<std::thread::JoinHandle<anyhow::Result<()>>>,
}

impl Daemon {
    fn start(server: &PrivateServer, source: &str) -> Daemon {
        Daemon::start_with(server, source, dictate::pulse_capture::REVERIFY)
    }

    /// Wie `start`, mit eigenem Abstand der erneuten Prüfung der Quelle.
    fn start_with(server: &PrivateServer, source: &str, reverify: Duration) -> Daemon {
        // kein Daemon, der etwas anderes als den privaten Server erreichen könnte
        server.assert_isolated();
        capture_logs();
        let timings = Timings { preroll_retry: Duration::from_millis(100), ..Timings::default() };
        let dir = temp_dir();
        let sock = dir.join("run/control.sock");
        let deps = Deps {
            backend: Arc::new(MockBackend(Arc::new(Ctl::default()))),
            audio: Arc::new(PulseSource { reverify }),
            history: dir.join("state/history.jsonl"),
            client_uid: dictate::protocol::peer::own_uid(),
        };
        let mut cfg = Config { source: source.to_string(), idle_unload_s: 0, ..Config::default() };
        cfg.features.preroll = true;
        let s2 = sock.clone();
        let handle = std::thread::spawn(move || run_at_path_with_timings(cfg, None, &s2, deps, timings, false));
        wait("daemon", 5, || std::os::unix::net::UnixStream::connect(&sock).is_ok());
        Daemon { sock, _dir: dir, handle: Some(handle) }
    }

    fn cmd(&self, c: &str) -> String {
        daemon_common::raw_cmd(&self.sock, c)
    }

    /// Ein Diktat von `ms`; liefert die Zahl der Proben, die die Engine bekam.
    fn dictate_for(&self, ms: u64) -> usize {
        let mut sub = Sub::connect(&self.sock);
        sub.until(|e| matches!(e, Event::State { state: State::Idle }));
        self.cmd("start");
        sleep(ms);
        self.cmd("stop");
        let events = sub.until(|e| matches!(e, Event::Final { .. }));
        let Some(Event::Final { text, .. }) = events.last() else { panic!("{events:?}") };
        text.rsplit("samples=").next().unwrap().trim().parse().unwrap_or_else(|_| panic!("{text:?}"))
    }

    fn shutdown(&mut self) {
        if let Some(h) = self.handle.take() {
            // Drop läuft auch beim Abbruch des Tests: dort darf `raw_cmd` nicht ein zweites Mal Panik machen
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.cmd("shutdown")));
            let _ = h.join();
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Der einzige Aufnahme-Stream des Servers; `None`, wenn es keinen oder mehr als einen gibt.
fn only_output(s: &PrivateServer) -> Option<SourceOutput> {
    let mut v = s.source_outputs();
    (v.len() == 1).then(|| v.remove(0))
}

fn mine(o: &SourceOutput) -> bool {
    o.pid.as_deref() == Some(std::process::id().to_string().as_str())
}

/// Ein Server mit zwei Nullsenken `A` und `B`; die Standardquelle ist `B.monitor`, nie die gewählte.
fn server_with_a_and_b() -> (PrivateServer, String, String) {
    let s = PrivateServer::start();
    let a = s.load_null_sink("dictate_pw_a");
    let b = s.load_null_sink("dictate_pw_b");
    s.set_default_source("dictate_pw_b.monitor");
    (s, a, b)
}

#[test]
#[ignore]
fn list_sources_real() {
    let server = PrivateServer::start();
    server.load_null_sink("dictate_list_sink");
    server.create_virtual_source("dictate_list_source");
    server.assert_isolated();
    let sources = dictate::audio::list_sources().unwrap();
    assert!(sources.iter().any(|s| s.name == "dictate_list_source"));
    assert!(sources.iter().all(|s| !s.name.ends_with(".monitor")));
    assert!(sources.iter().filter(|s| s.default).count() <= 1);
}

#[test]
#[ignore]
fn an_ended_server_leaves_a_dead_environment_never_a_fallback_to_the_real_server() {
    {
        let server = PrivateServer::start();
        server.assert_isolated();
        assert!(!pulse_common::private_server::environment_is_dead());
    }
    // `PULSE_SERVER` fehlt nicht: ohne sie fiele libpulse auf `$XDG_RUNTIME_DIR/pulse/native` zurück, den echten Server
    assert!(std::env::var_os("PULSE_SERVER").is_some(), "PULSE_SERVER was removed");
    assert!(pulse_common::private_server::environment_is_dead(), "the environment still points at a live socket");
    let root = test_root::root();
    assert!(std::env::var("XDG_RUNTIME_DIR").unwrap().starts_with(root.to_str().unwrap()), "XDG_RUNTIME_DIR left the test folder");
}

#[test]
#[ignore]
fn private_servers_never_overlap_in_one_process() {
    use std::sync::atomic::AtomicUsize;
    static ACTIVE: AtomicUsize = AtomicUsize::new(0);
    static MAX: AtomicUsize = AtomicUsize::new(0);
    let threads: Vec<_> = (0..3)
        .map(|_| {
            std::thread::spawn(|| {
                let server = PrivateServer::start();
                let n = ACTIVE.fetch_add(1, Ordering::SeqCst) + 1;
                MAX.fetch_max(n, Ordering::SeqCst);
                server.assert_isolated();
                sleep(300);
                ACTIVE.fetch_sub(1, Ordering::SeqCst);
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(MAX.load(Ordering::SeqCst), 1, "two private servers were alive at the same time");
}

#[test]
#[ignore]
fn exactly_one_stream_on_the_chosen_source_gives_the_lead_in_and_closes_with_the_daemon() {
    let (server, _a, _b) = server_with_a_and_b();
    let default_before = server.pactl(&["get-default-source"]);
    assert!(server.source_outputs().is_empty(), "the private server starts without any recording stream");
    let mut d = Daemon::start(&server, "dictate_pw_a.monitor");
    wait("the always-open stream", 10, || only_output(&server).is_some());
    let first = only_output(&server).unwrap();
    assert!(mine(&first), "{first:?}");
    assert_eq!(first.source, "dictate_pw_a.monitor", "on the chosen source, not on the default");
    sleep(800);
    assert_eq!(only_output(&server), Some(first.clone()), "still the same single stream");
    let n = d.dictate_for(100);
    assert!(n >= 8000, "{n} samples: the lead-in is missing");
    assert!(n <= 8000 + 3200, "{n} samples: more than the lead-in plus the dictation");
    assert_eq!(only_output(&server), Some(first), "the key press opened no second stream, and the stream stays open");
    // nichts Stichprobenabgeleitetes im Log, auf keiner Stufe
    let log = log();
    for w in ["first_signal", "start_levels", "rms_db", "stage=\"preroll\"", "first_read", "sample="] {
        assert!(!log.contains(w), "{w} in the log:\n{log}");
    }
    d.shutdown();
    wait("the stream to close with the daemon", 5, || server.source_outputs().is_empty());
    assert_eq!(server.pactl(&["get-default-source"]), default_before, "the default source is untouched");
}

#[test]
#[ignore]
fn a_missing_chosen_source_never_opens_a_stream_not_even_on_the_default() {
    let (server, _a, _b) = server_with_a_and_b();
    let d = Daemon::start(&server, "dictate_pw_nonexistent.monitor");
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(2500) {
        assert!(server.source_outputs().is_empty(), "a stream exists although the chosen source does not: {:?}", server.source_outputs());
        sleep(20);
    }
    // auch der Tastendruck öffnet keinen Stream auf ein anderes Mikrofon: der Rückfall hat die geprüfte Quelle
    d.cmd("start");
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(1500) {
        assert!(server.source_outputs().is_empty(), "the key press opened a stream: {:?}", server.source_outputs());
        sleep(20);
    }
    d.cmd("cancel");
}

#[test]
#[ignore]
fn the_stream_ends_with_its_source_and_returns_with_it() {
    let (server, _a, _b) = server_with_a_and_b();
    let c = server.load_null_sink("dictate_pw_c");
    let d = Daemon::start(&server, "dictate_pw_c.monitor");
    wait("the always-open stream", 10, || only_output(&server).is_some());
    let before = only_output(&server).unwrap();
    assert_eq!(before.source, "dictate_pw_c.monitor");
    server.unload_module(&c);
    // das Gerät ist weg: kein Stream, auch nicht auf der Standardquelle
    let t = Instant::now();
    wait("the stream to end", 5, || server.source_outputs().is_empty());
    while t.elapsed() < Duration::from_millis(2500) {
        assert!(server.source_outputs().is_empty(), "a stream is back although the source is gone: {:?}", server.source_outputs());
        sleep(20);
    }
    // und mit dem Gerät kommt der Stream zurück, ohne Tastendruck
    server.load_null_sink("dictate_pw_c");
    wait("the stream to come back on the returned source", 10, || only_output(&server).is_some());
    let after = only_output(&server).unwrap();
    assert_eq!(after.source, "dictate_pw_c.monitor");
    assert_ne!(after.index, before.index, "a new stream");
    drop(d);
}

#[test]
#[ignore]
fn a_pinned_stream_cannot_be_moved_and_ignores_the_default() {
    let (server, _a, _b) = server_with_a_and_b();
    let d = Daemon::start(&server, "dictate_pw_a.monitor");
    wait("the always-open stream", 10, || only_output(&server).is_some());
    let first = only_output(&server).unwrap();
    // der Server verweigert die Verschiebung
    let moved = std::process::Command::new("pactl")
        .args(["move-source-output", &first.index.to_string(), "dictate_pw_b.monitor"])
        .env("PULSE_SERVER", &server.pulse)
        .status()
        .unwrap();
    assert!(!moved.success(), "the server moved a DONT_MOVE stream");
    server.set_default_source("dictate_pw_a.monitor");
    server.set_default_source("dictate_pw_b.monitor");
    sleep(1500);
    assert_eq!(only_output(&server), Some(first), "the stream stays on its source");
    drop(d);
}

#[test]
#[ignore]
fn without_a_chosen_source_the_stream_follows_the_default_and_starts_over() {
    let (server, _a, _b) = server_with_a_and_b();
    // PipeWire wählt als Standard nur echte Quellen (keine Monitore): zwei virtuelle Quellen
    server.create_virtual_source("dictate_pw_m1");
    server.create_virtual_source("dictate_pw_m2");
    server.set_default_source("dictate_pw_m1");
    let d = Daemon::start(&server, "");
    wait("the always-open stream", 10, || only_output(&server).is_some());
    let first = only_output(&server).unwrap();
    assert_eq!(first.source, "dictate_pw_m1");
    server.set_default_source("dictate_pw_m2");
    wait("the stream on the new default", 10, || only_output(&server).is_some_and(|o| o.source == "dictate_pw_m2"));
    let second = only_output(&server).unwrap();
    assert_ne!(second.index, first.index, "a new stream, so the ring started empty");
    // ein Diktat sofort nach dem Wechsel: nichts aus der alten Quelle (der Ring beginnt leer)
    let n = d.dictate_for(60);
    assert!(n <= 8000 + 960, "{n} samples: more than 500 ms of lead-in plus the dictation");
    drop(d);
}

#[test]
#[ignore]
fn a_server_that_stops_answering_is_recovered_without_a_key_press() {
    let (server, _a, _b) = server_with_a_and_b();
    let d = Daemon::start(&server, "dictate_pw_a.monitor");
    wait("the always-open stream", 10, || only_output(&server).is_some());
    let before = only_output(&server).unwrap();
    server.signal_pulse("STOP");
    // die Frist ohne Daten ist 2 s; danach gibt der Reader auf
    sleep(dictate::pulse_capture::NO_DATA.as_millis() as u64 + 1500);
    server.signal_pulse("CONT");
    wait("a new stream after the server answers again", 15, || only_output(&server).is_some_and(|o| o.index != before.index));
    let after = only_output(&server).unwrap();
    assert_eq!(after.source, "dictate_pw_a.monitor");
    drop(d);
}

/// Zwei virtuelle Quellen `m1` und `m2` (nur echte Quellen können Standard sein), Standard `m1`.
fn two_defaults(s: &PrivateServer) {
    s.create_virtual_source("dictate_pw_m1");
    s.create_virtual_source("dictate_pw_m2");
    s.set_default_source("dictate_pw_m1");
}

#[test]
#[ignore]
fn the_default_source_stream_is_pinned_to_the_name_it_resolved() {
    let server = PrivateServer::start();
    two_defaults(&server);
    let d = Daemon::start(&server, "");
    wait("the always-open stream", 10, || only_output(&server).is_some());
    let first = only_output(&server).unwrap();
    assert_eq!(first.source, "dictate_pw_m1");
    // wie bei einer gewählten Quelle: der Server verschiebt den Stream nicht
    let moved = std::process::Command::new("pactl")
        .args(["move-source-output", &first.index.to_string(), "dictate_pw_m2"])
        .env("PULSE_SERVER", &server.pulse)
        .status()
        .unwrap();
    assert!(!moved.success(), "the server moved the stream of the default source: it is not pinned");
    drop(d);
}

#[test]
#[ignore]
fn a_default_change_the_server_does_not_follow_reopens_on_the_new_default_within_the_event_latency() {
    // Richtlinie ohne Mitnahme: der Stream bliebe auf der alten Standardquelle, bis jemand es merkt (früher bis zu 5 s)
    let server = PrivateServer::start_without_follow();
    two_defaults(&server);
    let d = Daemon::start(&server, "");
    wait("the always-open stream", 10, || only_output(&server).is_some());
    let first = only_output(&server).unwrap();
    assert_eq!(first.source, "dictate_pw_m1");
    let t = Instant::now();
    server.set_default_source("dictate_pw_m2");
    wait("the stream on the new default", 3, || only_output(&server).is_some_and(|o| o.source == "dictate_pw_m2"));
    assert!(t.elapsed() < Duration::from_millis(2500), "the switch took {:?}", t.elapsed());
    assert_ne!(only_output(&server).unwrap().index, first.index);
    drop(d);
}

#[test]
#[ignore]
fn a_key_press_after_a_default_change_gets_nothing_from_the_old_source() {
    let server = PrivateServer::start_without_follow();
    two_defaults(&server);
    let d = Daemon::start(&server, "");
    wait("the always-open stream", 10, || only_output(&server).is_some());
    sleep(800); // der Ring ist voll
    server.set_default_source("dictate_pw_m2");
    // der Server meldet den Wechsel kurz danach (Ereignis); die Prüfung beim Tastendruck deckt, was davor liegt
    sleep(150);
    let n = d.dictate_for(100);
    // ohne den Wechsel käme der volle Vorlauf (8000 Proben) von der alten Quelle
    assert!(n < 6500, "{n} samples: lead-in from the old source");
    wait("the stream on the new default", 5, || only_output(&server).is_some_and(|o| o.source == "dictate_pw_m2"));
    drop(d);
}

#[test]
#[ignore]
fn a_default_change_during_a_dictation_does_not_cancel_it() {
    let server = PrivateServer::start();
    two_defaults(&server);
    let d = Daemon::start(&server, "");
    wait("the always-open stream", 10, || only_output(&server).is_some());
    let mut sub = Sub::connect(&d.sock);
    sub.until(|e| matches!(e, Event::State { state: State::Idle }));
    d.cmd("start");
    sleep(700);
    server.set_default_source("dictate_pw_m2");
    wait("the stream on the new default", 10, || only_output(&server).is_some_and(|o| o.source == "dictate_pw_m2"));
    sleep(700);
    d.cmd("stop");
    let events = sub.until(|e| matches!(e, Event::Final { .. } | Event::Error { .. }));
    assert!(!events.iter().any(|e| matches!(e, Event::Error { .. })), "the dictation was cancelled by the default change: {events:?}");
    let Some(Event::Final { text, .. }) = events.last() else { panic!("{events:?}") };
    let n: usize = text.rsplit("samples=").next().unwrap().trim().parse().unwrap_or_else(|_| panic!("{text:?}"));
    // 1,4 s Diktat plus Vorlauf, abzüglich der Lücke des Wechsels
    assert!(n >= 16000, "{n} samples: the dictation lost its audio");
    // und danach liegt der Dauerstream wieder auf der neuen Standardquelle
    wait("the standing stream after the dictation", 10, || only_output(&server).is_some_and(|o| o.source == "dictate_pw_m2"));
    drop(d);
}

/// Die Samples eines `Final` (Attrappe der Engine zählt sie).
fn samples_of(text: &str) -> usize {
    text.rsplit("samples=").next().unwrap().trim().parse().unwrap_or_else(|_| panic!("{text:?}"))
}

#[test]
#[ignore]
fn unplugging_the_default_microphone_during_a_dictation_does_not_cancel_it() {
    // Standard m2, ein Diktat läuft, m2 wird abgezogen: der Daemon wechselt auf m1 (wie ohne Vorlauf), kein Fehler
    let server = PrivateServer::start();
    server.create_virtual_source("dictate_pw_m1");
    server.create_virtual_source("dictate_pw_m2");
    server.set_default_source("dictate_pw_m2");
    let d = Daemon::start(&server, "");
    wait("the always-open stream", 10, || only_output(&server).is_some_and(|o| o.source == "dictate_pw_m2"));
    let mut sub = Sub::connect(&d.sock);
    sub.until(|e| matches!(e, Event::State { state: State::Idle }));
    d.cmd("start");
    sleep(700);
    server.destroy_virtual_source("dictate_pw_m2");
    sleep(500);
    d.cmd("stop");
    let events = sub.until(|e| matches!(e, Event::Final { .. } | Event::Error { .. }));
    assert!(!events.iter().any(|e| matches!(e, Event::Error { .. })), "unplugging the default microphone cancelled the dictation: {events:?}");
    let Some(Event::Final { text, .. }) = events.last() else { panic!("{events:?}") };
    assert!(samples_of(text) >= 8000, "{text:?}: the dictation lost its audio");
    // danach liegt der Dauerstream auf der verbliebenen Quelle, und es ist genau einer
    wait("the standing stream on the remaining source", 10, || only_output(&server).is_some_and(|o| o.source == "dictate_pw_m1"));
    drop(d);
}

#[test]
#[ignore]
fn when_no_source_remains_the_dictation_fails_cleanly_and_the_microphone_closes() {
    let server = PrivateServer::start();
    server.create_virtual_source("dictate_pw_m1");
    server.set_default_source("dictate_pw_m1");
    let d = Daemon::start(&server, "");
    wait("the always-open stream", 10, || only_output(&server).is_some());
    let mut sub = Sub::connect(&d.sock);
    sub.until(|e| matches!(e, Event::State { state: State::Idle }));
    d.cmd("start");
    sleep(500);
    let t = Instant::now();
    server.destroy_virtual_source("dictate_pw_m1");
    // kein Fehler sofort (Wechsel im Gang), aber nach SETUP_TIMEOUT (3 s) und nicht stecken geblieben
    let events = sub.until(|e| matches!(e, Event::Final { .. } | Event::Error { .. } | Event::State { state: State::Error }));
    assert!(!events.iter().any(|e| matches!(e, Event::Final { .. })), "{events:?}");
    if let Some(Event::Error { msg, .. }) = events.iter().find(|e| matches!(e, Event::Error { .. })) {
        assert!(msg.contains("no default audio source"), "{msg}");
    }
    assert!(t.elapsed() >= Duration::from_millis(2500), "failed after {:?}: not given the time to find a new default", t.elapsed());
    assert!(t.elapsed() < Duration::from_secs(8), "failed only after {:?}", t.elapsed());
    wait("the microphone to close", 5, || server.source_outputs().is_empty());
    // nichts hängt: ein neues Diktat mit neuem Mikrofon geht wieder
    server.create_virtual_source("dictate_pw_m2");
    server.set_default_source("dictate_pw_m2");
    wait("the standing stream on the new microphone", 15, || only_output(&server).is_some_and(|o| o.source == "dictate_pw_m2"));
    d.cmd("start");
    sleep(300);
    d.cmd("stop");
    // das abgebrochene Diktat von oben kann noch ein leeres `Final` nachschicken
    let events = sub.until(|e| matches!(e, Event::Final { text, .. } if !text.is_empty()) || matches!(e, Event::Error { .. }));
    let Some(Event::Final { text, .. }) = events.last() else { panic!("{events:?}") };
    assert!(samples_of(text) >= 4000, "{text:?}");
    drop(d);
}

#[test]
#[ignore]
fn the_pending_requests_stay_bounded_over_many_verifications() {
    use dictate::pulse_capture::{OPS_PEAK, VERIFICATIONS};
    let server = PrivateServer::start();
    two_defaults(&server);
    OPS_PEAK.store(0, Ordering::SeqCst);
    let before = VERIFICATIONS.load(Ordering::SeqCst);
    let d = Daemon::start_with(&server, "", Duration::from_millis(20));
    wait("the always-open stream", 10, || only_output(&server).is_some());
    sleep(2500);
    drop(d);
    let n = VERIFICATIONS.load(Ordering::SeqCst) - before;
    let peak = OPS_PEAK.load(Ordering::SeqCst);
    println!("verifications: {n}, peak of pending requests: {peak}");
    assert!(n >= 40, "only {n} verifications: the test did not exercise the loop");
    assert!(peak <= 4, "pending requests grew to {peak} over {n} verifications");
}
