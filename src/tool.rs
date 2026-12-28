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
//! `dictate-text` since block 8 ([`crate::text_tool`]), `dictate-actions` since block 9 ([`crate::actions_tool`]),
//! `dictate-palette` since block 10 ([`crate::palette_tool`]), `dictate-diagnose` since block 11 ([`crate::diagnose_tool`]). One
//! request goes over the socket of the program and its reply comes back; intermediate lines before the reply (the
//! `delta` lines of a streamed answer, the `progress` lines of the diagnosis) can be relayed line by line. Request lines are built with `serde_json`; no type of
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

pub use dictate_socket::client::{Intermediate, Relay};
use serde_json::Value;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

/// Set to end a running exchange with a program (the client hung up, the user cancelled): its connection is closed
pub type CancelFlag = Arc<AtomicBool>;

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
        use dictate_socket::client::{socket_for, Socket, SocketErr};
        // an override is used as given when it is absolute; a relative one would resolve against the working folder of
        // this process (review of block 10c-1, S2)
        match socket_for(own_socket.clone(), None, self.socket_name) {
            Ok(Socket::Own(p)) => return Target::Socket(p),
            Err(SocketErr::RelativeOverride) => return Target::Off(Failure::Other(format!("{} is not an absolute path", self.socket_env))),
            _ => {}
        }
        let Some(config) = config.filter(|c| same_file(c, default_config)) else {
            return Target::Off(Failure::OtherConfig);
        };
        match socket_for(None, runtime_dir, self.socket_name) {
            Ok(Socket::Session(sock)) => Target::Session { sock, config: std::fs::canonicalize(config).unwrap_or_else(|_| config.to_path_buf()) },
            _ => Target::Off(Failure::NoRuntimeDir),
        }
    }
}

impl Target {
    /// [`request`] to the socket, or the failure without sending anything.
    pub fn request(&self, req: &Value, wait: Duration, cancel: Option<&CancelFlag>) -> Result<Value, Failure> {
        self.with_socket(req, |sock, req| request(sock, req, wait, cancel))
    }

    /// [`exchange`] with the socket, or the failure without sending anything.
    pub fn exchange(&self, req: &Value, wait: Duration, cancel: Option<&CancelFlag>, relay: Option<Relay<'_>>) -> Result<Value, Failure> {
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
        relay: Option<Relay<'_>>,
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
/// returns its whole reply object, `ok` true or false with all its fields: [`dictate_socket::client::exchange_as`], which
/// the overlay and the palette panel use as well (review of block 10c-1, S2: one bounded exchange for every client; a
/// reply line is read up to 4 MiB). A reply that says the program reads another configuration file is
/// [`Failure::OtherConfig`].
pub fn exchange_as(sock: &Path, req: &Value, wait: Duration, cancel: Option<&CancelFlag>, own_uid: u32, relay: Option<Relay<'_>>) -> Result<Value, Failure> {
    dictate_socket::client::exchange_as(sock, req, wait, cancel.map(|c| &**c), own_uid, relay).map_err(Failure::from)
}

impl From<dictate_socket::client::ClientErr> for Failure {
    fn from(e: dictate_socket::client::ClientErr) -> Failure {
        use dictate_socket::client::ClientErr as E;
        match e {
            E::Missing => Failure::Missing,
            E::NotRunning => Failure::NotRunning,
            E::NoAnswer => Failure::NoAnswer,
            E::OtherUser => Failure::OtherUser,
            E::OtherConfig => Failure::OtherConfig,
            E::Cancelled => Failure::Cancelled,
            E::Other(m) => Failure::Other(m),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::net::UnixListener;

    const TOOL_FOR_TESTS: Tool = Tool {
        name: "dictate-test",
        socket_env: "DICTATE_TEST_TOOL_SOCKET",
        socket_name: "p.sock",
        missing: "missing",
        not_running: "not running",
        no_answer: "no answer",
        other_user: "other user",
        no_runtime_dir: "no runtime dir",
        other_config: "other config",
    };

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
        let r = exchange_as(&sock, &json!({"cmd": "act_run"}), Duration::from_secs(5), None, own_uid(), Some((Intermediate::Delta, &mut relay)));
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

    /// Review of 10c-1, S2 (3): an override that is not an absolute path is no socket (it would resolve against the working
    /// folder of the daemon); an absolute one is used as given, whatever the configuration file is.
    #[test]
    fn a_relative_override_is_refused() {
        let tool = TOOL_FOR_TESTS;
        let default = Path::new("/home/u/.config/dictate/config.toml");
        let run = Some(OsString::from("/run/user/1000"));
        for rel in ["p.sock", "./p.sock", "../x/p.sock"] {
            let t = tool.resolve(Some(OsString::from(rel)), run.clone(), Some(default), default);
            assert!(matches!(t, Target::Off(Failure::Other(m)) if m.contains("absolute")), "{rel}");
        }
        assert_eq!(tool.resolve(Some(OsString::from("/x/p.sock")), run.clone(), None, default), Target::Socket(PathBuf::from("/x/p.sock")));
        assert_eq!(
            tool.resolve(None, run, Some(default), default),
            Target::Session { sock: PathBuf::from("/run/user/1000/p.sock"), config: default.to_path_buf() }
        );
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
        let r = Target::Socket(sock)
            .exchange_owned(secret_request(), Duration::from_secs(5), None, Some((Intermediate::Delta, &mut |_| true)), |v| after = Some(v.clone()));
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
        let r = target.exchange_owned(secret_request(), Duration::from_secs(5), None, Some((Intermediate::Delta, &mut |_| true)), |v| after = Some(v.clone()));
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
            let r =
                target.exchange_owned(secret_request(), Duration::from_secs(5), None, Some((Intermediate::Delta, &mut |_| true)), |v| after = Some(v.clone()));
            assert_eq!(r, Err(Failure::Missing));
            assert_owned_wiped(&after.expect("then ran"));
        }
        for session in [false, true] {
            let (sock, _dir, t) = program("owned-refused", vec![r#"{"ok":false,"error":"nope"}"#.into()]);
            let target = if session { Target::Session { sock, config: config.clone() } } else { Target::Socket(sock) };
            let mut after = None;
            let r =
                target.exchange_owned(secret_request(), Duration::from_secs(5), None, Some((Intermediate::Delta, &mut |_| true)), |v| after = Some(v.clone()));
            t.join().unwrap();
            // `exchange` hands an answer of the program over as it is; the caller reads `ok`
            assert_eq!(r, Ok(json!({"ok": false, "error": "nope"})));
            assert_owned_wiped(&after.expect("then ran"));
        }
        // a target without a program: nothing is sent, the value is still wiped
        let mut after = None;
        let r = Target::Off(Failure::Missing)
            .exchange_owned(secret_request(), Duration::from_secs(5), None, Some((Intermediate::Delta, &mut |_| true)), |v| after = Some(v.clone()));
        assert_eq!(r, Err(Failure::Missing));
        assert_owned_wiped(&after.expect("then ran"));
        // a panic in the relay
        for session in [false, true] {
            let (sock, _dir, t) = program("owned-panic", vec![r#"{"delta":"a piece"}"#.into(), r#"{"ok":true}"#.into()]);
            let target = if session { Target::Session { sock, config: config.clone() } } else { Target::Socket(sock) };
            let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
            let seen_by_then = seen.clone();
            let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = target.exchange_owned(
                    secret_request(),
                    Duration::from_secs(5),
                    None,
                    Some((Intermediate::Delta, &mut |_| panic!("the relay of a caller panicked"))),
                    move |v| *seen_by_then.lock().unwrap() = Some(v.clone()),
                );
            }));
            let _ = t.join();
            assert!(unwound.is_err());
            assert_owned_wiped(seen.lock().unwrap().as_ref().expect("then ran during the unwind"));
        }
    }
}
