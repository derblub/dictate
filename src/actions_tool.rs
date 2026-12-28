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

//! Dictation's side of the interface to `dictate-actions`, the separate program of the text actions (phase 1, block 9 of
//! `PLAN-phase-1-core-split.md`, decision D1; interface `docs/interfaces/actions.md`, example lines
//! `docs/interfaces/actions.jsonl`). During the transition release the dictation socket still accepts the five `act_*`
//! requests of the overlay and the command palette and forwards them line by line ([`crate::tool`]), the `delta` lines
//! of a streamed answer included; if the client hangs up, the connection to the program is closed and the program
//! cancels its call. When the program is missing or fails, the reply names the failure in fixed words.

use crate::tool::Tool;
use dictate_protocol::{Request, Source};
use serde_json::{json, Value};
use std::time::Duration;

/// Socket missing: the program is not installed, or its socket unit is not enabled (plan section 2.4).
pub const MISSING: &str = "text actions moved to the separate program dictate-actions; install it to use them (install its units as the README says, then: systemctl --user enable --now dictate-actions.socket)";
/// Connection refused: a socket file without a program behind it.
pub const NOT_RUNNING: &str = "dictate-actions is installed but not running (systemctl --user restart dictate-actions.socket)";
/// Connected, but no answer before the deadline.
pub const NO_ANSWER: &str = "dictate-actions is installed but did not answer in time (unit dictate-actions.service)";
/// The process behind the socket runs as another user: nothing was sent.
pub const OTHER_USER: &str = "the socket of dictate-actions belongs to another user, nothing was sent (check DICTATE_ACTIONS_SOCKET)";
/// Neither `DICTATE_ACTIONS_SOCKET` nor `XDG_RUNTIME_DIR` is set: there is no private place for the socket.
pub const NO_RUNTIME_DIR: &str =
    "dictate-actions cannot be reached: XDG_RUNTIME_DIR is not set (start dictate in the user session, or set DICTATE_ACTIONS_SOCKET)";
/// The daemon runs with `--config FILE`, the program of the session reads the default file.
pub const OTHER_CONFIG: &str = "dictate runs with another configuration file than dictate-actions reads (start dictate-actions serve --config FILE --socket PATH and set DICTATE_ACTIONS_SOCKET=PATH for dictate)";

/// The name of the socket in `$XDG_RUNTIME_DIR`, where the socket unit `dictate-actions.socket` listens.
pub const SOCKET_NAME: &str = "dictate-actions.sock";

/// `dictate-actions` as dictation reaches it.
pub const TOOL: Tool = Tool {
    name: "dictate-actions",
    socket_env: "DICTATE_ACTIONS_SOCKET",
    socket_name: SOCKET_NAME,
    missing: MISSING,
    not_running: NOT_RUNNING,
    no_answer: NO_ANSWER,
    other_user: OTHER_USER,
    no_runtime_dir: NO_RUNTIME_DIR,
    other_config: OTHER_CONFIG,
};

/// Time on top of the AI timeout of the text actions before dictation stops waiting for the program; the program ends a
/// call at `actions.timeout_ms` and answers with the timeout error.
pub const GRACE: Duration = Duration::from_secs(2);

/// How long dictation waits for the reply to `act_run`: the upper bound of `actions.timeout_ms` plus [`GRACE`]. The
/// program reads the configuration file for each request and holds the timeout of the moment itself, which can be
/// another one than the daemon's (an instance named by `DICTATE_ACTIONS_SOCKET` reads its own file); the client can
/// always hang up, which cancels the call at once.
pub const RUN_WAIT: Duration = Duration::from_millis(crate::config::ACTIONS_MAX_TIMEOUT_MS + GRACE.as_millis() as u64);

/// How long dictation waits for the reply to the other `act_*` requests, which call no provider.
pub const WAIT: Duration = Duration::from_secs(10);

/// The request as the program reads it (`docs/interfaces/actions.md`), or `None` for a request that is no `act_*`. The
/// text is a copy of exactly its size (block 10b-2: no growing buffer that frees a prefix of the selection unwiped); the
/// caller wipes the value as a whole ([`crate::tool::Target::exchange_owned`]).
pub fn request_value(req: &Request) -> Option<Value> {
    Some(match req {
        Request::ActGrab { text, app, source } => {
            let mut v = json!({"cmd": "act_grab", "text": text.as_str()});
            if let Some(a) = app {
                v["app"] = json!(a);
            }
            if *source != Source::Selection {
                v["source"] = json!(source.as_str());
            }
            v
        }
        Request::ActRun { id, action } => json!({"cmd": "act_run", "id": id, "action": action}),
        Request::ActCancel { id } => json!({"cmd": "act_cancel", "id": id}),
        Request::ActResult { id } => json!({"cmd": "act_result", "id": id}),
        Request::ActClear => json!({"cmd": "act_clear"}),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dictate_guard::SecretText;

    /// The value is what `Request::to_line` would have sent
    #[test]
    fn the_request_value_is_the_line_of_the_request() {
        for req in [
            Request::ActGrab { text: SecretText::new("a \"selected\" ß text".into()), app: None, source: Source::Selection },
            Request::ActGrab { text: SecretText::new("x".into()), app: Some("kitty".into()), source: Source::Clipboard },
            Request::ActGrab { text: SecretText::new("q".into()), app: None, source: Source::Question },
            Request::ActRun { id: "7".into(), action: "fix".into() },
            Request::ActCancel { id: "7".into() },
            Request::ActResult { id: "7".into() },
            Request::ActClear,
        ] {
            let from_line: Value = serde_json::from_str(&req.to_line()).unwrap();
            assert_eq!(request_value(&req).unwrap(), from_line);
        }
        assert!(request_value(&Request::Reload).is_none());
        assert!(request_value(&Request::PalSourcesRefresh).is_none());
    }
}
