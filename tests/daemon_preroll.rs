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

//! Vorlauf-Puffer (`features.preroll`, F5 Schritt 3) im Daemon: aus = das Mikrofon öffnet erst beim Start; an = ein
//! Dauerstream, dessen letzte 500 ms vor die Aufnahme gesetzt werden. Eigene Test-Binary, weil die Wartezeit des
//! Neuöffnens prozessweit verkürzt wird.
mod daemon_common;

use daemon_common::*;
use dictate::config::Config;
use dictate::daemon::Timings;
use dictate::preroll::PREROLL_SAMPLES;
use dictate::protocol::{Event, State};
use serde_json::json;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

fn cfg(preroll: bool) -> Config {
    let mut c = quick_cfg();
    c.features.preroll = preroll;
    c
}

/// Wartezeiten des Daemons mit eigener erster Wartezeit vor dem erneuten Öffnen des Dauerstreams.
fn retry(ms: u64) -> Timings {
    Timings { preroll_retry: std::time::Duration::from_millis(ms), ..Timings::default() }
}

fn realtime() -> Arc<Ctl> {
    let ctl = Arc::new(Ctl::default());
    ctl.realtime_audio.store(true, Ordering::SeqCst);
    ctl
}

fn live(h: &Harness) -> usize {
    h.ctl.live_recordings.load(Ordering::SeqCst)
}

fn opens(h: &Harness) -> usize {
    h.ctl.opens.load(Ordering::SeqCst)
}

fn pinned(h: &Harness) -> usize {
    h.ctl.pinned_opens.load(Ordering::SeqCst)
}

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Eine Aufnahme von `ms` Millisekunden; liefert die Zahl der Proben, die die Engine bekam (der Mock meldet sie im Text).
fn dictate_for(h: &Harness, ms: u64) -> usize {
    let mut sub = h.subscribe();
    sub.until_state(State::Idle);
    h.cmd("start");
    sleep(ms);
    h.cmd("stop");
    let events = sub.until(|e| matches!(e, Event::Final { .. }));
    let Some(Event::Final { text, cancelled: false, .. }) = events.last() else { panic!("no final: {events:?}") };
    text.rsplit("samples=").next().unwrap().trim().parse().unwrap_or_else(|_| panic!("no sample count in {text:?}"))
}

/// Aus (Standard): kein offener Stream vor dem Tastendruck, genau einer währenddessen, danach wieder keiner.
#[test]
fn off_opens_the_microphone_only_after_the_start() {
    let h = Harness::start_with(cfg(false), realtime());
    h.wait_state("idle");
    sleep(300);
    assert_eq!((opens(&h), live(&h)), (0, 0), "no stream before the key press");
    h.cmd("start");
    h.wait_state("listening");
    assert_eq!((opens(&h), live(&h)), (1, 1));
    assert_eq!(pinned(&h), 0, "off keeps main's ordinary open");
    h.cmd("cancel");
    h.wait_state("idle");
    h.wait_until("the stream closes after the dictation", || live(&h) == 0);
    sleep(300);
    assert_eq!((opens(&h), live(&h)), (1, 0), "and none opens again by itself");
}

#[test]
fn off_adds_no_lead_in_to_the_dictation() {
    let h = Harness::start_with(cfg(false), realtime());
    h.wait_state("idle");
    sleep(700);
    let n = dictate_for(&h, 100);
    assert!(n <= 3200, "{n} samples: more than the dictation itself");
}

/// An: ein Stream im Leerlauf, der Start öffnet keinen zweiten, und die letzten 500 ms gehen voran.
#[test]
fn on_keeps_one_stream_open_and_prepends_the_ring() {
    let h = Harness::start_with(cfg(true), realtime());
    h.wait_until("the always-open stream", || live(&h) == 1);
    sleep(700);
    assert_eq!(h.state(), "idle", "the standing stream is not a recording");
    let n = dictate_for(&h, 100);
    assert_eq!(opens(&h), 1, "the start reuses the open stream");
    assert_eq!(live(&h), 1, "and the stream stays open after the dictation");
    assert!(n >= PREROLL_SAMPLES + 800, "{n} samples: the lead-in is missing");
    assert!(n <= PREROLL_SAMPLES + 3200, "{n} samples: more than lead-in plus the dictation");
}

/// Nach einem Diktat bleibt nichts im Speicher: das nächste beginnt nur mit dem, was seitdem ankam.
#[test]
fn nothing_of_a_dictation_is_kept_for_the_next() {
    let h = Harness::start_with(cfg(true), realtime());
    h.wait_until("the always-open stream", || live(&h) == 1);
    sleep(700);
    let first = dictate_for(&h, 200);
    assert!(first >= PREROLL_SAMPLES);
    // sofort danach: höchstens die Zeit seit dem Ende (kurz) plus die neue Aufnahme
    let second = dictate_for(&h, 100);
    assert!(second <= 3200, "{second} samples: the earlier dictation came back as lead-in");
}

#[test]
fn toggling_at_runtime_opens_and_closes_the_stream() {
    let h = Harness::start_with_file(cfg(false));
    h.wait_state("idle");
    sleep(100);
    assert_eq!(live(&h), 0);
    let mut c = cfg(true);
    c.features.preroll = true;
    let r = h.req(&json!({"cmd": "set_config", "config": c.to_json()}).to_string());
    assert_eq!(r["ok"], true, "{r}");
    h.wait_until("stream opens", || live(&h) == 1);
    c.features.preroll = false;
    let r = h.req(&json!({"cmd": "set_config", "config": c.to_json()}).to_string());
    assert_eq!(r["ok"], true, "{r}");
    h.wait_until("stream closes", || live(&h) == 0);
    sleep(200);
    assert_eq!(live(&h), 0, "and stays closed");
    assert_eq!(opens(&h), 1);
}

/// Wechsel der Quelle (Einstellung): der Dauerstream öffnet auf der neuen und schließt die alte.
#[test]
fn a_new_source_reopens_the_stream() {
    let h = Harness::start_with_file(cfg(true));
    h.wait_until("stream", || live(&h) == 1);
    let mut c = cfg(true);
    c.source = "alsa_input.other".into();
    let r = h.req(&json!({"cmd": "set_config", "config": c.to_json()}).to_string());
    assert_eq!(r["ok"], true, "{r}");
    h.wait_until("reopened", || opens(&h) == 2 && live(&h) == 1);
    assert_eq!(*h.ctl.opened_sources.lock().unwrap(), vec![String::new(), "alsa_input.other".to_string()]);
}

/// Gerät weg beim Öffnen oder Strom beendet: kein Fehlerzustand, kein Absturz; der Daemon versucht es wieder, und ein
/// Tastendruck funktioniert in der Zwischenzeit wie ohne Puffer.
#[test]
fn a_missing_device_is_retried_without_an_error_state() {
    let ctl = realtime();
    ctl.audio_fail.store(true, Ordering::SeqCst);
    let h = Harness::start_timed(cfg(true), ctl.clone(), retry(40));
    let mut sub = h.subscribe();
    sub.until_state(State::Idle);
    h.wait_until("a few retries", || opens(&h) >= 3);
    assert_eq!(h.state(), "idle", "the missing device is no error state");
    // das Gerät kommt wieder
    ctl.audio_fail.store(false, Ordering::SeqCst);
    h.wait_until("the stream is back", || live(&h) == 1);
    sleep(150);
    assert_eq!(h.state(), "idle");
    let n = opens(&h);
    sleep(200);
    assert_eq!(opens(&h), n, "no more retries once it runs");
    h.cmd("start");
    h.wait_state("listening");
    assert_eq!(opens(&h), n, "the start uses the recovered stream");
    h.cmd("cancel");
    h.wait_state("idle");
}

/// Der Strom liefert nichts mehr (hängt): der Tastendruck öffnet frisch, der hängende Strom wird danach ersetzt.
#[test]
fn a_stalled_stream_falls_back_to_a_fresh_open() {
    let ctl = realtime();
    let h = Harness::start_timed(cfg(true), ctl.clone(), retry(40));
    h.wait_until("stream", || live(&h) == 1);
    sleep(100);
    ctl.hang_read.store(true, Ordering::SeqCst);
    sleep(300);
    // der frische Strom hängt im Mock ebenfalls (gleicher Schalter); es zählt, dass der Start nicht am toten Strom hängt
    h.cmd("start");
    h.wait_state("listening");
    assert_eq!(opens(&h), 2, "a fresh stream was opened for the dictation");
    assert_eq!(pinned(&h), 1, "and it was opened with a verified source, never as a plain stream the server may move");
    ctl.hang_read.store(false, Ordering::SeqCst);
    ctl.release_hang.store(true, Ordering::SeqCst);
    h.cmd("cancel");
    h.wait_state("idle");
    h.wait_until("the stream is replaced after the dictation", || opens(&h) == 3 && live(&h) == 1);
}

/// Ohne Dauerstrom (Gerät beim Start weg) öffnet der Tastendruck mit geprüfter Quelle, nie als gewöhnlicher Stream: der
/// Server könnte ihn auf ein anderes Mikrofon legen.
#[test]
fn without_a_standing_stream_the_start_opens_with_a_verified_source() {
    let ctl = realtime();
    ctl.audio_fail.store(true, Ordering::SeqCst);
    let h = Harness::start_timed(cfg(true), ctl.clone(), retry(60_000));
    let mut sub = h.subscribe();
    sub.until_state(State::Idle);
    h.wait_until("the failed standing open", || opens(&h) >= 1);
    let before = pinned(&h);
    ctl.audio_fail.store(false, Ordering::SeqCst);
    h.cmd("start");
    h.wait_state("listening");
    assert_eq!(pinned(&h), before + 1, "the fallback opened with a verified source");
    h.cmd("cancel");
    h.wait_state("idle");
}

/// „Aus“ gilt, sobald die Aufnahme zu Ende ist, nicht erst nach dem Finalisieren: der Stream hört nicht weiter mit, während
/// die Erkennung noch rechnet.
#[test]
fn off_is_honoured_when_the_recording_ends_not_after_the_finalisation() {
    let ctl = realtime();
    ctl.finish_delay_ms.store(1_500, Ordering::SeqCst);
    let h = Harness::start_with_file_ctl(cfg(true), ctl.clone());
    h.wait_until("the always-open stream", || live(&h) == 1);
    sleep(300);
    let mut sub = h.subscribe();
    sub.until_state(State::Idle);
    h.cmd("start");
    h.wait_state("listening");
    // während der Aufnahme gespeichert: aufgeschoben
    let mut c = cfg(false);
    c.features.preroll = false;
    let r = h.req(&json!({"cmd": "set_config", "config": c.to_json()}).to_string());
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["deferred"], true, "{r}");
    assert_eq!(live(&h), 1, "the dictation itself runs on the stream");
    h.cmd("stop");
    // die Erkennung braucht noch 1,5 s: der Stream ist trotzdem sofort zu
    h.wait_until("the stream is closed right after Stop", || live(&h) == 0);
    assert_ne!(h.state(), "idle", "the recognition is still finalising");
    let events = sub.until(|e| matches!(e, Event::Final { .. }));
    assert!(matches!(events.last(), Some(Event::Final { cancelled: false, .. })), "{events:?}");
    h.wait_state("idle");
    sleep(300);
    assert_eq!(live(&h), 0, "and it stays closed");
}

/// Wie oben bei einem Wechsel der Quelle: der alte Stream ist mit dem Ende der Aufnahme zu, der neue öffnet nach der Sitzung.
#[test]
fn a_new_source_is_honoured_when_the_recording_ends() {
    let ctl = realtime();
    ctl.finish_delay_ms.store(1_000, Ordering::SeqCst);
    let h = Harness::start_with_file_ctl(cfg(true), ctl.clone());
    h.wait_until("the always-open stream", || live(&h) == 1);
    sleep(200);
    let mut sub = h.subscribe();
    sub.until_state(State::Idle);
    h.cmd("start");
    h.wait_state("listening");
    let mut c = cfg(true);
    c.source = "alsa_input.other".into();
    let r = h.req(&json!({"cmd": "set_config", "config": c.to_json()}).to_string());
    assert_eq!(r["deferred"], true, "{r}");
    h.cmd("stop");
    h.wait_until("the old stream is closed right after Stop", || live(&h) == 0);
    sub.until(|e| matches!(e, Event::Final { .. }));
    h.wait_until("the stream reopens on the new source", || live(&h) == 1);
    assert_eq!(h.ctl.opened_sources.lock().unwrap().last().map(String::as_str), Some("alsa_input.other"));
}

#[test]
fn regression_new_source_skips_previous_retry_delay() {
    let ctl = realtime();
    ctl.audio_fail.store(true, Ordering::SeqCst);
    let h = Harness::start_full(cfg(true), ctl.clone(), true, retry(60_000));
    h.wait_state("idle");
    h.wait_until("failed open", || opens(&h) >= 1 && live(&h) == 0);
    ctl.audio_fail.store(false, Ordering::SeqCst);
    let mut c = cfg(true);
    c.source = "other".into();
    assert_eq!(h.req(&json!({"cmd":"set_config","config":c.to_json()}).to_string())["ok"], true);
    h.wait_until("new source", || live(&h) == 1);
}
