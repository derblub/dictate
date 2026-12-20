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

//! The overlay's side of the panel session on `ui.sock` (phase 1, block 9c-2b of `PLAN-phase-1-core-split.md`) as an
//! automaton without sockets and GTK: `bin/dictate-ui/panel_link.rs` feeds it the requests of the connections and carries
//! out its [`Effect`]s (write a reply, hang up, read the selection, type, copy, stop the text output). Wire types and the
//! panel's client are in `dictate_socket::panel`, the contract in `docs/interfaces/actions.md`.
//!
//! Rules (decisions (3) and (4) of 18.12.2026, decision 2 of 9c-2b):
//! - One session at a time, and only while no panel of the overlay is open and the desktop is not locked. A new
//!   `panel_open` while a panel is open closes that panel and is refused (the panel shortcut toggles, as before).
//! - The session is its connection: requests of another connection never reach the automaton (the server refuses them
//!   with `no panel session`), and every effect names the connection it belongs to.
//! - `read` after the window check of the server ([`Effect::StartRead`]), until one succeeded (a failed check or read
//!   may be asked again; it gave nothing); `replace` once and `copy` only after a successful read of the same session.
//! - Lock, another panel of the overlay, an idle session or a hang-up end the session; the text output is blocked while
//!   a session is open (focus at the panel) and free again before Replace and at the end.
//!
//! Texts are [`SecretText`] and never logged.

use dictate_guard::SecretText;
use dictate_socket::panel::{Closed, Request, KIND_ACTIONS};

/// The source the overlay reads for a session (the palette's sources follow in 9c-2b-2)
pub const SOURCE_SELECTION: &str = "selection";

/// A reply on a session
#[derive(Debug)]
pub enum Reply {
    /// `panel_open` accepted, with the session's number
    Opened(u64),
    Ok,
    /// The text of the source
    Read {
        source: &'static str,
        text: SecretText,
    },
    Error(String),
}

/// What the overlay carries out
#[derive(Debug)]
pub enum Effect {
    /// Write `reply` on connection `id`
    Reply {
        id: u64,
        reply: Reply,
    },
    /// Write the error `error` on connection `id` and hang up
    Refuse {
        id: u64,
        error: String,
    },
    /// Send the event `closed` with `reason` on connection `id` and hang up
    Close {
        id: u64,
        reason: Closed,
    },
    /// Hang up connection `id` after its replies (the panel closed the session)
    End {
        id: u64,
    },
    /// Block (`true`) or free the text output: nothing is typed into the panel while a session is open
    Output {
        blocked: bool,
    },
    /// Close the panel that the overlay shows itself, or cancel its opening (one panel at a time)
    CloseOwn,
    Chosen,
    Settings,
    /// Check that the focused window is the panel window of process `pid`, then read the selection; the result goes to
    /// [`PanelLink::read_done`]
    StartRead {
        id: u64,
        pid: u32,
    },
    /// Put `text` into the clipboard; the result goes to [`PanelLink::copy_done`]
    StartCopy {
        id: u64,
        text: SecretText,
    },
    /// Type `text` into `window` (an output job, as the Replace of the built-in panel)
    Replace {
        text: SecretText,
        window: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    No,
    Reading,
    Done,
}

#[derive(Debug)]
struct Session {
    id: u64,
    pid: u32,
    read: Read,
    copying: bool,
    replaced: bool,
    seen: bool,
}

/// The session of the overlay (at most one)
#[derive(Debug, Default)]
pub struct PanelLink {
    cur: Option<Session>,
}

impl PanelLink {
    pub fn new() -> PanelLink {
        PanelLink::default()
    }

    /// Is a session open?
    pub fn is_open(&self) -> bool {
        self.cur.is_some()
    }

    /// The connection of the open session
    pub fn current(&self) -> Option<u64> {
        self.cur.as_ref().map(|s| s.id)
    }

    /// `panel_open` of `kind` on connection `id` from process `pid`. `own_open`: the overlay shows a panel itself or is
    /// opening one; `locked`: the desktop is locked
    pub fn open(&mut self, id: u64, pid: u32, kind: &str, own_open: bool, locked: bool) -> Vec<Effect> {
        if kind != KIND_ACTIONS {
            return vec![Effect::Refuse { id, error: "unknown panel kind".into() }];
        }
        if locked {
            return vec![Effect::Refuse { id, error: "the session is locked".into() }];
        }
        if let Some(open) = self.cur.take() {
            return vec![
                Effect::Close { id: open.id, reason: Closed::Toggled },
                Effect::Output { blocked: false },
                Effect::Refuse { id, error: "a panel was open; it was closed".into() },
            ];
        }
        if own_open {
            return vec![Effect::CloseOwn, Effect::Refuse { id, error: "a panel was open; it was closed".into() }];
        }
        self.cur = Some(Session { id, pid, read: Read::No, copying: false, replaced: false, seen: false });
        vec![Effect::Output { blocked: true }, Effect::Reply { id, reply: Reply::Opened(id) }]
    }

    /// A request on connection `id` after its `panel_open`
    pub fn request(&mut self, id: u64, req: Request) -> Vec<Effect> {
        let Some(s) = self.cur.as_mut().filter(|s| s.id == id) else {
            // a connection whose session ended (the server hangs it up): nothing is served
            return vec![Effect::Refuse { id, error: dictate_socket::panel::NO_SESSION.into() }];
        };
        let error = |e: &str| vec![Effect::Reply { id, reply: Reply::Error(e.into()) }];
        match req {
            Request::Open { .. } => error("the session is open already"),
            Request::Chosen if s.read != Read::Done => error("nothing was read in this session"),
            Request::Chosen => vec![Effect::Chosen, Effect::Reply { id, reply: Reply::Ok }],
            Request::Settings => vec![Effect::Settings, Effect::Reply { id, reply: Reply::Ok }],
            Request::Read if s.read != Read::No => error("the text was read already"),
            Request::Read => {
                s.read = Read::Reading;
                vec![Effect::StartRead { id, pid: s.pid }]
            }
            Request::Replace { .. } | Request::Copy { .. } if s.read != Read::Done => error("nothing was read in this session"),
            Request::Replace { .. } if s.replaced => error("replaced already"),
            Request::Replace { window, text } => {
                s.replaced = true;
                // the panel is hidden: its Replace and later dictation may type again
                if text.as_str().is_empty() {
                    // as the built-in panel: an empty text only closes it, nothing is queued or typed
                    return vec![Effect::Output { blocked: false }, Effect::Reply { id, reply: Reply::Ok }];
                }
                vec![Effect::Output { blocked: false }, Effect::Replace { text, window }, Effect::Reply { id, reply: Reply::Ok }]
            }
            Request::Copy { .. } if s.copying => error("a copy is running"),
            Request::Copy { text } => {
                s.copying = true;
                vec![Effect::StartCopy { id, text }]
            }
            Request::Close => {
                self.cur = None;
                vec![Effect::Output { blocked: false }, Effect::Reply { id, reply: Reply::Ok }, Effect::End { id }]
            }
        }
    }

    pub fn seen(&mut self, id: u64) {
        if let Some(s) = self.cur.as_mut().filter(|s| s.id == id) {
            s.seen = true;
        }
    }
    pub fn deadline(&mut self, id: u64) -> Vec<Effect> {
        if self.cur.as_ref().is_some_and(|s| s.id == id && !s.seen) {
            return self.end(Closed::NoWindow);
        }
        vec![]
    }

    /// The selection was read for connection `id` (or the check or the read failed); a late result is dropped
    pub fn read_done(&mut self, id: u64, res: Result<SecretText, String>) -> Vec<Effect> {
        let Some(s) = self.cur.as_mut().filter(|s| s.id == id && s.read == Read::Reading) else { return vec![] };
        match res {
            Ok(text) => {
                s.read = Read::Done;
                vec![Effect::Reply { id, reply: Reply::Read { source: SOURCE_SELECTION, text } }]
            }
            Err(e) => {
                // nothing was read: the panel may ask again (the window check runs again)
                s.read = Read::No;
                vec![Effect::Reply { id, reply: Reply::Error(e) }]
            }
        }
    }

    /// The copy of connection `id` is done
    pub fn copy_done(&mut self, id: u64, res: Result<(), String>) -> Vec<Effect> {
        let Some(s) = self.cur.as_mut().filter(|s| s.id == id && s.copying) else { return vec![] };
        s.copying = false;
        vec![Effect::Reply { id, reply: res.map_or_else(Reply::Error, |()| Reply::Ok) }]
    }

    /// Connection `id` was closed by the panel (`idle`: no request for `IDLE`, the server hangs it up)
    pub fn gone(&mut self, id: u64, idle: bool) -> Vec<Effect> {
        if self.current() != Some(id) {
            return vec![];
        }
        self.cur = None;
        let mut out = vec![Effect::Output { blocked: false }];
        if idle {
            out.push(Effect::Close { id, reason: Closed::Idle });
        }
        out
    }

    /// The desktop was locked (or goes to sleep): end the session
    pub fn lock(&mut self) -> Vec<Effect> {
        self.end(Closed::Locked)
    }

    /// The overlay is asked for a panel of its own (a shortcut or the palette's handoff): an open session closes, and
    /// the overlay opens nothing (one panel at a time). `true`: a session was open
    pub fn own_panel_asked(&mut self) -> (bool, Vec<Effect>) {
        let open = self.is_open();
        (open, self.end(Closed::AnotherPanel))
    }

    fn end(&mut self, reason: Closed) -> Vec<Effect> {
        match self.cur.take() {
            Some(s) => vec![Effect::Close { id: s.id, reason }, Effect::Output { blocked: false }],
            None => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> SecretText {
        SecretText::new(s.into())
    }

    /// Names of the effects, for comparisons (texts are not compared through `Debug`)
    fn names(effects: &[Effect]) -> Vec<String> {
        effects
            .iter()
            .map(|e| match e {
                Effect::Reply { id, reply } => format!(
                    "reply {id} {}",
                    match reply {
                        Reply::Opened(n) => format!("opened {n}"),
                        Reply::Ok => "ok".into(),
                        Reply::Read { source, text } => format!("read {source} {}", text.as_str()),
                        Reply::Error(e) => format!("error {e}"),
                    }
                ),
                Effect::Refuse { id, error } => format!("refuse {id} {error}"),
                Effect::Close { id, reason } => format!("close {id} {}", reason.as_str()),
                Effect::End { id } => format!("end {id}"),
                Effect::Output { blocked } => format!("output blocked {blocked}"),
                Effect::CloseOwn => "close own".into(),
                Effect::StartRead { id, pid } => format!("start read {id} {pid}"),
                Effect::StartCopy { id, text } => format!("start copy {id} {}", text.as_str()),
                Effect::Chosen => "chosen".into(),
                Effect::Settings => "settings".into(),
                Effect::Replace { text, window } => format!("replace {window} {}", text.as_str()),
            })
            .collect()
    }

    fn opened() -> PanelLink {
        let mut l = PanelLink::new();
        assert_eq!(names(&l.open(1, 100, KIND_ACTIONS, false, false)), ["output blocked true", "reply 1 opened 1"]);
        l
    }

    #[test]
    fn a_session_reads_once_then_replaces_once_and_copies() {
        let mut l = opened();
        assert_eq!(names(&l.request(1, Request::Replace { window: 7, text: text("x") })), ["reply 1 error nothing was read in this session"]);
        assert_eq!(names(&l.request(1, Request::Copy { text: text("x") })), ["reply 1 error nothing was read in this session"]);
        assert_eq!(names(&l.request(1, Request::Read)), ["start read 1 100"]);
        assert_eq!(names(&l.request(1, Request::Read)), ["reply 1 error the text was read already"]);
        assert_eq!(names(&l.read_done(1, Ok(text("hallo")))), ["reply 1 read selection hallo"]);
        assert!(l.read_done(1, Ok(text("again"))).is_empty(), "a second result is dropped");
        assert_eq!(names(&l.request(1, Request::Copy { text: text("a") })), ["start copy 1 a"]);
        assert_eq!(names(&l.request(1, Request::Copy { text: text("b") })), ["reply 1 error a copy is running"]);
        assert_eq!(names(&l.copy_done(1, Err("busy".into()))), ["reply 1 error busy"]);
        assert_eq!(names(&l.request(1, Request::Replace { window: 7, text: text("neu") })), ["output blocked false", "replace 7 neu", "reply 1 ok"]);
        assert_eq!(names(&l.request(1, Request::Replace { window: 7, text: text("neu") })), ["reply 1 error replaced already"]);
        assert_eq!(names(&l.request(1, Request::Close)), ["output blocked false", "reply 1 ok", "end 1"]);
        assert!(!l.is_open());
        assert_eq!(names(&l.request(1, Request::Read)), ["refuse 1 no panel session"]);
    }

    /// Review of block 9c-2b-1, N5: as the built-in panel, a Replace with an empty text queues no job
    #[test]
    fn an_empty_replace_types_nothing() {
        let mut l = opened();
        l.request(1, Request::Read);
        l.read_done(1, Ok(text("hallo")));
        assert_eq!(names(&l.request(1, Request::Replace { window: 7, text: text("") })), ["output blocked false", "reply 1 ok"]);
        assert_eq!(names(&l.request(1, Request::Replace { window: 7, text: text("neu") })), ["reply 1 error replaced already"]);
    }

    #[test]
    fn a_failed_read_gives_nothing_and_may_be_asked_again() {
        let mut l = opened();
        l.request(1, Request::Read);
        assert_eq!(names(&l.read_done(1, Err("The panel window does not have the focus".into()))), ["reply 1 error The panel window does not have the focus"]);
        assert_eq!(names(&l.request(1, Request::Copy { text: text("a") })), ["reply 1 error nothing was read in this session"]);
        // asked again: the window check runs again
        assert_eq!(names(&l.request(1, Request::Read)), ["start read 1 100"]);
        assert_eq!(names(&l.read_done(1, Ok(text("hallo")))), ["reply 1 read selection hallo"]);
        assert_eq!(names(&l.request(1, Request::Read)), ["reply 1 error the text was read already"]);
    }

    #[test]
    fn one_panel_at_a_time() {
        // a second panel_open closes the open session and is refused (the shortcut toggles)
        let mut l = opened();
        assert_eq!(names(&l.open(2, 200, KIND_ACTIONS, false, false)), ["close 1 toggled", "output blocked false", "refuse 2 a panel was open; it was closed"]);
        assert!(!l.is_open());
        // a panel of the overlay is open: it closes, nothing opens
        assert_eq!(names(&l.open(3, 300, KIND_ACTIONS, true, false)), ["close own", "refuse 3 a panel was open; it was closed"]);
        assert!(!l.is_open());
        // a panel of the overlay is asked for while a session is open: the session closes, the overlay opens nothing
        let mut l = opened();
        let (was_open, out) = l.own_panel_asked();
        assert!(was_open);
        assert_eq!(names(&out), ["close 1 another_panel", "output blocked false"]);
        let (was_open, out) = l.own_panel_asked();
        assert!(!was_open && out.is_empty());
        // requests of a connection that is not the session
        let mut l = opened();
        assert_eq!(names(&l.request(9, Request::Read)), ["refuse 9 no panel session"]);
        assert!(l.read_done(9, Ok(text("x"))).is_empty());
        assert!(l.copy_done(9, Ok(())).is_empty());
        assert!(l.gone(9, false).is_empty());
        assert_eq!(l.current(), Some(1));
    }

    #[test]
    fn lock_ends_the_session_and_refuses_a_new_one() {
        let mut l = opened();
        l.request(1, Request::Read);
        assert_eq!(names(&l.lock()), ["close 1 locked", "output blocked false"]);
        assert!(l.read_done(1, Ok(text("late"))).is_empty(), "a read that ends after the lock goes nowhere");
        assert!(l.lock().is_empty());
        assert_eq!(names(&l.open(2, 200, KIND_ACTIONS, false, true)), ["refuse 2 the session is locked"]);
        assert!(!l.is_open());
    }

    #[test]
    fn a_hang_up_or_idle_session_frees_the_output() {
        let mut l = opened();
        assert_eq!(names(&l.gone(1, false)), ["output blocked false"]);
        let mut l = opened();
        assert_eq!(names(&l.gone(1, true)), ["output blocked false", "close 1 idle"]);
        assert_eq!(names(&PanelLink::new().open(1, 1, "palette", false, false)), ["refuse 1 unknown panel kind"]);
    }
}

#[test]
fn only_a_verified_window_survives_the_deadline() {
    let mut l = PanelLink::new();
    l.open(1, 2, KIND_ACTIONS, false, false);
    l.request(1, Request::Read);
    l.seen(7);
    assert!(matches!(l.deadline(1).as_slice(), [Effect::Close { reason: Closed::NoWindow, .. }, Effect::Output { blocked: false }]));
    l.open(2, 2, KIND_ACTIONS, false, false);
    l.seen(2);
    assert!(l.deadline(2).is_empty());
    assert_eq!(l.current(), Some(2));
}
