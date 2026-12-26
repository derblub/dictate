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
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

/// The first request of a session
pub const OPEN: &str = "panel_open";
/// The error of a session request on a connection that is not a session
pub const NO_SESSION: &str = "no panel session";
/// The panel kind of the text actions
pub const KIND_ACTIONS: &str = "actions";
/// The panel kind of the command palette (block 10c-1): no selection, no clipboard, no typing. It tells the overlay that
/// its window is shown ([`Request::Shown`]), that it is leaving, which notice to show and where to hand over; the overlay
/// pushes the voice events of the palette's recording ([`Event`]) to it. Which request each kind may send:
/// [`Request::allowed_for`]
pub const KIND_PALETTE: &str = "palette";
/// The panel kind of the Linux diagnosis (block 11b): it never reads the selection and never types. It tells the overlay
/// that its window is shown and is in use ([`Request::Alive`]), and hands the report over for the clipboard
/// ([`Request::Copy`], only from a verified window). The report itself comes from `dictate-diagnose.sock`, not from here
pub const KIND_DIAGNOSE: &str = "diagnose";
/// The error of a request that the kind of the session may not send
pub const NOT_ALLOWED: &str = "this request is not allowed in this kind of session";
/// Longest text of a [`Request::Notice`] (characters)
pub const MAX_NOTICE_CHARS: usize = 300;
/// Longest `target_id` and longest name or search term of a [`Request::Handoff`] (bytes; a path has at most 4096)
pub const MAX_HANDOFF_BYTES: usize = 4096;
/// Longest wait of a panel for a reply. The slowest reply is `read` (`dictate-ui`, `panel_link.rs`): the window check
/// asks niri until 3 s have passed, and a question that starts just before that may take 2 x 1.5 s more; the text
/// output then gets 10 s to start, and the read itself takes up to 2 s (the timeout of the selection). That is 18.1 s,
/// and 25 s leaves a reserve for the Wayland round trip of the output thread. `dictate-ui` pins the relation with a
/// compile-time assertion (`panel_link.rs`), so a longer server side fails the build instead of a panel.
///
/// A panel that gets no reply in time ends the session ([`Link`] hangs up): a late reply must never be taken for the
/// reply of the next request, and the overlay frees "one panel at a time" and the text output at once.
pub const REPLY_WAIT: Duration = Duration::from_secs(25);
/// How many inputs of the palette's window the overlay keeps in memory for the next windows (never on disk, never logged)
pub const HISTORY_MAX: usize = 50;
/// The longest input that is kept (characters); a longer one is not remembered
pub const HISTORY_ENTRY_CHARS: usize = 1000;

/// May `text` enter the history of the palette's inputs? Not empty after trimming, within [`HISTORY_ENTRY_CHARS`], and no
/// control character (the input line is one line)
pub fn valid_history_entry(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= HISTORY_ENTRY_CHARS && !text.chars().any(char::is_control)
}

/// Shared refusal for a password-manager offer.
pub const CLIPBOARD_PASSWORD: &str = "The clipboard holds a password";
/// The overlay ends a session without a request for this long ([`Closed::Idle`])
pub const IDLE: Duration = Duration::from_secs(15 * 60);

/// A request of a panel. `Debug` shows no text ([`SecretText`])
#[derive(Debug)]
pub enum Request {
    /// Open a session for a panel of `kind`
    Open {
        kind: String,
        secret: SecretText,
    },
    Chosen,
    Settings,
    /// The text the panel works on: the selection (PRIMARY), read by the overlay; once per session
    Read,
    /// Type `text` into the window `window` (niri id), which must have the focus again; the panel is hidden
    Replace {
        window: u64,
        text: SecretText,
    },
    /// Put `text` into the clipboard (decision 12: CLIPBOARD, without the password hint)
    Copy {
        text: SecretText,
    },
    /// End the session
    Close,
    /// Diagnosis and text actions: the panel is in use. It has no other effect than that the session does not count as idle
    /// ([`IDLE`]): a report is read for longer than that, and its panel needs the overlay for nothing meanwhile. The text
    /// actions ask it while they wait for the end of a Replace: an overlay that hangs gives no reply, which ends the session
    Alive,
    /// Palette and diagnosis: the window is shown; the overlay checks that the focused window is the panel window of the
    /// session's process (up to 3 s) and then counts the window as verified within the opening deadline
    Shown,
    /// Palette only: the panel is leaving (invisible, taking nothing any more): the overlay stops pushing voice events,
    /// cancels a recording of the palette and frees the text output. `input` is the input line of the command that was
    /// just chosen: the overlay keeps the last [`HISTORY_MAX`] of them in memory for the next windows (it travels in the
    /// `text` field, so it is wiped like every text). It is taken at most once per session, only from a verified window, and
    /// may follow the first `leaving` as a second one that carries only it
    Leaving {
        input: Option<SecretText>,
    },
    /// Palette only: cancel a recording of the palette (Esc while recording)
    VoiceCancel,
    /// Palette only: show `text` as a notice of the overlay (`error`: in the colour of an error)
    Notice {
        text: SecretText,
        error: bool,
    },
    /// Palette only: another panel takes over; the palette session ends in the same step
    Handoff(Handoff),
}

/// Which panel takes over from the palette ([`Request::Handoff`]); the names are the intents of the palette, fixed
#[derive(Debug)]
pub enum HandoffKind {
    /// `ask`: the text actions panel with the question as its text
    Ask { question: SecretText },
    /// `text_action`: the text actions panel on the selection, with `action` preselected
    TextAction { action: String },
    /// `explain_clipboard`: the text actions panel on the clipboard
    ExplainClipboard,
    /// `diagnose`: the diagnosis panel with a preset. `unit` and `container` are search terms and never logged
    Diagnose { profile: Option<String>, unit: Option<SecretText>, container: Option<SecretText> },
}

/// The built-in text actions that the palette may preselect in the text actions panel (`dictate_ai_config::actions::BUILTIN`;
/// pinned by `tests/palette_ui_mirror.rs`, because this crate links neither the AI configuration nor the palette)
pub const TEXT_ACTIONS: [&str; 6] = ["explain", "translate", "rephrase", "refine_prompt", "analyze_error", "explain_code"];

/// The profiles of the diagnosis that the palette may preselect (`dictate_palette::intent::DiagProfile::NAMES`; pinned by
/// `tests/palette_ui_mirror.rs`)
pub const DIAG_PROFILES: [&str; 6] = ["last_crash", "now", "unit", "docker", "network", "heat"];

impl HandoffKind {
    /// The one check of a handoff (review of 10c-1, N2), run by the palette's panel before it asks and by the overlay
    /// before it opens another panel: a question is not empty, the text action is a built-in one, the profile is one of
    /// the diagnosis. The error names no content
    pub fn check(&self) -> Result<(), &'static str> {
        match self {
            HandoffKind::Ask { question } if question.as_str().trim().is_empty() => Err("Nothing to ask"),
            HandoffKind::TextAction { action } if !TEXT_ACTIONS.contains(&action.as_str()) => Err("Unknown text action"),
            HandoffKind::Diagnose { profile: Some(p), .. } if !DIAG_PROFILES.contains(&p.as_str()) => Err("Unknown diagnosis profile"),
            _ => Ok(()),
        }
    }

    /// The intent of the palette that hands over (also the key of the deferred `pal_chosen`)
    pub fn intent(&self) -> &'static str {
        match self {
            HandoffKind::Ask { .. } => "ask",
            HandoffKind::TextAction { .. } => "text_action",
            HandoffKind::ExplainClipboard => "explain_clipboard",
            HandoffKind::Diagnose { .. } => "diagnose",
        }
    }
}

/// A handoff of the palette. `Debug` shows no text and no id
#[derive(Debug)]
pub struct Handoff {
    pub kind: HandoffKind,
    /// The niri id of the window that had the focus before the palette opened
    pub window: Option<u64>,
    /// Its `app_id`
    pub app: Option<String>,
    /// The id of the chosen target for the deferred `pal_chosen`
    pub target_id: SecretText,
}

/// A word of the wire: a short name of letters, digits, `_` and `-`
fn is_word(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A text of the wire: not empty, within [`MAX_HANDOFF_BYTES`], no control character
fn is_text(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_HANDOFF_BYTES && !s.chars().any(char::is_control)
}

/// Takes the string `key` out of `o` (moved, not copied: it is wiped with its owner); anything else under `key` is wiped
fn take_secret(o: &mut serde_json::Map<String, Value>, key: &str) -> Option<SecretText> {
    match o.remove(key) {
        Some(Value::String(s)) => Some(SecretText::new(s)),
        Some(mut other) => {
            wipe_value(&mut other);
            None
        }
        None => None,
    }
}

impl Handoff {
    /// Reads the fields of `{"cmd":"handoff",…}` out of `o`; the error names no content
    fn parse(o: &mut serde_json::Map<String, Value>) -> Result<Handoff, String> {
        let what = o.get("handoff").and_then(Value::as_str).map(str::to_string);
        let target_id = take_secret(o, "target_id").filter(|t| is_text(t.as_str())).ok_or("handoff needs a valid target_id")?;
        let window = match o.get("window") {
            None | Some(Value::Null) => None,
            Some(w) => Some(w.as_u64().ok_or("handoff window is not a number")?),
        };
        let app = match o.get("app") {
            None | Some(Value::Null) => None,
            Some(a) => Some(a.as_str().filter(|a| is_text(a)).ok_or("handoff app is not valid")?.to_string()),
        };
        let kind = match what.as_deref() {
            Some("ask") => {
                HandoffKind::Ask { question: take_secret(o, "question").filter(|q| q.as_str().len() <= MAX_HANDOFF_BYTES).ok_or("handoff needs a question")? }
            }
            Some("text_action") => {
                HandoffKind::TextAction { action: o.get("action").and_then(Value::as_str).filter(|a| is_word(a)).ok_or("handoff needs an action")?.to_string() }
            }
            Some("explain_clipboard") => HandoffKind::ExplainClipboard,
            Some("diagnose") => {
                let profile = match o.get("profile") {
                    None | Some(Value::Null) => None,
                    Some(p) => Some(p.as_str().filter(|p| is_word(p)).ok_or("handoff profile is not valid")?.to_string()),
                };
                let mut term = |key: &str| take_secret(o, key).filter(|t| t.as_str().len() <= MAX_HANDOFF_BYTES && !t.as_str().chars().any(char::is_control));
                HandoffKind::Diagnose { profile, unit: term("unit"), container: term("container") }
            }
            _ => return Err("unknown handoff".to_string()),
        };
        Ok(Handoff { kind, window, app, target_id })
    }

    fn to_value(&self) -> Value {
        let mut v = json!({"cmd": "handoff", "handoff": self.kind.intent(), "window": self.window, "app": self.app, "target_id": self.target_id.as_str()});
        let o = v.as_object_mut().expect("an object");
        match &self.kind {
            HandoffKind::Ask { question } => {
                o.insert("question".into(), question.as_str().into());
            }
            HandoffKind::TextAction { action } => {
                o.insert("action".into(), action.as_str().into());
            }
            HandoffKind::ExplainClipboard => {}
            HandoffKind::Diagnose { profile, unit, container } => {
                o.insert("profile".into(), json!(profile));
                o.insert("unit".into(), json!(unit.as_ref().map(SecretText::as_str)));
                o.insert("container".into(), json!(container.as_ref().map(SecretText::as_str)));
            }
        }
        v
    }
}

impl Request {
    /// The name of the request, for logs and errors
    pub fn name(&self) -> &'static str {
        match self {
            Request::Open { .. } => OPEN,
            Request::Chosen => "chosen",
            Request::Settings => "settings",
            Request::Read => "read",
            Request::Replace { .. } => "replace",
            Request::Copy { .. } => "copy",
            Request::Close => "close",
            Request::Alive => "alive",
            Request::Shown => "shown",
            Request::Leaving { .. } => "leaving",
            Request::VoiceCancel => "voice_cancel",
            Request::Notice { .. } => "notice",
            Request::Handoff(_) => "handoff",
        }
    }

    /// May a session of `kind` send this request? The text actions never send a request of the palette, and the palette
    /// never reads, replaces or copies, and has no `chosen` and no `settings` (the deferred `pal_chosen` of a handoff is the
    /// overlay's). The diagnosis neither reads nor replaces, asks for no notice and hands nothing over. `panel_open` and
    /// `close` are the same for all. An unknown kind may send nothing.
    pub fn allowed_for(&self, kind: &str) -> bool {
        let (open_or_close, actions, palette) = (
            matches!(self, Request::Open { .. } | Request::Close),
            matches!(self, Request::Chosen | Request::Settings | Request::Read | Request::Replace { .. } | Request::Copy { .. } | Request::Alive),
            matches!(self, Request::Shown | Request::Leaving { .. } | Request::VoiceCancel | Request::Notice { .. } | Request::Handoff(_)),
        );
        match kind {
            KIND_ACTIONS => open_or_close || actions,
            KIND_PALETTE => open_or_close || palette,
            KIND_DIAGNOSE => open_or_close || matches!(self, Request::Shown | Request::Alive | Request::Copy { .. } | Request::Chosen),
            _ => false,
        }
    }

    /// The request as one line with its newline; the caller wipes it after sending
    pub fn to_line(&self) -> String {
        let mut v = match self {
            Request::Open { kind, secret } => json!({"cmd": OPEN, "kind": kind, "secret":secret.as_str()}),
            Request::Chosen | Request::Settings | Request::Read | Request::Close => json!({"cmd": self.name()}),
            Request::Replace { window, text } => json!({"cmd": "replace", "window": window, "text": text.as_str()}),
            Request::Copy { text } => json!({"cmd": "copy", "text": text.as_str()}),
            Request::Shown | Request::Alive | Request::VoiceCancel => json!({"cmd": self.name()}),
            Request::Leaving { input: None } => json!({"cmd": "leaving"}),
            Request::Leaving { input: Some(text) } => json!({"cmd": "leaving", "text": text.as_str()}),
            Request::Notice { text, error } => json!({"cmd": "notice", "text": text.as_str(), "error": error}),
            Request::Handoff(h) => h.to_value(),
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
        let cmd = v["cmd"].as_str().unwrap_or_default().to_string();
        let r = match (Some(cmd.as_str()), text) {
            (Some(OPEN), _) => Ok(Request::Open {
                kind: v["kind"].as_str().unwrap_or_default().to_string(),
                secret: SecretText::new(v["secret"].as_str().unwrap_or_default().into()),
            }),
            (Some("chosen"), _) => Ok(Request::Chosen),
            (Some("settings"), _) => Ok(Request::Settings),
            (Some("read"), _) => Ok(Request::Read),
            (Some("close"), _) => Ok(Request::Close),
            (Some("shown"), _) => Ok(Request::Shown),
            (Some("alive"), _) => Ok(Request::Alive),
            (Some("leaving"), None) => Ok(Request::Leaving { input: None }),
            (Some("leaving"), Some(text)) if valid_history_entry(text.as_str()) => Ok(Request::Leaving { input: Some(text) }),
            (Some("leaving"), Some(_)) => Err("the input is not valid".to_string()),
            (Some("voice_cancel"), _) => Ok(Request::VoiceCancel),
            (Some("notice"), Some(text)) => {
                // the shape is checked here, so that no later stage sees a text it must not show
                if text.as_str().chars().count() > MAX_NOTICE_CHARS || text.as_str().chars().any(char::is_control) {
                    Err("the notice is not valid".to_string())
                } else {
                    Ok(Request::Notice { text, error: v["error"].as_bool().unwrap_or(false) })
                }
            }
            (Some("notice"), None) => Err("the request needs text".to_string()),
            (Some("handoff"), _) => match v.as_object_mut() {
                Some(o) => Handoff::parse(o).map(Request::Handoff),
                None => Err("unknown request".to_string()),
            },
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
    /// Another panel of the overlay was asked for (one panel at a time)
    AnotherPanel,
    /// No request for [`IDLE`]
    Idle,
    NoWindow,
}

impl Closed {
    pub fn as_str(self) -> &'static str {
        match self {
            Closed::Locked => "locked",
            Closed::AnotherPanel => "another_panel",
            Closed::Idle => "idle",
            Closed::NoWindow => "no_window",
        }
    }

    /// The event line of this reason
    pub fn event(self) -> Value {
        json!({"event": "closed", "reason": self.as_str()})
    }
}

/// The state of the palette's recording as the overlay tells it ([`Event::VoiceState`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceState {
    /// The model loads
    Loading,
    /// The microphone listens
    Listening,
    /// The recording ended, the final text follows
    Finalizing,
    /// The recording ended without a final text
    Idle,
}

impl VoiceState {
    pub fn as_str(self) -> &'static str {
        match self {
            VoiceState::Loading => "loading",
            VoiceState::Listening => "listening",
            VoiceState::Finalizing => "finalizing",
            VoiceState::Idle => "idle",
        }
    }

    fn parse(s: &str) -> Option<VoiceState> {
        [VoiceState::Loading, VoiceState::Listening, VoiceState::Finalizing, VoiceState::Idle].into_iter().find(|v| v.as_str() == s)
    }
}

/// How a Replace ended, as far as the overlay knows ([`Event::Replaced`]). The text is never inserted twice, so the panel says
/// what is certain and what is not
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The window has the text
    Written,
    /// The window was asked to paste and has not fetched the text yet; it stays in the clipboard
    Clipboard,
    /// Certain: nothing was written
    Nothing,
    /// It ended after the first key or the first piece: the window may have the text, or a part of it
    Unclear,
}

impl Outcome {
    pub const ALL: [Outcome; 4] = [Outcome::Written, Outcome::Clipboard, Outcome::Nothing, Outcome::Unclear];

    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Written => "written",
            Outcome::Clipboard => "clipboard",
            Outcome::Nothing => "nothing",
            Outcome::Unclear => "unclear",
        }
    }
}

/// An event that the overlay pushes (no reply, no request before it): to a palette session while the palette takes the
/// recording, and to a session of the text actions when its Replace has ended. `Debug` shows no text. Texts cross only this
/// socket and are wiped after writing and after use.
#[derive(Debug, PartialEq)]
pub enum Event {
    VoiceState(VoiceState),
    /// The running text of the recording: the stable part and the tail that may still change
    VoicePartial {
        stable: SecretText,
        tail: SecretText,
    },
    /// The level, 0 to 1
    VoiceLevel(f32),
    /// The final text of the recording; empty if it was cancelled. It replaces the input line and never runs
    VoiceFinal {
        text: SecretText,
    },
    /// Text actions: the Replace has ended. `reason`: why it did not write all, without any content; empty otherwise
    Replaced {
        outcome: Outcome,
        reason: String,
    },
}

impl Event {
    /// The name of the event (the value of `event`)
    pub fn name(&self) -> &'static str {
        match self {
            Event::VoiceState(_) => "voice_state",
            Event::VoicePartial { .. } => "voice_partial",
            Event::VoiceLevel(_) => "voice_level",
            Event::VoiceFinal { .. } => "voice_final",
            Event::Replaced { .. } => "replaced",
        }
    }

    /// The event as a JSON object; the caller wipes it after writing ([`wipe_value`])
    pub fn to_value(&self) -> Value {
        match self {
            Event::VoiceState(s) => json!({"event": self.name(), "state": s.as_str()}),
            Event::VoicePartial { stable, tail } => json!({"event": self.name(), "stable": stable.as_str(), "tail": tail.as_str()}),
            Event::VoiceLevel(l) => json!({"event": self.name(), "level": l}),
            Event::VoiceFinal { text } => json!({"event": self.name(), "text": text.as_str()}),
            Event::Replaced { outcome, reason } => json!({"event": self.name(), "result": outcome.as_str(), "reason": reason}),
        }
    }

    /// Reads a pushed event (`v["event"]` is not `closed`); `None` for an unknown or malformed one. The strings are moved
    /// out of `v`, not copied; the caller wipes the rest ([`wipe_value`])
    pub fn parse(v: &mut Value) -> Option<Event> {
        let text = |v: &mut Value, key: &str| match v.as_object_mut().and_then(|o| o.remove(key)) {
            Some(Value::String(s)) => Some(SecretText::new(s)),
            Some(mut other) => {
                wipe_value(&mut other);
                None
            }
            None => None,
        };
        match v["event"].as_str()? {
            "voice_state" => v["state"].as_str().and_then(VoiceState::parse).map(Event::VoiceState),
            "voice_partial" => Some(Event::VoicePartial { stable: text(v, "stable")?, tail: text(v, "tail")? }),
            "voice_level" => v["level"].as_f64().map(|l| Event::VoiceLevel((l as f32).clamp(0.0, 1.0))),
            "voice_final" => Some(Event::VoiceFinal { text: text(v, "text")? }),
            // a result that this side does not know is not certain
            "replaced" => Some(Event::Replaced {
                outcome: Outcome::ALL.into_iter().find(|o| v["result"] == o.as_str()).unwrap_or(Outcome::Unclear),
                reason: v["reason"].as_str().unwrap_or_default().to_string(),
            }),
            _ => None,
        }
    }
}

/// The reply `{"ok": true}`
pub fn ok() -> Value {
    json!({"ok": true})
}

/// The reply to an accepted [`Request::Replace`] whose end follows as [`Event::Replaced`]. An overlay without that event
/// answers [`ok`], and an empty text has no end to wait for either
pub fn replacing() -> Value {
    json!({"ok": true, "result": "follows"})
}

/// The reply to an accepted [`Request::Open`]
pub fn opened(session: u64) -> Value {
    json!({"ok": true, "session": session})
}

/// The reply to [`Request::Read`]; it takes `text` (the caller wipes the line after writing it)
pub fn read_reply(source: &str, text: SecretText) -> Value {
    json!({"ok": true, "source": source, "text": text.as_str()})
}

/// The reply to a verified `shown`: the remembered inputs, oldest first; it takes them (the caller wipes the line after
/// writing it)
pub fn history_reply(history: Vec<SecretText>) -> Value {
    json!({"ok": true, "history": history.iter().map(SecretText::as_str).collect::<Vec<_>>()})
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

/// Handle to shut down a [`Link`]'s Unix socket from another thread (e.g. on focus loss),
/// aborting any in-flight `read` or `copy` without requiring callers to import `std::net`.
pub struct Interrupt(UnixStream);

impl Interrupt {
    pub fn from_stream(stream: UnixStream) -> Self {
        Self(stream)
    }

    pub fn shutdown(self) -> std::io::Result<()> {
        self.0.shutdown(Shutdown::Both)
    }
}

/// The panel's end of a session: one connection, a reader thread for replies and the event `closed`. Dropping it
/// hangs up at once: the overlay ends the session ([`Link::close`] says so politely first)
pub struct Link {
    stream: UnixStream,
    replies: mpsc::Receiver<Message>,
    session: u64,
    pub metadata: Value,
    /// The session is over: the overlay ended it (the reason), or this end did after a request without a reply
    /// (`broken`)
    closed: Option<String>,
    /// How long a request waits for its reply ([`REPLY_WAIT`]; shorter in the tests)
    reply_wait: Duration,
}

/// The reason of a session that this end hung up after a request got no reply in time
pub const BROKEN: &str = "broken";

impl Link {
    /// Opens a session at the overlay's socket `path`; `on_closed` runs on the reader thread when the session ends (with
    /// the reason of the overlay, or `hangup` when the connection ends for any other cause, also when this end hung up:
    /// [`Link::close`], dropping the link, or a request without a reply), also during a request
    pub fn open(path: &Path, kind: &str, on_closed: impl Fn(&str) + Send + 'static) -> Result<Link, LinkErr> {
        Link::open_as(path, kind, crate::own_uid(), on_closed)
    }

    /// [`Link::open`] to an overlay that runs as `uid` only (tests pass another uid)
    pub fn open_as(path: &Path, kind: &str, uid: u32, on_closed: impl Fn(&str) + Send + 'static) -> Result<Link, LinkErr> {
        Self::open_waiting(path, kind, uid, REPLY_WAIT, SecretText::default(), on_closed, |_| {})
    }

    pub fn launched(path: &Path, secret: SecretText, on_closed: impl Fn(&str) + Send + 'static) -> Result<Link, LinkErr> {
        Self::open_waiting(path, KIND_ACTIONS, crate::own_uid(), REPLY_WAIT, secret, on_closed, |_| {})
    }

    /// A panel that the overlay launched, of `kind`: `secret` is the ticket from its stdin. `on_event` runs on the reader
    /// thread for each event that the overlay pushes ([`Event`]); it takes the event, which it must wipe after use (a
    /// `SecretText` wipes itself when dropped). An event is never taken for the reply of a request
    pub fn launched_as(
        path: &Path,
        kind: &str,
        secret: SecretText,
        on_closed: impl Fn(&str) + Send + 'static,
        on_event: impl Fn(Event) + Send + 'static,
    ) -> Result<Link, LinkErr> {
        Self::open_waiting(path, kind, crate::own_uid(), REPLY_WAIT, secret, on_closed, on_event)
    }

    /// [`Link::open_as`] with the wait for a reply as a parameter (the tests use a short one)
    fn open_waiting(
        path: &Path,
        kind: &str,
        uid: u32,
        reply_wait: Duration,
        secret: SecretText,
        on_closed: impl Fn(&str) + Send + 'static,
        on_event: impl Fn(Event) + Send + 'static,
    ) -> Result<Link, LinkErr> {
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
                while let Next::Line(mut line) = lines.next(IDLE + Duration::from_secs(60)) {
                    // the control socket answers a client of another uid in its own format: `error <text>`
                    let v: Option<Value> = match line.strip_prefix(b"error ") {
                        Some(e) => Some(json!({"ok": false, "error": String::from_utf8_lossy(e).trim()})),
                        None => serde_json::from_slice(&line).ok(),
                    };
                    dictate_guard::wipe_bytes(&mut line);
                    let Some(mut v) = v else { continue };
                    // a pushed event is no reply: it never reaches `replies`, so it cannot become the reply of a request
                    // that is waiting; its texts are moved into the event, and what is left is wiped
                    if v["event"].is_string() && v["event"] != "closed" {
                        if let Some(event) = Event::parse(&mut v) {
                            on_event(event);
                        }
                        wipe_value(&mut v);
                        continue;
                    }
                    if v["event"] == "closed" {
                        let reason = v["reason"].as_str().unwrap_or("closed").to_string();
                        on_closed(&reason);
                        let _ = tx.send(Message::Closed(reason));
                        return;
                    }
                    // nobody waits for it (the link is gone): the text of a late reply is wiped here
                    if let Err(mpsc::SendError(Message::Reply(mut v))) = tx.send(Message::Reply(v)) {
                        wipe_value(&mut v);
                        return;
                    }
                }
                on_closed("hangup");
                let _ = tx.send(Message::Closed("hangup".into()));
            })
            .map_err(|e| LinkErr::Broken(e.to_string()))?;
        let mut link = Link { stream, replies, session: 0, metadata: Value::Null, closed: None, reply_wait };
        let v = link.request(&Request::Open { kind: kind.to_string(), secret })?;
        link.session = v["session"].as_u64().unwrap_or_default();
        link.metadata = v;
        Ok(link)
    }

    /// Interrupt even an in-flight read or copy when the window loses focus.
    pub fn interrupt_handle(&self) -> std::io::Result<Interrupt> {
        self.stream.try_clone().map(Interrupt)
    }

    /// The number the overlay gave the session (for logs)
    pub fn session(&self) -> u64 {
        self.session
    }

    /// Sends `req` and waits for its reply; an error reply is [`LinkErr::Refused`]. A request that gets no reply in
    /// time, or cannot be sent, ends the session ([`BROKEN`]): the link hangs up, so a late reply is never taken for the
    /// reply of a later request, and every further request is [`LinkErr::Closed`]
    pub fn request(&mut self, req: &Request) -> Result<Value, LinkErr> {
        if self.ended() {
            return Err(LinkErr::Closed(self.closed.clone().unwrap_or_default()));
        }
        let mut line = req.to_line();
        let _ = self.stream.set_write_timeout(Some(self.reply_wait));
        let sent = self.stream.write_all(line.as_bytes());
        wipe(&mut line);
        // the overlay may have answered and hung up before the line went out (a refusal of another uid, the event
        // `closed`): that answer counts, not the broken pipe. The reader thread always passes on a reply or the hang-up
        match self.replies.recv_timeout(self.reply_wait) {
            Err(_) => {
                let why = sent.err().map(|e| e.to_string()).unwrap_or_else(|| "no reply from dictate-ui".into());
                self.hang_up(BROKEN);
                Err(LinkErr::Broken(why))
            }
            Ok(Message::Reply(v)) if v["ok"] == true => Ok(v),
            Ok(Message::Reply(mut v)) => {
                let e = v["error"].as_str().unwrap_or("refused").to_string();
                wipe_value(&mut v);
                Err(LinkErr::Refused(e))
            }
            Ok(Message::Closed(reason)) => {
                let reason = self.closed.get_or_insert(reason).clone();
                Err(LinkErr::Closed(reason))
            }
        }
    }

    /// Is the session over, as far as this end knows? Then a request sends nothing any more
    pub fn ended(&mut self) -> bool {
        // what came while the panel did not wait: the event `closed` (the overlay has hung up already); a reply nobody
        // asked for is wiped
        while let Ok(m) = self.replies.try_recv() {
            match m {
                // the first reason stays: after a hang-up of this end (`broken`) the reader reports `hangup` as well
                Message::Closed(reason) => {
                    self.closed.get_or_insert(reason);
                }
                Message::Reply(mut v) => wipe_value(&mut v),
            }
        }
        self.closed.is_some()
    }

    /// Ends the session from this end: no request is sent any more, and the overlay sees the hang-up
    fn hang_up(&mut self, reason: &str) {
        self.closed.get_or_insert_with(|| reason.to_string());
        let _ = self.stream.shutdown(Shutdown::Both);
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

    /// Replace the selection in `window` with `text`. `true`: the overlay has the text and tells the end as
    /// [`Event::Replaced`]; `false`: it has the text and tells nothing more
    pub fn replace(&mut self, window: u64, text: SecretText) -> Result<bool, LinkErr> {
        self.request(&Request::Replace { window, text }).map(|v| v["result"] == "follows")
    }

    /// Put `text` into the clipboard
    pub fn copy(&mut self, text: SecretText) -> Result<(), LinkErr> {
        self.request(&Request::Copy { text }).map(|mut v| wipe_value(&mut v))
    }

    /// Palette: the window is shown (the overlay checks its focus before it answers). The reply carries the inputs that the
    /// overlay remembers from earlier windows, oldest first (at most [`HISTORY_MAX`], each valid for [`valid_history_entry`])
    pub fn shown(&mut self) -> Result<Vec<SecretText>, LinkErr> {
        let mut v = self.request(&Request::Shown)?;
        let mut out = Vec::new();
        if let Some(Value::Array(items)) = v.as_object_mut().and_then(|o| o.remove("history")) {
            for item in items {
                if let Value::String(s) = item {
                    // a reply that does not keep to the limits is not trusted further than they allow
                    if out.len() < HISTORY_MAX && valid_history_entry(&s) {
                        out.push(SecretText::new(s));
                    } else {
                        let mut s = s;
                        wipe(&mut s);
                    }
                }
            }
        }
        wipe_value(&mut v);
        Ok(out)
    }

    /// Palette: the panel is leaving, the overlay stops pushing voice events and frees the dictation and the text output.
    /// `input`: the input line of the command that was chosen (see [`Request::Leaving`])
    pub fn leaving(&mut self, input: Option<SecretText>) -> Result<(), LinkErr> {
        self.request(&Request::Leaving { input }).map(|mut v| wipe_value(&mut v))
    }

    /// Palette: cancel the recording of the palette
    pub fn voice_cancel(&mut self) -> Result<(), LinkErr> {
        self.request(&Request::VoiceCancel).map(|mut v| wipe_value(&mut v))
    }

    /// Palette: show `text` as a notice of the overlay
    pub fn notice(&mut self, text: SecretText, error: bool) -> Result<(), LinkErr> {
        self.request(&Request::Notice { text, error }).map(|mut v| wipe_value(&mut v))
    }

    /// Palette: hand over to another panel; the session ends with the reply
    pub fn handoff(&mut self, handoff: Handoff) -> Result<(), LinkErr> {
        self.request(&Request::Handoff(handoff)).map(|mut v| wipe_value(&mut v))
    }

    /// Ends the session (the overlay frees "one panel at a time" and the text output)
    pub fn close(mut self) {
        let _ = self.request(&Request::Close);
    }
}

impl Drop for Link {
    /// A panel that lets go of its link without [`Link::close`] (an error path, a panic) hangs up: the overlay ends the
    /// session at once and frees "one panel at a time" and the text output, instead of waiting for [`IDLE`]. A reply
    /// that is still queued is wiped
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
        wipe_value(&mut self.metadata);
        while let Ok(m) = self.replies.try_recv() {
            if let Message::Reply(mut v) = m {
                wipe_value(&mut v);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// The end of a Replace goes over the wire as it is; what this side does not know is not certain
    #[test]
    fn the_end_of_a_replace_is_read_as_it_was_told() {
        for outcome in Outcome::ALL {
            let event = Event::Replaced { outcome, reason: "why".into() };
            assert_eq!(Event::parse(&mut event.to_value()), Some(event));
        }
        let unknown = Event::parse(&mut json!({"event": "replaced", "result": "new"}));
        assert_eq!(unknown, Some(Event::Replaced { outcome: Outcome::Unclear, reason: String::new() }));
    }

    /// Review of 10c-1, N2: the one check of a handoff, for the panel and the overlay alike
    #[test]
    fn a_handoff_is_checked_against_the_fixed_sets() {
        use HandoffKind as K;
        let secret = |t: &str| SecretText::new(t.into());
        for (kind, error) in [
            (K::Ask { question: secret("") }, "Nothing to ask"),
            (K::Ask { question: secret(" \t\n") }, "Nothing to ask"),
            (K::TextAction { action: "rm-rf".into() }, "Unknown text action"),
            (K::TextAction { action: "".into() }, "Unknown text action"),
            (K::TextAction { action: "Explain".into() }, "Unknown text action"),
            (K::Diagnose { profile: Some("root".into()), unit: None, container: None }, "Unknown diagnosis profile"),
            (K::Diagnose { profile: Some("".into()), unit: None, container: None }, "Unknown diagnosis profile"),
        ] {
            assert_eq!(kind.check(), Err(error), "{kind:?}");
        }
        let fine = [
            K::Ask { question: secret("what is a monad?") },
            K::ExplainClipboard,
            K::Diagnose { profile: None, unit: Some(secret("a.service")), container: None },
        ]
        .into_iter()
        .chain(TEXT_ACTIONS.iter().map(|a| K::TextAction { action: (*a).into() }))
        .chain(DIAG_PROFILES.iter().map(|p| K::Diagnose { profile: Some((*p).into()), unit: None, container: None }));
        for kind in fine {
            assert_eq!(kind.check(), Ok(()), "{kind:?}");
        }
    }

    use super::*;

    #[test]
    fn requests_roundtrip_and_errors_name_no_content() {
        let reqs = [
            Request::Open { kind: KIND_ACTIONS.into(), secret: SecretText::new("geheim".into()) },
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

    /// Block 10c-1: the requests of the palette session round-trip, name no content in `Debug` and in their errors, and each
    /// kind of session may send exactly its own
    #[test]
    fn palette_requests_roundtrip_and_each_kind_may_send_only_its_own() {
        let handoffs = [
            HandoffKind::Ask { question: SecretText::new("geheim".into()) },
            HandoffKind::TextAction { action: "translate".into() },
            HandoffKind::ExplainClipboard,
            HandoffKind::Diagnose { profile: Some("unit".into()), unit: Some(SecretText::new("geheim.service".into())), container: None },
        ];
        let mut reqs = vec![
            Request::Shown,
            Request::Leaving { input: None },
            Request::VoiceCancel,
            Request::Notice { text: SecretText::new("geheim".into()), error: true },
        ];
        reqs.extend(
            handoffs
                .into_iter()
                .map(|kind| Request::Handoff(Handoff { kind, window: Some(7), app: Some("firefox".into()), target_id: SecretText::new("geheim-id".into()) })),
        );
        for r in &reqs {
            let line = r.to_line();
            let back = Request::parse(line.as_bytes()).unwrap_or_else(|e| panic!("{}: {e}", r.name()));
            assert_eq!(back.name(), r.name());
            assert!(!format!("{back:?}").contains("geheim"), "Debug shows no text: {back:?}");
            assert!(back.allowed_for(KIND_PALETTE) && !back.allowed_for(KIND_ACTIONS), "{}", back.name());
        }
        match Request::parse(reqs[7].to_line().as_bytes()).unwrap() {
            Request::Handoff(h) => {
                assert_eq!((h.window, h.app.as_deref(), h.target_id.as_str(), h.kind.intent()), (Some(7), Some("firefox"), "geheim-id", "diagnose"));
                match h.kind {
                    HandoffKind::Diagnose { profile, unit, container } => {
                        assert_eq!(
                            (profile.as_deref(), unit.as_ref().map(SecretText::as_str), container.is_none()),
                            (Some("unit"), Some("geheim.service"), true)
                        );
                    }
                    other => panic!("{other:?}"),
                }
            }
            other => panic!("{other:?}"),
        }
        // the requests of the text actions are not the palette's, and `panel_open` and `close` are both
        let actions = [
            Request::Chosen,
            Request::Settings,
            Request::Read,
            Request::Replace { window: 1, text: SecretText::new("x".into()) },
            Request::Copy { text: SecretText::new("x".into()) },
        ];
        for r in &actions {
            assert!(r.allowed_for(KIND_ACTIONS) && !r.allowed_for(KIND_PALETTE) && !r.allowed_for("other"), "{}", r.name());
        }
        for r in [Request::Close, Request::Open { kind: KIND_PALETTE.into(), secret: SecretText::default() }] {
            assert!(r.allowed_for(KIND_ACTIONS) && r.allowed_for(KIND_PALETTE) && !r.allowed_for("other"), "{}", r.name());
        }
        // the diagnosis: its window, signs of life, copies and the key, nothing else
        for (r, allowed) in [
            (Request::Shown, true),
            (Request::parse(br#"{"cmd":"alive"}"#).unwrap(), true),
            (Request::Copy { text: SecretText::new("x".into()) }, true),
            (Request::Chosen, true),
            (Request::Close, true),
            (Request::Settings, false),
            (Request::Read, false),
            (Request::Replace { window: 1, text: SecretText::new("x".into()) }, false),
            (Request::Leaving { input: None }, false),
            (Request::VoiceCancel, false),
            (Request::Notice { text: SecretText::new("x".into()), error: false }, false),
        ] {
            assert_eq!(r.allowed_for(KIND_DIAGNOSE), allowed, "{}", r.name());
        }
        assert_eq!(Request::Alive.to_line(), "{\"cmd\":\"alive\"}\n");
        assert!(Request::Alive.allowed_for(KIND_ACTIONS) && !Request::Alive.allowed_for(KIND_PALETTE));
        // errors name no content
        let long = "ä".repeat(MAX_NOTICE_CHARS + 1);
        for (line, err) in [
            (r#"{"cmd":"notice"}"#.to_string(), "the request needs text"),
            (r#"{"cmd":"notice","text":"geheim\u0007"}"#.to_string(), "the notice is not valid"),
            (format!(r#"{{"cmd":"notice","text":"{long}"}}"#), "the notice is not valid"),
            (r#"{"cmd":"handoff","handoff":"geheim","target_id":"x"}"#.to_string(), "unknown handoff"),
            (r#"{"cmd":"handoff","handoff":"ask","question":"geheim"}"#.to_string(), "handoff needs a valid target_id"),
            (r#"{"cmd":"handoff","handoff":"ask","target_id":"x"}"#.to_string(), "handoff needs a question"),
            (r#"{"cmd":"handoff","handoff":"ask","target_id":"x\u0007","question":"geheim"}"#.to_string(), "handoff needs a valid target_id"),
            (r#"{"cmd":"handoff","handoff":"text_action","target_id":"x","action":"geheim action"}"#.to_string(), "handoff needs an action"),
            (r#"{"cmd":"handoff","handoff":"explain_clipboard","target_id":"x","window":"geheim"}"#.to_string(), "handoff window is not a number"),
            (r#"{"cmd":"handoff","handoff":"diagnose","target_id":"x","profile":"geheim profile"}"#.to_string(), "handoff profile is not valid"),
        ] {
            assert_eq!(Request::parse(line.as_bytes()).unwrap_err(), err, "{line}");
        }
    }

    #[test]
    fn events_roundtrip_name_no_content_and_ignore_the_unknown() {
        let events = [
            Event::VoiceState(VoiceState::Listening),
            Event::VoicePartial { stable: SecretText::new("geheim".into()), tail: SecretText::new("geheim2".into()) },
            Event::VoiceLevel(0.25),
            Event::VoiceFinal { text: SecretText::new("geheim".into()) },
        ];
        for e in events {
            assert!(!format!("{e:?}").contains("geheim"), "Debug shows no text");
            let mut v = e.to_value();
            assert_eq!(Event::parse(&mut v), Some(e));
        }
        assert_eq!(Event::parse(&mut json!({"event": "voice_level", "level": 7.0})), Some(Event::VoiceLevel(1.0)), "clamped");
        for mut v in [
            json!({"event": "other"}),
            json!({"event": "voice_state", "state": "geheim"}),
            json!({"event": "voice_partial", "stable": "x"}),
            json!({"event": "voice_final", "text": 3}),
            json!({"event": 1}),
            json!({"ok": true}),
        ] {
            assert_eq!(Event::parse(&mut v), None, "{v}");
        }
    }

    #[test]
    fn wipe_value_empties_every_string() {
        let mut v = json!({"text": "geheim", "list": ["a", {"b": "c"}], "n": 3});
        wipe_value(&mut v);
        assert_eq!(v, json!({"text": "", "list": ["", {"b": ""}], "n": 3}));
    }

    // --- the panel's end against a server that the test plays --------------------------------------------------------

    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};

    fn dir(tag: &str) -> crate::test_dir::TestDir {
        let d = crate::test_dir::TestDir::at(std::env::temp_dir().join(format!("dictate-socket-panel-{tag}-{}", std::process::id())));
        crate::private_dir(&d).unwrap();
        d
    }

    /// The server's side of one session: it accepts, reads the `panel_open` line and answers it
    fn accepted(l: &UnixListener) -> BufReader<UnixStream> {
        let (s, _) = l.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut r = BufReader::new(s);
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        assert!(line.contains(OPEN), "{line}");
        writeln!(r.get_ref(), r#"{{"ok":true,"session":1}}"#).unwrap();
        r
    }

    /// Review of block 9c-2b-1, S1: a request that gets no reply in time ends the session. The reply that comes late is
    /// never taken for the reply of the next request, and the server sees the hang-up
    #[test]
    fn a_request_without_a_reply_ends_the_session() {
        let d = dir("noreply");
        let path = d.join("ui.sock");
        let l = UnixListener::bind(&path).unwrap();
        // the server answers the first `read` only when the test says so, after the panel gave up
        let (late_tx, late_rx) = mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let mut r = accepted(&l);
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            assert!(line.contains("\"read\""), "{line}");
            // the panel hangs up: the next read of this connection is the end of it, nothing else was sent
            line.clear();
            let n = r.read_line(&mut line).unwrap();
            let sent_after = (n, line.clone());
            late_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            // the late reply goes to a connection that is gone: it may fail, which is no matter
            let _ = writeln!(r.get_ref(), r#"{{"ok":true,"source":"selection","text":"spät"}}"#);
            sent_after
        });
        let (closed, on_closed) = {
            let log: Arc<Mutex<Vec<String>>> = Arc::default();
            let rec = log.clone();
            (log, move |reason: &str| rec.lock().unwrap().push(reason.to_string()))
        };
        let mut link = Link::open_waiting(&path, KIND_ACTIONS, crate::own_uid(), Duration::from_millis(300), SecretText::default(), on_closed, |_| {}).unwrap();
        assert!(matches!(link.read().unwrap_err(), LinkErr::Broken(_)));
        late_tx.send(()).unwrap();
        // the reader thread reports the end of the connection to the panel
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while closed.lock().unwrap().is_empty() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        // the first reason stays, although the reader reported `hangup` meanwhile
        // the late reply must not become the reply of a later request: every request is refused as closed
        for _ in 0..3 {
            assert_eq!(link.read().unwrap_err(), LinkErr::Closed(BROKEN.into()));
            assert_eq!(link.copy(SecretText::new("x".into())).unwrap_err(), LinkErr::Closed(BROKEN.into()));
        }
        assert_eq!(server.join().unwrap(), (0, String::new()), "the server saw the hang-up and nothing more");
        assert_eq!(*closed.lock().unwrap(), ["hangup"]);
    }

    /// Review of block 9c-2b-1, S2: a panel that drops its link without `close` hangs up at once
    #[test]
    fn dropping_the_link_hangs_up() {
        let d = dir("drop");
        let path = d.join("ui.sock");
        let l = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let mut r = accepted(&l);
            let mut line = String::new();
            r.read_line(&mut line).unwrap()
        });
        let link = Link::open(&path, KIND_ACTIONS, |_| {}).unwrap();
        assert_eq!(link.session(), 1);
        drop(link);
        assert_eq!(server.join().unwrap(), 0, "the server read the end of the connection, within its 10 s");
    }

    /// Block 10c-1: an event that the overlay pushes while a request waits is no reply. It reaches `on_event`, the request
    /// gets its own reply, and an unknown event or one of the wrong shape is dropped.
    #[test]
    fn a_pushed_event_is_never_the_reply_of_a_request() {
        let d = dir("event");
        let path = d.join("ui.sock");
        let l = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let mut r = accepted(&l);
            // pushed before any request
            writeln!(r.get_ref(), r#"{{"event":"voice_state","state":"listening"}}"#).unwrap();
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            assert!(line.contains("\"shown\""), "{line}");
            // events, an unknown one and a broken one come before the reply of the request
            writeln!(r.get_ref(), r#"{{"event":"voice_partial","stable":"ein","tail":"zwei"}}"#).unwrap();
            writeln!(r.get_ref(), r#"{{"event":"nothing"}}"#).unwrap();
            writeln!(r.get_ref(), r#"{{"event":"voice_level"}}"#).unwrap();
            writeln!(r.get_ref(), r#"{{"event":"voice_final","text":"fertig"}}"#).unwrap();
            writeln!(r.get_ref(), r#"{{"ok":true,"marker":"reply"}}"#).unwrap();
            line.clear();
            r.read_line(&mut line).unwrap()
        });
        let events: Arc<Mutex<Vec<Event>>> = Arc::default();
        let rec = events.clone();
        let mut link = Link::launched_as(&path, KIND_PALETTE, SecretText::default(), |_| {}, move |e| rec.lock().unwrap().push(e)).unwrap();
        // the reply is the reply, whatever came before it
        link.shown().unwrap();
        assert_eq!(
            *events.lock().unwrap(),
            vec![
                Event::VoiceState(VoiceState::Listening),
                Event::VoicePartial { stable: SecretText::new("ein".into()), tail: SecretText::new("zwei".into()) },
                Event::VoiceFinal { text: SecretText::new("fertig".into()) },
            ],
            "the events in order, the unknown and the broken one dropped"
        );
        drop(link);
        assert_eq!(server.join().unwrap(), 0, "the server saw the hang-up");
    }

    /// Review of block 9c-2b-1, S5: the panel's own check of the uid. A server of another uid gets nothing, not even the
    /// `panel_open`
    #[test]
    fn a_server_of_another_uid_is_sent_nothing() {
        let d = dir("otheruid");
        let path = d.join("ui.sock");
        let l = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut got = Vec::new();
            std::io::Read::read_to_end(&mut s, &mut got).unwrap();
            got
        });
        let e = Link::open_as(&path, KIND_ACTIONS, crate::own_uid().wrapping_add(1), |_| {}).err().expect("refused");
        assert_eq!(e, LinkErr::Refused(crate::OTHER_USER.to_string()));
        assert!(server.join().unwrap().is_empty(), "nothing was sent");
    }

    /// Review of PR #104, N2: shutting down `interrupt_handle` aborts an in-flight `read` before `reply_wait` expires
    /// and the server sees the hang-up at once.
    #[test]
    fn interrupt_handle_aborts_an_in_flight_request() {
        let d = dir("interrupt");
        let path = d.join("ui.sock");
        let l = UnixListener::bind(&path).unwrap();
        let (in_flight_tx, in_flight_rx) = mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let mut r = accepted(&l);
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            assert!(line.contains("\"read\""), "{line}");
            in_flight_tx.send(()).unwrap();
            // never answer the read: wait for the client to hang up via interrupt_handle
            line.clear();
            r.read_line(&mut line).unwrap()
        });
        let (closed, on_closed) = {
            let log: Arc<Mutex<Vec<String>>> = Arc::default();
            let rec = log.clone();
            (log, move |reason: &str| rec.lock().unwrap().push(reason.to_string()))
        };
        let mut link = Link::open_waiting(&path, KIND_ACTIONS, crate::own_uid(), Duration::from_secs(10), SecretText::default(), on_closed, |_| {}).unwrap();
        let interrupt = link.interrupt_handle().unwrap();
        let started = std::time::Instant::now();
        let reader = std::thread::spawn(move || link.read());
        in_flight_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        interrupt.shutdown().unwrap();
        let res = reader.join().unwrap();
        assert_eq!(res.err(), Some(LinkErr::Closed("hangup".into())));
        assert!(started.elapsed() < Duration::from_secs(5), "interrupted read must unblock before reply_wait");
        assert_eq!(server.join().unwrap(), 0, "the server saw the hang-up");
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while closed.lock().unwrap().is_empty() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(*closed.lock().unwrap(), ["hangup"]);
    }

    /// Review of PR 110, finding 4: `leaving` may carry the chosen input in `text`, within the limits of the history
    #[test]
    fn leaving_carries_a_valid_input_only() {
        let line = Request::Leaving { input: Some(SecretText::new("open firefox".into())) }.to_line();
        assert_eq!(line.trim(), r#"{"cmd":"leaving","text":"open firefox"}"#);
        match Request::parse(line.as_bytes()).unwrap() {
            Request::Leaving { input } => assert_eq!(input.as_ref().map(SecretText::as_str), Some("open firefox")),
            other => panic!("{other:?}"),
        }
        assert!(matches!(Request::parse(br#"{"cmd":"leaving"}"#).unwrap(), Request::Leaving { input: None }));
        let at_limit = "a".repeat(HISTORY_ENTRY_CHARS);
        let over = "a".repeat(HISTORY_ENTRY_CHARS + 1);
        for (text, ok) in [(at_limit.as_str(), true), (over.as_str(), false), ("", false), ("   ", false), ("a\nb", false), ("a\u{7}b", false), ("ä ö ü", true)]
        {
            let line = serde_json::json!({"cmd": "leaving", "text": text}).to_string();
            assert_eq!(Request::parse(line.as_bytes()).is_ok(), ok, "{}", text.len());
        }
        assert_eq!(Request::parse(br#"{"cmd":"leaving","text":5}"#).map(|r| r.name()), Ok("leaving"), "a non-text field is dropped");
        assert!(!format!("{:?}", Request::Leaving { input: Some(SecretText::new("geheim".into())) }).contains("geheim"));
        assert!(Request::Leaving { input: None }.allowed_for(KIND_PALETTE) && !Request::Leaving { input: None }.allowed_for(KIND_ACTIONS));
        assert_eq!(history_reply(vec![SecretText::new("a".into()), SecretText::new("b".into())]), json!({"ok": true, "history": ["a", "b"]}));
    }
}
