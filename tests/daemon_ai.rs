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

//! KI im Daemon (Mock-Session + HTTP-Mock): `final` mit KI-Text, Timeout mit Rohtext und `error`-Event,
//! Zustand `finalizing` während der Anfrage sowie `ai_test` und `ai_models` über den Socket.
mod daemon_common;
mod mock_http;

use daemon_common::*;
use dictate::config::Config;
use dictate::protocol::{Event, State};
use mock_http::*;
use serde_json::json;

fn cfg(url: &str, timeout_ms: u64) -> Config {
    let mut c = quick_cfg();
    c.features.ai = true;
    c.ai.endpoint = url.into();
    c.ai.timeout_ms = timeout_ms;
    c.ai.default_mode = "clean".into();
    c
}

fn ready(c: Config) -> (Harness, Sub) {
    let h = Harness::start(c);
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    (h, s)
}

fn dictate(h: &Harness, s: &mut Sub, raw: &str) -> Vec<Event> {
    *h.ctl.finish_text.lock().unwrap() = Some(raw.to_string());
    assert_eq!(h.req(r#"{"cmd":"start"}"#)["ok"], true);
    h.cmd("stop");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    s.until_state(State::Idle);
    ev
}

fn final_text(ev: &[Event]) -> String {
    match ev.last().unwrap() {
        Event::Final { text, .. } => text.clone(),
        e => panic!("{e:?}"),
    }
}

fn errors(ev: &[Event]) -> Vec<String> {
    ev.iter().filter_map(|e| if let Event::Error { msg, .. } = e { Some(msg.clone()) } else { None }).collect()
}

#[test]
fn final_carries_ai_text_and_state_stays_finalizing() {
    let m = Mock::start(|_| Resp::ok(json!({"message": {"content": "Hallo, Welt."}})).delayed(500));
    let (h, mut s) = ready(cfg(&m.url, 3000));
    *h.ctl.finish_text.lock().unwrap() = Some("hallo welt".into());
    h.req(r#"{"cmd":"start"}"#);
    h.cmd("stop");
    h.wait_state("finalizing");
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert_eq!(h.state(), "finalizing", "still waiting for the model");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(errors(&ev).is_empty(), "{ev:?}");
    match ev.last().unwrap() {
        Event::Final { text, raw, .. } => assert_eq!((text.as_str(), raw.as_str()), ("Hallo, Welt. ", "hallo welt")),
        e => panic!("{e:?}"),
    }
    assert_eq!(m.requests().len(), 1);
}

#[test]
fn timeout_types_raw_text_and_reports_error() {
    let m = Mock::start(|_| Resp::ok(json!({"message": {"content": "zu spät"}})).delayed(3000));
    let (h, mut s) = ready(cfg(&m.url, 300));
    let ev = dictate(&h, &mut s, "hallo welt");
    assert_eq!(errors(&ev), ["AI timeout, raw text typed"]);
    assert_eq!(final_text(&ev), "hallo welt ");
}

#[test]
fn server_error_keeps_raw_text() {
    let m = Mock::start(|_| Resp::status(404, json!({"error": "model 'm' not found"})));
    let (h, mut s) = ready(cfg(&m.url, 2000));
    let ev = dictate(&h, &mut s, "hallo welt");
    let e = errors(&ev);
    assert_eq!(e.len(), 1);
    assert!(e[0].starts_with("AI error: ") && e[0].contains("not found"), "{e:?}");
    assert_eq!(final_text(&ev), "hallo welt ");
}

/// The window of a tool has removed the mode that a profile names (`ai.toml`): the text stays as dictated, nothing goes to the
/// provider, and the notice says why.
#[test]
fn a_profile_with_a_missing_mode_types_the_text_as_dictated() {
    let m = Mock::start(|_| Resp::ok(json!({"message": {"content": "X"}})));
    let mut c = cfg(&m.url, 2000);
    c.ai.modes.insert("mine".into(), "Do it.".into());
    c.profiles = vec![dictate::config::ProfileCfg { name: "default".into(), ai_mode: "mine".into(), ..Default::default() }];
    let h = Harness::start_with_file(c.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    assert_eq!(final_text(&dictate(&h, &mut s, "hallo")), "X ");
    assert_eq!(m.requests().len(), 1);

    let base = h.cfg_path.clone().unwrap();
    c.save(&base).unwrap();
    // dictation and the AI program of the harness have a folder each
    for folder in [base.parent().unwrap(), &h.dir.join("text")] {
        std::fs::write(folder.join("ai.toml"), format!("schema_version = 2\nendpoint = \"{}\"\ndefault_mode = \"clean\"\n", m.url)).unwrap();
    }
    let r = h.req(r#"{"cmd":"reload"}"#);
    assert_eq!(r["ok"], true, "{r}");
    let ev = dictate(&h, &mut s, "hallo");
    assert_eq!(final_text(&ev), "hallo ");
    assert!(matches!(errors(&ev).as_slice(), [e] if e.contains("unknown mode")), "{ev:?}");
    assert_eq!(m.requests().len(), 1);
}

#[test]
fn ai_off_or_no_mode_sends_nothing() {
    let m = Mock::start(|_| Resp::ok(json!({"message": {"content": "X"}})));
    let mut c = cfg(&m.url, 2000);
    c.features.ai = false;
    let (h, mut s) = ready(c);
    assert_eq!(final_text(&dictate(&h, &mut s, "hallo")), "hallo ");
    let mut c = cfg(&m.url, 2000);
    c.ai.default_mode.clear();
    let (h, mut s) = ready(c);
    assert_eq!(final_text(&dictate(&h, &mut s, "hallo")), "hallo ");
    assert!(m.requests().is_empty());
}

#[test]
fn ai_test_and_ai_models_over_the_socket() {
    let m = Mock::start(|r| match r.path.as_str() {
        "/api/tags" => Resp::ok(json!({"models": [{"name": "qwen2.5:7b-instruct"}]})),
        _ => Resp::ok(json!({"message": {"content": "\"Hallo, Welt.\""}})),
    });
    let (h, _s) = ready(cfg(&m.url, 2000));
    let r = h.req(r#"{"cmd":"ai_test","mode":"clean","text":"hallo welt"}"#);
    assert_eq!(r, json!({"ok": true, "text": "Hallo, Welt."}));
    let r = h.req(r#"{"cmd":"ai_models"}"#);
    assert_eq!(r, json!({"ok": true, "models": [{"name": "qwen2.5:7b-instruct"}]}));
    let r = h.req(r#"{"cmd":"ai_test","mode":"nope","text":"x"}"#);
    assert_eq!(r["ok"], false);
    assert!(r["error"].as_str().unwrap().contains("unknown mode"), "{r}");
    assert_eq!(h.req(r#"{"cmd":"ai_test","mode":"clean"}"#)["ok"], false);
}

/// An older settings window sends its test whatever the switches say: while nothing uses AI the daemon refuses it itself, with
/// or without the program behind it. The list of models sends no text and still works. Any one of the switches is enough.
#[test]
fn a_test_sends_nothing_while_nothing_uses_ai() {
    let m = Mock::start(|r| match r.path.as_str() {
        "/api/tags" => Resp::ok(json!({"models": [{"name": "m1"}]})),
        _ => Resp::ok(json!({"message": {"content": "Hallo."}})),
    });
    let off = json!({"ok": false, "error": dictate::config::AI_OFF});
    let line = r#"{"cmd":"ai_test","mode":"clean","text":"hallo"}"#;
    let with = |on: fn(&mut Config)| {
        let mut c = cfg(&m.url, 2000);
        c.features.ai = false;
        on(&mut c);
        c
    };
    let (h, _s) = ready(with(|_| {}));
    assert_eq!(h.req(line), off);
    assert_eq!(m.requests().len(), 0, "nothing went out");
    assert_eq!(h.req(r#"{"cmd":"ai_models"}"#)["ok"], true);
    let (h, _s) = ready_without_text_tool(with(|_| {}));
    assert_eq!(h.req(line), off);
    for on in [(|c| c.features.ai = true) as fn(&mut Config), |c| c.features.actions = true, |c| c.diagnose.enabled = true] {
        let (h, _s) = ready(with(on));
        assert_eq!(h.req(line), json!({"ok": true, "text": "Hallo."}));
    }
}

#[test]
fn slow_ai_request_does_not_block_the_core() {
    let m = Mock::start(|_| Resp::ok(json!({"message": {"content": "ok"}})).delayed(800));
    let (h, _s) = ready(cfg(&m.url, 3000));
    let sock = h.sock.clone();
    let t = std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Write};
        let mut c = std::os::unix::net::UnixStream::connect(sock).unwrap();
        writeln!(c, r#"{{"cmd":"ai_test","mode":"clean","text":"hi"}}"#).unwrap();
        let mut l = String::new();
        BufReader::new(c).read_line(&mut l).unwrap();
        l
    });
    std::thread::sleep(std::time::Duration::from_millis(150));
    let t0 = std::time::Instant::now();
    assert_eq!(h.state(), "idle");
    assert!(t0.elapsed() < std::time::Duration::from_millis(300));
    assert!(t.join().unwrap().contains("\"ok\":true"));
}

#[test]
fn shutdown_during_rewrite_delivers_local_text_without_waiting_for_the_provider() {
    let m = Mock::start(|_| Resp::ok(json!({"message": {"content": "Late."}})).delayed(8000));
    let mut c = cfg(&m.url, 30_000);
    c.features.history = true;
    let (mut h, mut s) = ready(c);
    *h.ctl.finish_text.lock().unwrap() = Some("hallo".into());
    h.cmd("start");
    h.cmd("stop");
    h.wait_until("rewrite request", || !m.requests().is_empty());
    h.cmd("start");

    let start = std::time::Instant::now();
    h.cmd("shutdown");
    h.join().unwrap();
    assert!(start.elapsed() < std::time::Duration::from_secs(3));
    let events = s.until(|e| matches!(e, Event::Final { .. }));
    assert_eq!(final_text(&events), "hallo ");
    assert!(std::fs::read_to_string(h.history_path()).unwrap().contains("hallo"));
    assert_eq!(h.ctl.live_recordings.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[test]
fn cancel_during_the_ai_call_returns_without_waiting_for_the_timeout() {
    // Der Mock antwortet erst nach 8 s, das Timeout ist 30 s: ohne Abbruch-Flag bliebe der Daemon so lange in finalizing.
    let n = std::sync::atomic::AtomicUsize::new(0);
    let m = Mock::start(move |_| {
        let first = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
        Resp::ok(json!({"message": {"content": if first { "Hallo." } else { "Zweites." }}})).delayed(if first { 8000 } else { 0 })
    });
    let (h, mut s) = ready(cfg(&m.url, 30_000));
    *h.ctl.finish_text.lock().unwrap() = Some("hallo".into());
    h.req(r#"{"cmd":"start"}"#);
    h.cmd("stop");
    h.wait_state("finalizing");
    std::thread::sleep(std::time::Duration::from_millis(300));
    let t = std::time::Instant::now();
    h.cmd("cancel");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(matches!(ev.last().unwrap(), Event::Final { cancelled: true, .. }), "{ev:?}");
    s.until_state(State::Idle);
    assert!(t.elapsed() < std::time::Duration::from_secs(3), "{:?}", t.elapsed());
    assert!(errors(&ev).is_empty(), "a user cancel is no error: {ev:?}");
    // der Daemon nimmt gleich das nächste Diktat an (Flag wurde zurückgesetzt)
    let ev = dictate(&h, &mut s, "zweites");
    assert_eq!(final_text(&ev).trim(), "Zweites.");
}

// --- dictate-text missing or not running (phase 1, block 8, decision D2; plan section 2.4) --------------------------

fn ready_without_text_tool(c: Config) -> (Harness, Sub) {
    let ctl = std::sync::Arc::new(Ctl::default());
    ctl.no_text_tool.store(true, std::sync::atomic::Ordering::SeqCst);
    let h = Harness::start_with(c, ctl);
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    (h, s)
}

#[test]
fn without_dictate_text_the_local_text_is_typed_and_the_notice_says_not_installed() {
    let m = Mock::start(|_| Resp::ok(json!({"message": {"content": "Hallo, Welt."}})));
    let (h, mut s) = ready_without_text_tool(cfg(&m.url, 2000));
    let ev = dictate(&h, &mut s, "hallo welt");
    assert_eq!(final_text(&ev), "hallo welt ");
    assert_eq!(errors(&ev), [format!("AI rewriting skipped, raw text typed: {}", dictate::text_tool::MISSING)]);
    // dictation itself never calls the provider
    assert!(m.requests().is_empty());
    // the forwarded requests of the settings window say the same
    assert_eq!(h.req(r#"{"cmd":"ai_models"}"#), json!({"ok": false, "error": dictate::text_tool::MISSING}));
    assert_eq!(h.req(r#"{"cmd":"ai_test","mode":"clean","text":"hallo"}"#), json!({"ok": false, "error": dictate::text_tool::MISSING}));
}

#[test]
fn a_socket_without_dictate_text_behind_it_says_not_running() {
    let m = Mock::start(|_| Resp::ok(json!({"message": {"content": "Hallo, Welt."}})));
    let (h, mut s) = ready_without_text_tool(cfg(&m.url, 2000));
    // a socket file that nobody listens on (a stopped program that left its socket)
    drop(std::os::unix::net::UnixListener::bind(&h.text_sock).unwrap());
    let ev = dictate(&h, &mut s, "hallo welt");
    assert_eq!(final_text(&ev), "hallo welt ");
    assert_eq!(errors(&ev), [format!("AI rewriting skipped, raw text typed: {}", dictate::text_tool::NOT_RUNNING)]);
    assert!(m.requests().is_empty());
}

#[test]
fn a_daemon_with_another_configuration_file_sends_nothing_to_the_program_of_the_session() {
    // what text_tool::target gives a daemon with `--config FILE` and without DICTATE_TEXT_SOCKET (review of block 8, S4);
    // the program runs and could answer, but no text reaches it or the provider
    let m = Mock::start(|_| Resp::ok(json!({"message": {"content": "Hallo, Welt."}})));
    let ctl = std::sync::Arc::new(Ctl::default());
    *ctl.text_off.lock().unwrap() = Some(dictate::text_tool::Failure::OtherConfig);
    let h = Harness::start_with(cfg(&m.url, 2000), ctl);
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    let ev = dictate(&h, &mut s, "hallo welt");
    assert_eq!(final_text(&ev), "hallo welt ");
    assert_eq!(errors(&ev), [format!("AI rewriting skipped, raw text typed: {}", dictate::text_tool::OTHER_CONFIG)]);
    assert!(m.requests().is_empty());
    assert_eq!(h.req(r#"{"cmd":"ai_test","mode":"clean","text":"hallo"}"#), json!({"ok": false, "error": dictate::text_tool::OTHER_CONFIG}));
    assert!(m.requests().is_empty());
}

/// The daemon reaches `dictate-text` as the program of the session (`Target::Session`, review of block 9a, N5) and the
/// real program in this process checks the configuration file named in each request: the file it reads gives the AI
/// text, another file is refused before the provider and dictation types the local text with the notice.
#[test]
fn the_program_of_the_session_rewrites_only_for_the_configuration_file_it_reads() {
    for matching in [true, false] {
        let m = Mock::start(|_| Resp::ok(json!({"message": {"content": "Hallo, Welt."}})));
        let ctl = std::sync::Arc::new(Ctl::default());
        *ctl.text_session.lock().unwrap() = Some(matching);
        let h = Harness::start_with(cfg(&m.url, 2000), ctl);
        h.wait_state("idle");
        let mut s = h.subscribe();
        s.until_state(State::Idle);
        let ev = dictate(&h, &mut s, "hallo welt");
        if matching {
            assert!(errors(&ev).is_empty(), "{ev:?}");
            assert_eq!(final_text(&ev), "Hallo, Welt. ");
            assert_eq!(m.requests().len(), 1);
        } else {
            assert_eq!(final_text(&ev), "hallo welt ");
            assert_eq!(errors(&ev), [format!("AI rewriting skipped, raw text typed: {}", dictate::text_tool::OTHER_CONFIG)]);
            assert!(m.requests().is_empty(), "nothing may reach the provider");
        }
    }
}
