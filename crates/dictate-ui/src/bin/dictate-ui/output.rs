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

//! Ausgabe-Thread von `dictate-ui` (PLAN-wayland.md 3.4, Block W2): führt die Aufträge der Warteschlange
//! (`ui::output::Queue`, Hauptthread) der Reihe nach aus. Weg je Auftrag nach `ui::output::route`: Eingabemethode
//! (T3), Einfügen über die Zwischenablage (`clip`) oder eigene virtuelle Tastatur (T2).
//!
//! Wait for Ctrl/Shift/Alt/Super release before each job (rule 2, briefly opening devices only for `EVIOCGKEY`).
//! If the state is unreadable, type instead of pasting. The virtual keymap has its own modifier state. In niri 26.12 keys
//! also go through bindings, but they do not inherit a physically held Alt (tested in `tests/wayland/output.sh`).
//!
//! Abbruch (Mod+Ctrl+E) über eine gemeinsame Nummer ([`Control`]): der laufende Auftrag hört nach dem aktuellen
//! Anschlag auf; nach dem `Ctrl+V` kommt die Zwischenablage erst nach dem Abholen zurück (Befund 2, `clip`). Beim Beenden lässt die
//! virtuelle Tastatur alles los, bevor sie zerstört wird, und die Eingabemethode wird zerstört (Regeln 3 und 9).
//!
//! Ins Log nur Wege, Zahlen und Zeiten, nie Text.

use crate::clip::{self, CtrlV, Outcome};
use crate::link::Msg;
use crate::niri;
use crate::ui::keymap::{self, Keymap, Stroke};
use crate::ui::keys::KeySource;
use crate::ui::output::{self, Job, OutCfg, Piece, Route, Target};
use crate::ui::view::NoticeKind;
use crate::wl::{poll_fds, Vkbd, Wl};
use dictate_guard::SecretText;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

/// Höchstgröße eines `commit_string` in Bytes (eine Wayland-Nachricht hat höchstens 4096 Bytes samt Kopf)
const COMMIT_BYTES: usize = 2000;
/// Wie lange nach dem Anlegen der Eingabemethode auf ihr erstes `done` gewartet wird (meist schon beim Abschließen
/// angelegt, `Cmd::Arm`: dann ist die Zeit beim `final` schon um)
const IM_SETTLE: Duration = Duration::from_millis(500);
/// Nach so langer Wartezeit auf losgelassene Modifikatoren ein Hinweis im Overlay
const MODS_HINT_AFTER: Duration = Duration::from_millis(1500);
/// Danach wird der Auftrag aufgegeben (mit Hinweis), statt endlos zu warten
const MODS_TIMEOUT: Duration = Duration::from_secs(30);
/// Takt der Abfrage des Tastenzustands
const MODS_POLL: Duration = Duration::from_millis(20);
/// Eine angelegte Eingabemethode ohne Auftrag wird nach dieser Zeit zerstört (falls ein `Disarm` fehlt)
const IM_IDLE: Duration = Duration::from_secs(10);
/// Abstand der Versuche, nach einem Wayland-Fehler neu zu verbinden
const RECONNECT: Duration = Duration::from_secs(2);
/// After backspaces and typed text the same window gets no text through the input method for this long: a busy program may
/// still have the keys in its queue, and the text would overtake them (block 11c). The same holds for a pasted text as long
/// as the window has not fetched it
const AFTER_KEYS: Duration = Duration::from_secs(5);
/// The idle thread looks at its deadlines at least this often
const IDLE: Duration = Duration::from_secs(1);
/// Focus unknown to niri: how long a field may be without the input method before the output counts it as left
const IM_GONE: Duration = Duration::from_millis(300);
/// Replace: so lange wartet die Ausgabe, bis niri den Fokus nach dem Schließen des Panels zurückgegeben hat
const FOCUS_RETURN: Duration = Duration::from_millis(1500);
/// Meldung, wenn sich das Ziel während der Ausgabe ändert
const FOCUS_MOVED: &str = "the focused window changed, output stopped";
/// Notice when niri does not say during an output whether the target still has the focus
const FOCUS_UNKNOWN: &str = "niri does not answer, so the focused window is unknown, output stopped";
/// Meldung, wenn das Panel der Textaktionen offen ist (es hätte den Fokus)
const PANEL_OPEN: &str = "a dictate panel has the focus, text not written. Paste last pastes it";

pub type OpenKeys = Arc<dyn Fn() -> Box<dyn KeySource> + Send + Sync>;

/// Befehle an den Ausgabe-Thread
pub enum Cmd {
    Job(Job, OutCfg),
    /// Eingabemethode schon anlegen (Daemon schließt ab: `activate` liegt dann beim `final` vor)
    Arm,
    /// Eingabemethode zerstören (nichts mehr auszugeben)
    Disarm,
    /// Markierung (PRIMARY) lesen für die Textaktionen (`primary.rs`); zwischen zwei Aufträgen ausgeführt, nur wenn
    /// der Anspruch noch im Slot liegt
    ReadPrimary(Claim<(Still, ())>, std::sync::mpsc::Sender<Result<SecretText, String>>),
    /// CLIPBOARD als Text lesen, nur für die Absicht `explain_clipboard` der Palette (`clip::read_clipboard_text`,
    /// Lesart L8); wie `ReadPrimary` zwischen zwei Aufträgen und nur mit Anspruch
    ReadClipboard(Claim<(Still, ())>, std::sync::mpsc::Sender<Result<SecretText, String>>),
    /// Text in CLIPBOARD legen (Copy der Textaktionen, eigene Quelle, die `dictate-ui` weiter bedient); der Text liegt
    /// im Slot
    Copy(Claim<(Still, SecretText)>, std::sync::mpsc::Sender<Result<(), String>>),
}

/// Anspruch auf einen Befehl mit Frist: wer den Inhalt zuerst aus dem Slot nimmt, entscheidet. Der Ausgabe-Thread führt
/// nur aus, was er dort noch findet; der Aufrufer gibt nach Ablauf der Frist nur auf, wenn er ihn selbst herausnimmt,
/// sonst wartet er auf das (dann schon laufende) Ergebnis. So stimmen Rückmeldung und Wirkung immer überein: ein als
/// gescheitert gemeldetes Copy setzt CLIPBOARD nie später doch noch (Durchsicht W3 M1)
pub type Claim<T> = Arc<std::sync::Mutex<Option<T>>>;

/// Does the request still belong to its panel session? The output thread asks right before it reads PRIMARY or CLIPBOARD
/// or fills the clipboard, on its own thread, so a lock or a closed panel that came while the request waited in the
/// queue (behind a running job) is seen (review of block 9c-2b-1, N3). The main thread flips what it reads
pub type Still = Arc<dyn Fn() -> bool + Send + Sync>;

/// The error of a read or copy whose panel closed before the output thread began it
pub const ENDED: &str = "The panel was closed";

/// What the output thread finds when it takes a claimed command
#[derive(Debug, PartialEq, Eq)]
enum Start<T> {
    /// The caller gave up first: do nothing
    GivenUp,
    /// The panel closed meanwhile: do nothing, answer [`ENDED`]
    Ended,
    Go(T),
}

/// Takes the claim and asks `still` right away (the output thread does this directly before the access)
fn start<T>(slot: &Claim<(Still, T)>) -> Start<T> {
    match claim(slot) {
        None => Start::GivenUp,
        Some((still, payload)) if still() => Start::Go(payload),
        Some(_) => Start::Ended,
    }
}

fn claim<T>(c: &Claim<T>) -> Option<T> {
    c.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Sendeseite zum Ausgabe-Thread; klonbar für andere Threads (Textaktionen)
#[derive(Clone)]
pub struct OutTx {
    tx: std::sync::mpsc::Sender<Cmd>,
    wake: Arc<OwnedFd>,
}

impl OutTx {
    fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
        let one: u64 = 1;
        // SAFETY: eventfd, 8 Bytes
        unsafe { libc::write(self.wake.as_raw_fd(), (&one as *const u64).cast(), 8) };
    }

    /// Befehl mit Anspruch (`Claim`) schicken und höchstens `max` auf den Beginn warten
    fn claimed<T, R>(&self, payload: T, make: impl FnOnce(Claim<T>, std::sync::mpsc::Sender<R>) -> Cmd, max: Duration, busy: R) -> R {
        let slot: Claim<T> = Arc::new(std::sync::Mutex::new(Some(payload)));
        let (tx, rx) = std::sync::mpsc::channel();
        self.send(make(slot.clone(), tx));
        match rx.recv_timeout(max) {
            Ok(r) => r,
            Err(_) => match claim(&slot) {
                // noch nicht begonnen: aufgeben (der Inhalt wird hier verworfen, der Thread überspringt den Befehl)
                Some(_) => busy,
                // schon begonnen: das Ergebnis kommt gleich
                None => rx.recv().unwrap_or(busy),
            },
        }
    }

    /// Markierung lesen; wartet höchstens `max` (ein laufender Auftrag der Ausgabe geht vor). `still`: der Ausgabe-Thread
    /// liest nur, wenn es unmittelbar davor noch `true` ist (sonst `ENDED`)
    pub fn read_primary(&self, max: Duration, still: Still) -> Result<SecretText, String> {
        self.claimed((still, ()), Cmd::ReadPrimary, max, Err("Cannot read the selection: the text output is busy. Try again.".into()))
    }

    /// CLIPBOARD lesen, nur für `explain_clipboard` (Aufrufer allein `panel_link.rs`, Test `sources_stay_apart`); wartet
    /// höchstens `max` wie [`OutTx::read_primary`]
    pub fn read_clipboard(&self, max: Duration, still: Still) -> Result<SecretText, String> {
        self.claimed((still, ()), Cmd::ReadClipboard, max, Err("Cannot read the clipboard: the text output is busy. Try again.".into()))
    }

    /// Text in CLIPBOARD legen (wartet höchstens `max`, ein laufender Auftrag geht vor); `still` wie bei
    /// [`OutTx::read_primary`]
    pub fn copy(&self, text: SecretText, max: Duration, still: Still) -> Result<(), String> {
        self.claimed((still, text), Cmd::Copy, max, Err("the text output is busy".into()))
    }
}

/// Antwort auf einen Befehl, den der Ausgabe-Thread ohne Wayland-Verbindung nicht ausführen kann
fn refuse(c: Cmd, why: &str, back: &async_channel::Sender<Msg>) -> bool {
    match c {
        Cmd::Job(job, _) => {
            let done = Done::Failed(why.to_string());
            info!("output {}: {done:?}", job.describe());
            back.send_blocking(Msg::OutputDone { id: job.id, done, began: false, written_window: None }).is_ok()
        }
        Cmd::ReadPrimary(slot, reply) => {
            if claim(&slot).is_some() {
                let _ = reply.send(Err(format!("Cannot read the selection: {why}")));
            }
            true
        }
        Cmd::ReadClipboard(slot, reply) => {
            if claim(&slot).is_some() {
                let _ = reply.send(Err(format!("Cannot read the clipboard: {why}")));
            }
            true
        }
        Cmd::Copy(slot, reply) => {
            if claim(&slot).is_some() {
                let _ = reply.send(Err(why.to_string()));
            }
            true
        }
        Cmd::Arm | Cmd::Disarm => true,
    }
}

/// Ergebnis eines Auftrags (für Hinweise und die Warteschlange)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    Written,
    Unconfirmed,
    Stopped,
    Failed(String),
}

/// Gemeinsamer Zustand zwischen Hauptthread und Ausgabe-Thread
#[derive(Default)]
pub struct Control {
    /// Aufträge mit einer Nummer bis hierhin sind abgebrochen
    cancel_upto: AtomicU64,
    quit: AtomicBool,
    /// Das Panel der Textaktionen ist sichtbar (setzt der Hauptthread bei Zeigen und Verbergen): dann wird nichts
    /// geschrieben, auch wenn niri die `app_id` nicht liefert; getippte Buchstaben wären dort Aktionstasten
    /// (Durchsicht W3 N1)
    panel_visible: AtomicBool,
}

/// Griff des Hauptthreads
pub struct Output {
    tx: OutTx,
    ctl: Arc<Control>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Output {
    pub fn spawn(back: async_channel::Sender<Msg>, open_keys: OpenKeys) -> Result<Output, String> {
        // SAFETY: eventfd ohne Vorbedingungen
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if fd < 0 {
            return Err(format!("eventfd: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: frisch angelegt
        let wake = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        let (tx, rx) = std::sync::mpsc::channel();
        let ctl = Arc::new(Control::default());
        let (w2, c2) = (wake.clone(), ctl.clone());
        let thread = std::thread::Builder::new()
            .name("output".into())
            .spawn(move || match Wl::connect() {
                Ok(wl) => {
                    Worker { wl, rx, wake: w2, ctl: c2, back, open_keys, im_since: None, keys_sent: None, undo_session: None, began: Arc::default() }.run()
                }
                Err(e) => {
                    warn!("text output unavailable: {e}");
                    // Aufträge trotzdem beantworten, damit Warteschlange und Panel nicht stehen
                    let why = format!("text output unavailable: {e}");
                    for c in rx {
                        if !refuse(c, &why, &back) {
                            break;
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Output { tx: OutTx { tx, wake }, ctl, thread: Some(thread) })
    }

    fn send(&self, c: Cmd) {
        self.tx.send(c);
    }

    /// Sendeseite für andere Threads
    pub fn handle(&self) -> OutTx {
        self.tx.clone()
    }

    pub fn job(&self, job: Job, cfg: OutCfg) {
        self.send(Cmd::Job(job, cfg));
    }

    pub fn arm(&self) {
        self.send(Cmd::Arm);
    }

    pub fn disarm(&self) {
        self.send(Cmd::Disarm);
    }

    /// Panel der Textaktionen sichtbar bzw. verborgen
    pub fn set_panel_visible(&self, on: bool) {
        self.ctl.panel_visible.store(on, Ordering::SeqCst);
    }

    /// Aufträge bis Nummer `id` abbrechen
    pub fn cancel(&self, id: u64) {
        self.ctl.cancel_upto.fetch_max(id, Ordering::SeqCst);
    }

    /// Beenden: laufenden Auftrag abbrechen, Tasten loslassen, Eingabemethode zerstören; wartet höchstens 3 s
    pub fn shutdown(mut self) {
        self.ctl.quit.store(true, Ordering::SeqCst);
        self.send(Cmd::Disarm);
        if let Some(t) = self.thread.take() {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !t.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if t.is_finished() {
                let _ = t.join();
            } else {
                warn!("output thread did not end in time");
            }
        }
    }
}

struct Worker {
    wl: Wl,
    rx: std::sync::mpsc::Receiver<Cmd>,
    wake: Arc<OwnedFd>,
    ctl: Arc<Control>,
    back: async_channel::Sender<Msg>,
    open_keys: OpenKeys,
    /// Seit wann die Eingabemethode ohne Auftrag besteht
    im_since: Option<Instant>,
    /// Window (niri's id, `None`: unknown) and end of the last output that went by keys ([`AFTER_KEYS`])
    keys_sent: Option<(Option<u64>, Instant)>,
    // Only the most recent confirmed output can be undone. Never reconnect for undo.
    undo_session: Option<(niri::FocusSession, Instant)>,
    /// The running job has sent its first piece of text, its first key or its `Ctrl+V`: from then on the window may have
    /// something of it, however the job ends
    began: Arc<AtomicBool>,
}

impl Worker {
    fn quitting(&self) -> bool {
        self.ctl.quit.load(Ordering::SeqCst)
    }

    fn run(mut self) {
        info!("text output ready");
        loop {
            if self.quitting() {
                break;
            }
            // Befehle abholen
            let mut eventfd_buf = [0u8; 8];
            // SAFETY: eventfd, 8 Bytes, nicht blockierend
            unsafe { libc::read(self.wake.as_raw_fd(), eventfd_buf.as_mut_ptr().cast(), 8) };
            loop {
                match self.rx.try_recv() {
                    Ok(Cmd::Arm) => {
                        self.wl.im_arm();
                        self.im_since = Some(Instant::now());
                    }
                    Ok(Cmd::Disarm) => {
                        self.wl.im_disarm();
                        self.im_since = None;
                    }
                    Ok(Cmd::ReadPrimary(slot, reply)) => {
                        match start(&slot) {
                            Start::Go(()) => {}
                            Start::GivenUp => {
                                debug!("primary: request given up before it started, not read");
                                continue;
                            }
                            Start::Ended => {
                                debug!("primary: the panel closed before the read, not read");
                                let _ = reply.send(Err(ENDED.into()));
                                continue;
                            }
                        }
                        let t = Instant::now();
                        let r = crate::primary::read_primary(&mut self.wl);
                        debug!("primary read in {} ms ({})", t.elapsed().as_millis(), if r.is_ok() { "ok" } else { "failed" });
                        let _ = reply.send(r);
                    }
                    Ok(Cmd::ReadClipboard(slot, reply)) => {
                        match start(&slot) {
                            Start::Go(()) => {}
                            Start::GivenUp => {
                                debug!("clipboard: request given up before it started, not read");
                                continue;
                            }
                            Start::Ended => {
                                debug!("clipboard: the panel closed before the read, not read");
                                let _ = reply.send(Err(ENDED.into()));
                                continue;
                            }
                        }
                        let t = Instant::now();
                        let r = crate::clip::read_clipboard_text(&mut self.wl);
                        debug!("clipboard read in {} ms ({})", t.elapsed().as_millis(), if r.is_ok() { "ok" } else { "failed" });
                        let _ = reply.send(r);
                    }
                    Ok(Cmd::Copy(slot, reply)) => match start(&slot) {
                        Start::Go(text) => {
                            let _ = reply.send(clip::copy(&mut self.wl, text));
                        }
                        Start::GivenUp => {
                            debug!("copy: given up before it started, clipboard untouched");
                        }
                        Start::Ended => {
                            debug!("copy: the panel closed before the copy, clipboard untouched");
                            let _ = reply.send(Err(ENDED.into()));
                        }
                    },
                    Ok(Cmd::Job(job, cfg)) => {
                        let mut written_window = None;
                        let done = self.job(&job, &cfg, &mut written_window);
                        if written_window.is_none() {
                            self.undo_session = None;
                        }
                        info!("output {}: {done:?}", job.describe());
                        let began = self.began.load(Ordering::SeqCst);
                        if self.back.send_blocking(Msg::OutputDone { id: job.id, done, began, written_window }).is_err() {
                            return self.finish();
                        }
                        if self.wl.has_im() {
                            self.im_since = Some(Instant::now());
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return self.finish(),
                }
                if self.quitting() {
                    return self.finish();
                }
            }
            if self.undo_session.as_ref().is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(30)) {
                self.undo_session = None;
            }
            if self.im_since.is_some_and(|t| t.elapsed() >= IM_IDLE) {
                debug!("input method idle: destroyed");
                self.wl.im_disarm();
                self.im_since = None;
            }
            // Old clipboard back after a paste, as soon as the window (and whoever else reads) has fetched the text
            let due = clip::tick(&mut self.wl).map(|t| t.saturating_duration_since(Instant::now()));
            // Warten auf Wayland (Zwischenablage bedienen) oder neue Befehle
            if let Err(e) = self.idle_wait(due.map_or(IDLE, |d| d.min(IDLE))) {
                warn!("text output: {e}; reconnecting");
                if !self.reconnect() {
                    return;
                }
            }
        }
        self.finish();
    }

    /// Nach einem Wayland-Fehler: Aufträge sofort als gescheitert beantworten (die Warteschlange steht nie), alle
    /// [`RECONNECT`] neu verbinden. `false`: beim Beenden aufgegeben. Eine zurückgelegte Zwischenablage ist mit der
    /// alten Verbindung verloren.
    fn reconnect(&mut self) -> bool {
        self.undo_session = None;
        let _ = self.back.send_blocking(Msg::OutputNotice("Dictation: text output lost the Wayland connection".into(), NoticeKind::Error));
        loop {
            let deadline = Instant::now() + RECONNECT;
            while Instant::now() < deadline {
                if self.quitting() {
                    return false;
                }
                match self.rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(c) => {
                        if !refuse(c, "text output has no Wayland connection", &self.back) {
                            return false;
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return false,
                }
            }
            match Wl::connect() {
                Ok(wl) => {
                    self.wl = wl;
                    self.im_since = None;
                    info!("text output reconnected");
                    return true;
                }
                Err(e) => debug!("text output: reconnect failed: {e}"),
            }
        }
    }

    fn finish(mut self) {
        self.wl.im_disarm();
        let _ = self.wl.flush();
        info!("text output ended");
    }

    /// Bis zu `max` auf Ereignisse oder das Wecken warten, dabei verteilen
    fn idle_wait(&mut self, max: Duration) -> Result<(), String> {
        self.wl.flush()?;
        let mut fds =
            [libc::pollfd { fd: self.wl.fd(), events: libc::POLLIN, revents: 0 }, libc::pollfd { fd: self.wake.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
        if poll_fds(&mut fds, max) > 0 && fds[0].revents != 0 {
            self.wl.pump(Instant::now())?;
        }
        Ok(())
    }

    fn stopped(&self, id: u64) -> bool {
        self.quitting() || self.ctl.cancel_upto.load(Ordering::SeqCst) >= id
    }

    fn panel_open(&self) -> bool {
        self.ctl.panel_visible.load(Ordering::SeqCst)
    }

    /// Warten, bis kein Modifikator gehalten ist. `Ok(true)`: frei; `Ok(false)`: Zustand nicht lesbar
    fn wait_mods(&mut self, id: u64) -> Result<bool, Done> {
        let ctl = self.ctl.clone();
        let stopped = move || ctl.quit.load(Ordering::SeqCst) || ctl.cancel_upto.load(Ordering::SeqCst) >= id;
        wait_mods_with(&mut self.wl, &self.open_keys, &stopped, &self.back)
    }

    fn undo_focus(&self) -> Option<niri::Focus> {
        self.undo_session.as_ref()?.0.focused().ok()?
    }

    fn job(&mut self, job: &Job, cfg: &OutCfg, written_window: &mut Option<u64>) -> Done {
        let t0 = Instant::now();
        self.began.store(false, Ordering::SeqCst);
        if self.stopped(job.id) {
            return Done::Stopped;
        }
        let mods_readable = match self.wait_mods(job.id) {
            Ok(r) => r,
            Err(d) => return d,
        };
        // Ziel: Fenster über niri, Feld über die Eingabemethode. Replace: nur im beim Öffnen gemerkten Fenster; niri
        // gibt den Fokus nach dem Schließen des Panels asynchron zurück (Befund 6), darum begrenzt darauf warten
        let t_mods = t0.elapsed();
        let focus = match job.replace {
            Some(want) => match self.wait_focus(job.id, want) {
                Ok(f) => Some(f),
                Err(d) => return d,
            },
            // no answer (asked twice) and no window: the target is unknown in both cases, and `route` picks a way that
            // needs no knowledge of it
            None if job.undo.is_some() => self.undo_focus(),
            None => {
                self.undo_session = None;
                niri::focus_session().map(|(session, focus)| {
                    self.undo_session = Some((session, Instant::now()));
                    focus
                })
            }
        };
        let window = focus.as_ref().map(|f| f.id);
        if job.undo.is_some_and(|target| !target.current(window)) {
            return Done::Failed("Nothing to undo in this window".into());
        }
        let watch = match window {
            Some(id) if job.undo.is_none() && job.replace.is_none() => niri::FocusWatch::start().map(|watch| (watch, id)),
            _ => None,
        };
        let app_id = focus.as_ref().and_then(|f| f.app_id.clone());
        let t_niri = t0.elapsed();
        if !self.wl.has_im() {
            self.wl.im_arm();
        }
        let trips = match self.wl.im_settle(IM_SETTLE) {
            Ok(n) => n,
            Err(e) => return Done::Failed(e),
        };
        let (im_active, im_terminal) = self.wl.im_state();
        let target = Target { app_id, im_active, im_terminal };
        let pieces = output::Pieces(output::pieces(&job.text, &job.keys));
        let mix = output::mix(&pieces);
        let unfetched = clip::waiting(&self.wl);
        let after_keys = self.keys_sent.is_some_and(|(w, at)| (unfetched || at.elapsed() < AFTER_KEYS) && (w == window || w.is_none() || window.is_none()));
        let mut route = output::route(&target, cfg, mix, after_keys);
        if route == Route::Paste && !mods_readable {
            route = Route::Keyboard;
        }
        // Nie ins eigene Panel schreiben: getippte Buchstaben wären dort Aktionstasten (`e` sendet an die KI). Erkannt
        // an der `app_id` und, unabhängig von niri, am Zustand des Hauptthreads
        if writes_into_own_panel(target.app_id.as_deref(), self.panel_open()) {
            return Done::Failed(PANEL_OPEN.into());
        }
        let terminal = output::is_terminal(&target, cfg);
        if job.replace.is_some() && terminal {
            // `replace_ok` des Daemons kennt nur die Liste; der Zweck des Felds (Eingabemethode) erkennt mehr Terminals
            return Done::Failed("Replace is off in terminals".into());
        }
        info!(
            "output job {}: route {}, app_id {}, terminal {terminal}, input method active {im_active} (settled after {trips} round trips), {} ms to decide (modifiers {} ms, niri {} ms)",
            job.id,
            route.name(),
            if target.app_id.is_some() { "known" } else { "unknown" },
            t0.elapsed().as_millis(),
            t_mods.as_millis(),
            (t_niri - t_mods).as_millis()
        );
        debug!("output job {}: app_id {:?}", job.id, target.app_id);
        let mut kbd = match self.wl.vkbd() {
            Ok(k) => k,
            Err(e) => return Done::Failed(e),
        };
        let res = self.write(job, cfg, route, terminal, Aim { window, field: im_active }, &mut kbd);
        let by_keys = match route {
            // the window has fetched a text that counts as written, nothing of it is left in the queue (typed instead: `write`)
            Route::Paste => !matches!(res, Ok(Done::Written)),
            Route::InputMethod => !output::one_commit(&pieces, terminal),
            Route::Keyboard => true,
        };
        if by_keys {
            self.keys_sent = Some((window, Instant::now()));
        }
        // Release all keys even on failure. The device itself lives with the Wayland connection.
        drop(kbd);
        let flushed = self.wl.flush();
        if flushed.is_ok() && matches!(res, Ok(Done::Written)) && !self.stopped(job.id) {
            *written_window = watch.and_then(|(watch, id)| watch.confirmed(id, &self.undo_session.as_ref()?.0));
        }
        match res {
            Ok(d) => d,
            Err(e) => Done::Failed(e),
        }
    }

    /// Replace: warten, bis das Fenster `want` fokussiert ist (höchstens [`FOCUS_RETURN`]); sonst aufgeben
    fn wait_focus(&mut self, id: u64, want: u64) -> Result<niri::Focus, Done> {
        let until = Instant::now() + FOCUS_RETURN;
        loop {
            if self.stopped(id) {
                return Err(Done::Stopped);
            }
            let now = niri::focused();
            if let Some(f) = now.filter(|f| f.id == want) {
                return Ok(f);
            }
            if Instant::now() >= until {
                info!("output job {id}: window {want} did not get the focus back");
                return Err(Done::Failed("the window did not get the focus back".into()));
            }
            self.wl.pump(Instant::now() + Duration::from_millis(50)).map_err(Done::Failed)?;
        }
    }

    /// Text und Tasten auf `route` schreiben. `aim`: das Ziel beim Start; vor jedem Zeilenumbruch, jeder Rücktaste und dem
    /// `Ctrl+V` wird geprüft, dass es noch fokussiert ist (sonst führte ein Return den Text in einem anderen Fenster aus),
    /// bei der Eingabemethode vor jedem Stück, dass das Feld noch aktiv ist. Text and keys of one output never take two
    /// ways (`output::route`), so their order is the order of one queue
    fn write(&mut self, job: &Job, cfg: &OutCfg, route: Route, terminal: bool, aim: Aim, kbd: &mut Vkbd) -> Result<Done, String> {
        let pieces = output::Pieces(output::pieces(&job.text, &job.keys));
        let mut result = Done::Written;
        let mut rest: &[Piece] = &pieces;
        let n_text = pieces.iter().take_while(|p| !matches!(p, Piece::BackSpace)).count();
        if route == Route::InputMethod && output::one_commit(&pieces, terminal) {
            // Text samt Zeilenumbrüchen in einem Weg und am Stück (im Terminal kommt "\n" als Return an, S2)
            let text = SecretText::new(output::sanitize(&job.text));
            for part in output::commits(text.as_str(), COMMIT_BYTES) {
                if self.stopped(job.id) {
                    return Ok(Done::Stopped);
                }
                if self.panel_open() {
                    return Ok(Done::Failed(PANEL_OPEN.into()));
                }
                // Feld noch aktiv? (ein Fokuswechsel deaktiviert die Eingabemethode)
                self.wl.pump(Instant::now())?;
                if !self.wl.im_state().0 {
                    return Ok(Done::Failed(FOCUS_MOVED.into()));
                }
                self.began.store(true, Ordering::SeqCst);
                self.wl.im_commit(part)?;
            }
            rest = &pieces[n_text..];
        }
        if route == Route::Paste {
            // Text ganz (mit Zeilenumbrüchen) einfügen, danach nur noch die Tasten
            let text = SecretText::new(output::sanitize(&job.text));
            if !text.is_empty() {
                let id = job.id;
                let ctl = self.ctl.clone();
                let ctl_v = self.ctl.clone();
                let stopped = move || ctl.quit.load(Ordering::SeqCst) || ctl.cancel_upto.load(Ordering::SeqCst) >= id;
                let stopped2 = stopped.clone();
                let open_keys = self.open_keys.clone();
                let back = self.back.clone();
                let began = self.began.clone();
                let mut ctrl_v = move |wl: &mut Wl, kbd: &mut Vkbd| -> CtrlV {
                    if stopped2() {
                        return CtrlV::Stopped;
                    }
                    // Unmittelbar vor dem Ctrl+V noch einmal: kein Modifikator gehalten (Pflicht, Regel 2)
                    match wait_mods_with(wl, &open_keys, &stopped2, &back) {
                        Ok(true) => {}
                        Ok(false) => return CtrlV::Unreadable,
                        Err(Done::Stopped) => return CtrlV::Stopped,
                        Err(Done::Failed(e)) => return CtrlV::Failed(e),
                        Err(d) => return CtrlV::Failed(format!("{d:?}")),
                    }
                    if let Some(why) = moved(aim, wl) {
                        return CtrlV::Failed(why.into());
                    }
                    if ctl_v.panel_visible.load(Ordering::SeqCst) {
                        return CtrlV::Failed(PANEL_OPEN.into());
                    }
                    // what others fetched until now does not count as the window's, and their content is never pasted
                    if let Err(e) = wl.pump(Instant::now()) {
                        return CtrlV::Failed(e);
                    }
                    if !clip::offered(wl) {
                        return CtrlV::TakenOver;
                    }
                    began.store(true, Ordering::SeqCst);
                    if let Err(e) = kbd.set_keymap(&Keymap::standard()) {
                        return CtrlV::Failed(e);
                    }
                    kbd.stroke(&Stroke::ctrl_v());
                    if let Err(e) = wl.flush() {
                        return CtrlV::Failed(e);
                    }
                    kbd.flushed();
                    CtrlV::Sent
                };
                match clip::paste(&mut self.wl, text.as_str(), kbd, &stopped, &mut ctrl_v) {
                    Outcome::Pasted => {}
                    Outcome::Unconfirmed => result = Done::Unconfirmed,
                    Outcome::Stopped => return Ok(Done::Stopped),
                    Outcome::Failed(e) => return Ok(Done::Failed(e)),
                    Outcome::Fallback(why) => {
                        info!("output job {}: not pasting ({why}), typing instead", job.id);
                        let typed = self.write(job, cfg, Route::Keyboard, terminal, aim, kbd);
                        self.keys_sent = Some((aim.window, Instant::now()));
                        return typed;
                    }
                }
            }
            rest = &pieces[n_text..];
        }
        // One map for all lines of the text if it takes their characters (`keymap`)
        let map_of_all = Keymap::for_text(&output::sanitize(&job.text));
        for p in rest {
            if self.stopped(job.id) {
                return Ok(Done::Stopped);
            }
            // auch Return und Rücktaste wären im Panel Bedientasten
            if self.panel_open() {
                return Ok(Done::Failed(PANEL_OPEN.into()));
            }
            match p {
                Piece::Text(t) => {
                    let segs = match &map_of_all {
                        Some(map) => vec![(map.clone(), t.clone())],
                        None => keymap::segments(t).ok_or("text has control characters")?,
                    };
                    for (map, part) in segs {
                        kbd.set_keymap(&map)?;
                        for c in part.chars() {
                            if self.stopped(job.id) {
                                return Ok(Done::Stopped);
                            }
                            // Panel mitten im Tippen geöffnet: kein Zeichen mehr (Aktionstasten)
                            if self.panel_open() {
                                return Ok(Done::Failed(PANEL_OPEN.into()));
                            }
                            let stroke = map.stroke(c).ok_or("character not in keymap")?;
                            self.tap(kbd, &stroke, cfg)?;
                        }
                    }
                }
                Piece::Newlines(n) => {
                    if let Some(why) = moved(aim, &mut self.wl) {
                        return Ok(Done::Failed(why.into()));
                    }
                    let stroke = if terminal { Stroke::tap(keymap::KEY_ENTER) } else { Stroke::shift_return() };
                    if kbd.map().is_none() {
                        kbd.set_keymap(&map_of_all.clone().unwrap_or_else(Keymap::standard))?;
                    }
                    for _ in 0..*n {
                        if self.stopped(job.id) {
                            return Ok(Done::Stopped);
                        }
                        self.tap(kbd, &stroke, cfg)?;
                    }
                }
                Piece::BackSpace => {
                    if kbd.map().is_none() {
                        kbd.set_keymap(&map_of_all.clone().unwrap_or_else(Keymap::standard))?;
                    }
                    // Compare with the confirmed insertion, not the focus at undo start.
                    if !job.undo.is_some_and(|target| target.current(self.undo_focus().map(|f| f.id))) {
                        return Ok(Done::Failed("Nothing to undo in this window".into()));
                    }
                    if self.stopped(job.id) || self.panel_open() {
                        return Ok(Done::Stopped);
                    }
                    self.tap(kbd, &Stroke::tap(keymap::KEY_BACKSPACE), cfg)?;
                }
            }
        }
        Ok(result)
    }

    /// Ein Anschlag: senden, `flush`, dann die Pause (`typing.delay_ms`) mit Verteilen
    fn tap(&mut self, kbd: &mut Vkbd, s: &Stroke, cfg: &OutCfg) -> Result<(), String> {
        self.began.store(true, Ordering::SeqCst);
        kbd.stroke(s);
        self.wl.flush()?;
        kbd.flushed();
        self.wl.pump(Instant::now() + Duration::from_millis(cfg.delay_ms))
    }
}

/// The target of an output when it began
#[derive(Debug, Clone, Copy)]
struct Aim {
    /// niri's id of the focused window; `None`: niri did not answer, or no window has the focus
    window: Option<u64>,
    /// The input method was active for the focused field
    field: bool,
}

/// Why the rest must not be written: another window has the focus than at the start, or niri does not say (asked twice).
/// With a window that was unknown at the start only the field is left to go by: it still has the input method
fn moved(aim: Aim, wl: &mut Wl) -> Option<&'static str> {
    let Some(start) = aim.window else {
        let left = aim.field && !wl.im_wait_active(IM_GONE).unwrap_or(false);
        if left {
            info!("output: the field lost the input method, the window was unknown at the start");
        }
        return left.then_some(FOCUS_MOVED);
    };
    let why = why_moved(start, niri::focus());
    if let Some(why) = why {
        info!("output: window {start} at the start, {}", if why == FOCUS_MOVED { "now another one" } else { "no answer from niri now" });
    }
    why
}

fn why_moved(start: u64, now: Result<Option<niri::Focus>, niri::NoAnswer>) -> Option<&'static str> {
    match now {
        Ok(Some(f)) if f.id == start => None,
        Ok(_) => Some(FOCUS_MOVED),
        Err(niri::NoAnswer) => Some(FOCUS_UNKNOWN),
    }
}

/// Warten, bis kein Modifikator gehalten ist (auch für das `Ctrl+V` im Ablauf von `clip::paste`). `Ok(true)`: frei;
/// `Ok(false)`: Zustand nicht lesbar; `Err`: abgebrochen, Frist abgelaufen oder Wayland-Fehler
fn wait_mods_with(wl: &mut Wl, open_keys: &OpenKeys, stopped: &dyn Fn() -> bool, back: &async_channel::Sender<Msg>) -> Result<bool, Done> {
    let mut keys = open_keys();
    let start = Instant::now();
    let mut hinted = false;
    loop {
        match keys.mods_down() {
            Some(false) => return Ok(true),
            None => return Ok(false),
            Some(true) => {}
        }
        if stopped() {
            return Err(Done::Stopped);
        }
        let waited = start.elapsed();
        if waited >= MODS_TIMEOUT {
            return Err(Done::Failed("modifier keys held for 30 s, text not inserted".into()));
        }
        if waited >= MODS_HINT_AFTER && !hinted {
            hinted = true;
            info!("output: waiting for the modifier keys to be released");
            let _ = back.send_blocking(Msg::OutputNotice("Release the modifier keys to insert the text".into(), NoticeKind::Info));
        }
        wl.pump(Instant::now() + MODS_POLL).map_err(Done::Failed)?;
    }
}

/// Would the text go into a panel of dictate itself? Letters typed there are action keys (`e` sends to the AI), so the
/// output refuses in two independent ways: the panel flag of the overlay (a session with a visible window; it is freed at
/// `leaving`, although the window may still hold the focus for a moment, as in a screenshot transition: review of PR 110,
/// second re-check) and the `app_id` of the focused window, which the panels of dictate share (the text actions, the palette and the
/// diagnosis). The refused text stays in the memory of `paste-last`
fn writes_into_own_panel(focused_app_id: Option<&str>, panel_flag: bool) -> bool {
    focused_app_id == Some(dictate_gtk_panel::APP_ID) || panel_flag
}

#[cfg(test)]
mod tests {
    use super::*;

    fn always() -> Still {
        Arc::new(|| true)
    }

    fn out_tx() -> (OutTx, std::sync::mpsc::Receiver<Cmd>) {
        // SAFETY: eventfd ohne Vorbedingungen, frisch angelegt
        let wake = Arc::new(unsafe { OwnedFd::from_raw_fd(libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK)) });
        let (tx, rx) = std::sync::mpsc::channel();
        (OutTx { tx, wake }, rx)
    }

    /// Review of PR 110 (second re-check), screenshot timing: after `leaving` the flag of the overlay is free while the
    /// transparent window of the palette still has the focus (screen and area screenshots wait for a frame and for the
    /// compositor). A dictation whose output falls into that moment is refused by the `app_id` of the focused window, not
    /// typed into the panel; with another focus it is written, and with the flag set it is refused whatever the focus says.
    /// The three panels (text actions, palette, diagnosis) share the `app_id`
    #[test]
    fn a_text_in_the_screenshot_transition_is_refused_by_the_focus_and_never_typed_into_the_panel() {
        let panel = dictate_gtk_panel::APP_ID;
        // the palette panel program names its window with the very constant compared here
        let src = include_str!("../../../../dictate-palette-panel/src/main.rs");
        assert!(src.contains("use dictate_gtk_panel::{UiEv, APP_ID};"));
        // the window has the focus, the flag is already free (after `leaving`)
        assert!(writes_into_own_panel(Some(panel), false));
        // the window with the flag still set, and the flag alone while niri does not answer
        assert!(writes_into_own_panel(Some(panel), true) && writes_into_own_panel(None, true));
        // the focus is back at the window of the user: the text is written
        assert!(!writes_into_own_panel(Some("firefox"), false) && !writes_into_own_panel(None, false));
        // what the user sees: the refusal names the situation and the way to the text
        assert!(PANEL_OPEN.contains("panel") && PANEL_OPEN.contains("Paste last"));
    }

    /// Block 11c: niri without an answer is not "the window changed"; both stop before a key goes anywhere
    #[test]
    fn a_missing_answer_and_another_window_stop_with_their_own_notice() {
        let f = |id| Ok(Some(niri::Focus { id, app_id: None }));
        assert_eq!(why_moved(3, f(3)), None);
        assert_eq!(why_moved(3, f(4)), Some(FOCUS_MOVED));
        assert_eq!(why_moved(3, Ok(None)), Some(FOCUS_MOVED));
        assert_eq!(why_moved(3, Err(niri::NoAnswer)), Some(FOCUS_UNKNOWN));
    }

    /// Durchsicht W3 M1: ein als gescheitert gemeldetes Copy setzt CLIPBOARD nie später doch noch
    #[test]
    fn copy_given_up_is_never_executed_later() {
        let (out, rx) = out_tx();
        let r = out.copy(SecretText::new("Antwort".into()), Duration::from_millis(30), always());
        assert_eq!(r, Err("the text output is busy".to_string()));
        // erst jetzt kommt der Ausgabe-Thread dran: der Slot ist leer, er tut nichts
        match rx.try_recv() {
            Ok(Cmd::Copy(slot, _)) => assert!(claim(&slot).is_none()),
            _ => panic!("no copy queued"),
        }
    }

    #[test]
    fn copy_started_before_the_deadline_reports_its_real_result() {
        let (out, rx) = out_tx();
        let worker = std::thread::spawn(move || {
            let Ok(Cmd::Copy(slot, reply)) = rx.recv() else { panic!("no copy") };
            let (_, text) = claim(&slot).expect("claimed in time");
            // länger als die Frist des Aufrufers
            std::thread::sleep(Duration::from_millis(120));
            assert_eq!(text.as_str(), "Antwort");
            reply.send(Ok(())).unwrap();
        });
        assert_eq!(out.copy(SecretText::new("Antwort".into()), Duration::from_millis(30), always()), Ok(()));
        worker.join().unwrap();
    }

    /// Review of block 9c-2b-1, N3: the output thread asks `still` right when it takes the claim, so a lock or a closed
    /// panel that came while the command waited behind a job stops the read or the copy
    #[test]
    fn a_command_of_a_closed_panel_is_not_started() {
        let open = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let flag = open.clone();
        let still: Still = Arc::new(move || flag.load(std::sync::atomic::Ordering::SeqCst));
        let slot: Claim<(Still, &str)> = Arc::new(std::sync::Mutex::new(Some((still.clone(), "text"))));
        assert_eq!(start(&slot), Start::Go("text"));
        assert_eq!(start(&slot), Start::GivenUp, "the claim is taken once");
        // the panel closes while the command waits in the queue
        let slot: Claim<(Still, &str)> = Arc::new(std::sync::Mutex::new(Some((still, "text"))));
        open.store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(start(&slot), Start::Ended);
        assert_eq!(start(&slot), Start::GivenUp);
    }

    #[test]
    fn primary_read_given_up_is_skipped() {
        let (out, rx) = out_tx();
        assert!(out.read_primary(Duration::from_millis(30), always()).is_err());
        match rx.try_recv() {
            Ok(Cmd::ReadPrimary(slot, _)) => assert!(claim(&slot).is_none()),
            _ => panic!("no read queued"),
        }
    }

    #[test]
    fn clipboard_read_given_up_is_skipped() {
        let (out, rx) = out_tx();
        assert!(out.read_clipboard(Duration::from_millis(30), always()).is_err());
        match rx.try_recv() {
            Ok(Cmd::ReadClipboard(slot, _)) => assert!(claim(&slot).is_none()),
            _ => panic!("no read queued"),
        }
    }
}
