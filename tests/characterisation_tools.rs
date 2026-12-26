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

//! Reference for the forward of the 22 tool requests (phase 1, block 1): the reply shapes of `ai_models`, `ai_test`,
//! `act_grab`, `act_run`, `act_cancel`, `act_result`, `act_clear`, `pal_resolve`, `pal_ask`, `pal_chosen`,
//! `pal_sources_refresh`, `pal_frecency_clear`, `diag_plan`, `diag_units`, `diag_collect`, `diag_preview`, `diag_check`,
//! `diag_send`, `diag_copy`, `diag_cancel`, `diag_clear` and `diag_boot_hint`, as the daemon answers them today.
//!
//! The behaviour of each family is tested in depth in `daemon_ai.rs`, `daemon_actions.rs`, `daemon_palette.rs` and
//! `daemon_diagnose.rs`; these tests pin the wire shape of one success and the error answers per request, in one place, as
//! the reference that the later forward of these requests to the tool programs must reproduce byte for byte in kind
//! (keys and types; values that depend on the run are masked). Tools are the fixtures of the existing tests: a Mock
//! server in the Ollama form (`tests/mock_http`), fixture folders for the palette, a fixture system for the diagnosis.
//! Only invented texts, nothing leaves the machine.
//!
//! Each family writes its transcript to a golden file; `every_tool_request_is_pinned` checks that all 22 requests occur in
//! them. To refresh the files run the tests with `CHARACTERISATION_UPDATE=1 -- --test-threads=1`.
mod characterisation_common;
mod daemon_common;
mod mock_http;

use characterisation_common::*;
use daemon_common::*;
use dictate::config::Config;
use dictate_diagnose::probes::{Clock, PingTargetCfg, ProbeContext, ProbePaths};
use dictate_diagnose::service::DiagDeps;
use dictate_diagnose::{CollectLock, Identity, ProbeEnv};
use dictate_palette::sources::DesktopEnv;
use mock_http::{ollama_ndjson, split, Mock, Resp};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Sends one request on a fresh connection; returns the lines without `ok` that came before the reply (progress and
/// delta lines) and the reply.
fn lines(sock: &Path, req: &Value) -> (Vec<Value>, Value) {
    let mut s = UnixStream::connect(sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    writeln!(s, "{req}").unwrap();
    let mut r = BufReader::new(s);
    let mut before = Vec::new();
    loop {
        let mut l = String::new();
        assert!(r.read_line(&mut l).unwrap() > 0, "closed before the reply");
        let v: Value = serde_json::from_str(l.trim()).unwrap();
        if v.get("ok").is_some() {
            return (before, v);
        }
        before.push(v);
    }
}

/// How a reply is written to the transcript.
#[derive(Clone, Copy)]
enum Mode {
    /// the reply as it is (deterministic replies)
    Exact,
    /// key-and-type skeleton (replies with ids, times or machine-dependent values)
    Shape,
}

/// Transcript of one family: `{"request": …, "lines_before_reply": […], "reply": …}`. Values of the key `id` in the
/// request are written as `<id>` (they differ per run).
#[derive(Default)]
struct Rec {
    log: Vec<Value>,
}

impl Rec {
    fn go(&mut self, h: &Harness, req: Value, mode: Mode) -> Value {
        self.go_masked(h, req, mode, &[])
    }

    /// Like `go`, with the given top-level keys of the reply masked.
    fn go_masked(&mut self, h: &Harness, req: Value, mode: Mode, mask: &[&str]) -> Value {
        let (before, reply) = lines(&h.sock, &req);
        let mut shown_req = req.clone();
        if let Some(id) = shown_req.get_mut("id") {
            *id = json!("<id>");
        }
        let shown_reply = match mode {
            Mode::Exact => masked(&reply, mask),
            Mode::Shape => shape(&reply),
        };
        let mut entry = json!({"request": shown_req, "reply": shown_reply});
        if !before.is_empty() {
            // the kinds of the intermediate lines (progress, delta) as skeletons, each kind once
            let mut kinds: Vec<Value> = Vec::new();
            for b in &before {
                let s = shape(b);
                if !kinds.contains(&s) {
                    kinds.push(s);
                }
            }
            entry["lines_before_reply"] = Value::Array(kinds);
        }
        self.log.push(entry);
        reply
    }

    fn finish(self, name: &str) {
        golden(name, &Value::Array(self.log));
    }
}

fn id_of(v: &Value) -> String {
    v["id"].as_str().unwrap_or_else(|| panic!("no id: {v}")).to_string()
}

// --- AI: ai_models, ai_test -------------------------------------------------------------------------------------

fn ai_cfg(url: &str) -> Config {
    let mut c = quick_cfg();
    c.ai.provider = "ollama".into();
    c.ai.endpoint = url.into();
    c.ai.model = "m1".into();
    c.ai.timeout_ms = 3000;
    // a test needs something that uses AI
    c.features.ai = true;
    c
}

#[test]
fn ai_requests_reply_shapes() {
    let m = Mock::start(|r| match r.path.as_str() {
        "/api/tags" => Resp::ok(json!({"models": [{"name": "model-a:7b"}, {"name": "model-b:3b"}]})),
        _ => Resp::ok(json!({"message": {"content": "\"An invented answer.\""}})),
    });
    let h = Harness::start(ai_cfg(&m.url));
    h.wait_state("idle");
    let mut rec = Rec::default();
    rec.go(&h, json!({"cmd": "ai_models"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "ai_test", "mode": "clean", "text": "invented words"}), Mode::Exact);
    // errors: unknown mode, missing fields
    rec.go(&h, json!({"cmd": "ai_test", "mode": "no_such_mode", "text": "x"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "ai_test", "mode": "clean"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "ai_test", "text": "x"}), Mode::Exact);
    // the model list falls back to a static list with a note when the server answers an error
    let bad = Mock::start(|_| Resp::status(500, json!({"error": "invented failure"})));
    let h2 = Harness::start(ai_cfg(&bad.url));
    h2.wait_state("idle");
    let r = h2.req(r#"{"cmd":"ai_models"}"#);
    rec.log.push(json!({"request": {"cmd": "ai_models", "server": "answers 500"}, "reply": shape(&r)}));
    // the server answers an error for the test
    let r = h2.req(r#"{"cmd":"ai_test","mode":"clean","text":"x"}"#);
    rec.log.push(json!({"request": {"cmd": "ai_test", "server": "answers 500"}, "reply": shape(&r)}));
    // nothing listens: the error text names the cause, not the server's body
    let h3 = Harness::start(ai_cfg("http://127.0.0.1:1"));
    h3.wait_state("idle");
    let r = h3.req(r#"{"cmd":"ai_models"}"#);
    rec.log.push(json!({"request": {"cmd": "ai_models", "server": "unreachable"}, "reply": shape(&r), "error_contains": r["error"].as_str().unwrap().contains("cannot reach server")}));
    rec.finish("tools-ai-replies");
}

// --- Text actions: act_* ----------------------------------------------------------------------------------------

fn act_cfg(url: &str) -> Config {
    let mut c = quick_cfg();
    c.features.actions = true;
    c.ai.provider = "ollama".into();
    c.ai.endpoint = url.into();
    c.ai.model = "m-ai".into();
    c
}

#[test]
fn act_requests_reply_shapes() {
    // answers with a fixed text; a streamed answer for the free question, so delta lines come before the reply
    let m = Mock::start(|r| {
        let body = r.json();
        if body["stream"] == true {
            let texts = ["An ", "invented ", "answer."];
            let bytes = ollama_ndjson(&texts, "stop");
            let per = bytes.len() / 3 + 1;
            return Resp::stream("application/x-ndjson", split(&bytes, per, 80));
        }
        Resp::ok(json!({"message": {"content": "An invented rewrite."}, "done_reason": "stop"}))
    });
    let h = Harness::start_actions(act_cfg(&m.url));
    h.wait_state("idle");
    let mut rec = Rec::default();
    let g = rec.go_masked(&h, json!({"cmd": "act_grab", "text": "An invented\nselection of two lines.", "app": "firefox"}), Mode::Shape, &[]);
    let id = id_of(&g);
    // the first action of the offer is shown completely, the offer is pinned by its names
    let actions: Vec<&str> = g["actions"].as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap()).collect();
    rec.log.push(json!({"request": {"cmd": "act_grab", "offer": "action names in order"}, "actions": actions, "first_action": g["actions"][0]}));
    rec.go_masked(&h, json!({"cmd": "act_result", "id": id}), Mode::Exact, &[]);
    rec.go_masked(&h, json!({"cmd": "act_run", "id": id, "action": "explain"}), Mode::Exact, &[]);
    rec.go_masked(&h, json!({"cmd": "act_result", "id": id}), Mode::Exact, &[]);
    rec.go_masked(&h, json!({"cmd": "act_run", "id": id, "action": "mode:clean"}), Mode::Exact, &[]);
    rec.go(&h, json!({"cmd": "act_cancel", "id": id}), Mode::Exact);
    rec.go(&h, json!({"cmd": "act_cancel", "id": "999999"}), Mode::Exact);
    // errors
    rec.go(&h, json!({"cmd": "act_run", "id": "999999", "action": "explain"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "act_run", "id": id, "action": "no_such_action"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "act_run", "id": id}), Mode::Exact);
    rec.go(&h, json!({"cmd": "act_result", "id": "999999"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "act_grab"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "act_grab", "text": "x", "source": "printer"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "act_grab", "text": ""}), Mode::Exact);
    rec.go(&h, json!({"cmd": "act_clear"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "act_run", "id": id, "action": "explain"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "act_clear"}), Mode::Exact);
    // a new grab for a result that is not there yet
    let g2 = h.req(&json!({"cmd": "act_grab", "text": "Another invented selection."}).to_string());
    rec.go(&h, json!({"cmd": "act_result", "id": id_of(&g2)}), Mode::Exact);
    rec.go(&h, json!({"cmd": "act_clear"}), Mode::Exact);
    // switched off: every request answers the same error
    let off = Harness::start_actions(quick_cfg());
    off.wait_state("idle");
    rec.go(&off, json!({"cmd": "act_grab", "text": "x"}), Mode::Exact);
    rec.go(&off, json!({"cmd": "act_run", "id": "1", "action": "explain"}), Mode::Exact);
    rec.go(&off, json!({"cmd": "act_cancel", "id": "1"}), Mode::Exact);
    rec.go(&off, json!({"cmd": "act_result", "id": "1"}), Mode::Exact);
    rec.go(&off, json!({"cmd": "act_clear"}), Mode::Exact);
    // streaming: a free question (clipboard-less `question` source) streams delta lines before the reply
    let g3 = h.req(&json!({"cmd": "act_grab", "text": "An invented question?", "source": "question"}).to_string());
    rec.go_masked(&h, json!({"cmd": "act_run", "id": id_of(&g3), "action": "ask"}), Mode::Exact, &[]);
    rec.finish("tools-act-replies");
}

// --- Palette: pal_* ---------------------------------------------------------------------------------------------

struct PalFx {
    /// the directory goes with its guard when the fixture drops
    root: daemon_common::TempDir,
}

impl PalFx {
    fn new() -> PalFx {
        let root = temp_dir();
        let apps = root.join("share/applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(apps.join("browser.desktop"), "[Desktop Entry]\nType=Application\nName=Invented Browser\nExec=invented-browser\n").unwrap();
        std::fs::create_dir_all(root.join("git/exampleproject/.git")).unwrap();
        PalFx { root }
    }

    fn cfg(&self) -> Config {
        let mut c = quick_cfg();
        c.palette.project_roots = vec![self.root.join("git").display().to_string()];
        c
    }

    fn start(&self, cfg: Config) -> Harness {
        let ctl = Arc::new(Ctl::default());
        *ctl.palette_env.lock().unwrap() = Some(DesktopEnv { data_home: None, data_dirs: vec![self.root.join("share")], ..DesktopEnv::default() });
        let h = Harness::start_palette(cfg, ctl);
        assert_eq!(h.req(r#"{"cmd":"status"}"#)["ok"], true);
        h
    }
}

fn pal_context() -> Value {
    json!({
        "workspaces": [{"id": 7, "idx": 1, "name": "web", "output": "DP-1"}, {"id": 8, "idx": 2, "output": "DP-1", "active": true, "focused": true}],
        "windows": [
            {"id": 101, "app_id": "invented-terminal", "title": "shell", "workspace_id": 8, "focused": true},
            {"id": 100, "app_id": "invented-browser", "title": "Invented page", "workspace_id": 7},
        ],
        "focus": 101,
    })
}

#[test]
fn pal_requests_reply_shapes() {
    let fx = PalFx::new();
    let m = Mock::start(|_| {
        let mut v = serde_json::Map::new();
        let intent = json!({"intent": "focus_window", "query": "browser"});
        for k in dictate_palette::ai::flat_schema()["properties"].as_object().unwrap().keys() {
            v.insert(k.clone(), intent.get(k).cloned().unwrap_or(Value::Null));
        }
        Resp::ok(json!({"message": {"role": "assistant", "content": Value::Object(v).to_string()}, "done_reason": "stop"}))
    });
    let mut cfg = fx.cfg();
    cfg.ai.provider = "ollama".into();
    cfg.ai.preset = String::new();
    cfg.ai.endpoint = m.url.clone();
    cfg.ai.model = "m1".into();
    cfg.palette.timeout_ms = 3000;
    let h = fx.start(cfg);
    let ctx = pal_context();
    let mut rec = Rec::default();
    let r = rec.go_masked(&h, json!({"cmd": "pal_resolve", "input": "browser", "context": ctx}), Mode::Shape, &[]);
    // the first candidate completely, the ids and kinds of all
    let first = masked(&r["candidates"][0], &["score"]);
    let target_id = r["candidates"][0]["target_id"].as_str().unwrap().to_string();
    let intent = r["candidates"][0]["intent"]["intent"].as_str().unwrap().to_string();
    rec.log.push(json!({"request": {"cmd": "pal_resolve", "offer": "candidate ids"}, "first_candidate": first,
        "ids": r["candidates"].as_array().unwrap().iter().map(|c| format!("{}:{}", c["intent"]["intent"].as_str().unwrap(), c["target_id"].as_str().unwrap())).collect::<Vec<_>>(),
        "scalars": {"confident": r["confident"], "web_search_url": r["web_search_url"], "terminal": r["terminal"], "project_command": r["project_command"], "clipboard_command": r["clipboard_command"], "emoji_command": r["emoji_command"]}}));
    // the session environment of the caller
    rec.go(&h, json!({"cmd": "pal_resolve", "input": "", "context": ctx, "path": "/nonexistent-bin", "desktop": "Invented", "data_dirs": "/nonexistent-share", "data_home": "/nonexistent-home"}), Mode::Shape);
    rec.go(&h, json!({"cmd": "pal_resolve", "input": "nothing matches this invented text"}), Mode::Shape);
    // the AI path
    let a = rec.go(&h, json!({"cmd": "pal_ask", "input": "go to the browser", "context": ctx}), Mode::Shape);
    rec.log.push(json!({"request": {"cmd": "pal_ask", "intent": "intent object"}, "intent": a["intent"]}));
    // choosing: the target the palette offered, a free text, an unknown intent
    rec.go(&h, json!({"cmd": "pal_chosen", "intent": intent, "target_id": target_id}), Mode::Exact);
    rec.go(&h, json!({"cmd": "pal_chosen", "intent": "no_such_intent", "target_id": "x"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "pal_chosen", "intent": intent}), Mode::Exact);
    rec.go(&h, json!({"cmd": "pal_chosen", "target_id": "x"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "pal_sources_refresh"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "pal_frecency_clear"}), Mode::Exact);
    // errors of the requests
    rec.go(&h, json!({"cmd": "pal_resolve"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "pal_resolve", "input": "x", "context": []}), Mode::Exact);
    rec.go(&h, json!({"cmd": "pal_ask"}), Mode::Exact);
    // switched off: every request answers an error
    let mut off = fx.cfg();
    off.palette.enabled = false;
    let h2 = fx.start(off);
    for req in [
        json!({"cmd": "pal_resolve", "input": "x"}),
        json!({"cmd": "pal_ask", "input": "x"}),
        json!({"cmd": "pal_chosen", "intent": "focus_window", "target_id": "1"}),
        json!({"cmd": "pal_sources_refresh"}),
        json!({"cmd": "pal_frecency_clear"}),
    ] {
        rec.go(&h2, req, Mode::Exact);
    }
    rec.finish("tools-pal-replies");
}

// --- Diagnosis: diag_* ------------------------------------------------------------------------------------------

/// A fixture system: a root with `proc` and `sys`, a home folder, a folder for fake programs.
struct DiagFx {
    /// the directory goes with its guard when the fixture drops
    dir: daemon_common::TempDir,
}

impl DiagFx {
    fn new() -> DiagFx {
        let dir = temp_dir();
        for sub in ["root/proc", "root/sys", "root/var/lib/systemd/pstore", "root/var/log", "root/home/alice", "root/templog", "bin", "run"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let fx = DiagFx { dir };
        fx.write("proc/version", "Linux version 7.2.14-fixture (alice@box) #1 SMP\n");
        fx.write("proc/cmdline", "BOOT_IMAGE=/vmlinuz-linux root=UUID=1111-2222 rw quiet\n");
        fx.write("sys/class/dmi/id/bios_version", "F7\n");
        fx.write("proc/meminfo", "MemTotal:       65536000 kB\nMemAvailable:   32768000 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n");
        fx.write("proc/loadavg", "1.20 0.80 0.50 3/812 12345\n");
        fx.write("proc/stat", "cpu  1000 0 500 8000 100 0 0 0 0 0\ncpu0 500 0 250 4000 50 0 0 0 0 0\n");
        fx
    }

    fn root(&self) -> PathBuf {
        self.dir.join("root")
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.root().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }

    fn script(&self, name: &str, body: &str) {
        let p = self.dir.join("bin").join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn deps(&self) -> DiagDeps {
        let (root, bin, run) = (self.root(), self.dir.join("bin"), self.dir.join("run"));
        DiagDeps {
            context: Arc::new(move |cfg| {
                let env = ProbeEnv::system().with_bin_dir(&bin)?.with_home(Some(root.join("home/alice")))?.with_runtime_dir(Some(run.clone()))?;
                Ok(ProbeContext {
                    env,
                    paths: ProbePaths::rooted(root.clone(), root.join("home/alice"), Some(root.join("templog")))?,
                    clock: Clock::system(),
                    ping_targets: cfg.ping_targets.iter().map(|t| PingTargetCfg { name: t.name.clone(), address: t.address.clone() }).collect(),
                    sample_interval: Duration::from_millis(20),
                })
            }),
            identity: Arc::new(|_| Identity { user: "alice".into(), home: "/home/alice".into(), hostname: "box".into(), ..Default::default() }),
            lock: Box::leak(Box::new(CollectLock::new())),
            ttl: dictate_diagnose::service::SESSION_TTL,
            state: Some(self.dir.join("state/diagnose.json")),
            first_id: 0,
            clock: std::sync::Arc::new(dictate_socket::clock::boottime),
        }
    }

    fn start(&self, cfg: Config) -> Harness {
        let ctl = Arc::new(Ctl::default());
        *ctl.diag.lock().unwrap() = Some(self.deps());
        Harness::start_diagnose(cfg, ctl)
    }
}

#[test]
fn diag_requests_reply_shapes() {
    let fx = DiagFx::new();
    fx.script("systemctl", r#"case "$*" in *--failed*) echo '[{"unit":"fixture.service","load":"loaded","active":"failed","sub":"failed","description":"Invented"}]';; *) exit 1;; esac"#);
    // the AI proposes one check, so diag_check has something to run
    let m = Mock::start(|_| {
        let answer = json!({
            "findings": [{"cause": "Memory is fine.", "confidence": "low", "evidence": [{"section": "S1", "from": 1, "to": 2}]}],
            "checks": [{"probe": {"probe": "load"}, "reason": "Load shows pressure."}],
            "notes": "Nothing to do.",
        });
        Resp::ok(
            json!({"message": {"role": "assistant", "content": answer.to_string()}, "done": true, "done_reason": "stop", "prompt_eval_count": 10, "eval_count": 5}),
        )
    });
    let mut cfg = quick_cfg();
    cfg.diagnose.enabled = true;
    cfg.ai.provider = "ollama".into();
    cfg.ai.endpoint = m.url.clone();
    cfg.ai.model = "mock-model".into();
    cfg.diagnose.timeout_ms = 10_000;
    let h = fx.start(cfg);
    h.wait_state("idle");
    let mut rec = Rec::default();
    rec.go(&h, json!({"cmd": "diag_plan"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_plan", "profile": "now"}), Mode::Shape);
    rec.go(&h, json!({"cmd": "diag_plan", "profile": "unit", "unit": "fixture.service"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_plan", "profile": "no_such_profile"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_units"}), Mode::Exact);
    // collect: progress lines, then the preview
    let c = rec.go(&h, json!({"cmd": "diag_collect", "profile": "now", "skip": [0, 1, 3, 4, 5, 6]}), Mode::Shape);
    let id = id_of(&c);
    rec.go(&h, json!({"cmd": "diag_collect", "profile": "unit"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_collect"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_preview", "id": id}), Mode::Shape);
    rec.go(&h, json!({"cmd": "diag_preview", "id": id, "deselected": ["S1"], "symptom": "An invented symptom."}), Mode::Shape);
    rec.go(&h, json!({"cmd": "diag_preview", "id": id, "deselected": [], "symptom": ""}), Mode::Shape);
    rec.go(&h, json!({"cmd": "diag_copy", "id": id}), Mode::Shape);
    rec.go(&h, json!({"cmd": "diag_check", "id": id, "checks": [{"probe": "load"}]}), Mode::Exact);
    let p = lines(&h.sock, &json!({"cmd": "diag_preview", "id": id})).1;
    let n = p["preview"].as_u64().unwrap();
    rec.go_masked(&h, json!({"cmd": "diag_send", "id": id, "preview": n + 5}), Mode::Exact, &[]);
    rec.go(&h, json!({"cmd": "diag_send", "id": id, "preview": n}), Mode::Shape);
    rec.go(&h, json!({"cmd": "diag_send", "id": id}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_check", "id": id, "checks": [{"probe": "load"}]}), Mode::Shape);
    rec.go(&h, json!({"cmd": "diag_check", "id": id, "checks": []}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_check", "id": id}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_cancel", "id": id}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_cancel", "id": "999999"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_copy", "id": "999999"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_preview", "id": "999999"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_clear"}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_copy", "id": id}), Mode::Exact);
    rec.go(&h, json!({"cmd": "diag_boot_hint"}), Mode::Shape);
    // switched off: every request answers an error
    let mut off = quick_cfg();
    off.diagnose.enabled = false;
    let h2 = fx.start(off);
    h2.wait_state("idle");
    for req in [
        json!({"cmd": "diag_plan"}),
        json!({"cmd": "diag_units"}),
        json!({"cmd": "diag_collect", "profile": "now"}),
        json!({"cmd": "diag_preview", "id": "1"}),
        json!({"cmd": "diag_check", "id": "1", "checks": []}),
        json!({"cmd": "diag_send", "id": "1", "preview": 1}),
        json!({"cmd": "diag_copy", "id": "1"}),
        json!({"cmd": "diag_cancel", "id": "1"}),
        json!({"cmd": "diag_clear"}),
        json!({"cmd": "diag_boot_hint"}),
    ] {
        rec.go(&h2, req, Mode::Exact);
    }
    rec.finish("tools-diag-replies");
}

// --- Coverage ---------------------------------------------------------------------------------------------------

/// All 22 tool requests occur as a request in the transcripts of the four families (run after them, the files exist in
/// the repository).
#[test]
fn every_tool_request_is_pinned() {
    const TOOLS: [&str; 22] = [
        "ai_models",
        "ai_test",
        "act_grab",
        "act_run",
        "act_cancel",
        "act_result",
        "act_clear",
        "pal_resolve",
        "pal_ask",
        "pal_chosen",
        "pal_sources_refresh",
        "pal_frecency_clear",
        "diag_plan",
        "diag_units",
        "diag_collect",
        "diag_preview",
        "diag_check",
        "diag_send",
        "diag_copy",
        "diag_cancel",
        "diag_clear",
        "diag_boot_hint",
    ];
    let mut seen = std::collections::BTreeSet::new();
    for file in ["tools-ai-replies", "tools-act-replies", "tools-pal-replies", "tools-diag-replies"] {
        let text = std::fs::read_to_string(fixture_dir().join(format!("{file}.json"))).unwrap_or_else(|e| panic!("{file}: {e}"));
        let log: Vec<Value> = serde_json::from_str(&text).unwrap();
        for entry in log {
            if let Some(c) = entry["request"]["cmd"].as_str() {
                seen.insert(c.to_string());
            }
        }
    }
    let missing: Vec<&str> = TOOLS.iter().copied().filter(|t| !seen.contains(*t)).collect();
    assert!(missing.is_empty(), "requests without a transcript: {missing:?}");
}
