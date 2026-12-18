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

use dictate_ai::CancelFlag;
use serde_json::{json, Value};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Socket missing: the program is not installed, or its socket unit is not enabled.
pub const MISSING: &str = "dictate-text is not installed or not enabled (package dictate-text, unit dictate-text.socket)";
/// Connection refused: a socket file without a program behind it.
pub const NOT_RUNNING: &str = "dictate-text is installed but not running (unit dictate-text.socket)";
/// Connected, but no answer before the deadline.
pub const NO_ANSWER: &str = "dictate-text is installed but did not answer in time (unit dictate-text.service)";

/// Longest reply line that is read (the answer of a rewrite is far shorter).
const MAX_REPLY: usize = 4 << 20;
/// Time on top of the AI timeout before dictation stops waiting for the program, which enforces the timeout itself.
pub const GRACE: Duration = Duration::from_secs(2);

/// Socket of `dictate-text`: `DICTATE_TEXT_SOCKET` if set, else `$XDG_RUNTIME_DIR/dictate-text.sock` (the socket unit
/// listens there). The daemon reads it once at start; its tests pass their own path.
pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("DICTATE_TEXT_SOCKET").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("dictate-text.sock")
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

/// Sends one request line to the program at `sock` and returns its reply object (`ok` true). Waits at most `wait` for the
/// answer and gives up at once when `cancel` is set.
pub fn request(sock: &Path, req: &Value, wait: Duration, cancel: Option<&CancelFlag>) -> Result<Value, Failure> {
    let mut stream = match UnixStream::connect(sock) {
        Ok(s) => s,
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(Failure::Missing),
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => return Err(Failure::NotRunning),
        Err(e) => return Err(Failure::Other(e.to_string())),
    };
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
    let mut req = json!({"cmd": "rewrite", "mode": mode, "text": text});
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
/// plus [`GRACE`]; the program enforces the timeout and answers with the timeout error.
pub fn rewrite_wait(ai: &dictate_ai::AiCfg, mode: &str) -> Duration {
    Duration::from_millis(dictate_ai::call_timeout_ms(ai, mode)) + GRACE
}

#[cfg(test)]
mod tests;
