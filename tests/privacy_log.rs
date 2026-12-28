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

//! Dictated text never reaches a log, with or without `DICTATE_DEBUG`. One test binary of its own, because the test
//! sets `DICTATE_DEBUG`, records the log of the whole process (every level) and replaces the panic hook.
//!
//! A synthetic marker travels through every layer that handles dictated text, each with its own suffix so a leak
//! names the layer: the real `Streamer` (partial and final passes, mock engine), the daemon (partial, final, raw
//! speech, history, palette dictation, `ai_test`), the AI correction through `dictate-text` (in-process, over its socket),
//! the text actions through `dictate-actions` (in-process, over its socket, forwarded by the daemon) against an HTTP
//! mock and the error paths (a server
//! that quotes the text in its error, a panic in the engine thread, panics that quote a value). The test asserts once
//! at the end and lists every leaking layer; before that it proves that the text did flow (events and results carry
//! the marker) and that the capture is not empty (debug lines of each layer are in it).

mod daemon_common;
mod mock_http;

use daemon_common::*;
use dictate::config::Config;
use dictate::engine::{Capabilities, DecodeOpts, Engine, Segment};
use dictate::protocol::{Event, State};
use dictate::stream::Streamer;
use mock_http::*;
use serde_json::json;
use std::io::Write;
use std::ops::Range;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const MARKER: &str = "DICTATE-PRIVACY-MARKER-7f3a";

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

/// Records every level of the process log and every panic report, with `DICTATE_DEBUG` set before any thread exists
fn capture_logs() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        std::env::set_var("DICTATE_DEBUG", "1");
        let sub = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_ansi(false).with_writer(|| LogWriter).finish();
        tracing::subscriber::set_global_default(sub).expect("no other subscriber in this test binary");
        dictate::panic_report::install_with(|line| {
            let mut log = LOG.lock().unwrap();
            log.extend_from_slice(line.as_bytes());
            log.push(b'\n');
            // a failing step still shows where it failed (the message itself is withheld, like in the services)
            eprintln!("{line}");
        });
    });
}

fn log() -> String {
    String::from_utf8_lossy(&LOG.lock().unwrap()).to_string()
}

fn marker(layer: &str) -> String {
    format!("{MARKER}-{layer}")
}

/// An engine that always hears the same words; speech is every non-zero sample
struct Echo {
    heard: String,
}

impl Echo {
    fn segments(&self) -> anyhow::Result<Vec<Segment>> {
        Ok(vec![Segment { text: format!(" {}", self.heard), t0_ms: 0, t1_ms: 0, no_speech_prob: 0.0 }])
    }
}

impl Engine for Echo {
    fn capabilities(&self) -> Capabilities {
        Capabilities { vocabulary_prompt: true, language_hint: true, preview_window: None, warmup: false }
    }
    fn decode_partial(&mut self, _pcm: &[f32], _opts: &DecodeOpts) -> anyhow::Result<Vec<Segment>> {
        self.segments()
    }
    fn decode_final(&mut self, _pcm: &[f32], _opts: &DecodeOpts) -> anyhow::Result<Vec<Segment>> {
        self.segments()
    }
    fn speech_ranges(&mut self, pcm: &[f32]) -> anyhow::Result<Vec<Range<usize>>> {
        let first = pcm.iter().position(|&x| x != 0.0);
        let last = pcm.iter().rposition(|&x| x != 0.0);
        Ok(first.zip(last).map(|(a, b)| a..b + 1).into_iter().collect())
    }
}

/// The real `Streamer`: partial passes while audio arrives, a final pass at the end
fn streamer_layer() {
    let text = marker("streamer");
    let cfg = Config { max_gain_db: 0, ..Config::default() };
    let mut s = Streamer::new(&dictate::core_options::session(&cfg));
    let mut engine = Echo { heard: format!("{text} eins zwei drei") };
    let mut pcm = vec![0.3f32; 16_000 * 2];
    pcm.extend(vec![0.0f32; 16_000]);
    let mut stable = String::new();
    for block in pcm.chunks(320) {
        s.push(block);
        if s.due() {
            if let Some(p) = s.tick(&mut engine).unwrap() {
                stable = p.stable;
            }
        }
    }
    let done = s.finish(&mut engine).unwrap();
    assert!(done.contains(&text) || stable.contains(&text), "the engine's words did not reach the streamer result: {done:?} / {stable:?}");
}

fn ai_cfg(url: &str) -> Config {
    let mut c = quick_cfg();
    c.features.ai = true;
    c.features.history = true;
    c.ai.endpoint = url.into();
    c.ai.timeout_ms = 3000;
    c.ai.default_mode = "clean".into();
    c
}

/// Starts a recording, waits for the partial result, stops it and returns the events up to the final one
fn dictate(h: &Harness, s: &mut Sub, start: &str, partial: &str, fin: &str) -> Vec<Event> {
    *h.ctl.partial_text.lock().unwrap() = Some(partial.to_string());
    *h.ctl.finish_text.lock().unwrap() = Some(fin.to_string());
    assert_eq!(h.req(start)["ok"], true, "{start}");
    s.until(|e| matches!(e, Event::Partial { stable, .. } if stable == partial));
    h.cmd("stop");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    s.until_state(State::Idle);
    ev
}

fn final_event(ev: &[Event]) -> (&str, &str, bool) {
    match ev.last() {
        Some(Event::Final { text, raw, cancelled, .. }) => (text, raw, *cancelled),
        e => panic!("no final event: {e:?}"),
    }
}

/// Window dictation, palette dictation, `ai_test` and the failures around them, through the daemon. A client event
/// that quotes the text is not a log, but it ends up in one when the receiver logs it: it is collected in `leaks`.
fn daemon_layer(leaks: &mut Vec<String>) {
    // 0 = the server answers with a corrected text, 1 = it answers with an error that quotes the input
    let mode = Arc::new(AtomicUsize::new(0));
    let seen = mode.clone();
    let server = Mock::start(move |req| {
        let asked = req.body.contains(&marker("daemon-final"));
        match seen.load(Ordering::SeqCst) {
            0 => Resp::ok(json!({"message": {"content": format!("{} korrigiert.", marker("ai-output"))}})),
            _ => Resp::status(400, json!({"error": format!("cannot process {} (quoted input: {asked})", marker("ai-error"))})),
        }
    });
    let ctl = Arc::new(Ctl::default());
    let h = Harness::start_with(ai_cfg(&server.url), ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);

    // window dictation with a successful AI correction
    let ev = dictate(&h, &mut s, r#"{"cmd":"start","app":"kitty"}"#, &marker("daemon-partial"), &marker("daemon-final"));
    let (text, raw, cancelled) = final_event(&ev);
    assert!(!cancelled && text.contains(&marker("ai-output")) && raw == marker("daemon-final"), "{ev:?}");
    assert_eq!(server.requests().len(), 1);

    // the server fails and quotes the text in its error: the raw text is typed, the error event is fixed text
    mode.store(1, Ordering::SeqCst);
    let ev = dictate(&h, &mut s, r#"{"cmd":"start","app":"kitty"}"#, &marker("daemon-partial"), &marker("daemon-final"));
    let (text, _, _) = final_event(&ev);
    assert!(text.contains(&marker("daemon-final")), "the raw text is typed on an AI error: {ev:?}");
    let errors: Vec<&String> = ev.iter().filter_map(|e| if let Event::Error { msg, .. } = e { Some(msg) } else { None }).collect();
    assert_eq!(errors.len(), 1, "{ev:?}");
    if errors[0].contains(MARKER) {
        leaks.push(format!("error event of an AI failure: {:?}", errors[0]));
    }

    // palette dictation (never in the history, never in a log)
    let ev = dictate(&h, &mut s, r#"{"cmd":"start","app":"kitty","target":"palette"}"#, &marker("palette-partial"), &marker("palette-final"));
    assert!(final_event(&ev).1.contains(&marker("palette-final")), "{ev:?}");

    // the settings window tests a mode with a text of its own, and the server rejects it
    let r = h.req(&json!({"cmd": "ai_test", "mode": "clean", "text": marker("ai-test")}).to_string());
    assert_eq!(r["ok"], false, "{r}");
    mode.store(0, Ordering::SeqCst);
    let r = h.req(&json!({"cmd": "ai_test", "mode": "clean", "text": marker("ai-test")}).to_string());
    assert_eq!(r["ok"], true, "{r}");

    // a panic in the engine thread whose message quotes the dictated text
    *ctl.finish_panic.lock().unwrap() = Some(marker("engine-panic"));
    *h.ctl.finish_text.lock().unwrap() = Some(marker("daemon-final"));
    assert_eq!(h.req(r#"{"cmd":"start","app":"kitty"}"#)["ok"], true);
    h.cmd("stop");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    let msgs: Vec<&String> = ev.iter().filter_map(|e| if let Event::Error { msg, .. } = e { Some(msg) } else { None }).collect();
    assert!(msgs.iter().any(|m| m.contains("panicked")), "the engine panic is reported: {ev:?}");
    if msgs.iter().any(|m| m.contains(MARKER)) {
        leaks.push(format!("error event of an engine panic: {msgs:?}"));
    }
    *ctl.finish_panic.lock().unwrap() = None;
}

/// The text actions through the daemon and `dictate-actions`: the selection, a streamed answer, a replacing answer and
/// a server error that quotes the selection. Replies to the client may carry the text (that is their purpose); only the
/// error texts are collected in `leaks`, as the receiver may log them.
fn actions_layer(leaks: &mut Vec<String>) {
    // 0 = an answer, 1 = an error that quotes the input
    let mode = Arc::new(AtomicUsize::new(0));
    let seen = mode.clone();
    let server = Mock::start(move |req| {
        let asked = req.body.contains(&marker("act-selection"));
        match seen.load(Ordering::SeqCst) {
            0 => Resp::ok(json!({"message": {"content": format!("{} answer.", marker("act-output"))}, "done_reason": "stop"})),
            _ => Resp::status(400, json!({"error": format!("cannot process {} (quoted input: {asked})", marker("act-error"))})),
        }
    });
    let mut c = quick_cfg();
    c.features.actions = true;
    c.ai.endpoint = server.url.clone();
    c.ai.model = "m-act".into();
    let h = Harness::start_actions(c);
    let g = h.req(&json!({"cmd": "act_grab", "text": marker("act-selection"), "app": "firefox"}).to_string());
    assert_eq!(g["ok"], true, "{g}");
    let id = g["id"].as_str().unwrap().to_string();
    for action in ["explain", "rephrase", "mode:clean"] {
        let r = h.req(&json!({"cmd": "act_run", "id": id, "action": action}).to_string());
        assert!(r["ok"] == true && r["text"].as_str().is_some_and(|t| t.contains(&marker("act-output"))), "{action}: {r}");
    }
    mode.store(1, Ordering::SeqCst);
    for action in ["explain", "mode:clean"] {
        let r = h.req(&json!({"cmd": "act_run", "id": id, "action": action}).to_string());
        assert_eq!(r["ok"], false, "{action}: {r}");
        if r.to_string().contains(MARKER) {
            leaks.push(format!("error reply of a failed action {action}: {r}"));
        }
    }
    assert_eq!(h.req(&json!({"cmd": "act_clear", "id": id}).to_string())["ok"], true);
}

/// A result the compiler cannot see through (a literal `Err` would make clippy reject the `unwrap` below)
fn failing(text: String) -> Result<(), String> {
    std::hint::black_box(Err(text))
}

/// Panics that quote the value they failed on: the default hook would print all of them
fn panic_layer() {
    let text = marker("panic");
    let _ = catch_unwind(AssertUnwindSafe(|| panic!("cannot type {text}")));
    let _ = catch_unwind(AssertUnwindSafe(|| failing(marker("unwrap")).unwrap()));
    let _ = catch_unwind(AssertUnwindSafe(|| failing(marker("expect")).expect("typing failed")));
    let _ = catch_unwind(AssertUnwindSafe(|| assert_eq!(marker("assert"), "other")));
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // slicing inside a multibyte character: the message quotes the whole string
        let s = format!("ä{}", marker("slice"));
        let _ = &s[1..];
    }));
}

#[test]
fn dictated_text_never_reaches_any_log_even_with_debug() {
    capture_logs();
    let mut leaks = Vec::new();
    streamer_layer();
    daemon_layer(&mut leaks);
    actions_layer(&mut leaks);
    panic_layer();
    // from here on a failing assertion prints its message like in any other test
    drop(std::panic::take_hook());
    let log = log();

    // the capture is not empty: each layer wrote its debug lines (the test would see a leak)
    // `rewrite: ` and `rewrite done` are written by dictate-text, which these tests run in-process (phase 1, block 8)
    // `act grab` and `act run` by dictate-actions, run in-process as well (phase 1, block 9)
    for line in ["partial pass", "final pass", "final: ", "partial: ", "ai clean: ", "rewrite: ", "rewrite done", "act grab", "act run", "panicked at"] {
        assert!(log.contains(line), "the capture has no line with {line:?}:\n{log}");
    }
    let layers = [
        "streamer",
        "daemon-partial",
        "daemon-final",
        "palette-partial",
        "palette-final",
        "ai-output",
        "ai-error",
        "ai-test",
        "engine-panic",
        "act-selection",
        "act-output",
        "act-error",
        "panic",
        "unwrap",
        "expect",
        "assert",
        "slice",
    ];
    leaks.extend(layers.iter().filter(|l| log.contains(&marker(l))).map(|l| format!("log, layer {l}")));
    assert!(
        leaks.is_empty(),
        "dictated text leaked: {leaks:#?}\nlog lines with the marker:\n{}",
        log.lines().filter(|l| l.contains(MARKER)).collect::<Vec<_>>().join("\n")
    );
    assert!(!log.contains(MARKER), "the marker is in the log");
}
