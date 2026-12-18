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

//! Dictation's side of the interface to `dictate-text`, the separate program for AI rewriting (phase 1, block 8 of
//! `PLAN-phase-1-core-split.md`, decision D2; interface `docs/interfaces/text.md`, example lines
//! `docs/interfaces/text.jsonl`). Dictation hands the final text of a session with an AI mode to the program over its
//! socket and types the answer; when the program is missing or fails, the local text is typed and the error event says
//! why. The settings window's `ai_models` and `ai_test` are forwarded the same way. This module builds the request lines
//! with `serde_json` and links no type of `dictate-text`.
//!
//! Three failures are told apart (plan section 2.4): the socket path is missing (not installed or not enabled), the
//! connection is refused or gets no answer in time (installed but not running), the program answers with an error
//! (passed through). Text goes only over the socket, never into an argument, the environment, a file or a log.
//!
//! Text goes only to a program of the same user that reads the same configuration file (review of block 8, S1 and S4):
//! the socket lies in `$XDG_RUNTIME_DIR` (no fallback into a shared directory), the uid of the process behind it is
//! checked before anything is sent ([`check_owner`]), and a daemon that runs with another configuration file than the
//! default one does not rewrite through the program of the session, which reads the default file ([`resolve`]). The
//! default file is computed from the environment of each process, which can differ (a daemon started by hand with
//! another `XDG_CONFIG_HOME`, re-check of block 8, R3): so every request to the program of the session names the
//! daemon's file (`config`), and the program refuses it, before it calls a provider, when it reads another one.

use dictate_ai::CancelFlag;
use serde_json::{json, Value};
use std::ffi::OsString;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Socket missing: the program is not installed, or its socket unit is not enabled.
pub const MISSING: &str =
    "dictate-text is not installed or not enabled (install its units as the README says, then: systemctl --user enable --now dictate-text.socket)";
/// Connection refused: a socket file without a program behind it.
pub const NOT_RUNNING: &str = "dictate-text is installed but not running (systemctl --user restart dictate-text.socket)";
/// Connected, but no answer before the deadline.
pub const NO_ANSWER: &str = "dictate-text is installed but did not answer in time (unit dictate-text.service)";
/// The process behind the socket runs as another user: nothing was sent.
pub const OTHER_USER: &str = "the socket of dictate-text belongs to another user, nothing was sent (check DICTATE_TEXT_SOCKET)";
/// Neither `DICTATE_TEXT_SOCKET` nor `XDG_RUNTIME_DIR` is set: there is no private place for the socket.
pub const NO_RUNTIME_DIR: &str = "dictate-text cannot be reached: XDG_RUNTIME_DIR is not set (start dictate in the user session, or set DICTATE_TEXT_SOCKET)";
/// The daemon runs with `--config FILE`, the program of the session reads the default file.
pub const OTHER_CONFIG: &str = "dictate runs with another configuration file than dictate-text reads (start dictate-text serve --config FILE --socket PATH and set DICTATE_TEXT_SOCKET=PATH for dictate)";

/// Longest reply line that is read (the answer of a rewrite is far shorter).
const MAX_REPLY: usize = 4 << 20;
/// Time on top of the AI timeout before dictation stops waiting for the program. The program ends a rewrite at the AI
/// timeout of the call, for all attempts together, and answers with the timeout error; this covers the socket and the
/// scheduling around it.
pub const GRACE: Duration = Duration::from_secs(2);
/// Longest wait for the program to take a request line.
const WRITE: Duration = Duration::from_secs(5);

/// The name of the socket in `$XDG_RUNTIME_DIR`, where the socket unit `dictate-text.socket` listens.
pub const SOCKET_NAME: &str = "dictate-text.sock";

/// Where dictation sends AI rewriting, or why it does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The socket of an instance that the caller named (`DICTATE_TEXT_SOCKET`)
    Socket(PathBuf),
    /// The program of the session at `sock`; every request names `config`, the daemon's configuration file (canonical
    /// where it exists), and the program refuses it when it reads another file
    Session { sock: PathBuf, config: PathBuf },
    /// Nothing is sent; the local text is typed and the error event names this failure
    Off(Failure),
}

impl Target {
    /// [`request`] to the socket, or the failure without sending anything.
    pub fn request(&self, req: &Value, wait: Duration, cancel: Option<&CancelFlag>) -> Result<Value, Failure> {
        match self {
            Target::Socket(p) => request(p, req, wait, cancel),
            Target::Session { sock, config } => {
                let mut req = req.clone();
                name_config(&mut req, config);
                request(sock, &req, wait, cancel)
            }
            Target::Off(f) => Err(f.clone()),
        }
    }

    /// [`rewrite`] through the socket, or the failure without sending anything.
    pub fn rewrite(&self, mode: &str, text: &str, wait: Duration, cancel: Option<&CancelFlag>) -> Result<String, Failure> {
        match self {
            Target::Socket(p) => rewrite_as(p, mode, text, None, wait, cancel),
            Target::Session { sock, config } => rewrite_as(sock, mode, text, Some(config), wait, cancel),
            Target::Off(f) => Err(f.clone()),
        }
    }
}

/// Puts the field `config` (the daemon's configuration file) into a request object.
fn name_config(req: &mut Value, config: &Path) {
    if let Some(o) = req.as_object_mut() {
        o.insert("config".into(), Value::String(config.to_string_lossy().into_owned()));
    }
}

/// The target of a daemon that read its configuration from `config` (`None`: no file, the configuration lives only in
/// memory), from the environment of this process: see [`resolve`]. The daemon reads it once at start.
pub fn target(config: Option<&Path>) -> Target {
    resolve(std::env::var_os("DICTATE_TEXT_SOCKET"), std::env::var_os("XDG_RUNTIME_DIR"), config, &crate::config::Config::default_path())
}

/// Where AI rewriting goes:
///
/// - `DICTATE_TEXT_SOCKET` set: that socket. The caller points at an instance of its own (for example
///   `dictate-text serve --config FILE --socket PATH`), so the configuration file does not matter.
/// - Otherwise the program of the session at `$XDG_RUNTIME_DIR/dictate-text.sock`, which reads the default configuration
///   file. A daemon with another file ([`OTHER_CONFIG`]) or without a file does not use it: its provider, endpoint and
///   modes could differ, and the text would go to a provider that another file chose. Since both sides compute the
///   default file from their own environment, the requests name the daemon's file and the program checks it as well
///   ([`Target::Session`]).
/// - Without an absolute `XDG_RUNTIME_DIR` there is no private place for the socket ([`NO_RUNTIME_DIR`]); a shared
///   directory such as `/tmp` is never used.
pub fn resolve(own_socket: Option<OsString>, runtime_dir: Option<OsString>, config: Option<&Path>, default_config: &Path) -> Target {
    if let Some(p) = own_socket.filter(|p| !p.is_empty()) {
        return Target::Socket(PathBuf::from(p));
    }
    let Some(config) = config.filter(|c| same_file(c, default_config)) else {
        return Target::Off(Failure::OtherConfig);
    };
    match runtime_dir.map(PathBuf::from).filter(|d| d.is_absolute()) {
        Some(dir) => Target::Session { sock: dir.join(SOCKET_NAME), config: std::fs::canonicalize(config).unwrap_or_else(|_| config.to_path_buf()) },
        None => Target::Off(Failure::NoRuntimeDir),
    }
}

/// The same path, or two paths of the same existing file.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// The process behind the socket must run as the same user as dictation; otherwise nothing is sent to it.
pub fn check_owner(peer_uid: u32, own_uid: u32) -> Result<(), Failure> {
    if peer_uid == own_uid {
        Ok(())
    } else {
        Err(Failure::OtherUser)
    }
}

/// The uid of the process that serves the connection (`SO_PEERCRED`).
fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for writing and `len` is the size of `cred`
    let rc = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &mut len) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(cred.uid)
}

/// Why a request did not give an answer of the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// [`MISSING`]
    Missing,
    /// [`NOT_RUNNING`]
    NotRunning,
    /// [`NO_ANSWER`]
    NoAnswer,
    /// [`OTHER_USER`]
    OtherUser,
    /// [`NO_RUNTIME_DIR`]
    NoRuntimeDir,
    /// [`OTHER_CONFIG`]
    OtherConfig,
    /// The program answered with an error (its text, passed through)
    Answer(String),
    /// The caller cancelled (the connection is closed, the program cancels its call)
    Cancelled,
    /// Anything else on the socket (a local error, no text of the request)
    Other(String),
}

impl Failure {
    /// Text for the settings window and the `error` reply of a forwarded request.
    pub fn message(&self) -> String {
        match self {
            Failure::Missing => MISSING.into(),
            Failure::NotRunning => NOT_RUNNING.into(),
            Failure::NoAnswer => NO_ANSWER.into(),
            Failure::OtherUser => OTHER_USER.into(),
            Failure::NoRuntimeDir => NO_RUNTIME_DIR.into(),
            Failure::OtherConfig => OTHER_CONFIG.into(),
            Failure::Answer(m) => m.clone(),
            Failure::Cancelled => "cancelled".into(),
            Failure::Other(m) => format!("dictate-text: {m}"),
        }
    }

    /// Text of the `error` event after a dictation whose rewrite failed (the local text is typed). An error answer of the
    /// program is already such a text (`AI timeout, raw text typed`, `AI error: ...`).
    pub fn event_message(&self) -> String {
        match self {
            Failure::Answer(m) => m.clone(),
            other => format!("AI rewriting skipped, raw text typed: {}", other.message()),
        }
    }
}

/// Sends one request line to the program at `sock` and returns its reply object (`ok` true). Sends only to a process of
/// the same user ([`check_owner`]). Waits at most `wait` for the answer and gives up at once when `cancel` is set.
pub fn request(sock: &Path, req: &Value, wait: Duration, cancel: Option<&CancelFlag>) -> Result<Value, Failure> {
    // SAFETY: getuid has no preconditions
    request_as(sock, req, wait, cancel, unsafe { libc::getuid() })
}

/// [`request`] to a program that must run as `own_uid` (tests pass another uid than their own to see the refusal).
pub fn request_as(sock: &Path, req: &Value, wait: Duration, cancel: Option<&CancelFlag>, own_uid: u32) -> Result<Value, Failure> {
    let mut stream = match UnixStream::connect(sock) {
        Ok(s) => s,
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(Failure::Missing),
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => return Err(Failure::NotRunning),
        Err(e) => return Err(Failure::Other(e.to_string())),
    };
    let peer = peer_uid(&stream).map_err(|e| Failure::Other(format!("no peer credentials: {e}")))?;
    check_owner(peer, own_uid)?;
    stream.set_write_timeout(Some(WRITE)).map_err(|e| Failure::Other(e.to_string()))?;
    let mut line = req.to_string();
    line.push('\n');
    let sent = stream.write_all(line.as_bytes());
    dictate_guard::wipe(&mut line);
    sent.map_err(|e| Failure::Other(e.to_string()))?;
    let reply = read_reply(&mut stream, wait, cancel)?;
    let mut v: Value = serde_json::from_slice(&reply).map_err(|_| Failure::Other("the answer is not a JSON line".into()))?;
    if v.get("ok") == Some(&Value::Bool(true)) {
        if let Some(o) = v.as_object_mut() {
            o.remove("ok");
        }
        return Ok(v);
    }
    // the program reads another configuration file than the one the request names: nothing went to a provider
    if v.get("other_config") == Some(&Value::Bool(true)) {
        return Err(Failure::OtherConfig);
    }
    match v.get("error").and_then(Value::as_str) {
        Some(m) => Err(Failure::Answer(m.to_string())),
        None => Err(Failure::Other("an answer without ok and without error".into())),
    }
}

/// Reads one line; polls in short steps so that a cancel takes effect at once (dropping the stream closes the
/// connection, and the program cancels the provider call when it sees the hang-up).
fn read_reply(stream: &mut UnixStream, wait: Duration, cancel: Option<&CancelFlag>) -> Result<Vec<u8>, Failure> {
    let deadline = Instant::now() + wait;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(Failure::Cancelled);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Failure::NoAnswer);
        }
        let _ = stream.set_read_timeout(Some(left.min(Duration::from_millis(50))));
        match stream.read(&mut chunk) {
            Ok(0) => return Err(Failure::Other("the connection closed without an answer".into())),
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(end) = buf.iter().position(|&b| b == b'\n') {
                    buf.truncate(end);
                    return Ok(buf);
                }
                if buf.len() > MAX_REPLY {
                    return Err(Failure::Other("the answer is too long".into()));
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            Err(e) => return Err(Failure::Other(e.to_string())),
        }
    }
}

/// The `rewrite` request of one dictation session: the answer text, or the failure.
pub fn rewrite(sock: &Path, mode: &str, text: &str, wait: Duration, cancel: Option<&CancelFlag>) -> Result<String, Failure> {
    rewrite_as(sock, mode, text, None, wait, cancel)
}

/// [`rewrite`], naming the daemon's configuration file `config` when the target is the program of the session.
fn rewrite_as(sock: &Path, mode: &str, text: &str, config: Option<&Path>, wait: Duration, cancel: Option<&CancelFlag>) -> Result<String, Failure> {
    let mut req = json!({"cmd": "rewrite", "mode": mode, "text": text});
    if let Some(c) = config {
        name_config(&mut req, c);
    }
    let r = request(sock, &req, wait, cancel);
    if let Some(Value::String(t)) = req.get_mut("text") {
        dictate_guard::wipe(t);
    }
    match r?.get("text").and_then(Value::as_str) {
        Some(t) => Ok(t.to_string()),
        None => Err(Failure::Other("an answer without text".into())),
    }
}

/// How long dictation waits for the answer to a rewrite in `mode`: the AI timeout of the call ([`dictate_ai::call_timeout_ms`])
/// plus [`GRACE`]. The program holds that timeout as one deadline for all attempts of the call (retries after a refused
/// parameter included) and then answers with the timeout error.
pub fn rewrite_wait(ai: &dictate_ai::AiCfg, mode: &str) -> Duration {
    Duration::from_millis(dictate_ai::call_timeout_ms(ai, mode)) + GRACE
}

#[cfg(test)]
mod tests;
