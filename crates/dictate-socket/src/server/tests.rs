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

//! The server without a program: a handler that answers every request with its `cmd`. What a program does with a line
//! is tested in the program (`dictate-text`'s `server::tests`).

use super::*;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("dictate-socket-server-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        crate::private_dir(&d).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Answers `{"cmd": X}` with `{"ok": true, "cmd": X}`.
struct Echo;

impl Handler for Echo {
    fn handle(&self, line: &[u8], _peer: &dyn Fn() -> Option<UnixStream>) -> Option<Value> {
        let v: Value = serde_json::from_slice(line).ok()?;
        Some(json!({"ok": true, "cmd": v["cmd"]}))
    }
}

fn service(owner: u32) -> Service {
    Service { name: "dictate-test", owner, refused: "refused: test", busy: "busy: test" }
}

fn start(path: &Path) -> std::io::Result<Running> {
    Running::start(path, service(crate::own_uid()), Echo)
}

fn ask(sock: &Path, req: &Value) -> Value {
    let mut s = UnixStream::connect(sock).unwrap();
    writeln!(s, "{req}").unwrap();
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

/// The reply of a server that refuses this client (another uid), or `None` when it closed the connection before the
/// request was written or read: it answers such a client at once and closes without reading, so the write may fail with
/// `BrokenPipe` and the read with `ConnectionReset`. Both count as refused, like the refusal line; any other error fails.
fn ask_refused(sock: &Path, req: &Value) -> Option<Value> {
    let gone = |e: &std::io::Error| matches!(e.kind(), std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset);
    let mut s = UnixStream::connect(sock).unwrap();
    if let Err(e) = writeln!(s, "{req}") {
        assert!(gone(&e), "writing the request failed with {e}");
    }
    let mut line = String::new();
    match BufReader::new(s).read_line(&mut line) {
        Ok(_) => Some(serde_json::from_str(&line).unwrap_or_else(|e| panic!("no reply but {line:?} ({e})"))),
        Err(e) if gone(&e) => None,
        Err(e) => panic!("reading the reply failed with {e}"),
    }
}

fn start_error(path: &Path) -> String {
    match start(path) {
        Ok(_) => panic!("started on {}", path.display()),
        Err(e) => e.to_string(),
    }
}

#[test]
fn the_socket_is_private() {
    let dir = Dir::new("private");
    let server = start(&dir.0.join("t.sock")).unwrap();
    assert_eq!(std::fs::metadata(server.path()).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(ask(server.path(), &json!({"cmd": "x"})), json!({"ok": true, "cmd": "x"}));
    // a second instance on the same path is refused while the first runs
    assert!(start_error(server.path()).contains("another dictate-test is running"));
    // a directory that others may enter is not used (review of block 9a, N1)
    let open = dir.0.join("open");
    std::fs::create_dir(&open).unwrap();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(start_error(&open.join("t.sock")).contains("must be a directory owned by you"));
    assert!(std::fs::read_dir(&open).unwrap().next().is_none(), "nothing left in the refused directory");
}

/// A connection of another uid gets only the refusal; nothing of it is handed to the program.
#[test]
fn a_connection_of_another_user_gets_only_the_refusal() {
    let dir = Dir::new("other");
    let server = Running::start(&dir.0.join("t.sock"), service(crate::own_uid().wrapping_add(1)), Echo).unwrap();
    let got = ask_refused(server.path(), &json!({"cmd": "x"}));
    assert!(got.is_none() || got == Some(json!({"ok": false, "error": "refused: test"})), "{got:?}");
}

#[test]
fn the_socket_has_mode_0600_from_the_start() {
    // without the chmod after bind: the mode comes from the socket itself (review of block 8, N1)
    let dir = Dir::new("mode");
    let p = dir.0.join("s.sock");
    let _l = bind_0600(&p).unwrap();
    assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(bind_0600(&dir.0.join("x".repeat(200))).is_err());
}

#[test]
fn only_a_stale_socket_is_ever_replaced() {
    let dir = Dir::new("stale");
    // a file that is not a socket stays (review of block 8, N2)
    let file = dir.0.join("file.sock");
    std::fs::write(&file, "data").unwrap();
    assert!(start_error(&file).contains("is not a socket"), "{}", start_error(&file));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "data");
    // a link neither, and not what it points to
    let link = dir.0.join("link.sock");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert!(start_error(&link).contains("is not a socket"));
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    // a socket that someone listens on (the one of <name>.socket, which holds no lock) stays (review of block 8, N3)
    let busy = dir.0.join("busy.sock");
    let listener = UnixListener::bind(&busy).unwrap();
    assert!(start_error(&busy).contains("is served already (by dictate-test.socket?)"), "{}", start_error(&busy));
    assert!(UnixStream::connect(&busy).is_ok());
    drop(listener);
    // a socket nobody listens on is stale and replaced
    let server = start(&busy).unwrap();
    assert_eq!(ask(server.path(), &json!({"cmd": "x"}))["ok"], true);
}

#[test]
fn at_most_max_connections_are_served_at_a_time() {
    let dir = Dir::new("slots");
    let server = start(&dir.0.join("t.sock")).unwrap();
    let open: Vec<UnixStream> = (0..MAX_CONNECTIONS).map(|_| UnixStream::connect(server.path()).unwrap()).collect();
    let one_more = UnixStream::connect(server.path()).unwrap();
    let mut line = String::new();
    BufReader::new(one_more).read_line(&mut line).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), json!({"ok": false, "error": "busy: test"}));
    // a closed connection gives its place back
    drop(open);
    let started = Instant::now();
    loop {
        let r = ask(server.path(), &json!({"cmd": "x"}));
        if r["ok"] == true {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(5), "{r}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A program with one urgent request.
struct Urgent;

impl Handler for Urgent {
    fn has_urgent(&self) -> bool {
        true
    }

    fn handle(&self, line: &[u8], peer: &dyn Fn() -> Option<UnixStream>) -> Option<Value> {
        Echo.handle(line, peer)
    }

    fn urgent(&self, line: &[u8]) -> Option<Value> {
        Echo.handle(line, &|| None).filter(|r| r["cmd"] == "stop")
    }
}

/// Security review of PR 111: beyond the limit a place in reserve serves the urgent request and no other; a silent client
/// holds such a place only for a short time, and one of another uid gets the refusal unread.
#[test]
fn an_urgent_request_is_served_beyond_the_limit() {
    let dir = Dir::new("urgent");
    let server = Running::start(&dir.0.join("t.sock"), service(crate::own_uid()), Urgent).unwrap();
    let _open: Vec<UnixStream> = (0..MAX_CONNECTIONS).map(|_| UnixStream::connect(server.path()).unwrap()).collect();
    assert_eq!(ask(server.path(), &json!({"cmd": "stop"})), json!({"ok": true, "cmd": "stop"}));
    assert_eq!(ask(server.path(), &json!({"cmd": "start"})), json!({"ok": false, "error": "busy: test"}));
    let started = Instant::now();
    let _silent: Vec<UnixStream> = (0..RESERVE).map(|_| UnixStream::connect(server.path()).unwrap()).collect();
    // the silent ones hold the reserve: one more hears `busy` (a client that repeats gets its place soon)
    while ask_refused(server.path(), &json!({"cmd": "stop"})).is_none_or(|r| r["ok"] != true) {
        assert!(started.elapsed() < RESERVE_WAIT * 3, "the reserve stays taken");
        std::thread::sleep(Duration::from_millis(50));
    }
    let other = Running::start(&dir.0.join("o.sock"), service(crate::own_uid().wrapping_add(1)), Urgent).unwrap();
    let got = ask_refused(other.path(), &json!({"cmd": "stop"}));
    assert!(got.is_none() || got == Some(json!({"ok": false, "error": "refused: test"})), "{got:?}");
}

/// Beyond the limit the owner hears that the server is busy, another uid only the refusal (review of block 9b-1, V2):
/// the uid is checked before the first byte goes out, as for every connection.
#[test]
fn beyond_the_limit_only_the_owner_hears_busy() {
    let (_client, server) = UnixStream::pair().unwrap();
    assert_eq!(over_limit(&server, &service(crate::own_uid())), Some("busy: test"));
    assert_eq!(over_limit(&server, &service(crate::own_uid().wrapping_add(1))), Some("refused: test"));
}

/// An empty path is refused before anything is created, also the lock file `.lock` in the working directory (review of
/// block 9b-1, V1).
#[test]
fn an_empty_path_is_refused_before_anything_is_created() {
    assert_eq!(start_error(Path::new("")), EMPTY_PATH);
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
