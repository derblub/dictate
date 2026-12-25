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

//! The program side of `docs/interfaces/diagnose.jsonl`: every example, step by step, against the server gives the example
//! replies and progress lines; plus the line limit, the messages of the field checks (against no value), the refusals (another
//! uid, another configuration file), the cancel on hang-up and the private state file. Probes run only against a fixture
//! folder and fake programs, never against the system, and the provider is a mock. The daemon side runs the same examples
//! through its forward (`tests/daemon_diagnose.rs`). The catalogue as the only limit of what runs is tested at the end.

use super::*;
use crate::probes::{Clock, ProbeContext, ProbePaths};
use crate::{CollectLock, Identity, ProbeEnv};
use std::io::{BufRead, BufReader, Read};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const EXAMPLES: &str = include_str!("../../../../docs/interfaces/diagnose.jsonl");

static DIRS: AtomicUsize = AtomicUsize::new(0);

/// A private directory with a socket, a configuration and a fixture system, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        let n = DIRS.fetch_add(1, Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("dictate-diagnose-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        dictate_socket::private_dir(&d).unwrap();
        for sub in ["root/home/alice", "bin", "run"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        Dir(d)
    }

    fn config(&self, text: &str) -> PathBuf {
        let p = self.0.join("config.toml");
        std::fs::write(&p, text).unwrap();
        p
    }

    /// A file of the fixture system
    fn file(&self, rel: &str, text: &str) {
        let p = self.0.join("root").join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// A fake program
    fn script(&self, name: &str, body: &str) {
        let p = self.0.join("bin").join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn state(&self) -> PathBuf {
        self.0.join("state/dictate-diagnose/diagnose.json")
    }

    fn options(&self, text: &str) -> Options {
        let (root, bin, run) = (self.0.join("root"), self.0.join("bin"), self.0.join("run"));
        let deps = DiagDeps {
            context: Arc::new(move |_| {
                Ok(ProbeContext {
                    env: ProbeEnv::system().with_bin_dir(&bin)?.with_home(Some(root.join("home/alice")))?.with_runtime_dir(Some(run.clone()))?,
                    paths: ProbePaths::rooted(root.clone(), root.join("home/alice"), None)?,
                    clock: Clock::system(),
                    ping_targets: Vec::new(),
                    sample_interval: Duration::from_millis(20),
                })
            }),
            identity: Arc::new(|_| Identity { user: "alice".into(), home: "/home/alice".into(), hostname: "box".into(), ..Default::default() }),
            lock: Box::leak(Box::new(CollectLock::new())),
            ttl: crate::service::SESSION_TTL,
            state: Some(self.state()),
            first_id: 0,
            clock: Arc::new(dictate_socket::clock::boottime),
        };
        Options::new(self.config(text), deps)
    }

    fn server(&self, text: &str) -> Server {
        Server::new(self.options(text)).unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const ON: &str = "[diagnose]\nenabled = true\n";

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

/// Sends `req` and reads the lines before the reply and the reply.
fn exchange(c: &mut BufReader<UnixStream>, req: &Value) -> (Vec<Value>, Value) {
    writeln!(c.get_mut(), "{req}").unwrap();
    let mut before = Vec::new();
    loop {
        let mut line = String::new();
        assert!(c.read_line(&mut line).unwrap() > 0, "closed before the reply to {req}");
        let v: Value = serde_json::from_str(&line).unwrap();
        if v.get("ok").is_some() {
            return (before, v);
        }
        before.push(v);
    }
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
        Value::String(s) => json!(without_time(s)),
        other => other.clone(),
    }
}

/// The report names the time of the collection; the examples have `$TIME` there, and everything else is compared as it is.
fn without_time(s: &str) -> String {
    const AT: &str = "\nCollected at ";
    let Some(from) = s.find(AT).map(|i| i + AT.len()) else { return s.to_string() };
    let Some(len) = s[from..].find(".\n") else { return s.to_string() };
    format!("{}$TIME{}", &s[..from], &s[from + len..])
}

/// Compares a reply with the example's reply; `ignore` names keys that are left out on both sides.
fn same_reply(got: &Value, want: &Value, ignore: &Value) -> bool {
    let ignore: Vec<&str> = ignore.as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    without(got, &ignore) == without(want, &ignore)
}

#[test]
fn every_example_gives_its_replies() {
    let mut n = 0;
    for line in EXAMPLES.lines().filter(|l| !l.trim().is_empty()) {
        let ex: Value = serde_json::from_str(line).unwrap();
        let case = ex["case"].as_str().unwrap();
        let dir = Dir::new();
        for (rel, text) in ex["files"].as_object().into_iter().flatten() {
            dir.file(rel, text.as_str().unwrap());
        }
        let (url, calls) = match ex.get("provider") {
            Some(p) => mock(p["status"].as_u64().unwrap(), p["body"].clone(), 0),
            // a case without a provider must not call one: this one counts every call and fails it
            None => no_call_expected(),
        };
        let mut opts = dir.options(&ex["config"].as_str().unwrap().replace("$URL", &url));
        if ex.get("peer").is_some() {
            opts.owner += 1;
        }
        let server = Running::start(&dir.0.join("dictate-diagnose.sock"), opts).unwrap();
        n += 1;
        if ex.get("peer").is_some() {
            // a client of another uid: refused before anything is read
            let step = &ex["steps"][0];
            let got = ask_refused(server.path(), &step["request"]);
            assert!(got.is_none() || got.as_ref() == Some(&step["reply"]), "{case}: {got:?}");
            continue;
        }
        let mut c = BufReader::new(UnixStream::connect(server.path()).unwrap());
        for step in ex["steps"].as_array().unwrap() {
            let (progress, reply) = exchange(&mut c, &step["request"]);
            let want = step.get("progress").cloned().unwrap_or_else(|| json!([]));
            assert!(same_reply(&json!(progress), &want, &step["ignore"]), "{case}: {}\n got  {}\n want {want}", step["request"], json!(progress));
            assert!(same_reply(&reply, &step["reply"], &step["ignore"]), "{case}: {}\n got  {reply}\n want {}", step["request"], step["reply"]);
        }
        assert_eq!(calls.load(Ordering::SeqCst) > 0, ex.get("provider").is_some(), "{case}: calls of the provider");
    }
    assert!(n >= 8, "{n} examples");
}

fn run_raw(s: &Server, line: &[u8]) -> Value {
    handle(line, s, &|| None)
}

fn ask(s: &Server, req: &Value) -> Value {
    run_raw(s, req.to_string().as_bytes())
}

/// 64 KiB, counted without the newline and without the field `config` that the daemon adds to the line it accepted.
#[test]
fn the_limit_of_the_line_is_exact_with_and_without_the_config_field() {
    let dir = Dir::new();
    let s = dir.server(ON);
    let config = dir.0.join("config.toml");
    for named in [false, true] {
        let extra = if named { format!(",\"config\":{}", serde_json::to_string(config.to_str().unwrap()).unwrap()) } else { String::new() };
        let line = |fill: usize| format!("{{\"cmd\":\"diag_copy\",\"id\":\"{}\"{extra}}}", "a".repeat(fill));
        let base = line(0).len() - extra.len();
        let ok = line(MAX_LINE - base);
        assert_eq!(ok.len() - extra.len(), MAX_LINE);
        for l in [ok.clone(), format!("{ok}\n")] {
            assert_eq!(run_raw(&s, l.as_bytes())["error"], crate::service::UNKNOWN_SESSION, "named={named}");
        }
        assert_eq!(run_raw(&s, line(MAX_LINE - base + 1).as_bytes()), json!({"ok": false, "error": TOO_LARGE}), "named={named}");
    }
}

/// The messages are those of the protocol of dictation and never quote a value.
#[test]
fn bad_requests_have_fixed_messages_without_the_value() {
    let dir = Dir::new();
    let s = dir.server(ON);
    for (line, want) in [
        ("{", "bad request: not valid JSON (line 1, column 1)"),
        ("[\"geheim\"]", "bad request: the line must be a JSON object"),
        ("{\"geheim\":1}", "bad request: missing \"cmd\""),
        ("{\"cmd\":3}", "bad request: \"cmd\" must be a string"),
        ("{\"cmd\":\"geheim\"}", "unknown request"),
        ("{\"cmd\":\"diag_collect\"}", "diag_collect needs \"profile\""),
        ("{\"cmd\":\"diag_collect\",\"profile\":\" \"}", "diag_collect needs \"profile\""),
        ("{\"cmd\":\"diag_collect\",\"profile\":[\"geheim\"]}", "bad request: \"profile\" must be a string"),
        ("{\"cmd\":\"diag_collect\",\"profile\":\"now\",\"skip\":[1,\"geheim\"]}", "bad request: \"skip\"[1] must be a non-negative integer"),
        ("{\"cmd\":\"diag_collect\",\"profile\":\"now\",\"skip\":[-1]}", "bad request: \"skip\"[0] must be a non-negative integer"),
        ("{\"cmd\":\"diag_preview\",\"id\":\"1\",\"deselected\":[{\"geheim\":1}]}", "bad request: \"deselected\"[0] must be a string"),
        ("{\"cmd\":\"diag_check\",\"id\":\"1\",\"checks\":\"geheim\"}", "bad request: \"checks\" must be an array"),
        ("{\"cmd\":\"diag_check\",\"id\":\"1\"}", "diag_check needs \"checks\" (a list of probes)"),
        ("{\"cmd\":\"diag_check\",\"id\":\"1\",\"checks\":[],\"network\":\"geheim\"}", "bad request: \"network\" must be true or false"),
        ("{\"cmd\":\"diag_send\",\"id\":\"1\"}", "diag_send needs \"preview\" (the number of the preview that was shown)"),
        ("{\"cmd\":\"diag_send\",\"id\":\"1\",\"preview\":1.5}", "bad request: \"preview\" must be a non-negative integer"),
        ("{\"cmd\":\"diag_copy\"}", "diag_copy needs \"id\""),
        ("{\"cmd\":\"diag_cancel\"}", "diag_cancel needs \"id\""),
    ] {
        assert_eq!(run_raw(&s, line.as_bytes()), json!({"ok": false, "error": want}), "{line}");
    }
}

/// A request that names another file is refused before any probe or call; a link to the same file is the same file.
#[test]
fn another_configuration_file_is_refused_and_a_link_to_the_file_is_not() {
    let dir = Dir::new();
    dir.script("systemctl", &format!("touch '{}'; echo '[]'", dir.0.join("ran").display()));
    let s = dir.server(ON);
    let other = dir.0.join("other.toml");
    std::fs::write(&other, ON).unwrap();
    for named in [json!(other), json!(5), json!("/nonexistent/config.toml")] {
        let r = ask(&s, &json!({"cmd": "diag_units", "config": named}));
        assert_eq!(r, json!({"ok": false, "error": OTHER_CONFIG, "other_config": true}));
    }
    assert!(!dir.0.join("ran").exists(), "a refused request started a probe");
    let link = dir.0.join("link.toml");
    std::os::unix::fs::symlink(dir.0.join("config.toml"), &link).unwrap();
    assert_eq!(ask(&s, &json!({"cmd": "diag_units", "config": link})), json!({"ok": true, "units": []}));
    assert!(dir.0.join("ran").exists(), "the fake program does not run, so the check above shows nothing");
}

/// `diag_cancel` and `diag_clear` work with a configuration file that cannot be read; every other request names the error.
#[test]
fn a_broken_configuration_ends_a_session_but_starts_nothing() {
    let dir = Dir::new();
    let s = dir.server(ON);
    let r = ask(&s, &json!({"cmd": "diag_collect", "profile": "now"}));
    assert_eq!((r["ok"].as_bool(), r["id"].as_str()), (Some(true), Some("1")), "{r}");
    let copy = json!({"cmd": "diag_copy", "id": "1"});
    dir.config("[diagnose]\nrounds = \"geheim\"\n");
    assert_eq!(ask(&s, &json!({"cmd": "diag_cancel", "id": "1"})), json!({"ok": true}));
    dir.config(ON);
    assert_eq!(ask(&s, &copy)["ok"], true, "the session was gone before diag_clear");
    dir.config("[diagnose]\nrounds = \"geheim\"\n");
    assert_eq!(ask(&s, &json!({"cmd": "diag_clear"})), json!({"ok": true}));
    dir.config(ON);
    assert_eq!(ask(&s, &copy)["error"], crate::service::UNKNOWN_SESSION, "diag_clear left the session");
    dir.config("[diagnose]\nrounds = \"geheim\"\n");
    for req in [json!({"cmd": "diag_plan"}), json!({"cmd": "diag_units"}), json!({"cmd": "diag_boot_hint"}), json!({"cmd": "diag_collect", "profile": "now"})] {
        let r = ask(&s, &req);
        let e = r["error"].as_str().unwrap_or_default();
        assert!(e.starts_with("configuration: ") && e.contains("diagnose") && !e.contains("geheim"), "{r}");
    }
}

/// `diagnose.toml` was written once and is gone while the program runs: nothing is collected with the weaker settings of the old
/// section, such as `pseudonymize = false`.
#[test]
fn a_lost_file_collects_nothing() {
    let dir = Dir::new();
    let s = dir.server(ON);
    assert_eq!(ask(&s, &json!({"cmd": "diag_plan"}))["ok"], true);
    std::fs::write(dir.0.join("diagnose.toml.lock"), "written\n").unwrap();
    for req in [json!({"cmd": "diag_plan"}), json!({"cmd": "diag_units"}), json!({"cmd": "diag_collect", "profile": "now"})] {
        let r = ask(&s, &req);
        assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("diagnose.toml is missing")), "{r}");
    }
}

/// Security review of PR 111: the two requests that only end work are accepted whatever configuration file is named, and
/// every other one is still refused.
#[test]
fn clear_and_cancel_do_not_depend_on_the_named_configuration_file() {
    let dir = Dir::new();
    let s = dir.server(ON);
    let copy = json!({"cmd": "diag_copy", "id": "1"});
    let other = "/nonexistent/config.toml";
    assert_eq!(ask(&s, &json!({"cmd": "diag_collect", "profile": "now"}))["id"], "1");
    assert_eq!(ask(&s, &json!({"cmd": "diag_copy", "id": "1", "config": other}))["other_config"], true);
    assert_eq!(ask(&s, &json!({"cmd": "diag_cancel", "id": "1", "config": other})), json!({"ok": true}));
    assert_eq!(ask(&s, &copy)["ok"], true, "diag_cancel keeps the report");
    assert_eq!(ask(&s, &json!({"cmd": "diag_clear", "config": other})), json!({"ok": true}));
    assert_eq!(ask(&s, &copy)["error"], crate::service::UNKNOWN_SESSION);
}

/// A clear that names a session deletes only that one: a repeated clear of a closed panel that comes late never takes the
/// report of the panel opened since.
#[test]
fn a_clear_with_a_number_deletes_only_that_session() {
    let dir = Dir::new();
    let s = dir.server(ON);
    assert_eq!(ask(&s, &json!({"cmd": "diag_collect", "profile": "now"}))["id"], "1");
    assert_eq!(ask(&s, &json!({"cmd": "diag_collect", "profile": "now"}))["id"], "2");
    let copy = json!({"cmd": "diag_copy", "id": "2"});
    for id in ["1", "3", "x"] {
        assert_eq!(ask(&s, &json!({"cmd": "diag_clear", "id": id})), json!({"ok": true}));
        assert_eq!(ask(&s, &copy)["ok"], true, "clear of {id}");
    }
    assert_eq!(ask(&s, &json!({"cmd": "diag_clear", "id": "2"})), json!({"ok": true}));
    assert_eq!(ask(&s, &copy)["error"], crate::service::UNKNOWN_SESSION);
}

/// Security review of PR 111: with all connections taken a clear still deletes the report; every other request hears that
/// the program is busy, and nothing starts.
#[test]
fn clear_and_cancel_are_served_when_all_connections_are_taken() {
    let dir = Dir::new();
    let server = Running::start(&dir.0.join("dictate-diagnose.sock"), dir.options(ON)).unwrap();
    let mut open: Vec<BufReader<UnixStream>> =
        (0..dictate_socket::server::MAX_CONNECTIONS).map(|_| BufReader::new(UnixStream::connect(server.path()).unwrap())).collect();
    assert_eq!(exchange(&mut open[0], &json!({"cmd": "diag_collect", "profile": "now"})).1["id"], "1");
    let extra = |req: Value| exchange(&mut BufReader::new(UnixStream::connect(server.path()).unwrap()), &req).1;
    for req in [json!({"cmd": "diag_copy", "id": "1"}), json!({"cmd": "diag_plan"}), json!({"cmd": "diag_collect", "profile": "now"})] {
        assert_eq!(extra(req), json!({"ok": false, "error": BUSY}));
    }
    assert_eq!(extra(json!({"cmd": "diag_cancel", "id": "1"})), json!({"ok": true}));
    assert_eq!(exchange(&mut open[1], &json!({"cmd": "diag_copy", "id": "1"})).1["ok"], true, "the report is still there");
    assert_eq!(extra(json!({"cmd": "diag_clear", "config": "/nonexistent"})), json!({"ok": true}));
    assert_eq!(exchange(&mut open[1], &json!({"cmd": "diag_copy", "id": "1"})).1["error"], crate::service::UNKNOWN_SESSION);
}

/// Security review of PR 111: the 30 minutes run on while the machine sleeps. The clock jumps by eight hours between two
/// moments, as `CLOCK_BOOTTIME` does over a suspend; the expiry thread deletes the report without any request.
#[test]
fn the_time_in_suspend_counts_for_the_life_of_a_session() {
    let dir = Dir::new();
    let slept = Arc::new(AtomicUsize::new(0));
    let mut opts = dir.options(ON);
    let s2 = slept.clone();
    opts.deps.clock = Arc::new(move || dictate_socket::clock::boottime() + Duration::from_secs(s2.load(Ordering::SeqCst) as u64));
    let s = Server::new(opts).unwrap();
    assert_eq!(ask(&s, &json!({"cmd": "diag_collect", "profile": "now"}))["id"], "1");
    slept.store(29 * 60, Ordering::SeqCst);
    let left = ask(&s, &json!({"cmd": "diag_preview", "id": "1"}))["expires_in_s"].as_u64().unwrap();
    assert!((50..=60).contains(&left), "{left}");
    slept.store(8 * 3600, Ordering::SeqCst);
    assert_eq!(ask(&s, &json!({"cmd": "diag_copy", "id": "1"}))["error"], crate::service::UNKNOWN_SESSION);
}

/// Two runs of the program never give the same id: a panel that did not notice the restart gets "unknown session" and not
/// the report of another client.
#[test]
fn a_session_id_of_an_earlier_run_names_no_session() {
    let first = DiagDeps::system().first_id;
    std::thread::sleep(Duration::from_millis(2));
    assert!(first > 1_700_000_000_000_000 && DiagDeps::system().first_id > first + 1000);
    let dir = Dir::new();
    let mut opts = dir.options(ON);
    opts.deps.first_id = first;
    let s = Server::new(opts).unwrap();
    let r = ask(&s, &json!({"cmd": "diag_collect", "profile": "now"}));
    assert_eq!(r["id"], (first + 1).to_string(), "{r}");
    assert_eq!(ask(&s, &json!({"cmd": "diag_copy", "id": "1"}))["error"], crate::service::UNKNOWN_SESSION);
}

/// A hang-up of the client ends the running probe, and soon.
#[test]
fn a_hang_up_cancels_the_probe() {
    let dir = Dir::new();
    let ran = dir.0.join("ran");
    dir.script("systemctl", &format!("touch '{}'; exec sleep 20", ran.display()));
    let s = dir.server(ON);
    let (client, peer) = UnixStream::pair().unwrap();
    let started = ran.clone();
    // the client goes away once the probe runs
    let hang_up = std::thread::spawn(move || {
        let t = Instant::now();
        while !started.exists() && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(client);
        Instant::now()
    });
    let r = handle(br#"{"cmd":"diag_units"}"#, &s, &|| peer.try_clone().ok());
    assert_eq!((r["ok"].as_bool(), r["cancelled"].as_bool()), (Some(false), Some(true)), "{r}");
    let gone = hang_up.join().unwrap();
    assert!(ran.exists(), "no probe ran");
    assert!(gone.elapsed() < Duration::from_secs(3), "{:?}", gone.elapsed());
}

/// The boot of the last hint is the one thing the program writes: 0600 in a folder of mode 0700; a planted link is not
/// followed, neither for reading nor for writing.
#[test]
fn the_state_file_is_private_and_a_link_is_not_followed() {
    let dir = Dir::new();
    let state = crate::boot_hint::BootHintState::new(dir.state());
    let boot = "0123456789abcdef0123456789abcdef";
    state.store(boot).unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&dir.state()), mode(dir.state().parent().unwrap())), (0o600, 0o700));
    assert_eq!(state.load().as_deref(), Some(boot));
    // a link in place of the file: read as nothing, replaced as a name, its target untouched
    let target = dir.0.join("target.json");
    std::fs::copy(dir.state(), &target).unwrap();
    let before = std::fs::read(&target).unwrap();
    std::fs::remove_file(dir.state()).unwrap();
    std::os::unix::fs::symlink(&target, dir.state()).unwrap();
    assert_eq!(state.load(), None, "the link was followed");
    state.store("ffffffffffffffffffffffffffffffff").unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), before, "the target of the link was written");
    assert!(std::fs::symlink_metadata(dir.state()).unwrap().is_file());
}

// ---------------------------------------------------------------------------------------------------------------
// The catalogue is the only limit on what runs

/// No text of a request reaches a child process as more than a checked name: commands, paths, options and shell syntax in
/// every field of the requests are refused before a program starts. Every program of the fixture is a fake that records
/// that it ran.
#[test]
fn no_command_path_or_option_of_a_request_reaches_a_child() {
    let dir = Dir::new();
    let ran = dir.0.join("ran");
    for p in crate::argv::Program::ALL {
        dir.script(p.name(), &format!("echo \"$0 $*\" >> '{}'", ran.display()));
    }
    let s = dir.server(ON);
    for bad in ["/bin/sh", "../../bin/sh", "a;id", "$(id)", "`id`", "a b", "--root=/", "-H", "a\nb", "a|b", "a&b", "a>b", "*"] {
        for req in [
            json!({"cmd": "diag_collect", "profile": bad}),
            json!({"cmd": "diag_collect", "profile": "unit", "unit": bad}),
            json!({"cmd": "diag_collect", "profile": "docker", "container": bad}),
            json!({"cmd": "diag_plan", "profile": "unit", "unit": bad}),
        ] {
            let r = ask(&s, &req);
            assert_eq!(r["ok"], false, "{req}: {r}");
        }
        // a check names a probe of the catalogue, with its typed parameters and nothing else
        for check in [
            json!(bad),
            json!({"probe": bad}),
            json!({"command": bad}),
            json!({"probe": "mem", "argv": [bad]}),
            json!({"probe": "unit_status", "unit": bad}),
            json!({"probe": "docker_state", "container": bad}),
            json!({"probe": "net_reach", "target": bad}),
        ] {
            let r = ask(&s, &json!({"cmd": "diag_check", "id": "1", "checks": [check]}));
            assert!(r["error"].as_str().is_some_and(|e| e.starts_with("Check 1: ")), "{check}: {r}");
        }
    }
    assert!(!ran.exists(), "a program ran: {}", std::fs::read_to_string(&ran).unwrap_or_default());
    // the fakes do record a start: without this the line above would show nothing
    ask(&s, &json!({"cmd": "diag_units"}));
    assert!(std::fs::read_to_string(&ran).unwrap_or_default().contains("systemctl"), "the fakes do not record that they ran");
}

/// The program starts child processes in exactly one place, from the fixed list of programs, and no source names a shell. A
/// second place, or a program that is named elsewhere, fails here.
#[test]
fn processes_start_in_one_place_from_the_fixed_programs() {
    fn sources(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                sources(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                out.push((p, text));
            }
        }
    }
    let mut all = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut all);
    assert!(all.len() > 25, "{} sources", all.len());
    let mut starts = Vec::new();
    for (path, text) in &all {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if ["tests.rs", "report_tests.rs", "test_support.rs", "testkit.rs", "live_eval.rs"].contains(&name.as_str()) {
            continue;
        }
        // the part before the unit tests (`mod tests {` or `mod unit_tests {`), without comments
        let code =
            ["mod tests {", "mod unit_tests {"].iter().filter_map(|m| text.find(&format!("#[cfg(test)]\n{m}"))).min().map_or(text.as_str(), |i| &text[..i]);
        for line in code.lines().map(str::trim).filter(|l| !l.starts_with("//")) {
            // the extension trait only sets options and has `exec`, which is searched for itself
            if line == "use std::os::unix::process::CommandExt;" {
                continue;
            }
            for token in ["process::Command", "posix_spawn", "libc::exec", "libc::fork", "libc::system", "libc::popen", ".exec()"] {
                if line.contains(token) {
                    starts.push(format!("{name}: {line}"));
                }
            }
            for shell in ["\"sh\"", "\"bash\"", "/bin/sh", "\"sudo\"", "\"pkexec\""] {
                // `pseudo.rs` lists file name endings, `sh` among them
                let ending = name == "pseudo.rs" && shell == "\"sh\"" && line.contains("\"txt\", \"log\"");
                assert!(ending || !line.contains(shell), "{name}: {line}");
            }
        }
    }
    starts.sort();
    // `open` replaces this process with one of the two sibling programs of a fixed name (`open.rs`, no child); a probe is
    // the one child
    assert_eq!(
        starts,
        [
            "open.rs: unsafe { libc::execv(program.as_ptr(), argv.as_ptr()) };",
            "run.rs: let mut cmd = std::process::Command::new(env.program_path(argv.program));"
        ]
    );
}
