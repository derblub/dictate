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

//! The server part of the panel session on `ui.sock` (phase 1, block 9c-2b of `PLAN-phase-1-core-split.md`): the
//! control socket ([`crate::link::CtlServer`], peer uid checked) hands a connection whose first line is JSON to
//! [`accept`]. Only `panel_open` starts a session; every other request on a fresh connection gets `no panel session`. A
//! session has a reader thread (requests to the main thread as [`LinkMsg`]) and a writer thread (replies and the event
//! `closed`); the automaton `ui::panel_link` decides on the main thread. Reading the selection first checks over niri
//! that the focused window is the panel window of the session's process ([`check_window`]), then reads PRIMARY on the
//! output thread; Copy goes to the output thread as well.
//!
//! Only names of requests, session numbers, sizes and durations are logged, never a text.

use crate::launch::Start;
use crate::link::Msg;
use crate::output::{OutTx, Still};
use crate::ui::panel_link::{Effect, PanelLink, Reply};
use dictate_guard::{wipe, wipe_bytes, SecretText};
use dictate_protocol::Source;
use dictate_socket::panel::{self as wire, Closed, Event, Outcome, Request};
use dictate_socket::server::{err, write_line, Lines, Next};
use serde_json::Value;
use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

/// Longest wait for the focus check: the panel shows its window right before it asks for the text, and niri may take
/// up to 1.5 s for an answer under load (`niri.rs`)
const FOCUS_WAIT: Duration = Duration::from_secs(3);
/// Pause between two focus checks
const FOCUS_EVERY: Duration = Duration::from_millis(100);
/// Longest wait for the output thread when reading or copying (a running dictation job goes first)
const OUTPUT_WAIT: Duration = Duration::from_secs(10);
/// Write timeout of a session's replies
const WRITE: Duration = Duration::from_secs(5);

/// Messages of the session threads to the main thread
pub enum LinkMsg {
    /// `panel_open` on connection `id` of process `pid`; `out` writes on it
    Open {
        id: u64,
        pid: u32,
        kind: String,
        secret: SecretText,
        out: Writer,
    },
    /// A further request of connection `id`
    Seen(u64),
    Req {
        id: u64,
        req: Request,
    },
    /// Connection `id` is closed (`idle`: no request for `IDLE`)
    Gone {
        id: u64,
        idle: bool,
    },
    /// Result of the window check and the read of the selection
    ReadDone {
        id: u64,
        res: Result<SecretText, String>,
    },
    /// Result of a copy
    CopyDone {
        chars: u64,
        id: u64,
        res: Result<(), String>,
    },
    /// Result of the focus check of a palette session's `shown`
    ShownDone {
        id: u64,
        res: Result<(), String>,
    },
}

enum Out {
    Line(Value),
    /// A pushed event (counted in [`Writer`]`::queued`)
    Event(Value),
    Close(Closed),
    End,
}

impl Drop for Out {
    /// Whatever way a message ends (written, left in the queue of a writer that stopped, handed back by a failed send), its
    /// texts are overwritten
    fn drop(&mut self) {
        if let Out::Line(v) | Out::Event(v) = self {
            wire::wipe_value(v);
        }
    }
}

/// How many pushed events may wait for the socket at most before the running text and the level are dropped. A panel that
/// reads slowly gets the newest state when it catches up (the state and the final text are never dropped, they are few)
const MAX_QUEUED_EVENTS: usize = 32;

/// The writing end of a session connection; dropping the last one also hangs up
#[derive(Clone)]
pub struct Writer {
    tx: mpsc::Sender<Out>,
    /// Pushed events in the queue that the writer thread has not written yet
    queued: Arc<AtomicUsize>,
    /// The connection itself, for [`Writer::hung_up`]
    peer: Arc<UnixStream>,
}

impl Writer {
    /// Write one reply (wiped after writing, also if it cannot be written)
    pub fn reply(&self, v: Value) {
        let _ = self.tx.send(Out::Line(v));
    }

    /// Push an event of the palette's recording (wiped after writing, never logged). The running text and the level are
    /// dropped while [`MAX_QUEUED_EVENTS`] wait, so that a panel that does not read cannot make the queue grow without a
    /// bound
    pub fn event(&self, event: &Event) {
        let droppable = matches!(event, Event::VoicePartial { .. } | Event::VoiceLevel(_));
        if droppable && self.queued.load(Ordering::SeqCst) >= MAX_QUEUED_EVENTS {
            return;
        }
        self.queued.fetch_add(1, Ordering::SeqCst);
        let _ = self.tx.send(Out::Event(event.to_value()));
    }

    /// Has the panel hung up, although its last request comes only now (this program hung meanwhile)?
    fn hung_up(&self) -> bool {
        let mut b = 0u8;
        // SAFETY: the descriptor belongs to `peer`, and one byte is written into `b` at most
        let n = unsafe { libc::recv(self.peer.as_raw_fd(), (&raw mut b).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) };
        n == 0
    }

    /// Send the event `closed` and hang up
    pub fn close(&self, reason: Closed) {
        let _ = self.tx.send(Out::Close(reason));
    }

    /// Hang up after the replies before
    pub fn end(&self) {
        let _ = self.tx.send(Out::End);
    }
}

/// The automaton with the writers of its connections: carries out the effects on the sockets itself and returns the
/// others (output, the overlay's own panels, read, copy, Replace) to the main thread
#[derive(Default)]
pub struct Sessions {
    link: PanelLink,
    pub start: Start,
    lifetime: crate::scopes::Lifetime,
    writers: HashMap<u64, Writer>,
    /// The connection of the open session (0: none), for the helper threads: they check it right before they read the
    /// selection or fill the clipboard, so nothing happens for a session that ended meanwhile (lock, close)
    current: Arc<AtomicU64>,
}

impl Sessions {
    /// End a session whose panel window was never verified within the opening deadline.
    ///
    /// Note on S4 (focus loss): once `seen` is set, the overlay does not continuously poll niri for focus changes,
    /// because closing on focus loss relies on the panel reacting to GTK `FocusLost` by shutting down its session
    /// socket (freeing dictation output immediately without weakening W3). If a panel hangs after `seen`, the
    /// overlay's backstops are the 15-minute `IDLE` timeout, a panel shortcut (`own_panel_asked`) and session lock.
    pub fn deadline(&mut self, id: u64) -> Vec<Effect> {
        let effects = self.link.deadline(id);
        self.route(effects)
    }

    /// The number of the open session as the helper threads see it
    pub fn current(&self) -> Arc<AtomicU64> {
        self.current.clone()
    }

    /// Is a session open?
    pub fn is_open(&self) -> bool {
        self.link.is_open()
    }

    /// The kind of the open session
    pub fn kind(&self) -> Option<crate::ui::panel_link::Kind> {
        self.link.kind()
    }

    /// Admit a `panel_open` against the pending launch ticket before changing session state, then handle `m`.
    /// Returns the opened session id (so the caller can arm its window deadline) and the remaining effects.
    pub fn admit(&mut self, ticket: &mut Option<crate::launch::Ticket>, m: LinkMsg, locked: bool) -> (Option<u64>, Vec<Effect>) {
        let mut opened = None;
        if let LinkMsg::Open { id, pid, secret, out, kind } = &m {
            let Some(launch) = crate::launch::redeem(ticket, *pid, secret, kind) else {
                info!("panel session {id}: refused: {}", wire::NO_SESSION);
                out.reply(err(wire::NO_SESSION));
                out.end();
                return (None, vec![]);
            };
            if !self.link.is_open() {
                self.start = launch.start;
                self.lifetime = launch.lifetime;
            }
            opened = Some(*id);
        }
        let effects = self.handle(m, locked);
        (opened.filter(|&id| self.link.current() == Some(id)), effects)
    }

    /// A message of the session threads. `locked`: the desktop is locked
    pub fn handle(&mut self, m: LinkMsg, locked: bool) -> Vec<Effect> {
        let effects = match m {
            LinkMsg::Seen(id) => {
                self.link.seen(id);
                vec![]
            }
            LinkMsg::Open { id, pid, kind, out, .. } => {
                info!("panel session {id}: open asked");
                self.writers.insert(id, out);
                self.link.open(id, pid, &kind, locked)
            }
            LinkMsg::Req { id, req } => {
                debug!("panel session {id}: {}", req.name());
                if matches!(req, Request::Replace { .. }) && self.writers.get(&id).is_some_and(Writer::hung_up) {
                    // it gave up waiting and offers the text for Copy: written now, it could be there twice
                    info!("panel session {id}: the panel hung up before its replace began, nothing is written");
                    self.link.gave_up(id)
                } else if matches!(req, Request::Replace { .. })
                    && self.link.current() == Some(id)
                    && self.link.kind() == Some(crate::ui::panel_link::Kind::Actions)
                    && !self.lifetime.allows_replace()
                {
                    self.link.refuse_replace(id)
                } else {
                    self.link.request(id, req)
                }
            }
            LinkMsg::Gone { id, idle } => {
                let effects = self.link.gone(id, idle);
                if self.writers.contains_key(&id) {
                    info!("panel session {id}: {}", if idle { "idle, closed" } else { "the panel hung up" });
                }
                effects
            }
            LinkMsg::ReadDone { id, res } => {
                let ok = res.is_ok();
                let effects = self.link.read_done(id, res);
                if ok && !effects.is_empty() {
                    // Consume and wipe the question only once a read actually succeeded.
                    self.start.question = SecretText::default();
                }
                effects
            }
            LinkMsg::CopyDone { id, res, .. } => self.link.copy_done(id, res),
            LinkMsg::ShownDone { id, res } => self.link.shown_done(id, res),
        };
        self.route(effects)
    }

    /// Does an open palette session take the recording of the palette (its window is verified and it is not leaving)?
    pub fn takes_voice(&self) -> bool {
        self.link.takes_voice()
    }

    /// Is the open session a palette whose window is gone (it only waits for the result of a command)?
    pub fn palette_leaving(&self) -> bool {
        self.link.palette_leaving()
    }

    /// Does the Replace of the open session run ([`PanelLink::replacing`])?
    pub fn replacing(&self) -> bool {
        self.link.replacing()
    }

    /// The output job of the Replace of session `id` has ended; `false`: no panel waits for it any more
    pub fn replace_done(&mut self, id: u64, outcome: Outcome, reason: String) -> (bool, Vec<Effect>) {
        let effects = self.link.replace_done(id, outcome, reason);
        (!effects.is_empty(), self.route(effects))
    }

    /// Is a palette session open whose window is not verified yet? Then no recording starts (N1 of the review of 10c-1)
    pub fn palette_pending(&self) -> bool {
        self.link.palette_pending()
    }

    /// Push an event of the palette's recording to the open palette session. Nothing is sent without one, or once its panel
    /// is leaving, and the text is wiped when `event` is dropped. Never logged
    pub fn push(&self, event: Event) {
        if !self.link.takes_voice() {
            return;
        }
        if let Some(w) = self.link.current().and_then(|id| self.writers.get(&id)) {
            w.event(&event);
        }
    }

    /// The desktop was locked: the session ends with `closed` `locked`
    pub fn lock(&mut self) -> Vec<Effect> {
        let effects = self.link.lock();
        self.route(effects)
    }

    /// The overlay is asked for a panel of its own: an open session ends (`another_panel`); `true` if one was open
    pub fn own_panel_asked(&mut self) -> (bool, Vec<Effect>) {
        let (open, effects) = self.link.own_panel_asked();
        (open, self.route(effects))
    }

    fn route(&mut self, effects: Vec<Effect>) -> Vec<Effect> {
        let mut rest = Vec::new();
        for e in effects {
            match e {
                Effect::Reply { id, reply } => {
                    if let Some(w) = self.writers.get(&id) {
                        w.reply(match reply {
                            Reply::Opened(n) => {
                                info!("panel session {n}: open");
                                let mut v = wire::opened(n);
                                if let Some(fields) = self.start.meta.as_object() {
                                    v.as_object_mut().unwrap().extend(fields.clone());
                                }
                                v
                            }
                            Reply::Ok => wire::ok(),
                            Reply::Replacing => wire::replacing(),
                            Reply::History(history) => wire::history_reply(history),
                            Reply::Read { source, text } => {
                                wire::read_reply(if self.start.source == Source::Selection { source } else { self.start.source.as_str() }, text)
                            }
                            Reply::Error(e) => err(e),
                        });
                    }
                }
                Effect::Replaced { id, outcome, reason } => {
                    info!("panel session {id}: replace ended ({})", outcome.as_str());
                    if let Some(w) = self.writers.get(&id) {
                        w.event(&Event::Replaced { outcome, reason });
                    }
                }
                Effect::Refuse { id, error } => {
                    if let Some(w) = self.writers.remove(&id) {
                        info!("panel session {id}: refused: {error}");
                        w.reply(err(error));
                        w.end();
                    }
                }
                Effect::Close { id, reason } => {
                    if let Some(w) = self.writers.remove(&id) {
                        info!("panel session {id}: closed ({})", reason.as_str());
                        w.close(reason);
                    }
                }
                Effect::End { id } => {
                    if let Some(w) = self.writers.remove(&id) {
                        info!("panel session {id}: closed by the panel");
                        w.end();
                    }
                }
                other => rest.push(other),
            }
        }
        // a connection that is not the session any more (it hung up) keeps no writer
        let cur = self.link.current();
        self.writers.retain(|id, _| Some(*id) == cur);
        if cur.is_none() {
            self.start = Start::default();
        }
        self.current.store(cur.unwrap_or(0), Ordering::SeqCst);
        rest
    }
}

/// Number of the next connection (and session)
static NEXT: AtomicU64 = AtomicU64::new(0);

/// A connection of the user (uid checked) whose first line `line` is JSON. The line is wiped here
pub fn accept(stream: UnixStream, line: &mut String, tx: &async_channel::Sender<Msg>) {
    let req = Request::parse(line.as_bytes());
    wipe(line);
    let (kind, secret) = match req {
        Ok(Request::Open { kind, secret }) => (kind, secret),
        Ok(r) => {
            info!("panel session: {} refused, the connection has no session", r.name());
            let _ = write_line(&stream, &err(wire::NO_SESSION));
            return;
        }
        Err(_) => {
            info!("panel session: a request without a session refused");
            let _ = write_line(&stream, &err(wire::NO_SESSION));
            return;
        }
    };
    let pid = match dictate_socket::peer_pid(&stream) {
        Ok(p) => p,
        Err(e) => {
            warn!("panel session: no peer process id ({e}), refused");
            let _ = write_line(&stream, &err("no process id of the panel"));
            return;
        }
    };
    let (Ok(read), Ok(write), Ok(peer)) = (stream.try_clone(), stream.try_clone(), stream.try_clone()) else { return };
    let id = NEXT.fetch_add(1, Ordering::Relaxed) + 1;
    let (otx, orx) = mpsc::channel();
    let out = Writer { tx: otx, queued: Arc::default(), peer: Arc::new(peer) };
    let queued = out.queued.clone();
    if let Err(e) = std::thread::Builder::new().name("panel-out".into()).spawn(move || writer(write, orx, queued)) {
        warn!("panel session: cannot start a thread: {e}");
        return;
    }
    // first the opening, then the reader: its requests come after it in the same channel
    if tx.send_blocking(Msg::Link(LinkMsg::Open { id, pid, kind, secret, out: out.clone() })).is_err() {
        out.end();
        return;
    }
    let tx = tx.clone();
    if let Err(e) = std::thread::Builder::new().name("panel-in".into()).spawn(move || reader(read, id, out, tx)) {
        warn!("panel session: cannot start a thread: {e}");
    }
    drop(stream);
}

fn writer(stream: UnixStream, rx: mpsc::Receiver<Out>, queued: Arc<AtomicUsize>) {
    let _ = stream.set_write_timeout(Some(WRITE));
    // each message is wiped when it is dropped at the end of its turn (`Out::drop`), also those that stay in the queue
    while let Ok(o) = rx.recv() {
        match &o {
            Out::Line(v) => {
                if write_line(&stream, v).is_err() {
                    break;
                }
            }
            Out::Event(v) => {
                queued.fetch_sub(1, Ordering::SeqCst);
                if write_line(&stream, v).is_err() {
                    break;
                }
            }
            Out::Close(reason) => {
                let _ = write_line(&stream, &reason.event());
                break;
            }
            Out::End => break,
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

fn reader(stream: UnixStream, id: u64, out: Writer, tx: async_channel::Sender<Msg>) {
    let mut lines = Lines::new(stream);
    loop {
        let waited = Instant::now();
        let msg = match lines.next(wire::IDLE) {
            Next::Line(mut l) => {
                let req = Request::parse(&l);
                wipe_bytes(&mut l);
                match req {
                    Ok(req) => LinkMsg::Req { id, req },
                    Err(e) => {
                        out.reply(err(e));
                        continue;
                    }
                }
            }
            Next::TooLong => {
                out.reply(err("request too long"));
                out.end();
                LinkMsg::Gone { id, idle: false }
            }
            Next::End => LinkMsg::Gone { id, idle: waited.elapsed() >= wire::IDLE },
        };
        let gone = matches!(msg, LinkMsg::Gone { .. });
        if tx.send_blocking(Msg::Link(msg)).is_err() || gone {
            return;
        }
    }
}

/// Is the focused window the panel window (`app_id` of `dictate-gtk-panel`) of process `pid`? Asked again until
/// [`FOCUS_WAIT`], because the panel asks for the text right after it showed its window
pub fn check_window(pid: u32, focus_is: &dyn Fn(u32) -> Result<bool, String>) -> Result<(), String> {
    let until = Instant::now() + FOCUS_WAIT;
    loop {
        let answer = focus_is(pid);
        if let Err(e) = &answer {
            debug!("panel session: niri: {e}");
        }
        match answer {
            Ok(true) => return Ok(()),
            _ if Instant::now() < until => std::thread::sleep(FOCUS_EVERY),
            Ok(false) => return Err("The panel window does not have the focus".into()),
            Err(_) => return Err("Cannot check the panel window over niri".into()),
        }
    }
}

/// The error of a read or copy whose session ended before it began
pub const ENDED: &str = crate::output::ENDED;

/// Longest time of a request of the panel that the overlay may need to answer: `read` (the window check, then the text
/// output; see [`dictate_socket::panel::REPLY_WAIT`])
const READ_WORST_CASE: Duration = Duration::from_millis(
    FOCUS_WAIT.as_millis() as u64
        // the last question starts just before FOCUS_WAIT is over and may take the write and the read timeout of niri
        + 2 * crate::niri::TIMEOUT.as_millis() as u64
        + FOCUS_EVERY.as_millis() as u64
        + OUTPUT_WAIT.as_millis() as u64
        + crate::selection::TIMEOUT.as_millis() as u64,
);
/// Longest time of `shown` (the window check only): never longer than `read`, which does the same check first
const SHOWN_WORST_CASE: Duration =
    Duration::from_millis(FOCUS_WAIT.as_millis() as u64 + 2 * crate::niri::TIMEOUT.as_millis() as u64 + FOCUS_EVERY.as_millis() as u64);
/// What the panel waits for a reply beyond [`READ_WORST_CASE`]: the Wayland round trip of the output thread and the
/// scheduling of the threads, which no timeout limits
const RESERVE: Duration = Duration::from_secs(5);
// the panel must not give up (and hang up) before the overlay can have answered; a longer server side breaks the build
const _: () = assert!(
    wire::REPLY_WAIT.as_millis() >= READ_WORST_CASE.as_millis() + RESERVE.as_millis(),
    "REPLY_WAIT of the panel is shorter than the slowest reply of the overlay"
);
const _: () =
    assert!(wire::REPLY_WAIT.as_millis() >= SHOWN_WORST_CASE.as_millis() + RESERVE.as_millis(), "REPLY_WAIT of the panel is shorter than the reply of `shown`");

/// Window check, then the selection, for session `id` (`read` reads PRIMARY); nothing is read once `id` is no longer
/// the open session (`current`), checked right before the read
pub fn read_for(
    id: u64,
    pid: u32,
    current: &AtomicU64,
    focus_is: &dyn Fn(u32) -> Result<bool, String>,
    read: &dyn Fn() -> Result<SecretText, String>,
) -> Result<SecretText, String> {
    check_window(pid, focus_is)?;
    if current.load(Ordering::SeqCst) != id {
        return Err(ENDED.into());
    }
    read()
}

/// Fill the clipboard for session `id` (`copy`), unless it is no longer the open session (`current`)
pub fn copy_for(id: u64, current: &AtomicU64, text: SecretText, copy: &dyn Fn(SecretText) -> Result<(), String>) -> Result<(), String> {
    if current.load(Ordering::SeqCst) != id {
        return Err(ENDED.into());
    }
    copy(text)
}

/// Is session `id` still the open one? The output thread asks right before it reads or copies (review of block 9c-2b-1,
/// N3: a lock that comes while the request waits behind a dictation job stops it)
fn still_of(id: u64, current: &Arc<AtomicU64>) -> Still {
    let current = current.clone();
    Arc::new(move || current.load(Ordering::SeqCst) == id)
}

/// What the read helper thread does: the window check with the `app_id` of the panel (`focus_is` gets it and the
/// process), then the selection (`read_primary` gets the check of the output thread); a seam for the tests, which must
/// never ask the real niri
pub fn read_task(
    id: u64,
    pid: u32,
    current: &Arc<AtomicU64>,
    focus_is: &dyn Fn(&str, u32) -> Result<bool, String>,
    read_primary: &dyn Fn(Still) -> Result<SecretText, String>,
) -> Result<SecretText, String> {
    let still = still_of(id, current);
    read_for(id, pid, current, &|pid| focus_is(dictate_gtk_panel::APP_ID, pid), &|| read_primary(still.clone()))
}

/// What the helper thread of a palette session's `shown` does: the same window check as the read of the text actions
/// (`focus_is` gets the `app_id` of the panel and the process); a seam for the tests
pub fn shown_task(pid: u32, focus_is: &dyn Fn(&str, u32) -> Result<bool, String>) -> Result<(), String> {
    check_window(pid, &|pid| focus_is(dictate_gtk_panel::APP_ID, pid))
}

/// [`Effect::StartShown`]: the window check in a helper thread (it asks niri for up to [`FOCUS_WAIT`])
pub fn start_shown(id: u64, pid: u32, tx: async_channel::Sender<Msg>) {
    let spawned = std::thread::Builder::new().name("panel-shown".into()).spawn(move || {
        let t = Instant::now();
        let res = shown_task(pid, &crate::niri::focus_is);
        info!("panel session {id}: window {} after {} ms", if res.is_ok() { "shown" } else { "not verified" }, t.elapsed().as_millis());
        let _ = tx.send_blocking(Msg::Link(LinkMsg::ShownDone { id, res }));
    });
    if let Err(e) = spawned {
        warn!("panel session: cannot start a thread: {e}");
    }
}

/// What the copy helper thread does (see [`read_task`])
pub fn copy_task(id: u64, current: &Arc<AtomicU64>, text: SecretText, copy: &dyn Fn(SecretText, Still) -> Result<(), String>) -> Result<(), String> {
    let still = still_of(id, current);
    copy_for(id, current, text, &|t| copy(t, still.clone()))
}

/// [`Effect::StartRead`]: window check, then PRIMARY, in a helper thread
pub fn start_read(id: u64, pid: u32, source: Source, question: SecretText, current: Arc<AtomicU64>, out: Option<OutTx>, tx: async_channel::Sender<Msg>) {
    let spawned = std::thread::Builder::new().name("panel-read".into()).spawn(move || {
        let t = Instant::now();
        let res = match out {
            None => Err("The text output is not running".to_string()),
            Some(out) => read_task(id, pid, &current, &crate::niri::focus_is, &|still| {
                let _ = tx.send_blocking(Msg::Link(LinkMsg::Seen(id)));
                match source {
                    Source::Selection => out.read_primary(OUTPUT_WAIT, still),
                    Source::Clipboard => out.read_clipboard(OUTPUT_WAIT, still),
                    Source::Question => Ok(question.clone()),
                }
            }),
        };
        match &res {
            Ok(text) => info!("panel session {id}: {} read, {} chars in {} ms", source.as_str(), text.as_str().chars().count(), t.elapsed().as_millis()),
            Err(e) => info!("panel session {id}: no selection: {e}"),
        }
        let _ = tx.send_blocking(Msg::Link(LinkMsg::ReadDone { id, res }));
    });
    if let Err(e) = spawned {
        warn!("panel session: cannot start a thread: {e}");
    }
}

/// [`Effect::StartCopy`] in a helper thread
pub fn start_copy(id: u64, text: SecretText, current: Arc<AtomicU64>, out: Option<OutTx>, tx: async_channel::Sender<Msg>) {
    let spawned = std::thread::Builder::new().name("panel-copy".into()).spawn(move || {
        let chars = text.as_str().chars().count();
        let res = match out {
            None => Err("The text output is not running".to_string()),
            Some(out) => copy_task(id, &current, text, &|t, still| out.copy(t, OUTPUT_WAIT, still).map_err(|e| format!("Cannot copy: {e}"))),
        };
        if res.is_ok() {
            info!("panel session {id}: copied {chars} chars");
        }
        let _ = tx.send_blocking(Msg::Link(LinkMsg::CopyDone { id, res, chars: chars as u64 }));
    });
    if let Err(e) = spawned {
        warn!("panel session: cannot start a thread: {e}");
    }
}

#[cfg(test)]
mod tests;
