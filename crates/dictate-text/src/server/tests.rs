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

//! The program side of `docs/interfaces/text.jsonl`: every example request against the server and a mock provider gives
//! the example reply; plus the socket mode, the refusal of another uid and the cancel on hang-up, and the fixes of the
//! review of block 8 (N1 to N5).

use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicUsize;

const EXAMPLES: &str = include_str!("../../../../docs/interfaces/text.jsonl");

static DIRS: AtomicUsize = AtomicUsize::new(0);

/// A private directory for socket and configuration, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        let n = DIRS.fetch_add(1, Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("dictate-text-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A provider on 127.0.0.1 that answers every request with `status` and `body` after `delay_ms`.
fn mock(status: u64, body: Value, delay_ms: u64) -> String {
    mock_counted(status, body, delay_ms).0
}

/// [`mock`], with the number of requests it got.
fn mock_counted(status: u64, body: Value, delay_ms: u64) -> (String, Arc<AtomicUsize>) {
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

fn config(dir: &Dir, url: &str) -> PathBuf {
    let p = dir.0.join("config.toml");
    std::fs::write(&p, format!("[ai]\nprovider = \"ollama\"\nendpoint = \"{url}\"\nmodel = \"m1\"\ntimeout_ms = 500\n")).unwrap();
    p
}

fn ask(sock: &Path, req: &Value) -> Value {
    let mut c = UnixStream::connect(sock).unwrap();
    writeln!(c, "{req}").unwrap();
    let mut line = String::new();
    BufReader::new(c).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

#[test]
fn every_example_gives_its_reply() {
    let mut n = 0;
    for line in EXAMPLES.lines().filter(|l| !l.trim().is_empty()) {
        let ex: Value = serde_json::from_str(line).unwrap();
        let case = ex["case"].as_str().unwrap();
        let dir = Dir::new();
        let url = match ex.get("provider") {
            Some(p) => mock(p["status"].as_u64().unwrap(), p["body"].clone(), p["delay_ms"].as_u64().unwrap_or(0)),
            // nothing listens here: a case without a provider must not call one
            None => "http://127.0.0.1:9".into(),
        };
        let mut opts = Options::new(config(&dir, &url));
        if ex.get("peer").is_some() {
            opts.owner += 1;
        }
        // `$CONFIG` in a request stands for the file this program reads
        let mut req = ex["request"].clone();
        if req["config"] == "$CONFIG" {
            req["config"] = json!(opts.config.to_str().unwrap());
        }
        let server = Running::start(&dir.0.join("dictate-text.sock"), opts).unwrap();
        assert_eq!(ask(server.path(), &req), ex["reply"], "{case}");
        n += 1;
    }
    assert!(n >= 9, "{n} examples");
}

#[test]
fn the_socket_is_private() {
    let dir = Dir::new();
    let server = Running::start(&dir.0.join("dictate-text.sock"), Options::new(dir.0.join("config.toml"))).unwrap();
    let mode = std::fs::metadata(server.path()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    // a second instance on the same path is refused while the first runs
    assert!(Running::start(server.path(), Options::new(dir.0.join("config.toml"))).is_err());
}

#[test]
fn a_hang_up_cancels_the_provider_call() {
    let dir = Dir::new();
    let url = mock(200, json!({"message": {"content": "late"}}), 5000);
    let p = dir.0.join("config.toml");
    std::fs::write(&p, format!("[ai]\nprovider = \"ollama\"\nendpoint = \"{url}\"\nmodel = \"m1\"\ntimeout_ms = 30000\n")).unwrap();
    let (gone, peer) = UnixStream::pair().unwrap();
    drop(gone);
    let t = std::time::Instant::now();
    let r = handle(br#"{"cmd":"rewrite","mode":"clean","text":"hallo"}"#, &Options::new(p), || peer.try_clone().ok());
    assert_eq!(r, None, "no answer to a client that hung up");
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
}

#[test]
fn errors_never_quote_the_request() {
    let opts = Options::new(PathBuf::from("/nonexistent/config.toml"));
    for line in [&br#"{"cmd":"rewrite","mode":"clean","text":"geheim_inhalt"#[..], br#"["geheim_inhalt"]"#, br#"{"cmd":"geheim_inhalt"}"#] {
        let r = handle(line, &opts, || None).unwrap();
        assert_eq!(r["ok"], false);
        assert!(!r.to_string().contains("geheim_inhalt"), "{r}");
    }
}

fn start_error(path: &Path) -> String {
    match Running::start(path, Options::new(path.with_file_name("config.toml"))) {
        Ok(_) => panic!("started on {}", path.display()),
        Err(e) => e.to_string(),
    }
}

#[test]
fn the_socket_has_mode_0600_from_the_start() {
    // without the chmod after bind: the mode comes from the socket itself (N1)
    let dir = Dir::new();
    let p = dir.0.join("s.sock");
    let _l = bind_0600(&p).unwrap();
    assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(bind_0600(&dir.0.join("x".repeat(200))).is_err());
}

#[test]
fn only_a_stale_socket_is_ever_replaced() {
    let dir = Dir::new();
    // a file that is not a socket stays (N2)
    let file = dir.0.join("file.sock");
    std::fs::write(&file, "data").unwrap();
    assert!(start_error(&file).contains("is not a socket"), "{}", start_error(&file));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "data");
    // a link neither, and not what it points to
    let link = dir.0.join("link.sock");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert!(start_error(&link).contains("is not a socket"));
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    // a socket that someone listens on (the one of dictate-text.socket, which holds no lock) stays (N3)
    let busy = dir.0.join("busy.sock");
    let listener = UnixListener::bind(&busy).unwrap();
    assert!(start_error(&busy).contains("is served already"), "{}", start_error(&busy));
    assert!(UnixStream::connect(&busy).is_ok());
    drop(listener);
    // a socket nobody listens on is stale and replaced
    let server = Running::start(&busy, Options::new(dir.0.join("config.toml"))).unwrap();
    assert_eq!(ask(server.path(), &json!({"cmd": "nope"}))["error"], "unknown request");
}

#[test]
fn at_most_max_connections_are_served_at_a_time() {
    let dir = Dir::new();
    let server = Running::start(&dir.0.join("dictate-text.sock"), Options::new(dir.0.join("config.toml"))).unwrap();
    let open: Vec<UnixStream> = (0..MAX_CONNECTIONS).map(|_| UnixStream::connect(server.path()).unwrap()).collect();
    let one_more = UnixStream::connect(server.path()).unwrap();
    let mut line = String::new();
    BufReader::new(one_more).read_line(&mut line).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), json!({"ok": false, "error": BUSY}));
    // a closed connection gives its place back
    drop(open);
    let started = Instant::now();
    loop {
        let r = ask(server.path(), &json!({"cmd": "nope"}));
        if r["error"] == "unknown request" {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(5), "{r}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_request_line_has_one_deadline_however_its_bytes_arrive() {
    let (client, server) = UnixStream::pair().unwrap();
    let trickle = std::thread::spawn(move || {
        // one byte every 50 ms, never a newline: a reader with a deadline per read would wait forever
        for _ in 0..40 {
            if (&client).write_all(b"x").is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let mut lines = Lines { stream: server, pending: Vec::new() };
    let started = Instant::now();
    assert!(matches!(lines.next(Duration::from_millis(300)), Next::End));
    assert!(started.elapsed() < Duration::from_millis(800), "{:?}", started.elapsed());
    drop(lines);
    trickle.join().unwrap();

    // lines that arrive together come one by one; the last one may lack its newline
    let (mut client, server) = UnixStream::pair().unwrap();
    client.write_all(b"{\"a\":1}\n{\"b\":2}\n{\"c\":3}").unwrap();
    drop(client);
    let mut lines = Lines { stream: server, pending: Vec::new() };
    for want in [&b"{\"a\":1}\n"[..], b"{\"b\":2}\n", b"{\"c\":3}"] {
        match lines.next(Duration::from_secs(1)) {
            Next::Line(l) => assert_eq!(l, want),
            _ => panic!("no line"),
        }
    }
    assert!(matches!(lines.next(Duration::from_secs(1)), Next::End));

    // a line longer than MAX_LINE, with or without its newline, is refused
    for newline in [false, true] {
        let (mut client, server) = UnixStream::pair().unwrap();
        let writer = std::thread::spawn(move || {
            let mut long = vec![b'x'; MAX_LINE + 1];
            if newline {
                long.push(b'\n');
            }
            let _ = client.write_all(&long);
        });
        let mut lines = Lines { stream: server, pending: Vec::new() };
        assert!(matches!(lines.next(Duration::from_secs(5)), Next::TooLong), "newline: {newline}");
        drop(lines);
        writer.join().unwrap();
    }
}

#[test]
fn one_deadline_holds_for_all_attempts_of_a_rewrite() {
    let dir = Dir::new();
    // every attempt is refused after 600 ms with a message that makes the client retry with another thinking setting
    let refusal = json!({"type": "error", "error": {"type": "invalid_request_error", "message": "thinking: this setting is not supported"}});
    let (url, calls) = mock_counted(400, refusal, 600);
    let key = dir.0.join("key");
    std::fs::write(&key, "mock-key").unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    let p = dir.0.join("config.toml");
    std::fs::write(
        &p,
        format!(
            "[ai]\nprovider = \"anthropic\"\nendpoint = \"{url}\"\nmodel = \"claude-mock-deadline\"\napi_key_file = \"{}\"\ntimeout_ms = 1000\n",
            key.display()
        ),
    )
    .unwrap();
    let started = Instant::now();
    let r = handle(br#"{"cmd":"rewrite","mode":"clean","text":"hallo"}"#, &Options::new(p), || None).unwrap();
    let took = started.elapsed();
    assert_eq!(r, json!({"ok": false, "error": "AI timeout, raw text typed"}));
    // the second attempt started, and the answer came at the AI timeout, not after all attempts (3 x 600 ms)
    assert!(calls.load(Ordering::SeqCst) >= 2, "{} calls", calls.load(Ordering::SeqCst));
    assert!(took >= Duration::from_millis(950) && took < Duration::from_millis(1500), "{took:?}");
}
