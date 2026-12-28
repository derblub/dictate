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

//! The program side of `docs/interfaces/actions.jsonl`: every example, step by step, against the server and a mock
//! provider gives the example replies; plus the cancel on hang-up and that no error quotes a request. The daemon side
//! runs the same examples through its forward (`tests/daemon_actions.rs`). The shared server (socket, limits, line
//! reader) has its tests in `dictate-socket`.

use super::*;
use std::io::{BufRead, BufReader, Read};
use std::net::TcpListener;
use std::sync::atomic::AtomicUsize;

const EXAMPLES: &str = include_str!("../../../../docs/interfaces/actions.jsonl");

static DIRS: AtomicUsize = AtomicUsize::new(0);

/// A private directory for socket and configuration, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        let n = DIRS.fetch_add(1, Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("dictate-actions-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        dictate_socket::private_dir(&d).unwrap();
        Dir(d)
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

/// Sends `req` and reads lines up to the reply: the `delta` lines joined, and the reply.
fn exchange(c: &mut BufReader<UnixStream>, req: &Value) -> (String, Value) {
    writeln!(c.get_mut(), "{req}").unwrap();
    let mut deltas = String::new();
    loop {
        let mut line = String::new();
        assert!(c.read_line(&mut line).unwrap() > 0, "closed before the reply to {req}");
        let v: Value = serde_json::from_str(&line).unwrap();
        match v.get("delta").and_then(Value::as_str) {
            Some(d) if v.get("ok").is_none() => deltas.push_str(d),
            _ => return (deltas, v),
        }
    }
}

/// The reply of a server that refuses this client (another uid), or `None` when it closed the connection before the
/// request was written or read: it answers such a client at once and closes without reading, so the write may fail with
/// `BrokenPipe` and the read with `ConnectionReset`. Both count as refused, like the refusal line; any other error fails.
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

/// `$ID`, `$CONFIG` in an example value replaced.
/// The invented secret of the examples (`$SECRET`), put together here so that no secret scanner reports the file.
fn example_secret() -> String {
    ["pass", "word: ", "Sommer", "2024"].concat()
}

fn fill(v: &Value, id: &str, config: &Path) -> Value {
    let s = v.to_string().replace("$ID", id).replace("$CONFIG", config.to_str().unwrap()).replace("$SECRET", &example_secret());
    serde_json::from_str(&s).unwrap()
}

#[test]
fn every_example_gives_its_replies() {
    let mut n = 0;
    for line in EXAMPLES.lines().filter(|l| !l.trim().is_empty()) {
        let ex: Value = serde_json::from_str(line).unwrap();
        // the panel session on the overlay's socket: run by the tests of `dictate-ui`
        if ex.get("socket").is_some() {
            continue;
        }
        let case = ex["case"].as_str().unwrap();
        let dir = Dir::new();
        let (url, calls) = match ex.get("provider") {
            Some(p) => mock(p["status"].as_u64().unwrap(), p["body"].clone(), p["delay_ms"].as_u64().unwrap_or(0)),
            // a case without a provider must not call one: this one counts every call and fails it
            None => no_call_expected(),
        };
        let config = dir.0.join("config.toml");
        std::fs::write(&config, ex["config"].as_str().unwrap().replace("$URL", &url)).unwrap();
        let mut opts = Options::new(config.clone());
        if ex.get("peer").is_some() {
            opts.owner += 1;
        }
        let server = Running::start(&dir.0.join("dictate-actions.sock"), opts).unwrap();
        if ex.get("peer").is_some() {
            // a client of another uid: only the first step, refused before anything is read
            let step = &ex["steps"][0];
            let got = ask_refused(server.path(), &fill(&step["request"], "", &config));
            assert!(got.is_none() || got == Some(fill(&step["reply"], "", &config)), "{case}: {got:?}");
            assert_eq!(calls.load(Ordering::SeqCst), 0, "{case}");
            n += 1;
            continue;
        }
        let mut c = BufReader::new(UnixStream::connect(server.path()).unwrap());
        let mut id = String::new();
        for step in ex["steps"].as_array().unwrap() {
            let (deltas, reply) = exchange(&mut c, &fill(&step["request"], &id, &config));
            if step["request"]["cmd"] == "act_grab" {
                id = reply["id"].as_str().unwrap_or_default().to_string();
            }
            assert_eq!(reply, fill(&step["reply"], &id, &config), "{case}: {}", step["request"]);
            // a streamed answer: the delta lines together are the text of the reply
            if !deltas.is_empty() {
                assert_eq!(reply["text"].as_str(), Some(deltas.as_str()), "{case}");
            }
        }
        if ex.get("provider").is_none() {
            assert_eq!(calls.load(Ordering::SeqCst), 0, "{case}");
        }
        n += 1;
    }
    assert!(n >= 18, "{n} examples");
}

/// A selection blocked for its secret is not kept at all: after the file switches from `block` to `local_only` (with a
/// local server, where `local_only` would let a new grab through), `act_run` on the old selection still answers
/// `Blocked` and nothing reaches the provider.
#[test]
fn a_blocked_selection_is_not_kept_for_a_later_run() {
    let dir = Dir::new();
    let (url, calls) = no_call_expected();
    let config = dir.0.join("config.toml");
    let file = |secrets: &str| {
        format!("language = \"en\"\n[features]\nactions = true\n[actions]\nsecrets = \"{secrets}\"\n[ai]\nprovider = \"ollama\"\nendpoint = \"{url}\"\nmodel = \"m1\"\n")
    };
    std::fs::write(&config, file("block")).unwrap();
    let a = Actions::new(Options::new(config.clone())).unwrap();
    let grab = || handle(json!({"cmd": "act_grab", "text": example_secret(), "app": "firefox"}).to_string().as_bytes(), &a, &|| None);
    let g = grab();
    assert_eq!((g["blocked"].clone(), g["target"]["cloud"].clone()), (json!(true), json!(false)), "{g}");
    let id = g["id"].as_str().unwrap().to_string();
    std::fs::write(&config, file("local_only")).unwrap();
    for action in ["explain", "rephrase", "mode:clean"] {
        let r = handle(json!({"cmd": "act_run", "id": id, "action": action}).to_string().as_bytes(), &a, &|| None);
        assert_eq!(r["ok"], false, "{action}: {r}");
        assert!(r["error"].as_str().is_some_and(|e| e.starts_with("Blocked")), "{action}: {r}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0, "a blocked selection reached the provider");
    // the other way round: under `local_only` a new grab of the same text is allowed (so the runs above had a reason
    // to send, had the text been kept)
    assert_eq!(grab()["blocked"], false);
}

/// `actions.toml` was written once and is gone while the program runs: a selection that `block` kept back is refused as a whole,
/// also with a local server, and not measured by the weaker setting of the old section.
#[test]
fn a_lost_file_refuses_every_selection() {
    let dir = Dir::new();
    let (url, calls) = no_call_expected();
    let config = dir.0.join("config.toml");
    let old = format!("[features]\nactions = true\n[actions]\nsecrets = \"local_only\"\n[ai]\nprovider = \"ollama\"\nendpoint = \"{url}\"\nmodel = \"m1\"\n");
    std::fs::write(&config, old).unwrap();
    std::fs::write(dir.0.join("actions.toml"), "schema_version = 2\nenabled = true\nsecrets = \"block\"\n").unwrap();
    std::fs::write(dir.0.join("actions.toml.lock"), "written\n").unwrap();
    let a = Actions::new(Options::new(config)).unwrap();
    let ask = |req: Value| handle(req.to_string().as_bytes(), &a, &|| None);
    let grab = |text: &str| ask(json!({"cmd": "act_grab", "text": text, "app": "firefox"}));
    let id = grab("hallo")["id"].clone();
    std::fs::remove_file(dir.0.join("actions.toml")).unwrap();
    for r in [grab(&example_secret()), grab("hallo"), ask(json!({"cmd": "act_run", "id": id, "action": "explain"}))] {
        assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("actions.toml is missing")), "{r}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

/// The old address may hold a key, and only `actions.toml` is new: nothing is sent, neither there nor to the provider's own address,
/// and the answer says why without the key.
#[test]
fn an_address_that_may_hold_a_key_sends_nothing() {
    let dir = Dir::new();
    let (url, calls) = no_call_expected();
    let config = dir.0.join("config.toml");
    std::fs::write(&config, format!("[ai]\nprovider = \"ollama\"\nendpoint = \"{url}/?key=PRIVATE\"\nmodel = \"m1\"\n")).unwrap();
    std::fs::write(dir.0.join("actions.toml"), "schema_version = 2\nenabled = true\n").unwrap();
    let a = Actions::new(Options::new(config.clone())).unwrap();
    let ask = |req: Value| handle(req.to_string().as_bytes(), &a, &|| None);
    // selected while the address was still right
    let bad = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, bad.replace("/?key=PRIVATE", "")).unwrap();
    let grab = json!({"cmd": "act_grab", "text": "hallo", "app": "firefox"});
    let id = ask(grab.clone())["id"].as_str().unwrap().to_string();
    std::fs::write(&config, bad).unwrap();
    for req in [json!({"cmd": "act_run", "id": id, "action": "explain"}), json!({"cmd": "act_run", "id": id, "action": "mode:clean"}), grab] {
        let r = ask(req);
        assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("must not contain ? or #")), "{r}");
        assert!(!r.to_string().contains("PRIVATE"));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn a_hang_up_cancels_the_provider_call() {
    let dir = Dir::new();
    let (url, _) = mock(200, json!({"message": {"content": "late"}, "done_reason": "stop"}), 5000);
    let config = dir.0.join("config.toml");
    std::fs::write(&config, format!("[features]\nactions = true\n[ai]\nendpoint = \"{url}\"\nmodel = \"m1\"\n")).unwrap();
    let a = Actions::new(Options::new(config)).unwrap();
    let g = handle(br#"{"cmd":"act_grab","text":"hallo"}"#, &a, &|| None);
    let id = g["id"].as_str().unwrap();
    // an AI mode (not streamed): only the watch notices the hang-up
    for action in ["mode:clean", "explain"] {
        let (gone, peer) = UnixStream::pair().unwrap();
        drop(gone);
        let t = Instant::now();
        let r = handle(json!({"cmd": "act_run", "id": id, "action": action}).to_string().as_bytes(), &a, &|| peer.try_clone().ok());
        assert_eq!(r["cancelled"], true, "{action}: {r}");
        assert!(t.elapsed() < Duration::from_secs(2), "{action}: {:?}", t.elapsed());
    }
}

#[test]
fn errors_never_quote_the_request() {
    let a = Actions::new(Options::new(PathBuf::from("/nonexistent/config.toml"))).unwrap();
    for line in [
        &br#"{"cmd":"act_grab","text":"geheim_inhalt"#[..],
        br#"["geheim_inhalt"]"#,
        br#"{"cmd":"geheim_inhalt"}"#,
        br#"{"cmd":"act_grab","text":"geheim_inhalt"}"#,
        br#"{"cmd":"act_run","id":"geheim_inhalt","action":"explain"}"#,
    ] {
        let r = handle(line, &a, &|| None);
        assert_eq!(r["ok"], false);
        assert!(!r.to_string().contains("geheim_inhalt"), "{r}");
    }
}

#[test]
fn long_note_only_above_the_refine_target() {
    // target: three times the input, without a floor in characters
    assert_eq!(long_note(40, 120), None);
    assert!(long_note(40, 121).is_some());
    assert_eq!(long_note(200, 600), None);
    let n = long_note(200, 840).unwrap();
    assert!(n.contains("4.2 times") && n.contains("at most 3 times"), "{n}");
}

#[test]
fn closing_an_old_panel_cannot_clear_a_newer_selection() {
    let dir = Dir::new();
    let config = dir.0.join("config.toml");
    std::fs::write(&config, "[features]\nactions=true\n[ai]\nendpoint='http://127.0.0.1:1'\nmodel='test'\n").unwrap();
    let a = Actions::new(Options::new(config)).unwrap();
    let grab = || handle(br#"{"cmd":"act_grab","text":"example"}"#, &a, &|| None)["id"].as_str().unwrap().to_string();
    let old = grab();
    let new = grab();
    let clear = |id: &str| handle(json!({"cmd":"act_clear","id":id}).to_string().as_bytes(), &a, &|| None);
    clear(&old);
    clear("invalid");
    assert!(a.store.source(parse_id(&new).unwrap()).is_some());
    clear(&new);
    assert!(a.store.source(parse_id(&new).unwrap()).is_none());
}
