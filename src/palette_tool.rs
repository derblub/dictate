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

//! Dictation's side of the interface to `dictate-palette`, the separate program of the command palette (phase 1, block 10
//! of `PLAN-phase-1-core-split.md`, decision D1; interface `docs/interfaces/palette.md`, example lines
//! `docs/interfaces/palette.jsonl`). During the transition release the dictation socket still accepts the five `pal_*`
//! requests of the overlay and the settings window and forwards them ([`crate::tool`]); if the client hangs up, the
//! connection to the program is closed and the program cancels its call. When the program is missing or fails, the reply
//! names the failure in fixed words.
//!
//! Input and context (window titles) travel only over the socket. The request is built here as a `Value` with each string
//! in a block of exactly its size, handed over to the call and wiped as a whole when the call is over, on every way out
//! ([`crate::tool::Target::exchange_owned`]). Nothing of it reaches a log.

use crate::tool::Tool;
use dictate_protocol::Request;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// Socket missing: the program is not installed, or its socket unit is not enabled (plan section 2.4).
pub const MISSING: &str = "the command palette moved to the separate program dictate-palette; install it to use it (install its units as the README says, then: systemctl --user enable --now dictate-palette.socket)";
/// Connection refused: a socket file without a program behind it.
pub const NOT_RUNNING: &str = "dictate-palette is installed but not running (systemctl --user restart dictate-palette.socket)";
/// Connected, but no answer before the deadline.
pub const NO_ANSWER: &str = "dictate-palette is installed but did not answer in time (unit dictate-palette.service)";
/// The process behind the socket runs as another user: nothing was sent.
pub const OTHER_USER: &str = "the socket of dictate-palette belongs to another user, nothing was sent (check DICTATE_PALETTE_SOCKET)";
/// Neither `DICTATE_PALETTE_SOCKET` nor `XDG_RUNTIME_DIR` is set: there is no private place for the socket.
pub const NO_RUNTIME_DIR: &str =
    "dictate-palette cannot be reached: XDG_RUNTIME_DIR is not set (start dictate in the user session, or set DICTATE_PALETTE_SOCKET)";
/// The daemon runs with `--config FILE`, the program of the session reads the default file.
pub const OTHER_CONFIG: &str = "dictate runs with another configuration file than dictate-palette reads (start dictate-palette serve --config FILE --socket PATH and set DICTATE_PALETTE_SOCKET=PATH for dictate)";

/// The name of the socket in `$XDG_RUNTIME_DIR`, where the socket unit `dictate-palette.socket` listens.
pub const SOCKET_NAME: &str = "dictate-palette.sock";

/// `dictate-palette` as dictation reaches it.
pub const TOOL: Tool = Tool {
    name: "dictate-palette",
    socket_env: "DICTATE_PALETTE_SOCKET",
    socket_name: SOCKET_NAME,
    missing: MISSING,
    not_running: NOT_RUNNING,
    no_answer: NO_ANSWER,
    other_user: OTHER_USER,
    no_runtime_dir: NO_RUNTIME_DIR,
    other_config: OTHER_CONFIG,
};

/// Time on top of the AI timeout of the palette before dictation stops waiting for the program; the program ends a call at
/// `palette.timeout_ms` and answers with the timeout error.
pub const GRACE: Duration = Duration::from_secs(2);

/// How long dictation waits for the reply to `pal_ask`: the upper bound of `palette.timeout_ms` plus [`GRACE`]. The program
/// reads the configuration file for each request and holds the timeout of the moment itself, which can be another one than
/// the daemon's (an instance named by `DICTATE_PALETTE_SOCKET` reads its own file); the client can always hang up, which
/// cancels the call at once.
pub const ASK_WAIT: Duration = Duration::from_millis(crate::config::PALETTE_TIMEOUT_RANGE.1 + GRACE.as_millis() as u64);

/// How long dictation waits for the reply to the other `pal_*` requests, which call no provider (the first one reads the
/// programs and projects from the disk).
pub const WAIT: Duration = Duration::from_secs(10);

/// How long dictation waits for the reply to `req`.
pub fn wait_for(req: &Request) -> Duration {
    if matches!(req, Request::PalAsk { .. }) {
        ASK_WAIT
    } else {
        WAIT
    }
}

/// The request as the program reads it (`docs/interfaces/palette.md`), or `None` for a request that is no `pal_*`. The
/// strings are copies of exactly their size (no growing buffer that frees a prefix of the input unwiped); the context,
/// which is JSON text in the request, becomes the object it is. The caller wipes the value ([`crate::tool::Wiped`]).
pub fn request_value(req: &Request) -> Option<Value> {
    Some(match req {
        Request::PalResolve { input, context, env } | Request::PalAsk { input, context, env } => {
            let mut m = Map::new();
            m.insert("cmd".into(), json!(if matches!(req, Request::PalAsk { .. }) { "pal_ask" } else { "pal_resolve" }));
            m.insert("input".into(), Value::String(input.as_str().to_owned()));
            if let Some(c) = context {
                // checked as an object when the request was read; on a failure here the request is not forwarded
                m.insert("context".into(), serde_json::from_str::<Value>(c.as_str()).ok().filter(Value::is_object)?);
            }
            for (key, _, value) in env.fields() {
                if let Some(v) = value {
                    m.insert(key.into(), Value::String(v.to_owned()));
                }
            }
            Value::Object(m)
        }
        Request::PalChosen { intent, target_id } => json!({"cmd": "pal_chosen", "intent": intent.as_str(), "target_id": target_id.as_str()}),
        Request::PalSourcesRefresh => json!({"cmd": "pal_sources_refresh"}),
        Request::PalFrecencyClear => json!({"cmd": "pal_frecency_clear"}),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dictate_guard::SecretText;
    use dictate_protocol::SessionEnv;

    /// The value is what `Request::to_line` would have sent: the same fields, the same texts
    #[test]
    fn the_request_value_is_the_line_of_the_request() {
        let env =
            SessionEnv { path: Some("/bin:/usr/bin".into()), desktop: Some("niri".into()), data_dirs: None, data_home: Some("/home/u/.local/share".into()) };
        let context = r#"{"windows":[{"id":1,"title":"a \"quoted\" title ä"}],"focus":1}"#;
        for req in [
            Request::PalResolve { input: SecretText::new("open mail ß".into()), context: Some(SecretText::new(context.into())), env: env.clone() },
            Request::PalAsk { input: SecretText::new("ask \"x\"".into()), context: None, env: SessionEnv::default() },
            Request::PalResolve { input: SecretText::new(String::new()), context: None, env },
            Request::PalChosen { intent: "launch_app".into(), target_id: " /home/git/a b ".into() },
            Request::PalSourcesRefresh,
            Request::PalFrecencyClear,
        ] {
            let from_line: Value = serde_json::from_str(&req.to_line()).unwrap();
            assert_eq!(request_value(&req).unwrap(), from_line, "{}", req.to_line().chars().take(60).collect::<String>());
        }
        assert!(request_value(&Request::ActClear).is_none(), "only the pal_* requests");
        assert!(request_value(&Request::Reload).is_none());
    }

    #[test]
    fn the_wait_covers_the_longest_timeout_of_the_palette() {
        assert_eq!(wait_for(&Request::PalSourcesRefresh), WAIT);
        let ask = Request::PalAsk { input: SecretText::new("x".into()), context: None, env: SessionEnv::default() };
        assert_eq!(wait_for(&ask), ASK_WAIT);
        assert_eq!(ASK_WAIT, Duration::from_secs(62), "the upper bound of palette.timeout_ms (60 s) and the grace of 2 s");
    }

    #[test]
    fn a_context_that_is_not_an_object_is_not_forwarded() {
        let req = Request::PalResolve { input: SecretText::new("x".into()), context: Some(SecretText::new("[1]".into())), env: SessionEnv::default() };
        assert!(request_value(&req).is_none());
    }

    #[test]
    fn the_messages_name_the_program_and_its_unit() {
        for m in [MISSING, NOT_RUNNING, NO_ANSWER, OTHER_USER, NO_RUNTIME_DIR, OTHER_CONFIG] {
            assert!(m.contains("dictate-palette"), "{m}");
        }
        assert!(MISSING.contains("dictate-palette.socket") && NOT_RUNNING.contains("dictate-palette.socket"));
        assert_eq!(TOOL.socket_env, "DICTATE_PALETTE_SOCKET");
        assert_eq!(TOOL.socket_name, SOCKET_NAME);
    }
}
