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

//! The panel session on the overlay's control socket `ui.sock` (phase 1, block 9c-2b of `PLAN-phase-1-core-split.md`;
//! decisions (3) and (4) of 18.12.2026, Daniel's decision of 19.12.2026). A panel program (`dictate-actions-panel`)
//! leaves the selection, Replace and Copy to the overlay: the overlay reads PRIMARY, types into the focused window and
//! fills the clipboard, so the panel needs no Wayland data control. The overlay serves these wire types
//! (`dictate-ui`, `panel_link.rs`), a panel uses [`Link`]. The contract is in `docs/interfaces/actions.md`.
//!
//! A connection whose first line is [`Request::Open`] becomes the session and stays open. The other requests are served
//! only on that connection; on any other one they get [`NO_SESSION`]. Replies are JSON objects with `ok`, in order. The
//! overlay may send the event `{"event": "closed", "reason": ...}` ([`Closed`]) at any time and then hangs up. Texts
//! (the selection, the text of Replace and Copy) cross only this socket, are never logged and are wiped after use.

use crate::server::{Lines, Next};
use dictate_guard::{wipe, SecretText};
use serde_json::{json, Value};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

/// The first request of a session
pub const OPEN: &str = "panel_open";
/// The error of a session request on a connection that is not a session
pub const NO_SESSION: &str = "no panel session";
/// The panel kind of the text actions (the only one so far)
pub const KIND_ACTIONS: &str = "actions";
/// Longest wait of a panel for a reply: reading the selection waits for the window check (2 s) and the text output
/// (10 s)
pub const REPLY_WAIT: Duration = Duration::from_secs(15);
/// The overlay ends a session without a request for this long ([`Closed::Idle`])
pub const IDLE: Duration = Duration::from_secs(15 * 60);

/// A request of a panel. `Debug` shows no text ([`SecretText`])
#[derive(Debug)]
pub enum Request {
    /// Open a session for a panel of `kind`
    Open { kind: String },
    /// The text the panel works on: the selection (PRIMARY), read by the overlay; once per session
    Read,
    /// Type `text` into the window `window` (niri id), which must have the focus again; the panel is hidden
    Replace { window: u64, text: SecretText },
    /// Put `text` into the clipboard (decision 12: CLIPBOARD, without the password hint)
    Copy { text: SecretText },
    /// End the session
    Close,
}

impl Request {
    /// The name of the request, for logs and errors
    pub fn name(&self) -> &'static str {
        match self {
            Request::Open { .. } => OPEN,
            Request::Read => "read",
            Request::Replace { .. } => "replace",
            Request::Copy { .. } => "copy",
            Request::Close => "close",
        }
    }

    /// The request as one line with its newline; the caller wipes it after sending
    pub fn to_line(&self) -> String {
        let mut v = match self {
            Request::Open { kind } => json!({"cmd": OPEN, "kind": kind}),
            Request::Read | Request::Close => json!({"cmd": self.name()}),
            Request::Replace { window, text } => json!({"cmd": "replace", "window": window, "text": text.as_str()}),
            Request::Copy { text } => json!({"cmd": "copy", "text": text.as_str()}),
        };
        let mut line = v.to_string();
        line.push('\n');
        wipe_value(&mut v);
        line
    }

    /// Reads one request line (the caller wipes the line); the error names no content
    pub fn parse(line: &[u8]) -> Result<Request, String> {
        let mut v: Value = serde_json::from_slice(line).map_err(|_| "not a JSON request".to_string())?;
        // `remove`, not `v["text"]`: indexing a JSON value that is no object for writing panics
        let text = match v.as_object_mut().and_then(|o| o.remove("text")) {
            Some(Value::String(s)) => Some(SecretText::new(s)),
            Some(mut other) => {
                wipe_value(&mut other);
                None
            }
            None => None,
        };
        let r = match (v["cmd"].as_str(), text) {
            (Some(OPEN), _) => Ok(Request::Open { kind: v["kind"].as_str().unwrap_or_default().to_string() }),
            (Some("read"), _) => Ok(Request::Read),
            (Some("close"), _) => Ok(Request::Close),
            (Some("replace"), Some(text)) => match v["window"].as_u64() {
                Some(window) => Ok(Request::Replace { window, text }),
                None => Err("replace needs window".to_string()),
            },
            (Some("copy"), Some(text)) => Ok(Request::Copy { text }),
            (Some("replace" | "copy"), None) => Err("the request needs text".to_string()),
            _ => Err("unknown request".to_string()),
        };
        wipe_value(&mut v);
        r
    }
}

/// Why the overlay ended a session (the event `closed`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    /// The session of the desktop was locked (or the machine went to sleep)
    Locked,
    /// The panel shortcut came again while the panel was open (a new `panel_open`): the open panel closes
    Toggled,
    /// Another panel of the overlay was asked for (one panel at a time)
    AnotherPanel,
    /// No request for [`IDLE`]
    Idle,
}

impl Closed {
    pub fn as_str(self) -> &'static str {
        match self {
            Closed::Locked => "locked",
            Closed::Toggled => "toggled",
            Closed::AnotherPanel => "another_panel",
            Closed::Idle => "idle",
        }
    }

    /// The event line of this reason
    pub fn event(self) -> Value {
        json!({"event": "closed", "reason": self.as_str()})
    }
}

/// The reply `{"ok": true}`
pub fn ok() -> Value {
    json!({"ok": true})
}

/// The reply to an accepted [`Request::Open`]
pub fn opened(session: u64) -> Value {
    json!({"ok": true, "session": session})
}

/// The reply to [`Request::Read`]; it takes `text` (the caller wipes the line after writing it)
pub fn read_reply(source: &str, text: SecretText) -> Value {
    json!({"ok": true, "source": source, "text": text.as_str()})
}

/// Overwrites every string of `v` ([`wipe`]); numbers and names of keys stay
pub fn wipe_value(v: &mut Value) {
    match v {
        Value::String(s) => wipe(s),
        Value::Array(a) => a.iter_mut().for_each(wipe_value),
        Value::Object(o) => o.values_mut().for_each(wipe_value),
        _ => {}
    }
}

/// Why a request of a panel failed
#[derive(Debug, PartialEq, Eq)]
pub enum LinkErr {
    /// No overlay at the path
    NotRunning,
    /// The overlay answered with an error (its text; [`crate::OTHER_USER`] if the socket belongs to another user)
    Refused(String),
    /// The overlay ended the session (the reason of [`Closed`], or `hangup`)
    Closed(String),
    /// No reply in time, or the connection broke
    Broken(String),
}

/// What the reader thread of [`Link`] passes on
enum Message {
    Reply(Value),
    Closed(String),
}

/// The panel's end of a session: one connection, a reader thread for replies and the event `closed`
pub struct Link {
    stream: UnixStream,
    replies: mpsc::Receiver<Message>,
    session: u64,
    /// The overlay ended the session (the reason)
    closed: Option<String>,
}

impl Link {
    /// Opens a session at the overlay's socket `path`; `on_closed` runs on the reader thread when the overlay ends the
    /// session (with the reason, or `hangup`), also during a request
    pub fn open(path: &Path, kind: &str, on_closed: impl Fn(&str) + Send + 'static) -> Result<Link, LinkErr> {
        Link::open_as(path, kind, crate::own_uid(), on_closed)
    }

    /// [`Link::open`] to an overlay that runs as `uid` only (tests pass another uid)
    pub fn open_as(path: &Path, kind: &str, uid: u32, on_closed: impl Fn(&str) + Send + 'static) -> Result<Link, LinkErr> {
        let stream = match UnixStream::connect(path) {
            Ok(s) => s,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) => return Err(LinkErr::NotRunning),
            Err(e) => return Err(LinkErr::Broken(e.to_string())),
        };
        crate::check(&stream, uid).map_err(|e| LinkErr::Refused(e.to_string()))?;
        let read = stream.try_clone().map_err(|e| LinkErr::Broken(e.to_string()))?;
        let (tx, replies) = mpsc::channel();
        std::thread::Builder::new()
            .name("panel-link".into())
            .spawn(move || {
                let mut lines = Lines::new(read);
                loop {
                    let mut line = match lines.next(IDLE + Duration::from_secs(60)) {
                        Next::Line(l) => l,
                        Next::TooLong | Next::End => break,
                    };
                    // the control socket answers a client of another uid in its own format: `error <text>`
                    let v: Option<Value> = match line.strip_prefix(b"error ") {
                        Some(e) => Some(json!({"ok": false, "error": String::from_utf8_lossy(e).trim()})),
                        None => serde_json::from_slice(&line).ok(),
                    };
                    dictate_guard::wipe_bytes(&mut line);
                    let Some(v) = v else { continue };
                    if v["event"] == "closed" {
                        let reason = v["reason"].as_str().unwrap_or("closed").to_string();
                        on_closed(&reason);
                        let _ = tx.send(Message::Closed(reason));
                        return;
                    }
                    if tx.send(Message::Reply(v)).is_err() {
                        return;
                    }
                }
                on_closed("hangup");
                let _ = tx.send(Message::Closed("hangup".into()));
            })
            .map_err(|e| LinkErr::Broken(e.to_string()))?;
        let mut link = Link { stream, replies, session: 0, closed: None };
        let v = link.request(&Request::Open { kind: kind.to_string() })?;
        link.session = v["session"].as_u64().unwrap_or_default();
        Ok(link)
    }

    /// The number the overlay gave the session (for logs)
    pub fn session(&self) -> u64 {
        self.session
    }

    /// Sends `req` and waits for its reply; an error reply is [`LinkErr::Refused`]
    pub fn request(&mut self, req: &Request) -> Result<Value, LinkErr> {
        // an event `closed` that came while the panel waited: the overlay has hung up already
        if let Ok(Message::Closed(reason)) = self.replies.try_recv() {
            self.closed = Some(reason);
        }
        if let Some(reason) = &self.closed {
            return Err(LinkErr::Closed(reason.clone()));
        }
        let mut line = req.to_line();
        let _ = self.stream.set_write_timeout(Some(REPLY_WAIT));
        let sent = self.stream.write_all(line.as_bytes());
        wipe(&mut line);
        // the overlay may have answered and hung up before the line went out (a refusal of another uid, the event
        // `closed`): that answer counts, not the broken pipe
        let wait = if sent.is_ok() { REPLY_WAIT } else { Duration::from_millis(200) };
        match self.replies.recv_timeout(wait) {
            Err(_) if sent.is_err() => Err(LinkErr::Broken(sent.err().map(|e| e.to_string()).unwrap_or_default())),
            Ok(Message::Reply(v)) if v["ok"] == true => Ok(v),
            Ok(Message::Reply(mut v)) => {
                let e = v["error"].as_str().unwrap_or("refused").to_string();
                wipe_value(&mut v);
                Err(LinkErr::Refused(e))
            }
            Ok(Message::Closed(reason)) => {
                self.closed = Some(reason.clone());
                Err(LinkErr::Closed(reason))
            }
            Err(_) => Err(LinkErr::Broken("no reply from dictate-ui".into())),
        }
    }

    /// The text of the session's source: `(source, text)`
    pub fn read(&mut self) -> Result<(String, SecretText), LinkErr> {
        let mut v = self.request(&Request::Read)?;
        let text = match v["text"].take() {
            Value::String(s) => SecretText::new(s),
            _ => SecretText::default(),
        };
        let source = v["source"].as_str().unwrap_or("selection").to_string();
        wipe_value(&mut v);
        Ok((source, text))
    }

    /// Replace the selection in `window` with `text`
    pub fn replace(&mut self, window: u64, text: SecretText) -> Result<(), LinkErr> {
        self.request(&Request::Replace { window, text }).map(drop)
    }

    /// Put `text` into the clipboard
    pub fn copy(&mut self, text: SecretText) -> Result<(), LinkErr> {
        self.request(&Request::Copy { text }).map(drop)
    }

    /// Ends the session (the overlay frees "one panel at a time" and the text output)
    pub fn close(mut self) {
        let _ = self.request(&Request::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_roundtrip_and_errors_name_no_content() {
        let reqs = [
            Request::Open { kind: KIND_ACTIONS.into() },
            Request::Read,
            Request::Replace { window: 42, text: SecretText::new("geheim".into()) },
            Request::Copy { text: SecretText::new("geheim".into()) },
            Request::Close,
        ];
        for r in &reqs {
            let line = r.to_line();
            assert!(line.ends_with('\n'));
            let back = Request::parse(line.as_bytes()).unwrap();
            assert_eq!(back.name(), r.name());
            assert!(!format!("{back:?}").contains("geheim"), "Debug shows no text");
        }
        match Request::parse(reqs[2].to_line().as_bytes()).unwrap() {
            Request::Replace { window, text } => assert_eq!((window, text.as_str()), (42, "geheim")),
            other => panic!("{other:?}"),
        }
        for (line, err) in [
            (r#"{"cmd":"copy"}"#, "the request needs text"),
            (r#"{"cmd":"replace","text":"geheim"}"#, "replace needs window"),
            (r#"{"cmd":"geheim"}"#, "unknown request"),
            ("geheim", "not a JSON request"),
            (r#""geheim""#, "unknown request"),
            (r#"["geheim"]"#, "unknown request"),
        ] {
            assert_eq!(Request::parse(line.as_bytes()).unwrap_err(), err);
        }
        assert_eq!(Closed::Locked.event(), json!({"event": "closed", "reason": "locked"}));
    }

    #[test]
    fn wipe_value_empties_every_string() {
        let mut v = json!({"text": "geheim", "list": ["a", {"b": "c"}], "n": 3});
        wipe_value(&mut v);
        assert_eq!(v, json!({"text": "", "list": ["", {"b": ""}], "n": 3}));
    }
}
