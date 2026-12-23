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
//! why. The settings window's `ai_models` and `ai_test` are forwarded the same way. The socket, the uid check, the
//! choice of the target and the three failures are shared with the other programs ([`crate::tool`], since block 9);
//! this module names them for `dictate-text` ([`TOOL`]) and builds the request lines with `serde_json`, without a type of
//! `dictate-text`.

use crate::tool::CancelFlag;
use crate::tool::Tool;
pub use crate::tool::{request, request_as, Failure, Target};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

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

/// Time on top of the AI timeout before dictation stops waiting for the program. The program ends a rewrite at the AI
/// timeout of the call, for all attempts together, and answers with the timeout error; this covers the socket and the
/// scheduling around it.
pub const GRACE: Duration = Duration::from_secs(2);

/// The name of the socket in `$XDG_RUNTIME_DIR`, where the socket unit `dictate-text.socket` listens.
pub const SOCKET_NAME: &str = "dictate-text.sock";

/// `dictate-text` as dictation reaches it.
pub const TOOL: Tool = Tool {
    name: "dictate-text",
    socket_env: "DICTATE_TEXT_SOCKET",
    socket_name: SOCKET_NAME,
    missing: MISSING,
    not_running: NOT_RUNNING,
    no_answer: NO_ANSWER,
    other_user: OTHER_USER,
    no_runtime_dir: NO_RUNTIME_DIR,
    other_config: OTHER_CONFIG,
};

/// The target of AI rewriting for a daemon that read its configuration from `config` ([`Tool::target`]).
pub fn target(config: Option<&Path>) -> Target {
    TOOL.target(config)
}

/// Where AI rewriting goes ([`Tool::resolve`] of [`TOOL`]).
pub fn resolve(own_socket: Option<OsString>, runtime_dir: Option<OsString>, config: Option<&Path>, default_config: &Path) -> Target {
    TOOL.resolve(own_socket, runtime_dir, config, default_config)
}

/// Text of a failure for the settings window and the `error` reply of a forwarded request.
pub fn message(f: &Failure) -> String {
    TOOL.message(f)
}

/// Text of the `error` event after a dictation whose rewrite failed (the local text is typed). An error answer of the
/// program is already such a text (`AI timeout, raw text typed`, `AI error: ...`).
pub fn event_message(f: &Failure) -> String {
    match f {
        Failure::Answer(m) => m.clone(),
        other => format!("AI rewriting skipped, raw text typed: {}", message(other)),
    }
}

impl Target {
    /// [`rewrite`] through the socket, or the failure without sending anything.
    pub fn rewrite(&self, mode: &str, text: &str, wait: Duration, cancel: Option<&CancelFlag>) -> Result<String, Failure> {
        let mut req = json!({"cmd": "rewrite", "mode": mode, "text": text});
        let r = self.request(&req, wait, cancel);
        if let Some(Value::String(t)) = req.get_mut("text") {
            dictate_guard::wipe(t);
        }
        answer_text(r)
    }
}

/// The `rewrite` request of one dictation session: the answer text, or the failure.
pub fn rewrite(sock: &Path, mode: &str, text: &str, wait: Duration, cancel: Option<&CancelFlag>) -> Result<String, Failure> {
    Target::Socket(sock.to_path_buf()).rewrite(mode, text, wait, cancel)
}

fn answer_text(r: Result<Value, Failure>) -> Result<String, Failure> {
    match r?.get("text").and_then(Value::as_str) {
        Some(t) => Ok(t.to_string()),
        None => Err(Failure::Other("an answer without text".into())),
    }
}

/// How long dictation waits for the answer to a rewrite in `mode`: the AI timeout of the call ([`crate::config::call_timeout_ms`])
/// plus [`GRACE`]. The program holds that timeout as one deadline for all attempts of the call (retries after a refused
/// parameter included) and then answers with the timeout error.
pub fn rewrite_wait(ai: &crate::config::AiCfg, mode: &str) -> Duration {
    Duration::from_millis(crate::config::call_timeout_ms(ai, mode)) + GRACE
}

#[cfg(test)]
mod tests;
