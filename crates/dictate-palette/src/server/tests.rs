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

//! The program side of `docs/interfaces/palette.jsonl`: every example, step by step, against the server (and a mock
//! provider for the AI path) gives the example replies; plus the limits of the lines, the cancel on hang-up, that no
//! error quotes a request and that the log holds no content. The daemon side runs the same examples through its
//! forward (`tests/daemon_palette.rs`). The shared server (socket, limits, line reader) has its tests in
//! `dictate-socket`.

use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const EXAMPLES: &str = include_str!("../../../../docs/interfaces/palette.jsonl");

static DIRS: AtomicUsize = AtomicUsize::new(0);

/// A private directory for socket, configuration and state, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        let n = DIRS.fetch_add(1, Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("dictate-palette-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        dictate_socket::private_dir(&d).unwrap();
        Dir(d)
    }

    fn state(&self) -> PathBuf {
        self.0.join("state/dictate-palette")
    }

    fn config(&self, text: &str) -> PathBuf {
        let p = self.0.join("config.toml");
        std::fs::write(&p, text).unwrap();
        p
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A provider on 127.0.0.1 that answers every request with `status` and `body` after `delay_ms`; counts the requests.
fn mock(status: u64, body: Value, delay_ms: u64) -> (String, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            counted.fetch_add(1, Ordering::SeqCst);
            let body = body.to_string();
            std::thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut len = 0usize;
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) == 0 {
                        return;
                    }
                    if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                    if h == "\r\n" {
                        break;
                    }
                }
                let mut b = vec![0; len];
                let _ = r.read_exact(&mut b);
                std::thread::sleep(Duration::from_millis(delay_ms));
                let _ = write!(s, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            });
        }
    });
    (url, calls)
}

/// A provider that no request may reach: it counts every call and answers it with HTTP 500.
fn no_call_expected() -> (String, Arc<AtomicUsize>) {
    mock(500, json!({"error": "no call expected"}), 0)
}

/// Sends `req` and reads the reply line.
fn exchange(c: &mut BufReader<UnixStream>, req: &Value) -> Value {
    writeln!(c.get_mut(), "{req}").unwrap();
    let mut line = String::new();
    assert!(c.read_line(&mut line).unwrap() > 0, "closed before the reply to {req}");
    serde_json::from_str(&line).unwrap()
}

/// The reply of a server that refuses this client (another uid), or `None` when it closed the connection before the
/// request was written or read (see the same helper of `dictate-actions`).
fn ask_refused(sock: &Path, req: &Value) -> Option<Value> {
    let gone = |e: &std::io::Error| matches!(e.kind(), std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset);
    let mut c = UnixStream::connect(sock).unwrap();
    if let Err(e) = writeln!(c, "{req}") {
        assert!(gone(&e), "writing the request failed with {e}");
    }
    let mut line = String::new();
    match BufReader::new(c).read_line(&mut line) {
        Ok(_) => Some(serde_json::from_str(&line).unwrap_or_else(|e| panic!("no reply but {line:?} ({e})"))),
        Err(e) if gone(&e) => None,
        Err(e) => panic!("reading the reply failed with {e}"),
    }
}

/// The value `v` without the keys `ignore` anywhere in it (the volatile parts of a reply, such as scores).
fn without(v: &Value, ignore: &[&str]) -> Value {
    match v {
        Value::Object(m) => Value::Object(m.iter().filter(|(k, _)| !ignore.contains(&k.as_str())).map(|(k, x)| (k.clone(), without(x, ignore))).collect()),
        Value::Array(a) => Value::Array(a.iter().map(|x| without(x, ignore)).collect()),
        other => other.clone(),
    }
}

/// Compares a reply with the example's reply; `ignore` names keys that are left out on both sides.
pub fn same_reply(got: &Value, want: &Value, ignore: &Value) -> bool {
    let ignore: Vec<&str> = ignore.as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    without(got, &ignore) == without(want, &ignore)
}

#[test]
fn every_example_gives_its_replies() {
    let mut n = 0;
    for line in EXAMPLES.lines().filter(|l| !l.trim().is_empty()) {
        let ex: Value = serde_json::from_str(line).unwrap();
        // the examples of the overlay's `ui.sock` (block 10c-1) are run by `dictate-ui`; this socket is not theirs
        if ex["socket"] == "ui.sock" {
            continue;
        }
        let case = ex["case"].as_str().unwrap();
        let dir = Dir::new();
        let (url, calls) = match ex.get("provider") {
            Some(p) => mock(p["status"].as_u64().unwrap(), p["body"].clone(), p["delay_ms"].as_u64().unwrap_or(0)),
            // a case without a provider must not call one: this one counts every call and fails it
            None => no_call_expected(),
        };
        let config = dir.config(&ex["config"].as_str().unwrap().replace("$URL", &url));
        let mut opts = Options::new(config.clone(), dir.state());
        if ex.get("peer").is_some() {
            opts.owner += 1;
        }
        let server = Running::start(&dir.0.join("dictate-palette.sock"), opts).unwrap();
        if ex.get("peer").is_some() {
            // a client of another uid: only the first step, refused before anything is read
            let step = &ex["steps"][0];
            let got = ask_refused(server.path(), &step["request"]);
            assert!(got.is_none() || got.as_ref() == Some(&step["reply"]), "{case}: {got:?}");
            assert_eq!(calls.load(Ordering::SeqCst), 0, "{case}");
            n += 1;
            continue;
        }
        let mut c = BufReader::new(UnixStream::connect(server.path()).unwrap());
        for step in ex["steps"].as_array().unwrap() {
            let reply = exchange(&mut c, &step["request"]);
            assert!(same_reply(&reply, &step["reply"], &step["ignore"]), "{case}: {}\n got  {reply}\n want {}", step["request"], step["reply"]);
        }
        if ex.get("provider").is_none() {
            assert_eq!(calls.load(Ordering::SeqCst), 0, "{case}");
        }
        n += 1;
    }
    assert!(n >= 9, "{n} examples");
}

/// A server on a configuration with the palette on and no model.
fn server(dir: &Dir, text: &str) -> Server {
    Server::new(Options::new(dir.config(text), dir.state()))
}

fn run(s: &Server, req: &Value) -> Value {
    handle(req.to_string().as_bytes(), s, &|| None)
}

/// The line limits: 512 KiB for `pal_resolve` and `pal_ask`, 64 KiB for the others, counted without the newline, and
/// without the field `config` that the daemon adds to the line it accepted. One byte over is refused with the fixed
/// notice, and the boundary is the same with and without that field.
#[test]
fn the_limits_of_the_lines_are_exact_with_and_without_the_config_field() {
    let dir = Dir::new();
    // `pal_ask` at the limit reaches the model call: the provider is a mock that fails it
    let (url, _) = no_call_expected();
    let s =
        server(&dir, &format!("[palette]\nproject_roots = [\"/nonexistent-projects\"]\n[ai]\nprovider = \"ollama\"\nendpoint = \"{url}\"\nmodel = \"m1\"\n"));
    let config = dir.0.join("config.toml");
    // a line of exactly `total` bytes: the input is the filler
    let line = |cmd: &str, total: usize, named: bool| {
        let extra = if named { format!(",\"config\":{}", serde_json::to_string(config.to_str().unwrap()).unwrap()) } else { String::new() };
        let frame = format!("{{\"cmd\":\"{cmd}\",\"input\":\"\"{extra}}}");
        let fill = total - frame.len();
        let line = format!("{{\"cmd\":\"{cmd}\",\"input\":\"{}\"{extra}}}", "a".repeat(fill));
        // the line the program reads is the line without the field of the daemon
        assert_eq!(line.len(), total);
        line
    };
    let counted_extra = |named: bool| if named { format!(",\"config\":{}", serde_json::to_string(config.to_str().unwrap()).unwrap()).len() } else { 0 };
    for named in [false, true] {
        let extra = counted_extra(named);
        for (cmd, limit) in [("pal_resolve", MAX_PAL_RESOLVE_LINE), ("pal_ask", MAX_PAL_RESOLVE_LINE)] {
            // exactly at the limit (without the field): accepted past the size check (the input is too long for
            // the palette, which cuts it; the reply is not the notice)
            let ok = line(cmd, limit + extra, named);
            let r = handle(ok.as_bytes(), &s, &|| None);
            assert_ne!(r["error"], TOO_LARGE, "{cmd} named={named}: the line at the limit is refused");
            // a newline after the line does not count
            let r = handle(format!("{ok}\n").as_bytes(), &s, &|| None);
            assert_ne!(r["error"], TOO_LARGE, "{cmd} named={named}: the newline is counted");
            // one byte more
            let over = line(cmd, limit + extra + 1, named);
            let r = handle(over.as_bytes(), &s, &|| None);
            assert_eq!(r, json!({"ok": false, "error": TOO_LARGE}), "{cmd} named={named}");
        }
    }
    // the small requests
    for named in [false, true] {
        let extra = counted_extra(named);
        let tail = if named { format!(",\"config\":{}", serde_json::to_string(config.to_str().unwrap()).unwrap()) } else { String::new() };
        let frame = |fill: usize| format!("{{\"cmd\":\"pal_chosen\",\"intent\":\"focus_window\",\"target_id\":\"{}\"{tail}}}", "a".repeat(fill));
        let base = frame(0).len() - extra;
        let ok = frame(MAX_SMALL_LINE - base);
        assert_eq!(ok.len() - extra, MAX_SMALL_LINE);
        assert_ne!(handle(ok.as_bytes(), &s, &|| None)["error"], TOO_LARGE, "named={named}");
        let over = frame(MAX_SMALL_LINE - base + 1);
        assert_eq!(handle(over.as_bytes(), &s, &|| None), json!({"ok": false, "error": TOO_LARGE}), "named={named}");
    }
}

/// `palette.toml` was written once and is gone while the program runs: every request is refused with the way out, and the old
/// section, which has the palette on, does not come back.
#[test]
fn a_lost_file_refuses_every_request() {
    let dir = Dir::new();
    let s = server(&dir, "[palette]\nproject_roots = [\"/nonexistent-projects\"]\n");
    let resolve = json!({"cmd": "pal_resolve", "input": "lock"});
    assert_eq!(run(&s, &resolve)["ok"], true);
    std::fs::write(dir.0.join("palette.toml.lock"), "written\n").unwrap();
    for req in [
        resolve,
        json!({"cmd": "pal_ask", "input": "lock"}),
        json!({"cmd": "pal_chosen", "intent": "lock", "target_id": "x"}),
        json!({"cmd": "pal_sources_refresh"}),
    ] {
        let r = run(&s, &req);
        assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("palette.toml is missing")), "{r}");
    }
}

/// A hang-up of the client cancels the model call: the reply is `cancelled`, and soon.
#[test]
fn a_hang_up_cancels_the_model_call() {
    let dir = Dir::new();
    let (url, _) = mock(200, json!({"message": {"content": "{\"intent\":\"lock\"}"}, "done_reason": "stop"}), 5000);
    let s =
        server(&dir, &format!("[palette]\nproject_roots = [\"/nonexistent-projects\"]\n[ai]\nprovider = \"ollama\"\nendpoint = \"{url}\"\nmodel = \"m1\"\n"));
    let (gone, peer) = UnixStream::pair().unwrap();
    drop(gone);
    let t = Instant::now();
    let r = handle(br#"{"cmd":"pal_ask","input":"lock the screen"}"#, &s, &|| peer.try_clone().ok());
    assert_eq!(r["cancelled"], true, "{r}");
    assert_eq!(r["error"], "Cancelled", "{r}");
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
}

/// No error names the content of the request.
#[test]
fn errors_never_quote_the_request() {
    let dir = Dir::new();
    let s = server(&dir, "");
    for line in [
        &br#"{"cmd":"pal_resolve","input":"geheim_inhalt"#[..],
        br#"["geheim_inhalt"]"#,
        br#"{"cmd":"geheim_inhalt"}"#,
        br#"{"cmd":"pal_resolve","input":"geheim_inhalt","context":["geheim_inhalt"]}"#,
        br#"{"cmd":"pal_resolve","input":["geheim_inhalt"]}"#,
        br#"{"cmd":"pal_chosen","intent":"launch_app","target_id":"geheim_inhalt"}"#,
        br#"{"cmd":"pal_resolve","input":"x","context":{"windows":"geheim_inhalt"}}"#,
        br#"{"cmd":"pal_resolve","input":"x","path":"geheim_inhalt\u0001"}"#,
    ] {
        let r = handle(line, &s, &|| None);
        assert_eq!(r["ok"], false, "{r}");
        assert!(!r.to_string().contains("geheim_inhalt"), "{r}");
    }
}

/// A line that is not valid names the position and nothing of the content; the other kinds have their fixed text.
#[test]
fn bad_lines_have_fixed_messages() {
    let dir = Dir::new();
    let s = server(&dir, "");
    let msg = |line: &[u8]| run_raw(&s, line)["error"].as_str().unwrap().to_string();
    assert_eq!(msg(b"{"), "bad request: not valid JSON (line 1, column 1)");
    assert_eq!(msg(b"[]"), "bad request: the line must be a JSON object");
    assert_eq!(msg(b"{}"), "bad request: missing \"cmd\"");
    assert_eq!(msg(br#"{"cmd":3}"#), "bad request: \"cmd\" must be a string");
    assert_eq!(msg(br#"{"cmd":"pal_resolve","input":3}"#), "bad request: \"input\" must be a string");
    assert_eq!(msg(br#"{"cmd":"nothing"}"#), "unknown request");
}

fn run_raw(s: &Server, line: &[u8]) -> Value {
    handle(line, s, &|| None)
}

/// A request that names another file is refused before anything is read, whatever else is wrong with it; the same file
/// under another name (a link) is the same file.
#[test]
fn another_configuration_file_is_refused_and_a_link_to_the_file_is_not() {
    let dir = Dir::new();
    let s = server(&dir, "");
    let other = dir.0.join("other.toml");
    std::fs::write(&other, "").unwrap();
    let r = run(&s, &json!({"cmd": "pal_resolve", "input": "x", "config": other}));
    assert_eq!(r, json!({"ok": false, "error": OTHER_CONFIG, "other_config": true}));
    let r = run(&s, &json!({"cmd": "pal_frecency_clear", "config": 5}));
    assert_eq!(r["other_config"], true, "{r}");
    let link = dir.0.join("link.toml");
    std::os::unix::fs::symlink(dir.0.join("config.toml"), &link).unwrap();
    assert_eq!(run(&s, &json!({"cmd": "pal_sources_refresh", "config": link})), json!({"ok": true}));
}

/// Only the state folder is written: after a choice, `frecency.json` lies there with the mode 0600 and no other file
/// anywhere in the test directory was created by the program.
#[test]
fn a_choice_writes_only_the_palette_folder() {
    let dir = Dir::new();
    let s = server(&dir, "[palette]\nproject_roots = [\"/nonexistent-projects\"]\n");
    // only a target that was offered counts
    let ctx = json!({"workspaces": [{"id": 7, "idx": 1, "name": "web"}], "windows": [{"id": 100, "app_id": "invented-browser", "title": "Invented page", "workspace_id": 7}], "focus": 100});
    let env = json!({"path": "/nonexistent-bin", "data_dirs": "/nonexistent-share", "data_home": "/nonexistent-home"});
    let offered = run(
        &s,
        &json!({"cmd": "pal_resolve", "input": "browser", "context": ctx, "path": env["path"], "data_dirs": env["data_dirs"], "data_home": env["data_home"]}),
    );
    assert_eq!(offered["candidates"][0]["target_id"], "invented-browser", "{offered}");
    let r = run(&s, &json!({"cmd": "pal_chosen", "intent": "focus_window", "target_id": "invented-browser"}));
    assert_eq!(r, json!({"ok": true, "recorded": true}));
    let file = dir.state().join("frecency.json");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(dir.state()).unwrap().permissions().mode() & 0o777, 0o700);
    let mut names: Vec<_> = std::fs::read_dir(dir.state()).unwrap().map(|e| e.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, vec![std::ffi::OsString::from("frecency.json")]);
    // the clear empties it: an empty document stays in the folder (review of 10b-2, N9)
    assert_eq!(run(&s, &json!({"cmd": "pal_frecency_clear"})), json!({"ok": true}));
    assert!(std::fs::read_to_string(&file).unwrap().contains(r#""entries": {}"#));
}

/// The log holds no content at the most verbose level: a request with an input, a context, an environment and a model
/// answer is served with a logger at TRACE, and nothing the caller sent (or the model answered) is in the log.
#[test]
fn the_log_holds_no_content() {
    use std::sync::Mutex;
    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Sink {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Sink {
        type Writer = Sink;
        fn make_writer(&'a self) -> Sink {
            self.clone()
        }
    }
    let sink = Sink::default();
    let sub = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_writer(sink.clone()).with_ansi(false).finish();
    let dir = Dir::new();
    let (url, _) = mock(200, json!({"message": {"content": "{\"intent\":\"focus_window\",\"query\":\"geheim_app\"}"}, "done_reason": "stop"}), 0);
    let s =
        server(&dir, &format!("[palette]\nproject_roots = [\"/nonexistent-projects\"]\n[ai]\nprovider = \"ollama\"\nendpoint = \"{url}\"\nmodel = \"m1\"\n"));
    let ctx = json!({"workspaces": [{"id": 1, "idx": 1}], "windows": [{"id": 5, "app_id": "geheim_app", "title": "geheim_titel", "workspace_id": 1, "focused": true}], "focus": 5});
    let env = json!({"path": "/geheim_pfad", "desktop": "geheim_desktop", "data_dirs": "/geheim_daten", "data_home": "/geheim_heim"});
    tracing::subscriber::with_default(sub, || {
        for cmd in ["pal_resolve", "pal_ask"] {
            let mut req = json!({"cmd": cmd, "input": "geheim_eingabe", "context": ctx});
            for (k, v) in env.as_object().unwrap() {
                req[k] = v.clone();
            }
            let r = run(&s, &req);
            assert_eq!(r["ok"], true, "{cmd}: {r}");
        }
        run(&s, &json!({"cmd": "pal_chosen", "intent": "focus_window", "target_id": "geheim_ziel"}));
        run(&s, &json!({"cmd": "pal_resolve", "input": "geheim_eingabe", "context": ["geheim_titel"]}));
    });
    let log = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
    assert!(!log.is_empty(), "the test saw no log lines at all");
    assert!(!log.contains("geheim"), "content in the log:\n{log}");
}

/// A secret in the input of `pal_ask` is blocked for a cloud model before any request: the reply is `Blocked` with the
/// kinds found and never quotes the input.
#[test]
fn a_secret_in_the_input_never_reaches_a_cloud_model() {
    let dir = Dir::new();
    let s = server(&dir, "[ai]\npreset = \"anthropic\"\nprovider = \"anthropic\"\napi_key_file = \"/nonexistent/key\"\n");
    let secret = ["pass", "word: ", "Sommer", "2024"].concat();
    let r = run(&s, &json!({"cmd": "pal_ask", "input": secret}));
    assert_eq!(r["ok"], false, "{r}");
    assert!(r["error"].as_str().is_some_and(|e| e.starts_with("Blocked")), "{r}");
    assert!(r["secret"].as_array().is_some_and(|k| !k.is_empty()), "{r}");
    assert!(!r.to_string().contains("Sommer"), "{r}");
}
