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
//! - One session at a time, and only while the desktop is not locked. A new
//!   `panel_open` while a session is open is refused without closing the open session (the overlay toggles via its
//!   shortcut handler before issuing a launch ticket).
//! - The session is its connection: requests of another connection never reach the automaton (the server refuses them
//!   with `no panel session`), and every effect names the connection it belongs to.
//! - `read` after the window check of the server ([`Effect::StartRead`]), until one succeeded (a failed check or read
//!   may be asked again; it gave nothing); `replace` once and `copy` only after a successful read of the same session.
//! - Lock, another panel of the overlay, an idle session or a hang-up end the session; the text output is blocked while
//!   a session is open (focus at the panel) and free again before Replace and at the end.
//! - Two kinds of session (block 10c-1). `actions` reads, copies and replaces; `palette` (the command palette's panel)
//!   never touches the text, but tells the overlay that its window is shown (`shown`: the focus check that marks the
//!   window as verified within the opening deadline), that it is leaving (`leaving`), cancels its recording
//!   (`voice_cancel`), asks for a notice (`notice`) and hands over to another panel (`handoff`). One check at the top of
//!   [`PanelLink::request`] ([`Request::allowed_for`]) decides which requests a kind may send, before any request is looked
//!   at, so neither kind can reach the arms of the other. Every way out of a palette session cancels the recording of the
//!   palette ([`Effect::VoiceCancel`]), and the overlay pushes voice events only while [`PanelLink::takes_voice`].
//!
//! - A third kind since block 11b, `diagnose`: `shown` as the palette, then `copy` (the report) and `chosen` (the deferred
//!   `pal_chosen` after a handoff), both only from a verified window. It never reads the selection and never types.
//!
//! Texts are [`SecretText`] and never logged.

use dictate_guard::SecretText;
use dictate_socket::panel::{
    valid_history_entry, Closed, HandoffKind, Outcome, Request, DIAG_PROFILES, HISTORY_MAX, KIND_ACTIONS, KIND_DIAGNOSE, KIND_PALETTE, NOT_ALLOWED,
    TEXT_ACTIONS,
};

/// The kind of a panel session
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The text actions panel: selection, Replace, Copy
    Actions,
    /// The command palette's panel: no text, notices, handoffs and the recording of the palette
    Palette,
    /// The panel of the Linux diagnosis: Copy of the report, nothing else of the text
    Diagnose,
}

impl Kind {
    /// The kind of a wire name; `None` for any other
    pub fn of(wire: &str) -> Option<Kind> {
        match wire {
            KIND_ACTIONS => Some(Kind::Actions),
            KIND_PALETTE => Some(Kind::Palette),
            KIND_DIAGNOSE => Some(Kind::Diagnose),
            _ => None,
        }
    }

    /// The name on the wire
    pub fn wire(self) -> &'static str {
        match self {
            Kind::Actions => KIND_ACTIONS,
            Kind::Palette => KIND_PALETTE,
            Kind::Diagnose => KIND_DIAGNOSE,
        }
    }
}

/// The source the overlay reads for a session (the palette's sources follow in 9c-2b-2)
pub const SOURCE_SELECTION: &str = "selection";

/// A reply on a session
#[derive(Debug)]
pub enum Reply {
    /// `panel_open` accepted, with the session's number
    Opened(u64),
    Ok,
    /// `replace` accepted; its end follows ([`Effect::Replaced`])
    Replacing,
    /// The answer to a verified `shown` of the palette: the remembered inputs, oldest first
    History(Vec<SecretText>),
    /// The text of the source
    Read {
        source: &'static str,
        text: SecretText,
    },
    Error(String),
}

/// What the palette's panel asks the overlay to open instead of itself, checked against the fixed sets (the text actions
/// that exist, the diagnosis profiles): the free texts (question, search terms) are [`SecretText`], so they are wiped
/// wherever they end and `Debug` never shows them
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handoff {
    Ask { question: SecretText },
    TextAction { action: &'static str },
    ExplainClipboard,
    Diagnose { profile: Option<&'static str>, unit: Option<SecretText>, container: Option<SecretText> },
}

impl Handoff {
    /// The handoff of `kind`. The check is the one of [`HandoffKind::check`] (shared with the panel, which refuses before it
    /// asks); the name is then looked up in the fixed sets, so the result carries a `&'static str` and never text of the
    /// wire. The error names no content
    pub fn from_wire(kind: &HandoffKind) -> Result<Handoff, &'static str> {
        kind.check()?;
        Ok(match kind {
            HandoffKind::Ask { question } => Handoff::Ask { question: question.clone() },
            HandoffKind::TextAction { action } => {
                Handoff::TextAction { action: TEXT_ACTIONS.iter().find(|a| **a == action.as_str()).ok_or("Unknown text action")? }
            }
            HandoffKind::ExplainClipboard => Handoff::ExplainClipboard,
            HandoffKind::Diagnose { profile, unit, container } => Handoff::Diagnose {
                profile: match profile {
                    None => None,
                    Some(p) => Some(*DIAG_PROFILES.iter().find(|x| **x == p.as_str()).ok_or("Unknown diagnosis profile")?),
                },
                unit: unit.clone(),
                container: container.clone(),
            },
        })
    }
}

/// A handoff of the palette's panel, checked: the panel that takes over, the window that had the focus before the palette
/// opened, and the target for the deferred `pal_chosen` (a [`SecretText`], wiped on every way out). `Debug` shows only the
/// intent
pub struct Handover {
    pub handoff: Handoff,
    pub intent: &'static str,
    pub window: Option<u64>,
    pub app: Option<String>,
    pub target_id: SecretText,
}

impl std::fmt::Debug for Handover {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Handover").field("intent", &self.intent).finish_non_exhaustive()
    }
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
    /// Palette: check that the focused window is the panel window of process `pid` (up to 3 s); the result goes to
    /// [`PanelLink::shown_done`]
    StartShown {
        id: u64,
        pid: u32,
    },
    /// Show `text` as a notice of the overlay (`error`: as an error); the panel asked for it
    Notice {
        text: SecretText,
        error: bool,
    },
    /// Cancel the recording of the palette: the session ended, the panel is leaving or it asked for it. The overlay
    /// discards the recording and its final text
    VoiceCancel,
    /// The palette hands over to another panel. The session has ended already (in the same step), so the overlay may
    /// open the other panel at once
    Handoff(Handover),
    /// The panel of connection `id` hung up while its Replace runs: it no longer waits for the end and offers the text for Copy,
    /// so a Replace that comes now could insert it a second time. Stop it
    StopReplace {
        id: u64,
    },
    /// The panel process `pid` hung up without ending its session, after it had asked for a Replace: it may go on showing the
    /// text, and no session closes it any more
    Left {
        pid: u32,
    },
    /// The Replace of connection `id` has ended: push the event
    Replaced {
        id: u64,
        outcome: Outcome,
        reason: String,
    },
    /// Type `text` into `window` (an output job, as the Replace of the built-in panel); its end goes to
    /// [`PanelLink::replace_done`]
    Replace {
        id: u64,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    No,
    /// The focus check of `shown` runs
    Checking,
    Done,
}

#[derive(Debug)]
struct Session {
    id: u64,
    pid: u32,
    kind: Kind,
    read: Read,
    copying: bool,
    replaced: bool,
    /// The output job of its Replace has not ended: the panel is hidden and waits for the end
    replacing: bool,
    seen: bool,
    /// Palette and diagnosis: the window was shown and verified
    shown: Shown,
    /// Palette: the panel is leaving, no voice event is pushed any more
    leaving: bool,
    /// Palette: the input of the chosen command went into the history of this session (once)
    remembered: bool,
}

impl Session {
    /// Has the session done what `copy`, `replace` and `chosen` need? The text actions read the selection, the diagnosis has
    /// a verified window (it reads nothing here). The palette may send none of the three
    fn ready(&self) -> Result<(), &'static str> {
        match self.kind {
            Kind::Diagnose if self.shown != Shown::Done => Err("the window was not shown"),
            Kind::Diagnose => Ok(()),
            Kind::Actions | Kind::Palette if self.read != Read::Done => Err("nothing was read in this session"),
            Kind::Actions | Kind::Palette => Ok(()),
        }
    }

    /// What a session of this kind frees when it ends: the text output and, for the palette, its recording. A palette that
    /// said `leaving` freed both then (its window is gone, the session only waits for the result of a command): ending it
    /// frees nothing a second time, or a dictation that began meanwhile would be cancelled and its output blocked again
    fn released(&self) -> Vec<Effect> {
        if self.leaving {
            return vec![];
        }
        let mut out = vec![Effect::Output { blocked: false }];
        if self.kind == Kind::Palette {
            out.push(Effect::VoiceCancel);
        }
        out
    }
}

/// Adds `text` to `history` as the newest entry: an equal older one moves up, and the oldest leaves (wiped) beyond
/// [`HISTORY_MAX`]
fn remember(history: &mut Vec<SecretText>, text: SecretText) {
    history.retain(|h| h.as_str() != text.as_str());
    history.push(text);
    if history.len() > HISTORY_MAX {
        history.drain(..history.len() - HISTORY_MAX);
    }
}

/// The session of the overlay (at most one)
#[derive(Debug, Default)]
pub struct PanelLink {
    cur: Option<Session>,
    /// The inputs of the palette's windows, oldest first, at most [`HISTORY_MAX`]: in memory only, never written, never
    /// logged, wiped when an entry leaves (`SecretText`). It outlives the sessions, as the single palette of the overlay
    /// did before the window became a program of its own (review of PR 110, finding 4)
    history: Vec<SecretText>,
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

    /// The kind of the open session
    pub fn kind(&self) -> Option<Kind> {
        self.cur.as_ref().map(|s| s.kind)
    }

    /// Does an open palette session take the recording of the palette? Its window is verified (`shown`, so the user sees
    /// what is dictated into it) and it is not leaving. Then the overlay pushes the voice events
    /// ([`dictate_socket::panel::Event`]) to it (review of 10c-1, N1)
    pub fn takes_voice(&self) -> bool {
        self.cur.as_ref().is_some_and(|s| s.kind == Kind::Palette && !s.leaving && s.shown == Shown::Done)
    }

    /// Is the open session a palette whose panel said `leaving` (its window is gone, it waits for a command)?
    pub fn palette_leaving(&self) -> bool {
        self.cur.as_ref().is_some_and(|s| s.kind == Kind::Palette && s.leaving)
    }

    /// Does the Replace of the open session run? Its panel is hidden and holds the text until the end is known, so no shortcut
    /// ends the session
    pub fn replacing(&self) -> bool {
        self.cur.as_ref().is_some_and(|s| s.replacing)
    }

    /// Is a palette session open whose window is not verified yet (and not leaving)? A recording that starts now belongs
    /// to nobody: the output is blocked while a session is open, and the palette does not take it yet, so the overlay
    /// refuses to start it, with a notice (review of 10c-1, N1)
    pub fn palette_pending(&self) -> bool {
        self.cur.as_ref().is_some_and(|s| s.kind == Kind::Palette && !s.leaving && s.shown != Shown::Done)
    }

    /// `panel_open` of `kind` on connection `id` from process `pid`. An unknown kind never gets here from the wire (the launch
    /// ticket carries its kind and `redeem` refuses any other first, with `no panel session`); the refusal here is defence in
    /// depth, and its test is the only way to reach it (review of 10c-1, N4). `own_open`: the overlay shows a panel itself or is
    /// opening one; `locked`: the desktop is locked
    pub fn open(&mut self, id: u64, pid: u32, kind: &str, locked: bool) -> Vec<Effect> {
        let Some(kind) = Kind::of(kind) else {
            return vec![Effect::Refuse { id, error: "unknown panel kind".into() }];
        };
        if locked {
            return vec![Effect::Refuse { id, error: "the session is locked".into() }];
        }
        if self.cur.is_some() {
            return vec![Effect::Refuse { id, error: "a panel is open already".into() }];
        }
        self.cur = Some(Session {
            id,
            pid,
            kind,
            read: Read::No,
            copying: false,
            replaced: false,
            replacing: false,
            seen: false,
            shown: Shown::No,
            leaving: false,
            remembered: false,
        });
        vec![Effect::Output { blocked: true }, Effect::Reply { id, reply: Reply::Opened(id) }]
    }

    /// A request on connection `id` after its `panel_open`
    pub fn request(&mut self, id: u64, req: Request) -> Vec<Effect> {
        let Some(s) = self.cur.as_mut().filter(|s| s.id == id) else {
            // a connection whose session ended (the server hangs it up): nothing is served
            return vec![Effect::Refuse { id, error: dictate_socket::panel::NO_SESSION.into() }];
        };
        let error = |e: &str| vec![Effect::Reply { id, reply: Reply::Error(e.into()) }];
        // the one check of the rights of a kind, before anything else is looked at: no kind reaches an arm of the other
        if !req.allowed_for(s.kind.wire()) {
            return error(NOT_ALLOWED);
        }
        if matches!(req, Request::Chosen | Request::Replace { .. } | Request::Copy { .. }) {
            if let Err(e) = s.ready() {
                return error(e);
            }
        }
        match req {
            Request::Alive => vec![Effect::Reply { id, reply: Reply::Ok }],
            Request::Open { .. } => error("the session is open already"),
            Request::Shown if s.shown != Shown::No => error("the window was shown already"),
            Request::Shown => {
                s.shown = Shown::Checking;
                vec![Effect::StartShown { id, pid: s.pid }]
            }
            // The window is gone (hidden for a command, or closing): the recording of the palette ends and the text
            // output is free again, whatever the session still waits for (the result of a command may take seconds; a
            // dictation that starts meanwhile goes to the focused window). Review of PR 110, finding 2. The input of the
            // command that was chosen goes into the history, once, from a verified window only (finding 4); a second
            // `leaving` is accepted for that alone (a vanishing window says `leaving` before the command starts)
            Request::Leaving { input } => {
                let keep = input.filter(|t| s.shown == Shown::Done && !s.remembered && valid_history_entry(t.as_str()));
                if s.leaving && keep.is_none() {
                    return error("the panel is leaving already");
                }
                let first = !s.leaving;
                s.leaving = true;
                let mut out = if first { vec![Effect::VoiceCancel, Effect::Output { blocked: false }] } else { vec![] };
                if let Some(text) = keep {
                    s.remembered = true;
                    remember(&mut self.history, text);
                }
                out.push(Effect::Reply { id, reply: Reply::Ok });
                out
            }
            Request::VoiceCancel => vec![Effect::VoiceCancel, Effect::Reply { id, reply: Reply::Ok }],
            // a window that was never verified (`shown`) has nothing to say to the user or to hand over
            Request::Notice { .. } | Request::Handoff(_) if s.shown != Shown::Done => error("the window was not shown"),
            Request::Notice { text, error } => vec![Effect::Notice { text, error }, Effect::Reply { id, reply: Reply::Ok }],
            Request::Handoff(h) => {
                // the same fixed sets as the built-in palette; a refused handoff leaves the session as it was
                let handoff = match Handoff::from_wire(&h.kind) {
                    Ok(handoff) => handoff,
                    Err(e) => return error(e),
                };
                let handover = Handover { handoff, intent: h.kind.intent(), window: h.window, app: h.app.clone(), target_id: h.target_id.clone() };
                // the session ends in this step: the overlay opens the other panel after it, with no request in between
                let mut out = s.released();
                self.cur = None;
                out.extend([Effect::Reply { id, reply: Reply::Ok }, Effect::End { id }, Effect::Handoff(handover)]);
                out
            }
            Request::Chosen => vec![Effect::Chosen, Effect::Reply { id, reply: Reply::Ok }],
            Request::Settings => vec![Effect::Settings, Effect::Reply { id, reply: Reply::Ok }],
            Request::Read if s.read != Read::No => error("the text was read already"),
            Request::Read => {
                s.read = Read::Reading;
                vec![Effect::StartRead { id, pid: s.pid }]
            }
            Request::Replace { .. } if s.replaced => error("replaced already"),
            Request::Replace { window, text } => {
                s.replaced = true;
                // the panel hides as soon as it has the reply: its Replace and later dictation may type again. The Replace itself waits
                // for the focus of its window. The session stays: the panel keeps the text until it knows the end
                if text.as_str().is_empty() {
                    // as the built-in panel: an empty text only closes it, nothing is queued or typed
                    return vec![Effect::Output { blocked: false }, Effect::Reply { id, reply: Reply::Ok }];
                }
                s.replacing = true;
                vec![Effect::Output { blocked: false }, Effect::Replace { id, text, window }, Effect::Reply { id, reply: Reply::Replacing }]
            }
            Request::Copy { .. } if s.copying => error("a copy is running"),
            Request::Copy { text } => {
                s.copying = true;
                vec![Effect::StartCopy { id, text }]
            }
            Request::Close => {
                let mut out = s.released();
                self.cur = None;
                out.extend([Effect::Reply { id, reply: Reply::Ok }, Effect::End { id }]);
                out
            }
        }
    }

    /// The focus check of `shown` for connection `id` is done: the window is verified (and counts within the opening
    /// deadline), or the panel may ask again until the deadline ends the session
    pub fn shown_done(&mut self, id: u64, res: Result<(), String>) -> Vec<Effect> {
        let Some(s) = self.cur.as_mut().filter(|s| s.id == id && s.shown == Shown::Checking) else { return vec![] };
        match res {
            Ok(()) => {
                s.shown = Shown::Done;
                s.seen = true;
                // only the palette has a history, and only it gets it
                let reply = if s.kind == Kind::Palette { Reply::History(self.history.clone()) } else { Reply::Ok };
                vec![Effect::Reply { id, reply }]
            }
            Err(e) => {
                s.shown = Shown::No;
                vec![Effect::Reply { id, reply: Reply::Error(e) }]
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

    /// The output job of the Replace of connection `id` has ended. If the text is not in the window, the panel shows itself
    /// again, so the text output is blocked first. No effects: the session is over, nobody waits for the end
    pub fn replace_done(&mut self, id: u64, outcome: Outcome, reason: String) -> Vec<Effect> {
        let Some(s) = self.cur.as_mut().filter(|s| s.id == id && s.replacing) else { return vec![] };
        s.replacing = false;
        let mut out = match outcome {
            Outcome::Written | Outcome::Clipboard => vec![],
            Outcome::Nothing | Outcome::Unclear => vec![Effect::Output { blocked: true }],
        };
        out.push(Effect::Replaced { id, outcome, reason });
        out
    }

    /// Keep the window and output block in place. The panel now offers Copy and may stay after a hangup.
    pub fn refuse_replace(&mut self, id: u64) -> Vec<Effect> {
        if let Some(s) = self.cur.as_mut().filter(|s| s.id == id) {
            s.replaced = true;
        }
        vec![Effect::Reply { id, reply: Reply::Error("the panel could not be registered".into()) }]
    }

    /// Connection `id` hung up before its Replace was read: nothing is written, and the panel shows the text
    pub fn gave_up(&mut self, id: u64) -> Vec<Effect> {
        if let Some(s) = self.cur.as_mut().filter(|s| s.id == id) {
            s.replaced = true;
        }
        self.gone(id, false)
    }

    /// Connection `id` was closed by the panel (`idle`: no request for `IDLE`, the server hangs it up)
    pub fn gone(&mut self, id: u64, idle: bool) -> Vec<Effect> {
        if self.current() != Some(id) {
            return vec![];
        }
        let mut out = vec![];
        if let Some(s) = self.cur.take() {
            if s.replacing {
                out.push(Effect::StopReplace { id });
            }
            if s.replaced {
                out.push(Effect::Left { pid: s.pid });
            }
            out.extend(s.released());
        }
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
            Some(s) => {
                let mut out = vec![Effect::Close { id: s.id, reason }];
                out.extend(s.released());
                out
            }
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
                        Reply::History(h) => format!("history {}", h.iter().map(SecretText::as_str).collect::<Vec<_>>().join("|")),
                        Reply::Replacing => "replacing".into(),
                        Reply::Read { source, text } => format!("read {source} {}", text.as_str()),
                        Reply::Error(e) => format!("error {e}"),
                    }
                ),
                Effect::Refuse { id, error } => format!("refuse {id} {error}"),
                Effect::Close { id, reason } => format!("close {id} {}", reason.as_str()),
                Effect::End { id } => format!("end {id}"),
                Effect::Output { blocked } => format!("output blocked {blocked}"),
                Effect::StartRead { id, pid } => format!("start read {id} {pid}"),
                Effect::StartCopy { id, text } => format!("start copy {id} {}", text.as_str()),
                Effect::Chosen => "chosen".into(),
                Effect::Settings => "settings".into(),
                Effect::Replace { text, window, .. } => format!("replace {window} {}", text.as_str()),
                Effect::StopReplace { id } => format!("stop replace {id}"),
                Effect::Left { pid } => format!("left {pid}"),
                Effect::Replaced { id, outcome, reason } => format!("replaced {id} {} {reason}", outcome.as_str()),
                Effect::StartShown { id, pid } => format!("start shown {id} {pid}"),
                Effect::Notice { text, error } => format!("notice {} {}", if *error { "error" } else { "info" }, text.as_str()),
                Effect::VoiceCancel => "voice cancel".into(),
                Effect::Handoff(h) => format!("handoff {}", h.intent),
            })
            .collect()
    }

    fn opened() -> PanelLink {
        let mut l = PanelLink::new();
        assert_eq!(names(&l.open(1, 100, KIND_ACTIONS, false)), ["output blocked true", "reply 1 opened 1"]);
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
        assert_eq!(names(&l.request(1, Request::Replace { window: 7, text: text("neu") })), ["output blocked false", "replace 7 neu", "reply 1 replacing"]);
        assert_eq!(names(&l.request(1, Request::Replace { window: 7, text: text("neu") })), ["reply 1 error replaced already"]);
        assert_eq!(names(&l.request(1, Request::Close)), ["output blocked false", "reply 1 ok", "end 1"]);
        assert!(!l.is_open());
        assert_eq!(names(&l.request(1, Request::Read)), ["refuse 1 no panel session"]);
    }

    /// The panel hears once how its Replace ended. Before it shows the text again, the text output is blocked
    #[test]
    fn the_end_of_a_replace_goes_to_its_session_once() {
        for (outcome, blocked) in [(Outcome::Written, false), (Outcome::Clipboard, false), (Outcome::Nothing, true), (Outcome::Unclear, true)] {
            let mut l = opened();
            l.request(1, Request::Read);
            l.read_done(1, Ok(text("hallo")));
            assert!(l.replace_done(1, outcome, String::new()).is_empty(), "nothing runs yet");
            assert!(!l.replacing());
            l.request(1, Request::Replace { window: 7, text: text("neu") });
            assert!(l.replacing(), "a shortcut must not end it");
            assert_eq!(names(&l.request(1, Request::Alive)), ["reply 1 ok"]);
            assert!(l.replace_done(2, outcome, String::new()).is_empty(), "another session");
            let mut wanted = vec!["output blocked true".to_string(); usize::from(blocked)];
            wanted.push(format!("replaced 1 {} why", outcome.as_str()));
            assert_eq!(names(&l.replace_done(1, outcome, "why".into())), wanted);
            assert!(!l.replacing() && l.is_open());
            assert!(l.replace_done(1, outcome, String::new()).is_empty(), "only once");
        }
        // the session ended meanwhile (lock, another panel): nobody waits
        let mut l = opened();
        l.request(1, Request::Read);
        l.read_done(1, Ok(text("hallo")));
        l.request(1, Request::Replace { window: 7, text: text("neu") });
        l.lock();
        assert!(l.replace_done(1, Outcome::Nothing, String::new()).is_empty());
        // the panel gave up waiting: it shows the text, so the job must not write it any more. After the end nothing is stopped
        for (ended, wanted) in [(false, "stop replace 1"), (true, "left 100")] {
            let mut l = opened();
            l.request(1, Request::Read);
            l.read_done(1, Ok(text("hallo")));
            l.request(1, Request::Replace { window: 7, text: text("neu") });
            if ended {
                l.replace_done(1, Outcome::Nothing, String::new());
            }
            let effects = names(&l.gone(1, false));
            assert_eq!(effects[0], wanted);
            assert!(effects.contains(&"left 100".to_string()), "nobody else closes the panel that shows the text");
        }
        // a panel that never asked for a Replace closes by itself
        assert_eq!(names(&opened().gone(1, false)), ["output blocked false"]);
        assert!(names(&opened().gave_up(1)).contains(&"left 100".to_string()));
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
        // a second panel_open while a session is open is refused without closing the open session
        let mut l = opened();
        assert_eq!(names(&l.open(2, 200, KIND_ACTIONS, false)), ["refuse 2 a panel is open already"]);
        assert_eq!(l.current(), Some(1));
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
        assert_eq!(names(&l.open(2, 200, KIND_ACTIONS, true)), ["refuse 2 the session is locked"]);
        assert!(!l.is_open());
    }

    #[test]
    fn a_hang_up_or_idle_session_frees_the_output() {
        let mut l = opened();
        assert_eq!(names(&l.gone(1, false)), ["output blocked false"]);
        let mut l = opened();
        assert_eq!(names(&l.gone(1, true)), ["output blocked false", "close 1 idle"]);
        assert_eq!(names(&PanelLink::new().open(1, 1, "other", false)), ["refuse 1 unknown panel kind"]);
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;
    use dictate_socket::panel::Handoff as Wire;

    fn text(s: &str) -> SecretText {
        SecretText::new(s.into())
    }

    fn names(effects: &[Effect]) -> Vec<String> {
        effects
            .iter()
            .map(|e| match e {
                Effect::Reply { id, reply } => format!(
                    "reply {id} {}",
                    match reply {
                        Reply::Opened(n) => format!("opened {n}"),
                        Reply::Ok => "ok".into(),
                        Reply::History(h) => format!("history {}", h.iter().map(SecretText::as_str).collect::<Vec<_>>().join("|")),
                        Reply::Replacing => "replacing".into(),
                        Reply::Read { .. } => "read".into(),
                        Reply::Error(e) => format!("error {e}"),
                    }
                ),
                Effect::Refuse { id, error } => format!("refuse {id} {error}"),
                Effect::Close { id, reason } => format!("close {id} {}", reason.as_str()),
                Effect::End { id } => format!("end {id}"),
                Effect::Output { blocked } => format!("output blocked {blocked}"),
                Effect::StartShown { id, pid } => format!("start shown {id} {pid}"),
                Effect::Notice { text, error } => format!("notice {} {}", if *error { "error" } else { "info" }, text.as_str()),
                Effect::VoiceCancel => "voice cancel".into(),
                Effect::Handoff(h) => format!("handoff {}", h.intent),
                Effect::StartCopy { id, text } => format!("start copy {id} {}", text.as_str()),
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn handoff() -> Wire {
        Wire { kind: HandoffKind::ExplainClipboard, window: Some(3), app: None, target_id: text("id") }
    }

    /// An open palette session whose window was shown and verified
    fn shown() -> PanelLink {
        let mut l = PanelLink::new();
        assert_eq!(names(&l.open(1, 100, KIND_PALETTE, false)), ["output blocked true", "reply 1 opened 1"]);
        assert_eq!(names(&l.request(1, Request::Shown)), ["start shown 1 100"]);
        assert_eq!(names(&l.shown_done(1, Ok(()))), ["reply 1 history "]);
        l
    }

    /// Each kind may send exactly its own requests: every other one is refused with an error and changes nothing
    #[test]
    fn a_kind_never_reaches_the_arms_of_the_other() {
        let palette_only = || {
            [
                Request::Shown,
                Request::Leaving { input: None },
                Request::VoiceCancel,
                Request::Notice { text: text("x"), error: false },
                Request::Handoff(handoff()),
            ]
        };
        let actions_only =
            || [Request::Chosen, Request::Settings, Request::Read, Request::Replace { window: 1, text: text("x") }, Request::Copy { text: text("x") }];
        // the text actions: nothing of the palette, and nothing changes
        let mut l = PanelLink::new();
        l.open(1, 100, KIND_ACTIONS, false);
        for r in palette_only() {
            let name = r.name();
            assert_eq!(names(&l.request(1, r)), [format!("reply 1 error {NOT_ALLOWED}")], "{name}");
        }
        assert_eq!(l.kind(), Some(Kind::Actions));
        assert!(!l.takes_voice(), "an actions session never takes the recording");
        assert!(matches!(l.request(1, Request::Read).as_slice(), [Effect::StartRead { id: 1, pid: 100 }]), "and it works as before");
        // the palette: no text, no clipboard, no typing, no `chosen`, no `settings`
        let mut l = shown();
        for r in actions_only() {
            let name = r.name();
            assert_eq!(names(&l.request(1, r)), [format!("reply 1 error {NOT_ALLOWED}")], "{name}");
        }
        assert_eq!(l.current(), Some(1), "the session is still open and untouched");
        assert!(l.takes_voice());
    }

    /// The diagnosis: nothing before its window is verified, then copies of the report, the key and signs of life, and never a
    /// text, a typed key, a notice, a handoff, the recording or the history
    #[test]
    fn a_diagnosis_session_copies_only_after_its_window_is_verified() {
        let mut l = PanelLink::new();
        assert_eq!(names(&l.open(1, 100, KIND_DIAGNOSE, false)), ["output blocked true", "reply 1 opened 1"]);
        assert_eq!(l.kind(), Some(Kind::Diagnose));
        for r in [Request::Copy { text: text("x") }, Request::Chosen] {
            let name = r.name();
            let out = names(&l.request(1, r));
            assert!(matches!(out.as_slice(), [e] if e.starts_with("reply 1 error ")), "{name}: {out:?}");
        }
        assert_eq!(names(&l.request(1, Request::Shown)), ["start shown 1 100"]);
        assert_eq!(names(&l.shown_done(1, Ok(()))), ["reply 1 ok"], "and it gets no history");
        for r in [
            Request::Settings,
            Request::Read,
            Request::Replace { window: 1, text: text("x") },
            Request::Leaving { input: None },
            Request::VoiceCancel,
            Request::Notice { text: text("x"), error: false },
            Request::Handoff(handoff()),
        ] {
            let name = r.name();
            assert_eq!(names(&l.request(1, r)), [format!("reply 1 error {NOT_ALLOWED}")], "{name}");
        }
        assert!(!l.takes_voice());
        assert_eq!(names(&l.request(1, Request::Alive)), ["reply 1 ok"]);
        for _ in 0..2 {
            assert_eq!(names(&l.request(1, Request::Copy { text: text("a") })), ["start copy 1 a"]);
            assert_eq!(names(&l.copy_done(1, Ok(()))), ["reply 1 ok"]);
        }
        assert_eq!(names(&l.lock()), ["close 1 locked", "output blocked false"]);
        // a sign of life belongs to the panels that stay open for long, and the palette is none of them
        let mut l = PanelLink::new();
        l.open(1, 100, KIND_PALETTE, false);
        assert_eq!(names(&l.request(1, Request::Alive)), [format!("reply 1 error {NOT_ALLOWED}")]);
    }

    /// Review of 10c-1, N1: the recording of the palette is routed to a session only after its window is verified; before
    /// that no recording starts for nobody, and a leaving panel is neither pending nor taking
    #[test]
    fn voice_goes_to_a_palette_session_only_after_its_window_is_verified() {
        let mut l = PanelLink::new();
        assert!(!l.takes_voice() && !l.palette_pending(), "no session");
        l.open(1, 100, KIND_PALETTE, false);
        assert!(!l.takes_voice(), "opened, not shown");
        assert!(l.palette_pending());
        l.request(1, Request::Shown);
        assert!(!l.takes_voice() && l.palette_pending(), "being checked is not verified");
        l.shown_done(1, Err("not focused".into()));
        assert!(!l.takes_voice() && l.palette_pending(), "a failed check is not verified");
        l.request(1, Request::Shown);
        l.shown_done(1, Ok(()));
        assert!(l.takes_voice() && !l.palette_pending());
        l.request(1, Request::Leaving { input: None });
        assert!(!l.takes_voice() && !l.palette_pending(), "leaving: nothing is pushed, nothing waits");
        // the text actions never take a recording and are never pending for one
        let mut a = PanelLink::new();
        a.open(1, 100, KIND_ACTIONS, false);
        assert!(!a.takes_voice() && !a.palette_pending());
    }

    #[test]
    fn shown_verifies_the_window_and_may_be_asked_again_after_a_failure() {
        let mut l = PanelLink::new();
        l.open(1, 100, KIND_PALETTE, false);
        // a notice and a handoff come only from a verified window
        assert_eq!(names(&l.request(1, Request::Notice { text: text("x"), error: false })), ["reply 1 error the window was not shown"]);
        assert_eq!(names(&l.request(1, Request::Handoff(handoff()))), ["reply 1 error the window was not shown"]);
        assert_eq!(l.current(), Some(1), "a refused handoff does not end the session");
        assert_eq!(names(&l.request(1, Request::Shown)), ["start shown 1 100"]);
        assert_eq!(names(&l.request(1, Request::Shown)), ["reply 1 error the window was shown already"], "one check at a time");
        // not seen yet: the opening deadline ends the session with `no_window`
        let mut other = PanelLink::new();
        other.open(2, 100, KIND_PALETTE, false);
        assert_eq!(names(&other.deadline(2)), ["close 2 no_window", "output blocked false", "voice cancel"]);
        // the check fails: the panel may ask again
        assert_eq!(names(&l.shown_done(1, Err("The panel window does not have the focus".into()))), ["reply 1 error The panel window does not have the focus"]);
        assert_eq!(names(&l.request(1, Request::Shown)), ["start shown 1 100"]);
        assert_eq!(names(&l.shown_done(1, Ok(()))), ["reply 1 history "]);
        assert!(l.shown_done(1, Ok(())).is_empty(), "a second result is dropped");
        assert!(l.deadline(1).is_empty(), "a verified window survives the deadline");
        assert_eq!(names(&l.request(1, Request::Shown)), ["reply 1 error the window was shown already"]);
        // a late result of another connection goes nowhere
        assert!(l.shown_done(9, Ok(())).is_empty());
    }

    /// Review of PR 110, finding 2: a palette whose window is hidden for a command says `leaving`. That frees the recording
    /// and the text output at once, and the session that waits for the result of the command frees nothing a second time:
    /// a dictation that began meanwhile is neither cancelled by the late `close` nor blocked again
    #[test]
    fn a_hidden_palette_frees_the_dictation_and_its_end_frees_nothing_twice() {
        let mut l = shown();
        assert!(!l.palette_leaving());
        assert_eq!(names(&l.request(1, Request::Leaving { input: None })), ["voice cancel", "output blocked false", "reply 1 ok"]);
        assert!(l.palette_leaving() && !l.takes_voice() && !l.palette_pending());
        // the late end: the session closes, nothing is cancelled or blocked
        assert_eq!(names(&l.request(1, Request::Close)), ["reply 1 ok", "end 1"]);
        for end in [0, 1, 2, 3] {
            let mut l = shown();
            l.request(1, Request::Leaving { input: None });
            let effects = match end {
                0 => l.gone(1, false),
                1 => l.lock(),
                2 => l.own_panel_asked().1,
                _ => l.request(1, Request::Handoff(handoff())),
            };
            let all = names(&effects);
            assert!(!all.iter().any(|e| e.starts_with("output") || e == "voice cancel"), "end {end}: {all:?}");
        }
        // a session that never said `leaving` frees both when it ends
        let mut l = shown();
        assert!(names(&l.gone(1, false)).contains(&"voice cancel".to_string()));
    }

    /// Review of PR 110, finding 4: the overlay keeps the last 50 inputs of the palette's windows in memory, takes one per
    /// session from a verified window, once, with `leaving`, and gives them to the next verified window in its `shown`
    /// reply, oldest first
    #[test]
    fn the_inputs_of_the_windows_are_kept_for_the_next_one() {
        let leave = |l: &mut PanelLink, id: u64, input: Option<&str>| l.request(id, Request::Leaving { input: input.map(text) });
        let open = |l: &mut PanelLink, id: u64| {
            l.open(id, 100, KIND_PALETTE, false);
            l.request(id, Request::Shown);
            names(&l.shown_done(id, Ok(())))
        };
        let mut l = PanelLink::new();
        assert_eq!(open(&mut l, 1), ["reply 1 history "], "nothing yet");
        // the first `leaving` carries the input
        assert_eq!(names(&leave(&mut l, 1, Some("open firefox"))), ["voice cancel", "output blocked false", "reply 1 ok"]);
        // only once per session: a second input is refused as already leaving, and so is a bare second `leaving`
        assert_eq!(names(&leave(&mut l, 1, Some("other"))), ["reply 1 error the panel is leaving already"]);
        assert_eq!(names(&leave(&mut l, 1, None)), ["reply 1 error the panel is leaving already"]);
        l.request(1, Request::Close);
        // the next window gets it, in its verified reply only
        assert_eq!(open(&mut l, 2), ["reply 2 history open firefox"]);
        // a vanishing window says `leaving` first and adds the input when the command starts: no second voice cancel
        assert_eq!(names(&leave(&mut l, 2, None)), ["voice cancel", "output blocked false", "reply 2 ok"]);
        assert_eq!(names(&leave(&mut l, 2, Some("screenshot"))), ["reply 2 ok"], "the addition frees nothing twice");
        assert_eq!(names(&leave(&mut l, 2, Some("again"))), ["reply 2 error the panel is leaving already"]);
        l.gone(2, false);
        assert_eq!(open(&mut l, 3), ["reply 3 history open firefox|screenshot"]);
        // an equal input moves up instead of repeating
        leave(&mut l, 3, Some("open firefox"));
        l.request(3, Request::Close);
        assert_eq!(open(&mut l, 4), ["reply 4 history screenshot|open firefox"]);
        l.request(4, Request::Close);
        // no input from a window that was never verified, nor from a text actions session
        l.open(5, 100, KIND_PALETTE, false);
        leave(&mut l, 5, Some("unverified"));
        l.gone(5, false);
        assert!(!open(&mut l, 6)[0].contains("unverified"));
        l.request(6, Request::Close);
        let mut a = PanelLink::new();
        a.open(1, 100, "actions", false);
        assert_eq!(names(&a.request(1, Request::Leaving { input: Some(text("x")) })), ["reply 1 error this request is not allowed in this kind of session"]);
    }

    /// Review of PR 110, finding 4: 51 inputs keep the newest 50, the oldest is dropped; an input that is too long or has
    /// no text is not kept
    #[test]
    fn the_history_keeps_the_newest_fifty() {
        let mut l = PanelLink::new();
        for n in 0..51 {
            l.open(n + 1, 100, KIND_PALETTE, false);
            l.request(n + 1, Request::Shown);
            l.shown_done(n + 1, Ok(()));
            l.request(n + 1, Request::Leaving { input: Some(text(&format!("input {n}"))) });
            l.request(n + 1, Request::Close);
        }
        l.open(99, 100, KIND_PALETTE, false);
        l.request(99, Request::Shown);
        let reply = names(&l.shown_done(99, Ok(())));
        let items: Vec<&str> = reply[0].strip_prefix("reply 99 history ").unwrap().split('|').collect();
        assert_eq!((items.len(), items[0], items[49]), (50, "input 1", "input 50"));
        l.request(99, Request::Leaving { input: Some(text(&"x".repeat(1001))) });
        l.request(99, Request::Close);
        l.open(100, 100, KIND_PALETTE, false);
        l.request(100, Request::Shown);
        assert_eq!(names(&l.shown_done(100, Ok(())))[0].matches('|').count(), 49, "the long input was not kept");
        // the history is private memory: no file, no log
        let src = include_str!("panel_link.rs");
        let code = &src[..src.find("#[cfg(test)]").unwrap()];
        for bad in ["std::fs", "File::", "info!", "debug!", "warn!", "println!"] {
            assert!(!code.contains(bad), "{bad}");
        }
    }

    /// Voice events are pushed while the palette's panel is open and not leaving; every way out cancels the recording
    #[test]
    fn the_recording_of_the_palette_stops_on_leaving_and_on_every_way_out() {
        let mut l = shown();
        assert!(l.takes_voice());
        assert_eq!(names(&l.request(1, Request::VoiceCancel)), ["voice cancel", "reply 1 ok"]);
        assert!(l.takes_voice(), "a cancelled recording does not end the session");
        assert_eq!(names(&l.request(1, Request::Leaving { input: None })), ["voice cancel", "output blocked false", "reply 1 ok"]);
        assert!(!l.takes_voice(), "no voice event once the panel is leaving");
        assert_eq!(names(&l.request(1, Request::Leaving { input: None })), ["reply 1 error the panel is leaving already"]);
        // a leaving panel still asks for its notice and hands over
        assert_eq!(names(&l.request(1, Request::Notice { text: text("fertig"), error: true })), ["notice error fertig", "reply 1 ok"]);
        // close, hang-up, idle, lock, another panel, deadline: all cancel
        let mut l = shown();
        assert_eq!(names(&l.request(1, Request::Close)), ["output blocked false", "voice cancel", "reply 1 ok", "end 1"]);
        assert!(!l.takes_voice());
        let mut l = shown();
        assert_eq!(names(&l.gone(1, false)), ["output blocked false", "voice cancel"]);
        let mut l = shown();
        assert_eq!(names(&l.gone(1, true)), ["output blocked false", "voice cancel", "close 1 idle"]);
        let mut l = shown();
        assert_eq!(names(&l.lock()), ["close 1 locked", "output blocked false", "voice cancel"]);
        let mut l = shown();
        assert_eq!(names(&l.own_panel_asked().1), ["close 1 another_panel", "output blocked false", "voice cancel"]);
        // an actions session cancels no recording of the palette
        let mut l = PanelLink::new();
        l.open(1, 100, KIND_ACTIONS, false);
        assert_eq!(names(&l.gone(1, false)), ["output blocked false"]);
    }

    /// Review of 10c-1, S1: the handoff of a palette panel is checked against the fixed sets of the built-in palette (the
    /// built-in text actions, the diagnosis profiles, a question that says something). A refused handoff names no content,
    /// ends nothing and hands nothing over; a name of each set is accepted
    #[test]
    fn a_handoff_outside_the_fixed_sets_is_refused_and_the_session_stays() {
        let with = |kind| Wire { kind, window: Some(3), app: None, target_id: text("id") };
        let refused = [
            (HandoffKind::TextAction { action: "rm-rf".into() }, "Unknown text action"),
            (HandoffKind::TextAction { action: "translate2".into() }, "Unknown text action"),
            (HandoffKind::Diagnose { profile: Some("root".into()), unit: None, container: None }, "Unknown diagnosis profile"),
            (HandoffKind::Diagnose { profile: Some("".into()), unit: None, container: None }, "Unknown diagnosis profile"),
            (HandoffKind::Ask { question: text("") }, "Nothing to ask"),
            (HandoffKind::Ask { question: text("  \t ") }, "Nothing to ask"),
        ];
        for (kind, error) in refused {
            let mut l = shown();
            assert_eq!(names(&l.request(1, Request::Handoff(with(kind)))), [format!("reply 1 error {error}")], "{error}");
            assert!(l.is_open() && l.takes_voice(), "{error}: the session is untouched");
        }
        // one of each set is accepted, and `from_wire` itself gives the same answers
        let accepted = [
            HandoffKind::TextAction { action: TEXT_ACTIONS[0].into() },
            HandoffKind::Diagnose { profile: Some(DIAG_PROFILES[0].into()), unit: None, container: None },
            HandoffKind::Diagnose { profile: None, unit: Some(text("backup.service")), container: None },
            HandoffKind::Ask { question: text("what is a monad?") },
            HandoffKind::ExplainClipboard,
        ];
        for kind in accepted {
            assert!(Handoff::from_wire(&kind).is_ok(), "{kind:?}");
            let mut l = shown();
            assert!(names(&l.request(1, Request::Handoff(with(kind)))).last().is_some_and(|n| n.starts_with("handoff ")));
            assert!(!l.is_open());
        }
        for p in DIAG_PROFILES {
            assert!(Handoff::from_wire(&HandoffKind::Diagnose { profile: Some(p.into()), unit: None, container: None }).is_ok(), "{p}");
        }
        assert_eq!(Handoff::from_wire(&HandoffKind::Diagnose { profile: Some("root".into()), unit: None, container: None }), Err("Unknown diagnosis profile"));
    }

    /// The handoff ends the session in the same step: the effects are the end of the session, then the handoff, and a later
    /// request of the connection finds no session
    #[test]
    fn a_handoff_ends_the_session_in_one_step() {
        let mut l = shown();
        let out = l.request(1, Request::Handoff(handoff()));
        assert_eq!(names(&out), ["output blocked false", "voice cancel", "reply 1 ok", "end 1", "handoff explain_clipboard"]);
        assert!(!l.is_open() && !l.takes_voice());
        assert_eq!(names(&l.request(1, Request::Close)), ["refuse 1 no panel session"]);
        assert!(l.gone(1, false).is_empty(), "the hang-up that follows the end changes nothing");
        // a new session may open at once
        assert_eq!(names(&l.open(2, 200, KIND_PALETTE, false)), ["output blocked true", "reply 2 opened 2"]);
    }
}

#[test]
fn only_a_verified_window_survives_the_deadline() {
    let mut l = PanelLink::new();
    l.open(1, 2, KIND_ACTIONS, false);
    l.request(1, Request::Read);
    l.seen(7);
    assert!(matches!(l.deadline(1).as_slice(), [Effect::Close { reason: Closed::NoWindow, .. }, Effect::Output { blocked: false }]));
    l.open(2, 2, KIND_ACTIONS, false);
    l.seen(2);
    assert!(l.deadline(2).is_empty());
    assert_eq!(l.current(), Some(2));
}
