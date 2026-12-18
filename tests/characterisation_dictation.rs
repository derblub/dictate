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

//! Characterisation of dictation (phase 1, block 1): one golden test per reply shape of the 16 dictation requests
//! (`Cmd`, `Start`, `Toggle`, `Subscribe`, `GetConfig`, `SetConfig`, `Reload`, `ListSources`, `ListModels`, `History`,
//! `HistoryDelete`, `HistoryClear`, `Commands`, `Meter`, `WindowCapture`, `PaletteVoice`), seen from the socket, with the
//! mock engine and mock audio of `daemon_common` and invented text only.
//!
//! Every test records the exchanged JSON lines as a transcript and compares it with a golden file under
//! `tests/fixtures/characterisation/` (or with inline values). The tests bind to the wire format, not to `Request`,
//! `Reply` or `Event`, so later blocks may move those types without touching a test. Values that vary from run to run
//! (levels, timings, ids, machine-dependent engine details) are masked or reduced to their type; the PR description
//! lists what is not pinned.
mod characterisation_common;
mod daemon_common;

use characterisation_common::*;
use daemon_common::*;
use dictate::config::{Config, ProfileCfg};
use dictate::protocol::{Event, State};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

/// Records `line` and its reply as `{"request": …, "reply": …}`; a line that is not JSON is recorded as a string.
fn exchange(h: &Harness, log: &mut Vec<Value>, line: &str) -> Value {
    let reply = h.req(line);
    let request = serde_json::from_str::<Value>(line).unwrap_or_else(|_| json!(line));
    log.push(json!({"request": request, "reply": reply.clone()}));
    reply
}

fn ready(cfg: Config) -> (Harness, Sub) {
    let h = Harness::start(cfg);
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    (h, s)
}

fn terminal_profile() -> ProfileCfg {
    ProfileCfg { name: "terminal".into(), match_class: vec!["Alacritty".into()], language: "en".into(), ..ProfileCfg::default() }
}

/// One dictation with a fixed raw text; returns after the daemon is idle again.
fn dictate(h: &Harness, s: &mut Sub, raw: &str) {
    *h.ctl.finish_text.lock().unwrap() = Some(raw.to_string());
    assert_eq!(h.req(r#"{"cmd":"start"}"#)["ok"], true);
    h.cmd("stop");
    s.until(|e| matches!(e, Event::Final { .. }));
    s.until_state(State::Idle);
}

// --- Cmd ---------------------------------------------------------------------------------------------------------

/// `start`, `stop`, `cancel`, `toggle`, `status` and `shutdown` answer `{"ok":true,"state":…}`; unknown commands and
/// malformed lines answer `{"ok":false,"error":…}` and leave the connection usable; a missing model answers a start
/// with `model_missing`.
#[test]
fn cmd_reply_shapes() {
    let mut log = Vec::new();
    let mut h = Harness::start(quick_cfg());
    h.wait_state("idle");
    for line in [
        r#"{"cmd":"status"}"#,
        r#"{"cmd":"stop"}"#,
        r#"{"cmd":"cancel"}"#,
        r#"{"cmd":"start"}"#,
        r#"{"cmd":"status"}"#,
        r#"{"cmd":"start"}"#,
        r#"{"cmd":"stop"}"#,
    ] {
        exchange(&h, &mut log, line);
    }
    h.wait_state("idle");
    exchange(&h, &mut log, r#"{"cmd":"toggle"}"#);
    exchange(&h, &mut log, r#"{"cmd":"toggle"}"#);
    h.wait_state("idle");
    exchange(&h, &mut log, r#"{"cmd":"start"}"#);
    exchange(&h, &mut log, r#"{"cmd":"cancel"}"#);
    h.wait_state("idle");
    for line in ["nonsense", r#"["start"]"#, r#"{"command":"start"}"#, r#"{"cmd":7}"#, r#"{"cmd":"dance"}"#, r#"{"cmd":"Start"}"#] {
        exchange(&h, &mut log, line);
    }
    // a start without a speech model is refused with `model_missing`, the daemon stays in idle (own daemon: the model is
    // checked while the daemon starts)
    let ctl = Arc::new(Ctl::default());
    ctl.model_missing.store(true, Ordering::SeqCst);
    let missing = Harness::start_with(quick_cfg(), ctl);
    missing.wait_state("idle");
    for line in [r#"{"cmd":"start"}"#, r#"{"cmd":"toggle"}"#, r#"{"cmd":"start","app":"firefox"}"#, r#"{"cmd":"status"}"#] {
        exchange(&missing, &mut log, line);
    }
    // shutdown answers once with the state at that moment and the socket goes away
    exchange(&h, &mut log, r#"{"cmd":"shutdown"}"#);
    h.join().unwrap();
    assert!(!h.sock.exists(), "socket removed after shutdown");
    golden("cmd-replies", &Value::Array(log));
}

// --- Start, Toggle -----------------------------------------------------------------------------------------------

/// `start` and `toggle` with an `app` answer like the plain commands; an empty or blank `app` counts as none; `target`
/// other than `window` or `palette` is an error; the app selects the profile of the session.
#[test]
fn start_and_toggle_with_an_app_reply_shapes() {
    let mut cfg = quick_cfg();
    cfg.profiles = vec![terminal_profile()];
    let mut log = Vec::new();
    let (h, mut s) = ready(cfg);
    exchange(&h, &mut log, r#"{"cmd":"start","app":"Alacritty"}"#);
    h.wait_until("the profile language", || *h.ctl.language.lock().unwrap() == Some(Some("en".to_string())));
    exchange(&h, &mut log, r#"{"cmd":"start","app":"firefox"}"#);
    exchange(&h, &mut log, r#"{"cmd":"toggle","app":"firefox"}"#);
    s.until(|e| matches!(e, Event::Final { .. }));
    h.wait_state("idle");
    exchange(&h, &mut log, r#"{"cmd":"toggle","app":"Alacritty"}"#);
    exchange(&h, &mut log, r#"{"cmd":"cancel"}"#);
    h.wait_state("idle");
    exchange(&h, &mut log, r#"{"cmd":"start","app":"   "}"#);
    exchange(&h, &mut log, r#"{"cmd":"cancel"}"#);
    h.wait_state("idle");
    exchange(&h, &mut log, r#"{"cmd":"toggle","app":""}"#);
    exchange(&h, &mut log, r#"{"cmd":"cancel"}"#);
    h.wait_state("idle");
    exchange(&h, &mut log, r#"{"cmd":"start","app":5}"#);
    exchange(&h, &mut log, r#"{"cmd":"start","target":"printer"}"#);
    exchange(&h, &mut log, r#"{"cmd":"toggle","target":"printer"}"#);
    golden("start-toggle-replies", &Value::Array(log));
}

// --- Subscribe ---------------------------------------------------------------------------------------------------

/// The first lines after `subscribe` are state, overlay and terminals; a request on the subscriber connection is
/// answered between the events; a second `subscribe` and a window capture on that connection are refused. The shape of
/// every event kind of one session and the order of the kinds are pinned.
#[test]
fn subscribe_stream_and_requests_on_the_connection() {
    let (h, _s) = ready(quick_cfg());
    let stream = UnixStream::connect(&h.sock).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut conn = BufReader::new(stream);
    fn read(conn: &mut BufReader<UnixStream>) -> Value {
        let mut l = String::new();
        conn.read_line(&mut l).unwrap();
        serde_json::from_str(l.trim()).unwrap_or_else(|e| panic!("bad line {l:?}: {e}"))
    }
    writeln!(conn.get_mut(), r#"{{"cmd":"subscribe"}}"#).unwrap();
    let mut lines = vec![read(&mut conn), read(&mut conn), read(&mut conn)];
    for line in [r#"{"cmd":"status"}"#, r#"{"cmd":"subscribe"}"#, r#"{"cmd":"window_start"}"#, r#"{"cmd":"window_toggle"}"#, r#"{"cmd":"nonsense"}"#] {
        writeln!(conn.get_mut(), "{line}").unwrap();
        lines.push(json!({"request": serde_json::from_str::<Value>(line).unwrap_or_else(|_| json!(line)), "reply": read(&mut conn)}));
    }
    // one session seen from this connection: collect the lines until the daemon is idle again (stopped once a partial and a level were seen)
    *h.ctl.finish_text.lock().unwrap() = Some("Invented sentence for the stream.".into());
    *h.ctl.partial_text.lock().unwrap() = Some("Invented".into());
    h.cmd("start");
    let mut kinds: Vec<String> = Vec::new();
    let mut first_of_kind: std::collections::BTreeMap<String, Value> = std::collections::BTreeMap::new();
    let (mut saw_partial, mut saw_level, mut stopped) = (false, false, false);
    loop {
        let v = read(&mut conn);
        let kind = match v["event"].as_str() {
            Some("state") => format!("state:{}", v["state"].as_str().unwrap()),
            // partial and level events interleave freely while listening: one kind for the order
            Some("partial" | "level") => "audio".to_string(),
            Some(k) => k.to_string(),
            None => panic!("a line without an event: {v}"),
        };
        let own = v["event"].as_str().filter(|k| *k == "partial" || *k == "level").map(str::to_string).unwrap_or_else(|| kind.clone());
        saw_partial |= own == "partial";
        saw_level |= own == "level";
        if kinds.last() != Some(&kind) {
            kinds.push(kind.clone());
        }
        first_of_kind.entry(own).or_insert(masked(&v, &["db", "audio_ms", "finalize_ms"]));
        if !stopped && saw_partial && saw_level {
            h.cmd("stop");
            stopped = true;
        }
        if kind == "state:idle" {
            break;
        }
    }
    let order = kinds;
    golden("subscribe-stream", &json!({"start_and_requests": lines, "event_kinds_in_order": order, "first_line_of_each_kind": first_of_kind}));
}

// --- GetConfig ---------------------------------------------------------------------------------------------------

/// `get_config` answers `config`, `path`, `schema` and `model_ready` (plus `engine` and `model_hint` when the engine
/// reports them: machine dependent, not pinned). The skeleton of the whole configuration is pinned, so every key that
/// a block removes or renames shows up here.
#[test]
fn get_config_reply_skeleton() {
    let h = Harness::start(quick_cfg());
    h.wait_state("idle");
    let r = h.req(r#"{"cmd":"get_config"}"#);
    assert_eq!((r["ok"].clone(), r["schema"].clone(), r["path"].clone(), r["model_ready"].clone()), (json!(true), json!(2), json!(""), json!(true)));
    golden("get-config-skeleton", &shape(&without(&r, &["engine", "model_hint"])));
    // with a file the path is its path
    let hf = Harness::start_with_file(quick_cfg());
    hf.wait_state("idle");
    let r = hf.req(r#"{"cmd":"get_config"}"#);
    assert_eq!(r["path"].as_str().unwrap(), hf.cfg_path.as_ref().unwrap().display().to_string());
    // a missing model reports model_ready false
    hf.ctl.model_missing.store(true, Ordering::SeqCst);
    assert_eq!(hf.req(r#"{"cmd":"get_config"}"#)["model_ready"], false);
}

// --- SetConfig ---------------------------------------------------------------------------------------------------

/// `set_config` answers `reload` (`live`, `model`, …) and `deferred`; a refused value answers the error with the
/// `field`; keys of the top level replace the old ones, the others stay.
#[test]
fn set_config_reply_shapes() {
    let mut log = Vec::new();
    let h = Harness::start_with_file(quick_cfg());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    for line in [
        r#"{"cmd":"set_config","config":{}}"#,
        r#"{"cmd":"set_config","config":{"language":"en"}}"#,
        r#"{"cmd":"set_config","config":{"overlay":{"position":"top"}}}"#,
        r#"{"cmd":"set_config","config":{"trailing_space":false}}"#,
        r#"{"cmd":"set_config","config":{"language":""}}"#,
        r#"{"cmd":"set_config","config":{"overlay":{"position":"left"}}}"#,
        r#"{"cmd":"set_config","config":{"no_such_key":1}}"#,
        r#"{"cmd":"set_config","config":[]}"#,
        r#"{"cmd":"set_config","config":"x"}"#,
        r#"{"cmd":"set_config"}"#,
    ] {
        exchange(&h, &mut log, line);
    }
    // a change of the model reloads the model; during a session the change waits for its end
    exchange(&h, &mut log, r#"{"cmd":"set_config","config":{"model":"/tmp/dictate-characterisation-model-a.bin"}}"#);
    h.wait_state("idle");
    h.cmd("start");
    exchange(&h, &mut log, r#"{"cmd":"set_config","config":{"threads":3}}"#);
    h.cmd("cancel");
    s.until(|e| matches!(e, Event::Final { .. }));
    h.wait_state("idle");
    golden("set-config-replies", &Value::Array(log));
}

// --- Reload ------------------------------------------------------------------------------------------------------

/// `reload` reads the file again and answers like `set_config`; without a file and with a broken file it answers an
/// error (the broken file's path is masked, the rest of the text is pinned).
#[test]
fn reload_reply_shapes() {
    let mut log = Vec::new();
    let nofile = Harness::start(quick_cfg());
    nofile.wait_state("idle");
    exchange(&nofile, &mut log, r#"{"cmd":"reload"}"#);

    let h = Harness::start_with_file(quick_cfg());
    h.wait_state("idle");
    let path = h.cfg_path.clone().unwrap();
    // file missing: defaults are installed
    exchange(&h, &mut log, r#"{"cmd":"reload"}"#);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "language = \"en\"\n[overlay]\nposition = \"top\"\n").unwrap();
    exchange(&h, &mut log, r#"{"cmd":"reload"}"#);
    assert_eq!(h.req(r#"{"cmd":"get_config"}"#)["config"]["language"], "en");
    exchange(&h, &mut log, r#"{"cmd":"reload"}"#);
    std::fs::write(&path, "language = [broken\n").unwrap();
    let r = exchange(&h, &mut log, r#"{"cmd":"reload"}"#);
    assert_eq!(r["ok"], false);
    // the error names the file: replace the temp folder so the golden file is stable
    let n = log.len() - 1;
    let text = log[n]["reply"].to_string().replace(&h.dir.display().to_string(), "<dir>");
    log[n]["reply"] = serde_json::from_str(&text).unwrap();
    golden("reload-replies", &Value::Array(log));
}

// --- ListSources -------------------------------------------------------------------------------------------------

/// `list_sources` answers the `sources` of the audio backend with `name`, `description` and `default`; a failing
/// backend answers its error text.
#[test]
fn list_sources_reply_and_failure() {
    let h = Harness::start(quick_cfg());
    h.wait_state("idle");
    assert_eq!(
        h.req(r#"{"cmd":"list_sources"}"#),
        json!({"ok": true, "sources": [
            {"name": "alsa_input.mock", "description": "Mock Microphone", "default": true},
            {"name": "alsa_input.other", "description": "Other Input", "default": false},
        ]})
    );
    let h = start_with_failing_sources();
    assert_eq!(h.req(r#"{"cmd":"list_sources"}"#), json!({"ok": false, "error": "invented audio server failure"}));
}

/// Audio backend whose source list fails, for the error reply of `list_sources`.
struct FailingSources(MockAudio);

impl dictate::audio::AudioSource for FailingSources {
    fn open(&self, source: &str, sink: dictate::audio::Sink) -> Box<dyn Send> {
        self.0.open(source, sink)
    }
    fn list_sources(&self) -> Result<Vec<dictate::audio::SourceInfo>, String> {
        Err("invented audio server failure".into())
    }
}

fn start_with_failing_sources() -> FailingHarness {
    let dir = temp_dir();
    let sock = dir.join("run/control.sock");
    let ctl = Arc::new(Ctl::default());
    let deps = dictate::daemon::Deps {
        backend: Arc::new(MockBackend(ctl.clone())),
        audio: Arc::new(FailingSources(MockAudio(ctl))),
        history: dir.join("state/dictate/history.jsonl"),
        act_ttl: dictate::actions::store::TTL,
        palette_env: None,
        diagnose: dictate::diagnose::service::DiagDeps::unavailable(),
        client_uid: dictate::protocol::peer::own_uid(),
    };
    let s2 = sock.clone();
    let handle = std::thread::spawn(move || dictate::daemon::run_at_path(quick_cfg(), None, &s2, deps, false));
    let t = std::time::Instant::now();
    while UnixStream::connect(&sock).is_err() {
        assert!(t.elapsed() < Duration::from_secs(5), "daemon did not come up");
        std::thread::sleep(Duration::from_millis(5));
    }
    FailingHarness { sock, dir, handle: Some(handle) }
}

struct FailingHarness {
    sock: std::path::PathBuf,
    dir: std::path::PathBuf,
    handle: Option<std::thread::JoinHandle<anyhow::Result<()>>>,
}

impl FailingHarness {
    fn req(&self, line: &str) -> Value {
        let mut s = UnixStream::connect(&self.sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        writeln!(s, "{line}").unwrap();
        let mut out = String::new();
        BufReader::new(s).read_line(&mut out).unwrap();
        serde_json::from_str(out.trim()).unwrap()
    }
}

impl Drop for FailingHarness {
    fn drop(&mut self) {
        let _ = raw_cmd(&self.sock, "shutdown");
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// --- ListModels --------------------------------------------------------------------------------------------------

/// `list_models` answers `installed` (what lies on this machine: not pinned) and the `catalog`; the skeleton of an
/// entry and the ids of the catalog are pinned.
#[test]
fn list_models_reply_skeleton() {
    let h = Harness::start(quick_cfg());
    h.wait_state("idle");
    let r = h.req(r#"{"cmd":"list_models"}"#);
    assert_eq!(r["ok"], true);
    assert!(r["installed"].is_array());
    let catalog = r["catalog"].as_array().expect("catalog");
    let ids: Vec<&str> = catalog.iter().map(|e| e["id"].as_str().unwrap()).collect();
    // an installed entry has `file` and `size` (the list itself depends on the machine and is not pinned)
    for e in r["installed"].as_array().unwrap() {
        assert_eq!(shape(e), json!({"file": "string", "size": "number"}));
    }
    golden("list-models-skeleton", &json!({"reply": shape(&without(&r, &["installed"])), "catalog_ids": ids}));
}

// --- History, HistoryDelete, HistoryClear --------------------------------------------------------------------------

/// `history` answers `entries` (newest first, only with the feature on), filtered by `query` and cut by `limit`;
/// `history_delete` answers `deleted`; `history_clear` answers `{"ok":true}` and empties the list.
#[test]
fn history_reply_shapes() {
    let mut cfg = quick_cfg();
    cfg.features.history = true;
    let (h, mut s) = ready(cfg);
    let mut log = Vec::new();
    exchange(&h, &mut log, r#"{"cmd":"history"}"#);
    dictate(&h, &mut s, "First invented sentence Punkt");
    dictate(&h, &mut s, "Second invented sentence");
    let all = h.req(r#"{"cmd":"history"}"#);
    let entries = all["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    // newest first; the id and the time are not pinned, their types are
    assert_eq!(entries[0]["text"], "Second invented sentence", "the history keeps the text without the trailing space");
    assert_eq!(entries[1]["raw"], "First invented sentence Punkt");
    let mask = |v: &Value| {
        let mut v = v.clone();
        for e in v["entries"].as_array_mut().unwrap() {
            *e = masked(e, &["id", "ts"]);
        }
        v
    };
    log.push(json!({"request": {"cmd": "history"}, "reply": mask(&all)}));
    for (line, key) in [
        (r#"{"cmd":"history","limit":1}"#, "limit"),
        (r#"{"cmd":"history","query":"FIRST"}"#, "query"),
        (r#"{"cmd":"history","query":"no such words"}"#, "nothing"),
        (r#"{"cmd":"history","limit":0}"#, "limit zero"),
    ] {
        let r = h.req(line);
        log.push(json!({"request": serde_json::from_str::<Value>(line).unwrap(), "case": key, "reply": mask(&r)}));
    }
    // delete: found once, then gone
    let id = entries[1]["id"].as_str().unwrap().to_string();
    exchange(&h, &mut log, &json!({"cmd": "history_delete", "id": "ffffffffffffffff"}).to_string());
    let del = h.req(&json!({"cmd": "history_delete", "id": id}).to_string());
    log.push(json!({"request": {"cmd": "history_delete", "id": "<id of the first entry>"}, "reply": del}));
    let again = h.req(&json!({"cmd": "history_delete", "id": id}).to_string());
    log.push(json!({"request": {"cmd": "history_delete", "id": "<same id again>"}, "reply": again}));
    log.push(json!({"request": {"cmd": "history"}, "reply": mask(&h.req(r#"{"cmd":"history"}"#))}));
    exchange(&h, &mut log, r#"{"cmd":"history_clear"}"#);
    exchange(&h, &mut log, r#"{"cmd":"history"}"#);
    exchange(&h, &mut log, r#"{"cmd":"history_clear"}"#);
    golden("history-replies", &Value::Array(log));
}

// --- Commands ----------------------------------------------------------------------------------------------------

/// `commands` answers the whole table of voice commands: first German phrase, first English phrase and the effect.
#[test]
fn commands_reply_is_the_whole_table() {
    let h = Harness::start(quick_cfg());
    h.wait_state("idle");
    golden("commands-table", &h.req(r#"{"cmd":"commands"}"#));
}

// --- Meter -------------------------------------------------------------------------------------------------------

/// `meter` answers the current state; `on` is required and must be a boolean; the level events reach subscribers.
#[test]
fn meter_reply_shapes() {
    let mut log = Vec::new();
    let (h, mut s) = ready(quick_cfg());
    exchange(&h, &mut log, r#"{"cmd":"meter","on":true}"#);
    let ev = s.until(|e| matches!(e, Event::Level { .. }));
    assert!(matches!(ev.last(), Some(Event::Level { db, .. }) if db.is_finite()));
    exchange(&h, &mut log, r#"{"cmd":"meter","on":true}"#);
    exchange(&h, &mut log, r#"{"cmd":"meter","on":false}"#);
    exchange(&h, &mut log, r#"{"cmd":"meter","on":false}"#);
    for line in [r#"{"cmd":"meter"}"#, r#"{"cmd":"meter","on":"yes"}"#, r#"{"cmd":"meter","on":null}"#, r#"{"cmd":"meter","on":1}"#] {
        exchange(&h, &mut log, line);
    }
    h.cmd("start");
    exchange(&h, &mut log, r#"{"cmd":"meter","on":true}"#);
    h.cmd("cancel");
    h.wait_state("idle");
    exchange(&h, &mut log, r#"{"cmd":"meter","on":false}"#);
    golden("meter-replies", &Value::Array(log));
}

// --- WindowCapture -----------------------------------------------------------------------------------------------

/// `window_start` and `window_toggle` answer the opening line with `focus_pending`; the client then sends the app id as
/// a JSON string (or `null`) on the same connection; while a recording runs the answer says `focus_pending` false and the
/// connection closes.
#[test]
fn window_capture_reply_shapes() {
    let mut cfg = quick_cfg();
    cfg.profiles = vec![terminal_profile()];
    let (h, mut sub) = ready(cfg);
    let mut log: Vec<Value> = Vec::new();
    let open = |line: &str| -> (BufReader<UnixStream>, Value) {
        let stream = UnixStream::connect(&h.sock).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut conn = BufReader::new(stream);
        writeln!(conn.get_mut(), "{line}").unwrap();
        let mut l = String::new();
        conn.read_line(&mut l).unwrap();
        (conn, serde_json::from_str(l.trim()).unwrap())
    };
    // start: the reply comes before the app id; the app id selects the profile
    let (mut conn, r) = open(r#"{"cmd":"window_start"}"#);
    log.push(json!({"request": {"cmd": "window_start"}, "reply": r}));
    writeln!(conn.get_mut(), r#""Alacritty""#).unwrap();
    h.wait_until("the profile language", || h.ctl.language.lock().unwrap().is_some());
    assert_eq!(*h.ctl.language.lock().unwrap(), Some(Some("en".to_string())));
    // a second window_start during the recording: no focus pending, the daemon closes the connection
    let (mut second, r) = open(r#"{"cmd":"window_start"}"#);
    log.push(json!({"request": {"cmd": "window_start", "while": "recording"}, "reply": r}));
    let mut rest = String::new();
    assert_eq!(second.read_line(&mut rest).unwrap(), 0, "the connection is closed after the reply");
    // window_toggle during the recording stops it
    let (_, r) = open(r#"{"cmd":"window_toggle"}"#);
    log.push(json!({"request": {"cmd": "window_toggle", "while": "recording"}, "reply": r}));
    sub.until(|e| matches!(e, Event::Final { .. }));
    h.wait_state("idle");
    // window_toggle from idle starts; the app id null means the default profile
    let (mut conn, r) = open(r#"{"cmd":"window_toggle"}"#);
    log.push(json!({"request": {"cmd": "window_toggle", "while": "idle"}, "reply": r}));
    writeln!(conn.get_mut(), "null").unwrap();
    h.cmd("cancel");
    h.wait_state("idle");
    golden("window-capture-replies", &Value::Array(log));
}

// --- PaletteVoice ------------------------------------------------------------------------------------------------

/// `start` and `toggle` with `"target":"palette"` answer like the plain commands; the final text still goes out as an
/// event but is neither kept in the history nor counted as typed (`target` `window` is the plain command).
#[test]
fn palette_voice_reply_shapes() {
    let mut cfg = quick_cfg();
    cfg.features.history = true;
    cfg.profiles = vec![terminal_profile()];
    let (h, mut s) = ready(cfg);
    let mut log = Vec::new();
    *h.ctl.finish_text.lock().unwrap() = Some("Invented palette phrase".into());
    exchange(&h, &mut log, r#"{"cmd":"start","target":"palette"}"#);
    exchange(&h, &mut log, r#"{"cmd":"stop"}"#);
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(matches!(ev.last(), Some(Event::Final { text, cancelled: false, .. }) if text == "Invented palette phrase "));
    h.wait_state("idle");
    exchange(&h, &mut log, r#"{"cmd":"toggle","target":"palette","app":"Alacritty"}"#);
    h.wait_until("the profile language", || *h.ctl.language.lock().unwrap() == Some(Some("en".to_string())));
    exchange(&h, &mut log, r#"{"cmd":"toggle","target":"palette"}"#);
    s.until(|e| matches!(e, Event::Final { .. }));
    h.wait_state("idle");
    exchange(&h, &mut log, r#"{"cmd":"start","target":"palette","app":"  "}"#);
    exchange(&h, &mut log, r#"{"cmd":"cancel"}"#);
    h.wait_state("idle");
    // `window` is the plain command
    exchange(&h, &mut log, r#"{"cmd":"start","target":"window"}"#);
    exchange(&h, &mut log, r#"{"cmd":"stop"}"#);
    s.until(|e| matches!(e, Event::Final { .. }));
    h.wait_state("idle");
    // only the window dictation is in the history
    let entries = h.req(r#"{"cmd":"history"}"#);
    log.push(json!({"request": {"cmd": "history"}, "reply_entry_count": entries["entries"].as_array().unwrap().len()}));
    golden("palette-voice-replies", &Value::Array(log));
}
