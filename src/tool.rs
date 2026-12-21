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

//! Dictation's side of the interface to its separate programs (phase 1 of `PLAN-phase-1-core-split.md`, section 2.4):
//! `dictate-text` since block 8 ([`crate::text_tool`]), `dictate-actions` since block 9 ([`crate::actions_tool`]). One
//! request goes over the socket of the program and its reply comes back; intermediate lines before the reply (the
//! `delta` lines of a streamed answer) can be relayed line by line. Request lines are built with `serde_json`; no type of
//! a program is linked.
//!
//! Three failures are told apart (plan section 2.4): the socket path is missing (not installed or not enabled), the
//! connection is refused or gets no answer in time (installed but not running), the program answers with an error
//! (passed through). Each program names them in its own words ([`Tool`]). Text goes only over the socket, never into an
//! argument, the environment, a file or a log.
//!
//! Text goes only to a program of the same user that reads the same configuration file (review of block 8, S1 and S4):
//! the socket lies in `$XDG_RUNTIME_DIR` (no fallback into a shared directory), the uid of the process behind it is
//! checked before anything is sent ([`crate::protocol::peer::check`]), and a daemon that runs with another configuration
//! file than the default one does not use the program of the session, which reads the default file ([`Tool::resolve`]).
//! The default file is computed from the environment of each process, which can differ (re-check of block 8, R3): so
//! every request to the program of the session names the daemon's file (`config`), and the program refuses it, before
//! it does anything, when it reads another one.

use dictate_ai::CancelFlag;
use serde_json::Value;
use std::ffi::OsString;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Longest reply line that is read (an answer of a provider is far shorter).
const MAX_REPLY: usize = 4 << 20;
/// Longest wait for the program to take a request line.
const WRITE: Duration = Duration::from_secs(5);

/// A separate program as dictation reaches it: its socket and the texts of the failures.
#[derive(Debug)]
pub struct Tool {
    /// Program name, as in `dictate-text`
    pub name: &'static str,
    /// The variable that names an instance of the caller's own, as `DICTATE_TEXT_SOCKET`
    pub socket_env: &'static str,
    /// The name of the socket in `$XDG_RUNTIME_DIR`, where the socket unit of the program listens
    pub socket_name: &'static str,
    /// [`Failure::Missing`]
    pub missing: &'static str,
    /// [`Failure::NotRunning`]
    pub not_running: &'static str,
    /// [`Failure::NoAnswer`]
    pub no_answer: &'static str,
    /// [`Failure::OtherUser`]
    pub other_user: &'static str,
    /// [`Failure::NoRuntimeDir`]
    pub no_runtime_dir: &'static str,
    /// [`Failure::OtherConfig`]
    pub other_config: &'static str,
}

/// Where dictation sends the requests of a program, or why it does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The socket of an instance that the caller named (the program's variable, as `DICTATE_TEXT_SOCKET`)
    Socket(PathBuf),
    /// The program of the session at `sock`; every request names `config`, the daemon's configuration file (canonical
    /// where it exists), and the program refuses it when it reads another file
    Session { sock: PathBuf, config: PathBuf },
    /// Nothing is sent; the caller names this failure
    Off(Failure),
}

/// Why a request did not give an answer of the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The socket is missing: the program is not installed, or its socket unit is not enabled
    Missing,
    /// Connection refused: a socket file without a program behind it
    NotRunning,
    /// Connected, but no answer before the deadline
    NoAnswer,
    /// The process behind the socket runs as another user: nothing was sent
    OtherUser,
    /// Neither the program's variable nor `XDG_RUNTIME_DIR` is set: there is no private place for the socket
    NoRuntimeDir,
    /// The daemon runs with `--config FILE`, the program of the session reads the default file
    OtherConfig,
    /// The program answered with an error (its text, passed through)
    Answer(String),
    /// The caller cancelled (the connection is closed, the program cancels its call)
    Cancelled,
    /// Anything else on the socket (a local error, no text of the request)
    Other(String),
}

impl Tool {
    /// Text of `f` for the settings window, the overlay and the `error` reply of a forwarded request.
    pub fn message(&self, f: &Failure) -> String {
        match f {
            Failure::Missing => self.missing.into(),
            Failure::NotRunning => self.not_running.into(),
            Failure::NoAnswer => self.no_answer.into(),
            Failure::OtherUser => self.other_user.into(),
            Failure::NoRuntimeDir => self.no_runtime_dir.into(),
            Failure::OtherConfig => self.other_config.into(),
            Failure::Answer(m) => m.clone(),
            Failure::Cancelled => "cancelled".into(),
            Failure::Other(m) => format!("{}: {m}", self.name),
        }
    }

    /// The target of a daemon that read its configuration from `config` (`None`: no file, the configuration lives only
    /// in memory), from the environment of this process: see [`Tool::resolve`]. The daemon reads it once at start.
    pub fn target(&self, config: Option<&Path>) -> Target {
        self.resolve(std::env::var_os(self.socket_env), std::env::var_os("XDG_RUNTIME_DIR"), config, &crate::config::Config::default_path())
    }

    /// Where the requests of this program go:
    ///
    /// - The program's variable set (as `DICTATE_TEXT_SOCKET`): that socket. The caller points at an instance of its
    ///   own (for example `dictate-text serve --config FILE --socket PATH`), so the configuration file does not matter.
    /// - Otherwise the program of the session at `$XDG_RUNTIME_DIR/<socket_name>`, which reads the default configuration
    ///   file. A daemon with another file ([`Failure::OtherConfig`]) or without a file does not use it: its provider,
    ///   endpoint and switches could differ, and the text would go where another file chose. Since both sides compute
    ///   the default file from their own environment, the requests name the daemon's file and the program checks it as
    ///   well ([`Target::Session`]).
    /// - Without an absolute `XDG_RUNTIME_DIR` there is no private place for the socket ([`Failure::NoRuntimeDir`]); a
    ///   shared directory such as `/tmp` is never used.
    pub fn resolve(&self, own_socket: Option<OsString>, runtime_dir: Option<OsString>, config: Option<&Path>, default_config: &Path) -> Target {
        if let Some(p) = own_socket.filter(|p| !p.is_empty()) {
            return Target::Socket(PathBuf::from(p));
        }
        let Some(config) = config.filter(|c| same_file(c, default_config)) else {
            return Target::Off(Failure::OtherConfig);
        };
        match runtime_dir.map(PathBuf::from).filter(|d| d.is_absolute()) {
            Some(dir) => Target::Session { sock: dir.join(self.socket_name), config: std::fs::canonicalize(config).unwrap_or_else(|_| config.to_path_buf()) },
            None => Target::Off(Failure::NoRuntimeDir),
        }
    }
}

impl Target {
    /// [`request`] to the socket, or the failure without sending anything.
    pub fn request(&self, req: &Value, wait: Duration, cancel: Option<&CancelFlag>) -> Result<Value, Failure> {
        self.with_socket(req, |sock, req| request(sock, req, wait, cancel))
    }

    /// [`exchange`] with the socket, or the failure without sending anything.
    pub fn exchange(&self, req: &Value, wait: Duration, cancel: Option<&CancelFlag>, relay: Option<&mut dyn FnMut(&str) -> bool>) -> Result<Value, Failure> {
        self.with_socket(req, |sock, req| exchange_as(sock, req, wait, cancel, crate::protocol::peer::own_uid(), relay))
    }

    /// [`Target::exchange`] of a request that the caller hands over: `value` is wiped as a whole ([`Wiped`], every string at
    /// any depth) when the call ends, whatever way it ends (a reply, any [`Failure`], an early return, a panic in `relay`),
    /// on **every** path: the request of a caller that named its own socket ([`Target::Socket`]) is sent as it is and is
    /// wiped here; the request for the program of the session is sent from a copy that is wiped as well (review of block
    /// 10a, N1: the callers wiped only the text, and not on every path). `then` sees `value` after the wipe (the tests look
    /// at it there; nothing else does).
    pub fn exchange_owned(
        &self,
        value: Value,
        wait: Duration,
        cancel: Option<&CancelFlag>,
        relay: Option<&mut dyn FnMut(&str) -> bool>,
        then: impl FnOnce(&Value),
    ) -> Result<Value, Failure> {
        let owned = Wiped::new(value, then);
        self.exchange(&owned.value, wait, cancel, relay)
    }

    /// Runs `f` with the socket and the request, which names the daemon's file for the program of the session.
    fn with_socket(&self, req: &Value, f: impl FnOnce(&Path, &Value) -> Result<Value, Failure>) -> Result<Value, Failure> {
        self.with_socket_then(req, f, |_| {})
    }

    /// [`Target::with_socket`], and `then` sees the copy of the request that went to the program of the session when the
    /// copy has been wiped, on the way out of the call by any path (the tests look at it there; nothing else does).
    ///
    /// The copy is wiped as a whole ([`dictate_socket::panel::wipe_value`]), every string in it at any depth: a program
    /// takes whatever fields its requests have, and not only `text` (block 10a: `pal_resolve` and `pal_ask` carry the
    /// typed `input` and the `context` with window titles). A field that a later request adds is covered without a change
    /// here. A drop guard ([`Wiped`]) does it, so it holds for every way out: a reply, any [`Failure`], an early return
    /// with `?` that a later change adds, and a panic in `f`. The request of a caller that named its own socket
    /// ([`Target::Socket`]) is the caller's; it wipes it.
    fn with_socket_then(&self, req: &Value, f: impl FnOnce(&Path, &Value) -> Result<Value, Failure>, then: impl FnOnce(&Value)) -> Result<Value, Failure> {
        match self {
            Target::Socket(p) => f(p, req),
            Target::Session { sock, config } => {
                let mut copy = Wiped::new(req.clone(), then);
                name_config(&mut copy.value, config);
                f(sock, &copy.value)
            }
            Target::Off(f) => Err(f.clone()),
        }
    }
}

/// A request that is wiped when it drops, whatever way the call ends; `then` sees it after the wipe.
pub struct Wiped<F: FnOnce(&Value)> {
    pub value: Value,
    then: Option<F>,
}

impl<F: FnOnce(&Value)> Wiped<F> {
    pub fn new(value: Value, then: F) -> Wiped<F> {
        Wiped { value, then: Some(then) }
    }
}

impl<F: FnOnce(&Value)> Drop for Wiped<F> {
    fn drop(&mut self) {
        dictate_socket::panel::wipe_value(&mut self.value);
        if let Some(then) = self.then.take() {
            then(&self.value);
        }
    }
}

/// Puts the field `config` (the daemon's configuration file) into a request object.
pub fn name_config(req: &mut Value, config: &Path) {
    if let Some(o) = req.as_object_mut() {
        o.insert("config".into(), Value::String(config.to_string_lossy().into_owned()));
    }
}

/// The same path, or two paths of the same existing file.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// Sends one request line to the program at `sock` and returns its answer (`ok` true) without `ok`; an error answer is
/// [`Failure::Answer`] with its text. Sends only to a process of the same user ([`crate::protocol::peer::check`]). Waits
/// at most `wait` for the answer and gives up at once when `cancel` is set.
pub fn request(sock: &Path, req: &Value, wait: Duration, cancel: Option<&CancelFlag>) -> Result<Value, Failure> {
    request_as(sock, req, wait, cancel, crate::protocol::peer::own_uid())
}

/// [`request`] to a program that must run as `own_uid` (tests pass another uid than their own to see the refusal).
pub fn request_as(sock: &Path, req: &Value, wait: Duration, cancel: Option<&CancelFlag>, own_uid: u32) -> Result<Value, Failure> {
    let mut v = exchange_as(sock, req, wait, cancel, own_uid, None)?;
    if v.get("ok") == Some(&Value::Bool(true)) {
        if let Some(o) = v.as_object_mut() {
            o.remove("ok");
        }
        return Ok(v);
    }
    match v.get("error").and_then(Value::as_str) {
        Some(m) => Err(Failure::Answer(m.to_string())),
        None => Err(Failure::Other("an answer without ok and without error".into())),
    }
}

/// Sends one request line to the program at `sock` (a process of the user `own_uid`, checked before anything is sent) and
/// returns its whole reply object, `ok` true or false with all its fields. With `relay`, the `delta` lines of a streamed
/// answer before the reply (objects whose only key is `delta`, with a string) go to `relay` one by one as they come, in
/// the form `{"delta":"…"}`; any other line without `ok` is an error, so the program cannot put lines of another shape
/// (such as events) into the stream of a client. When `relay` returns `false` (the client is gone), the connection is
/// closed and the program cancels its call. Without `relay`, the first line is the reply. A reply that says the program reads another configuration file is [`Failure::OtherConfig`]. Waits at most
/// `wait` for the reply and gives up at once when `cancel` is set. The lines read are wiped after use.
pub fn exchange_as(
    sock: &Path,
    req: &Value,
    wait: Duration,
    cancel: Option<&CancelFlag>,
    own_uid: u32,
    mut relay: Option<&mut dyn FnMut(&str) -> bool>,
) -> Result<Value, Failure> {
    let mut stream = match UnixStream::connect(sock) {
        Ok(s) => s,
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(Failure::Missing),
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => return Err(Failure::NotRunning),
        Err(e) => return Err(Failure::Other(e.to_string())),
    };
    // the process behind the socket must run as the same user as dictation; otherwise nothing is sent to it
    match crate::protocol::peer::check(&stream, own_uid) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::PermissionDenied => return Err(Failure::OtherUser),
        Err(e) => return Err(Failure::Other(format!("no peer credentials: {e}"))),
    }
    stream.set_write_timeout(Some(WRITE)).map_err(|e| Failure::Other(e.to_string()))?;
    // the one copy of the request line, sized exactly, wiped when it drops (every way out of this function)
    let line = RequestLine::new(req);
    stream.write_all(line.bytes()).map_err(|e| Failure::Other(e.to_string()))?;
    let mut reader = Lines { stream, buf: Vec::new(), deadline: Instant::now() + wait };
    loop {
        let mut raw = reader.next(cancel)?;
        let parsed = serde_json::from_slice::<Value>(&raw);
        let v = match parsed {
            Ok(v) => v,
            Err(_) => {
                dictate_guard::wipe_bytes(&mut raw);
                return Err(Failure::Other("the answer is not a JSON line".into()));
            }
        };
        let intermediate = v.is_object() && v.get("ok").is_none();
        match relay.as_mut() {
            Some(relay) if intermediate => {
                dictate_guard::wipe_bytes(&mut raw);
                let Some(mut delta) = delta_of(v) else {
                    return Err(Failure::Other("the program sent a line that is neither a delta nor a reply".into()));
                };
                // written anew: exactly the one key, whatever spacing the program used
                let mut text = serde_json::json!({ "delta": delta }).to_string();
                dictate_guard::wipe(&mut delta);
                let alive = relay(&text);
                dictate_guard::wipe(&mut text);
                if !alive {
                    return Err(Failure::Cancelled);
                }
            }
            _ => {
                dictate_guard::wipe_bytes(&mut raw);
                // the program reads another configuration file than the one the request names: nothing was done
                if v.get("other_config") == Some(&Value::Bool(true)) {
                    return Err(Failure::OtherConfig);
                }
                return Ok(v);
            }
        }
    }
}

/// The request line (the request as JSON and a newline) in one buffer that never grows while it is written, and is wiped
/// when it drops (review of 10a, S3). `Value::to_string` starts with an empty `String` and doubles it while serde writes,
/// so each growth freed the old block with a prefix of the request (`input`, window titles) unwiped, and `push('\n')`
/// could reallocate once more. Here the size is counted first, so exactly one block ever holds the request.
struct RequestLine(Vec<u8>);

#[cfg(test)]
thread_local! {
    /// How many request lines this thread has built (tests only): proves that `exchange_as` sends through `RequestLine`
    /// and not through a growing `String` (review of 10a, re-check R1)
    static LINES_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl RequestLine {
    fn new(req: &Value) -> RequestLine {
        #[cfg(test)]
        LINES_BUILT.with(|n| n.set(n.get() + 1));
        let mut buf = Vec::with_capacity(request_line_len(req));
        RequestLine::write_into(&mut buf, req);
        RequestLine(buf)
    }

    /// Writes the line into `buf`, which holds `request_line_len(req)` bytes of capacity already: no reallocation
    fn write_into(buf: &mut Vec<u8>, req: &Value) {
        // a `Value` always serialises: its keys are strings
        let _ = serde_json::to_writer(&mut *buf, req);
        buf.push(b'\n');
    }

    fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for RequestLine {
    fn drop(&mut self) {
        dictate_guard::wipe_bytes(&mut self.0);
    }
}

/// Bytes of the request line: the JSON of `req` counted without storing it, plus the newline.
fn request_line_len(req: &Value) -> usize {
    struct Count(usize);
    impl Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut n = Count(0);
    let _ = serde_json::to_writer(&mut n, req);
    n.0 + 1
}

/// The text of a `delta` line: an object whose only key is `delta`, with a string. Anything else gives `None` (and is
/// wiped as far as it holds text in `delta`).
fn delta_of(v: Value) -> Option<String> {
    let Value::Object(mut m) = v else { return None };
    let d = m.remove("delta");
    match d {
        Some(Value::String(t)) if m.is_empty() => Some(t),
        Some(Value::String(mut t)) => {
            dictate_guard::wipe(&mut t);
            None
        }
        _ => None,
    }
}

/// The reply lines of one request: one deadline for all of them; polls in short steps so that a cancel takes effect at
/// once (dropping the stream closes the connection, and the program cancels its call when it sees the hang-up).
struct Lines {
    stream: UnixStream,
    buf: Vec<u8>,
    deadline: Instant,
}

impl Lines {
    fn next(&mut self, cancel: Option<&CancelFlag>) -> Result<Vec<u8>, Failure> {
        let mut chunk = vec![0u8; 8192];
        let r = loop {
            if let Some(end) = self.buf.iter().position(|&b| b == b'\n') {
                let line = self.buf[..end].to_vec();
                let rest = self.buf[end + 1..].to_vec();
                dictate_guard::wipe_bytes(&mut self.buf);
                self.buf = rest;
                break Ok(line);
            }
            if self.buf.len() > MAX_REPLY {
                break Err(Failure::Other("the answer is too long".into()));
            }
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                break Err(Failure::Cancelled);
            }
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break Err(Failure::NoAnswer);
            }
            let _ = self.stream.set_read_timeout(Some(left.min(Duration::from_millis(50))));
            match self.stream.read(&mut chunk) {
                Ok(0) => break Err(Failure::Other("the connection closed without an answer".into())),
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(e) => break Err(Failure::Other(e.to_string())),
            }
        };
        dictate_guard::wipe_bytes(&mut chunk);
        r
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        dictate_guard::wipe_bytes(&mut self.buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::net::UnixListener;

    /// A private directory of a test (mode 0700), removed with everything in it when the guard drops, also when the
    /// test fails or panics (phase 1, block 9c).
    struct PrivateDir(PathBuf);

    impl Drop for PrivateDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A program that reads one request and writes `lines`, then closes (its thread returns the request line it read); in a private directory of its own, which goes
    /// when the returned guard drops.
    fn program(tag: &str, lines: Vec<String>) -> (PathBuf, PrivateDir, std::thread::JoinHandle<String>) {
        let dir = std::env::temp_dir().join(format!("dictate-tool-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let guard = PrivateDir(dir.clone());
        let sock = dir.join("p.sock");
        let l = UnixListener::bind(&sock).unwrap();
        let t = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut req = String::new();
            BufReader::new(s.try_clone().unwrap()).read_line(&mut req).unwrap();
            for line in lines {
                if writeln!(&s, "{line}").is_err() {
                    break;
                }
            }
            // the request line as the program received it, for the tests that compare it
            req
        });
        (sock, guard, t)
    }

    fn relayed(tag: &str, lines: &[&str]) -> (Result<Value, Failure>, Vec<String>) {
        let (sock, _dir, t) = program(tag, lines.iter().map(|l| l.to_string()).collect());
        let mut got = Vec::new();
        let mut relay = |l: &str| {
            got.push(l.to_string());
            true
        };
        let r = exchange_as(&sock, &json!({"cmd": "act_run"}), Duration::from_secs(5), None, own_uid(), Some(&mut relay));
        t.join().unwrap();
        (r, got)
    }

    fn own_uid() -> u32 {
        crate::protocol::peer::own_uid()
    }

    /// Only `{"delta": "…"}` lines reach the client before the reply, written anew; a line of any other shape without
    /// `ok` (an event, a delta with more keys or another type) ends the exchange with an error and is not relayed.
    #[test]
    fn only_delta_lines_are_relayed() {
        let (r, got) = relayed("ok", &[r#"{ "delta" : "Hal" }"#, r#"{"delta":"lo"}"#, r#"{"ok":true,"text":"Hallo"}"#]);
        assert_eq!(r, Ok(json!({"ok": true, "text": "Hallo"})));
        assert_eq!(got, [r#"{"delta":"Hal"}"#, r#"{"delta":"lo"}"#]);
        for (tag, bad) in
            [("event", r#"{"event":"state","state":"idle"}"#), ("extra", r#"{"delta":"x","event":"final"}"#), ("number", r#"{"delta":5}"#), ("empty", r#"{}"#)]
        {
            let (r, got) = relayed(tag, &[r#"{"delta":"a"}"#, bad, r#"{"ok":true,"text":"a"}"#]);
            assert!(matches!(r, Err(Failure::Other(_))), "{tag}: {r:?}");
            assert_eq!(got, [r#"{"delta":"a"}"#], "{tag}");
        }
    }

    /// The request of a program of the session is sent from a copy, and the copy is wiped as a whole afterwards (block
    /// 10a): `pal_resolve` and `pal_ask` carry the typed `input` and the `context` (window titles) outside of `text`, and
    /// strings in arrays and objects at any depth count as well. `then` sees the copy after the call.
    #[test]
    fn the_copy_of_a_forwarded_request_is_wiped_in_every_field() {
        let (sock, _dir, t) = program("wipe-all", vec![r#"{"ok":true}"#.into()]);
        let target = Target::Session { sock, config: PathBuf::from("/tmp/dictate-config.toml") };
        let req = json!({
            "cmd": "pal_resolve",
            "input": "open my tax return",
            "context": {
                "windows": [{"id": 4, "title": "Tax return 2026 - Firefox", "app_id": "firefox"}],
                "workspaces": [{"id": 1, "name": "private mail"}],
                "focused": {"title": "secret.txt - Editor", "nested": {"deep": ["very deep string"]}}
            },
            "text": "selected words",
            "limit": 5,
            "flag": true,
            "none": null
        });
        let mut after = None;
        let r = target.with_socket_then(
            &req,
            |sock, sent| {
                // the program gets everything unchanged, and the daemon's file besides
                assert_eq!(sent["input"], "open my tax return");
                assert_eq!(sent["context"]["windows"][0]["title"], "Tax return 2026 - Firefox");
                assert_eq!(sent["context"]["focused"]["nested"]["deep"][0], "very deep string");
                assert_eq!(sent["config"], "/tmp/dictate-config.toml");
                request(sock, sent, Duration::from_secs(5), None)
            },
            |copy| after = Some(copy.clone()),
        );
        t.join().unwrap();
        assert_eq!(r, Ok(json!({})));
        // every string is gone, the numbers, booleans, null and the names of the keys stay
        assert_eq!(
            after.unwrap(),
            json!({
                "cmd": "",
                "input": "",
                "context": {
                    "windows": [{"id": 4, "title": "", "app_id": ""}],
                    "workspaces": [{"id": 1, "name": ""}],
                    "focused": {"title": "", "nested": {"deep": [""]}}
                },
                "text": "",
                "limit": 5,
                "flag": true,
                "none": null,
                "config": ""
            })
        );
        // the caller's own request is not touched: the copy was wiped, not the original
        assert_eq!(req["input"], "open my tax return");
    }

    /// The request line is written into one buffer of exactly the needed size: capacity and address are the same before
    /// and after the write, so no earlier block with a prefix of the request was freed unwiped (review of 10a, S3).
    #[test]
    fn the_request_line_is_written_without_reallocation() {
        let req = json!({"cmd": "pal_resolve", "input": "x".repeat(12000), "context": {"windows": (0..200).map(|i| json!({"id": i, "title": format!("window title number {i}")})).collect::<Vec<_>>()}});
        let expected = {
            let mut s = req.to_string();
            s.push('\n');
            s
        };
        let n = request_line_len(&req);
        assert_eq!(n, expected.len());
        assert!(n > 16 << 10, "big enough that a growing String would have reallocated several times");
        let mut buf = Vec::with_capacity(n);
        let (cap, ptr) = (buf.capacity(), buf.as_ptr());
        RequestLine::write_into(&mut buf, &req);
        assert_eq!(buf, expected.as_bytes());
        assert_eq!((buf.capacity(), buf.as_ptr()), (cap, ptr), "the write reallocated");
        // the type itself: the buffer has exactly the size of the line
        let line = RequestLine::new(&req);
        assert_eq!((line.bytes().len(), line.0.capacity()), (n, n));
    }

    /// `exchange_as` sends the request through `RequestLine`: exactly one line is built per call, and the program receives
    /// the bytes of the request and a newline, compared with what it read. A revert to `req.to_string()` builds none and fails here, not only in clippy
    /// as dead code (review of 10a, re-check R1).
    #[test]
    fn exchange_as_sends_the_request_through_the_sized_line() {
        let (sock, _dir, t) = program("sized-line", vec![r#"{"ok":true}"#.to_string()]);
        let before = LINES_BUILT.with(|n| n.get());
        let req = json!({"cmd": "pal_ask", "input": "x".repeat(20000)});
        let r = exchange_as(&sock, &req, Duration::from_secs(5), None, own_uid(), None);
        let received = t.join().unwrap();
        assert!(r.is_ok());
        // the bytes that arrive are the request and a newline, as `serde_json` writes them (review of 10b-1, F6)
        assert_eq!(received, serde_json::to_string(&req).unwrap() + "\n");
        assert_eq!(LINES_BUILT.with(|n| n.get()) - before, 1, "exchange_as did not build its line with RequestLine");
    }

    /// A request that goes to the program of the session, with strings at several depths
    fn secret_request() -> Value {
        json!({"cmd": "pal_ask", "input": "open my tax return", "context": {"windows": [{"id": 4, "title": "Tax return 2026"}]}, "text": "selected words"})
    }

    /// The copy as `then` saw it after the wipe: every string empty, the rest as it was
    fn assert_wiped(after: &Value) {
        assert_eq!(
            after,
            &json!({"cmd": "", "input": "", "context": {"windows": [{"id": 4, "title": ""}]}, "text": "", "config": ""}),
            "the copy must hold no string after the call"
        );
    }

    /// The wipe does not depend on how the call ends (review of 10a, S2): a missing socket, an `ok: false` answer and a
    /// panic in the call each leave a wiped copy.
    #[test]
    fn the_copy_is_wiped_when_the_call_fails() {
        let config = PathBuf::from("/tmp/dictate-config.toml");
        // no program behind the socket: `Failure::Missing`
        let dir = PrivateDir(std::env::temp_dir().join(format!("dictate-tool-test-{}-missing", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir.0);
        std::fs::DirBuilder::new().mode(0o700).create(&dir.0).unwrap();
        let target = Target::Session { sock: dir.0.join("none.sock"), config: config.clone() };
        let mut after = None;
        let r = target.with_socket_then(&secret_request(), |sock, sent| request(sock, sent, Duration::from_secs(5), None), |c| after = Some(c.clone()));
        assert_eq!(r, Err(Failure::Missing));
        assert_wiped(&after.expect("then ran"));

        // the program answers `ok: false`: `Failure::Answer`
        let (sock, _dir, t) = program("wipe-refused", vec![r#"{"ok":false,"error":"nope"}"#.into()]);
        let target = Target::Session { sock, config: config.clone() };
        let mut after = None;
        let r = target.with_socket_then(&secret_request(), |sock, sent| request(sock, sent, Duration::from_secs(5), None), |c| after = Some(c.clone()));
        t.join().unwrap();
        assert_eq!(r, Err(Failure::Answer("nope".into())));
        assert_wiped(&after.expect("then ran"));

        // a panic in the call (for example in a relay closure) unwinds past the caller: the guard still wipes
        let target = Target::Session { sock: dir.0.join("none.sock"), config };
        let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
        let seen_by_then = seen.clone();
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = target.with_socket_then(
                &secret_request(),
                |_, sent| {
                    assert_eq!(sent["input"], "open my tax return");
                    panic!("the relay of a caller panicked")
                },
                move |c| *seen_by_then.lock().unwrap() = Some(c.clone()),
            );
        }));
        assert!(unwound.is_err());
        assert_wiped(seen.lock().unwrap().as_ref().expect("then ran during the unwind"));
    }

    /// A refused target sends nothing, so there is no copy and nothing to wipe.
    #[test]
    fn a_target_without_a_program_sends_and_copies_nothing() {
        let target = Target::Off(Failure::Missing);
        let mut called = false;
        let r = target.with_socket_then(&json!({"input": "x"}), |_, _| Ok(json!({})), |_| called = true);
        assert_eq!(r, Err(Failure::Missing));
        assert!(!called);
    }

    /// The caller's own request after `exchange_owned`, as its `then` saw it: every string empty (no `config`: only the
    /// copy for the program of the session carries it)
    fn assert_owned_wiped(after: &Value) {
        assert_eq!(
            after,
            &json!({"cmd": "", "input": "", "context": {"windows": [{"id": 4, "title": ""}]}, "text": ""}),
            "the caller's request must hold no string after the call"
        );
    }

    /// Review of 10a, N1: a caller that hands its request to `exchange_owned` has it wiped on every path. On the path of a
    /// caller's own socket (`Target::Socket`) the program receives the caller's value itself, and nothing else wiped it
    /// before; read after the call, it holds no string.
    #[test]
    fn the_callers_request_is_wiped_on_the_path_of_its_own_socket() {
        let (sock, _dir, t) = program("owned-socket", vec![r#"{"ok":true,"text":"fine"}"#.into()]);
        let mut after = None;
        let r = Target::Socket(sock).exchange_owned(secret_request(), Duration::from_secs(5), None, Some(&mut |_| true), |v| after = Some(v.clone()));
        let received = t.join().unwrap();
        assert_eq!(r.unwrap()["text"], "fine");
        // the program got the request itself, unchanged and without `config`
        assert_eq!(received, serde_json::to_string(&secret_request()).unwrap() + "\n");
        assert_owned_wiped(&after.expect("then ran"));
    }

    /// The same on the path of the program of the session: the copy that goes out carries `config` and is wiped, and the
    /// caller's value is wiped as well (the copy was all that was wiped before).
    #[test]
    fn the_callers_request_is_wiped_on_the_path_of_the_session() {
        let (sock, _dir, t) = program("owned-session", vec![r#"{"ok":true,"text":"fine"}"#.into()]);
        let target = Target::Session { sock, config: PathBuf::from("/tmp/dictate-config.toml") };
        let mut after = None;
        let r = target.exchange_owned(secret_request(), Duration::from_secs(5), None, Some(&mut |_| true), |v| after = Some(v.clone()));
        let received: Value = serde_json::from_str(t.join().unwrap().trim()).unwrap();
        assert!(r.is_ok());
        assert_eq!(received["config"], "/tmp/dictate-config.toml");
        assert_eq!(received["input"], "open my tax return");
        assert_owned_wiped(&after.expect("then ran"));
    }

    /// And on the ways out that are not a success: a missing program, an `ok: false` answer, a target that sends nothing, and
    /// a panic in the relay of a caller (a streamed line arrives, the relay panics, the guard still wipes).
    #[test]
    fn the_callers_request_is_wiped_when_the_call_does_not_succeed() {
        let config = PathBuf::from("/tmp/dictate-config.toml");
        let dir = PrivateDir(std::env::temp_dir().join(format!("dictate-tool-test-{}-owned", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir.0);
        std::fs::DirBuilder::new().mode(0o700).create(&dir.0).unwrap();
        for target in [Target::Socket(dir.0.join("none.sock")), Target::Session { sock: dir.0.join("none.sock"), config: config.clone() }] {
            let mut after = None;
            let r = target.exchange_owned(secret_request(), Duration::from_secs(5), None, Some(&mut |_| true), |v| after = Some(v.clone()));
            assert_eq!(r, Err(Failure::Missing));
            assert_owned_wiped(&after.expect("then ran"));
        }
        for session in [false, true] {
            let (sock, _dir, t) = program("owned-refused", vec![r#"{"ok":false,"error":"nope"}"#.into()]);
            let target = if session { Target::Session { sock, config: config.clone() } } else { Target::Socket(sock) };
            let mut after = None;
            let r = target.exchange_owned(secret_request(), Duration::from_secs(5), None, Some(&mut |_| true), |v| after = Some(v.clone()));
            t.join().unwrap();
            // `exchange` hands an answer of the program over as it is; the caller reads `ok`
            assert_eq!(r, Ok(json!({"ok": false, "error": "nope"})));
            assert_owned_wiped(&after.expect("then ran"));
        }
        // a target without a program: nothing is sent, the value is still wiped
        let mut after = None;
        let r = Target::Off(Failure::Missing).exchange_owned(secret_request(), Duration::from_secs(5), None, Some(&mut |_| true), |v| after = Some(v.clone()));
        assert_eq!(r, Err(Failure::Missing));
        assert_owned_wiped(&after.expect("then ran"));
        // a panic in the relay
        for session in [false, true] {
            let (sock, _dir, t) = program("owned-panic", vec![r#"{"delta":"a piece"}"#.into(), r#"{"ok":true}"#.into()]);
            let target = if session { Target::Session { sock, config: config.clone() } } else { Target::Socket(sock) };
            let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
            let seen_by_then = seen.clone();
            let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ =
                    target.exchange_owned(secret_request(), Duration::from_secs(5), None, Some(&mut |_| panic!("the relay of a caller panicked")), move |v| {
                        *seen_by_then.lock().unwrap() = Some(v.clone())
                    });
            }));
            let _ = t.join();
            assert!(unwound.is_err());
            assert_owned_wiped(seen.lock().unwrap().as_ref().expect("then ran during the unwind"));
        }
    }

    /// A program that answers its first connection with `chunks` of bytes, in the order given, and keeps the connection open
    /// until the daemon's side hangs up (at most `hold`). Writes that fail (the daemon hung up) end it quietly.
    fn raw_program(tag: &str, chunks: Vec<Vec<u8>>, hold: Duration) -> (PathBuf, PrivateDir, std::thread::JoinHandle<()>) {
        let dir = std::env::temp_dir().join(format!("dictate-tool-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let guard = PrivateDir(dir.clone());
        let sock = dir.join("p.sock");
        let l = UnixListener::bind(&sock).unwrap();
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut req = String::new();
            BufReader::new(s.try_clone().unwrap()).read_line(&mut req).unwrap();
            for c in chunks {
                if s.write_all(&c).is_err() {
                    return;
                }
            }
            // keep the connection open: only the hang-up of the other side (or `hold`) ends it
            let _ = s.set_read_timeout(Some(hold));
            let mut sink = [0u8; 16];
            let _ = std::io::Read::read(&mut s, &mut sink);
        });
        (sock, guard, t)
    }

    /// Review of 10b-2, S2: a reply that grows without a newline is cut at `MAX_REPLY`, long before the deadline, and not
    /// buffered until a newline or the deadline arrives (a program that is compromised or broken must not make the daemon
    /// hold gigabytes). The check is per line: one line over the limit fails, however it ends, and many short `delta` lines
    /// that together exceed it do not.
    #[test]
    fn a_reply_over_the_limit_is_cut_and_never_buffered_without_a_bound() {
        // the bytes go out in blocks, so the reader is at the limit long before the writer is done
        let block = vec![b'a'; 64 * 1024];
        let mut chunks: Vec<Vec<u8>> = vec![block; MAX_REPLY / (64 * 1024) + 1];
        chunks.push(vec![b'a'; 1]);
        let (sock, _dir, t) = raw_program("reply-no-newline", chunks, Duration::from_secs(20));
        let started = Instant::now();
        // a deadline of 20 s: the answer must come from the limit
        let r = exchange_as(&sock, &json!({"cmd": "pal_resolve"}), Duration::from_secs(20), None, own_uid(), None);
        assert_eq!(r, Err(Failure::Other("the answer is too long".into())));
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        t.join().unwrap();

        // one line over the limit that ends with a newline fails as well (the newline arrives after the limit)
        let mut long = vec![b'a'; MAX_REPLY + 64 * 1024];
        long.push(b'\n');
        let (sock, _dir, t) = raw_program("reply-long-line", vec![long], Duration::from_secs(20));
        let r = exchange_as(&sock, &json!({"cmd": "pal_resolve"}), Duration::from_secs(20), None, own_uid(), None);
        assert_eq!(r, Err(Failure::Other("the answer is too long".into())));
        t.join().unwrap();

        // short `delta` lines over the limit together are fine: the limit is per line
        let line = format!("{{\"delta\":\"{}\"}}\n", "d".repeat(1000));
        let n = MAX_REPLY / line.len() + 8;
        let mut lines = vec![line.as_bytes().repeat(n)];
        lines.push(b"{\"ok\":true}\n".to_vec());
        let (sock, _dir, t) = raw_program("reply-many-deltas", lines, Duration::from_millis(200));
        let mut relayed = 0usize;
        let mut relay = |_: &str| {
            relayed += 1;
            true
        };
        let r = exchange_as(&sock, &json!({"cmd": "act_run"}), Duration::from_secs(20), None, own_uid(), Some(&mut relay));
        assert_eq!(r, Ok(json!({"ok": true})));
        assert_eq!(relayed, n);
        t.join().unwrap();
    }
}
