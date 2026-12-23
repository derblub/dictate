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

//! Dictation's side of the Linux diagnosis: the client of the separate program `dictate-diagnose` (phase 1, block 11 of
//! `PLAN-phase-1-core-split.md`; interface `docs/interfaces/diagnose.md`, example lines `docs/interfaces/diagnose.jsonl`).
//! During the transition release the dictation socket still accepts the ten `diag_*` requests of the overlay and forwards
//! them ([`crate::tool`]); if the client hangs up, the connection to the program is closed and the program cancels its work.
//! When the program is missing or fails, the reply names the failure in fixed words.
//!
//! The daemon holds no session, no report and no probe. A request and the lines that come back may name units, containers
//! and the user's own words (`symptom`): they travel only over the socket, the forwarded copies are wiped after use, and
//! nothing of them reaches a log.

use crate::tool::Tool;
use dictate_protocol::Request;
use dictate_socket::client::Intermediate;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// Socket missing: the program is not installed, or its socket unit is not enabled (plan section 2.4).
pub const MISSING: &str = "the Linux diagnosis moved to the separate program dictate-diagnose; install it to use it (install its units as the README says, then: systemctl --user enable --now dictate-diagnose.socket)";
/// Connection refused: a socket file without a program behind it.
pub const NOT_RUNNING: &str = "dictate-diagnose is installed but not running (systemctl --user restart dictate-diagnose.socket)";
/// Connected, but no answer before the deadline.
pub const NO_ANSWER: &str = "dictate-diagnose is installed but did not answer in time (unit dictate-diagnose.service)";
/// The process behind the socket runs as another user: nothing was sent.
pub const OTHER_USER: &str = "the socket of dictate-diagnose belongs to another user, nothing was sent (check DICTATE_DIAGNOSE_SOCKET)";
/// Neither `DICTATE_DIAGNOSE_SOCKET` nor `XDG_RUNTIME_DIR` is set: there is no private place for the socket.
pub const NO_RUNTIME_DIR: &str =
    "dictate-diagnose cannot be reached: XDG_RUNTIME_DIR is not set (start dictate in the user session, or set DICTATE_DIAGNOSE_SOCKET)";
/// The daemon runs with `--config FILE`, the program of the session reads the default file.
pub const OTHER_CONFIG: &str = "dictate runs with another configuration file than dictate-diagnose reads (start dictate-diagnose serve --config FILE --socket PATH and set DICTATE_DIAGNOSE_SOCKET=PATH for dictate)";

/// The name of the socket in `$XDG_RUNTIME_DIR`, where the socket unit `dictate-diagnose.socket` listens.
pub const SOCKET_NAME: &str = "dictate-diagnose.sock";

/// `dictate-diagnose` as dictation reaches it.
pub const TOOL: Tool = Tool {
    name: "dictate-diagnose",
    socket_env: "DICTATE_DIAGNOSE_SOCKET",
    socket_name: SOCKET_NAME,
    missing: MISSING,
    not_running: NOT_RUNNING,
    no_answer: NO_ANSWER,
    other_user: OTHER_USER,
    no_runtime_dir: NO_RUNTIME_DIR,
    other_config: OTHER_CONFIG,
};

/// Time on top of the longest work of the program before dictation stops waiting for it.
pub const GRACE: Duration = Duration::from_secs(2);

/// How long dictation waits for the reply to a request that runs probes: longer than the panel of the overlay waits (40 s,
/// `COLLECT_TIMEOUT` in `crates/dictate-ui/src/diag_panel.rs`), so the panel's own deadline ends first and cancels the work.
/// `tests/daemon_diagnose.rs` compares the three waits with those of the panel.
pub const PROBE_WAIT: Duration = Duration::from_secs(40 + GRACE.as_secs());

/// How long dictation waits for the reply to `diag_send`: longer than the panel (330 s, `SEND_TIMEOUT`), which itself waits
/// longer than the upper bound of `diagnose.timeout_ms`. The program holds the time limit of the moment itself.
pub const SEND_WAIT: Duration = Duration::from_secs(330 + GRACE.as_secs());

/// How long dictation waits for the reply to the other requests, which run no probe and call no provider: longer than the
/// panel (15 s, `CALL_TIMEOUT`).
pub const WAIT: Duration = Duration::from_secs(15 + GRACE.as_secs());

/// How long dictation waits for the reply to `req`.
pub fn wait_for(req: &Request) -> Duration {
    match req {
        Request::DiagCollect { .. } | Request::DiagCheck { .. } | Request::DiagUnits | Request::DiagBootHint => PROBE_WAIT,
        Request::DiagSend { .. } => SEND_WAIT,
        _ => WAIT,
    }
}

/// The lines that may come before the reply to `req`: progress for the two requests that report it, none for the others.
pub fn lines_of(req: &Request) -> Option<Intermediate> {
    matches!(req, Request::DiagCollect { .. } | Request::DiagCheck { .. }).then_some(Intermediate::Progress)
}

/// The request as the program reads it (`docs/interfaces/diagnose.md`), or `None` for a request that is no `diag_*`. The
/// caller hands the value to the call, which wipes it ([`crate::tool::Wiped`]).
pub fn request_value(req: &Request) -> Option<Value> {
    fn put(m: &mut Map<String, Value>, key: &str, v: &Option<String>) {
        if let Some(v) = v {
            m.insert(key.into(), Value::String(v.clone()));
        }
    }
    let mut m = Map::new();
    let cmd = match req {
        Request::DiagPlan { profile, unit, container } => {
            put(&mut m, "profile", profile);
            put(&mut m, "unit", unit);
            put(&mut m, "container", container);
            "diag_plan"
        }
        Request::DiagUnits => "diag_units",
        Request::DiagCollect { profile, unit, container, skip } => {
            m.insert("profile".into(), json!(profile));
            put(&mut m, "unit", unit);
            put(&mut m, "container", container);
            if !skip.is_empty() {
                m.insert("skip".into(), json!(skip));
            }
            "diag_collect"
        }
        Request::DiagPreview { id, deselected, symptom } => {
            m.insert("id".into(), json!(id));
            if let Some(d) = deselected {
                m.insert("deselected".into(), json!(d));
            }
            if let Some(s) = symptom {
                m.insert("symptom".into(), Value::String(s.as_str().to_owned()));
            }
            "diag_preview"
        }
        Request::DiagCheck { id, checks, network } => {
            m.insert("id".into(), json!(id));
            m.insert("checks".into(), json!(checks));
            m.insert("network".into(), json!(network));
            "diag_check"
        }
        Request::DiagSend { id, preview } => {
            m.insert("id".into(), json!(id));
            m.insert("preview".into(), json!(preview));
            "diag_send"
        }
        Request::DiagCopy { id } => {
            m.insert("id".into(), json!(id));
            "diag_copy"
        }
        Request::DiagCancel { id } => {
            m.insert("id".into(), json!(id));
            "diag_cancel"
        }
        Request::DiagClear => "diag_clear",
        Request::DiagBootHint => "diag_boot_hint",
        _ => return None,
    };
    m.insert("cmd".into(), json!(cmd));
    Some(Value::Object(m))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dictate_guard::SecretText;

    fn all() -> Vec<Request> {
        use Request::*;
        vec![
            DiagPlan { profile: None, unit: None, container: None },
            DiagPlan { profile: Some("unit".into()), unit: Some("docker".into()), container: Some("web".into()) },
            DiagUnits,
            DiagCollect { profile: "now".into(), unit: None, container: None, skip: vec![] },
            DiagCollect { profile: "docker".into(), unit: Some("a".into()), container: Some("web".into()), skip: vec![1, 3] },
            DiagPreview { id: "3".into(), deselected: None, symptom: None },
            DiagPreview { id: "3".into(), deselected: Some(vec!["S2".into()]), symptom: Some(SecretText::new("Wifi \"drops\" ä".into())) },
            DiagCheck { id: "3".into(), checks: vec![json!({"probe": "mem"})], network: true },
            DiagSend { id: "3".into(), preview: 2 },
            DiagCopy { id: "3".into() },
            DiagCancel { id: "3".into() },
            DiagClear,
            DiagBootHint,
        ]
    }

    #[test]
    fn the_request_value_is_the_line_of_the_request() {
        let mut names = std::collections::BTreeSet::new();
        for req in all() {
            let v = request_value(&req).unwrap();
            assert_eq!(v, serde_json::from_str::<Value>(&req.to_line()).unwrap(), "{}", req.to_line());
            names.insert(v["cmd"].as_str().unwrap().to_string());
        }
        assert_eq!(names.len(), 10, "the ten requests: {names:?}");
        assert!(request_value(&Request::ActClear).is_none() && request_value(&Request::Reload).is_none(), "only the diag_* requests");
    }

    #[test]
    fn the_wait_covers_the_work_and_only_two_requests_have_progress() {
        for req in all() {
            let probes = matches!(req, Request::DiagCollect { .. } | Request::DiagCheck { .. } | Request::DiagUnits | Request::DiagBootHint);
            let want = if probes {
                Duration::from_secs(42)
            } else if matches!(req, Request::DiagSend { .. }) {
                Duration::from_secs(332)
            } else {
                WAIT
            };
            assert_eq!(wait_for(&req), want, "{}", req.to_line());
            assert_eq!(lines_of(&req).is_some(), matches!(req, Request::DiagCollect { .. } | Request::DiagCheck { .. }), "{}", req.to_line());
        }
    }

    #[test]
    fn the_messages_name_the_program_and_its_unit() {
        for m in [MISSING, NOT_RUNNING, NO_ANSWER, OTHER_USER, NO_RUNTIME_DIR, OTHER_CONFIG] {
            assert!(m.contains("dictate-diagnose"), "{m}");
        }
        assert!(MISSING.contains("dictate-diagnose.socket") && NOT_RUNNING.contains("dictate-diagnose.socket"));
        assert_eq!((TOOL.socket_env, TOOL.socket_name), ("DICTATE_DIAGNOSE_SOCKET", SOCKET_NAME));
    }
}
