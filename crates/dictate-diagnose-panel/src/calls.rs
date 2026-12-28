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

//! The diagnosis program's side of the panel (until block 11a the daemon side in `dictate-ui`): all `diag_*` calls run one
//! after the other on a thread of their own, each on a connection of its own with the deadline of its call
//! ([`Call::timeout`]), straight to `dictate-diagnose.sock` (not through the daemon's forward). Progress lines and replies
//! go to the main thread as [`DiagMsg`], which hands them to the automaton `diag_panel`; only answers of the current `gen`
//! and of a waiting call count there.
//!
//! **The socket and its rules** are those of the other panels ([`dictate_socket::client`]): an absolute override or
//! `$XDG_RUNTIME_DIR/dictate-diagnose.sock`, the default configuration file named in every request to the program of the
//! session, the uid of the program checked before anything is sent.
//!
//! **Calls of an old `gen`** are not even begun, except `diag_cancel` and `diag_clear` (they come with the old `gen` when the
//! panel closes). **The clear is repeated** until the program confirms it ([`clear_until`], security review of PR 111): the
//! process lives on without a window until then ([`Diag::finish`]). The overlay clears as well when the session ends, so a
//! panel that dies leaves no report behind.
//!
//! **Hanging up** ([`Diag::hangup`]) does not go through the queue but straight from the main thread to a clone of the running
//! call's socket: the blocked reader returns, the program sees the hang-up and cancels. A call that has not begun is
//! remembered and skipped.
//!
//! Copy fetches the report with `diag_copy` and hands it to the overlay over the panel session, which fills the clipboard;
//! the main thread gets only the number of characters. The report, progress lines with parameters, answers, the clear text of
//! the placeholders and the symptom never reach a log or an argv: the requests sent are wiped, the values read travel in
//! [`Wiped`]. The log gets the name of a call, its duration and the kind of an error.

use dictate_diagnose_panel::diag_panel::{Call, CLOSED, MISSING, NOT_RUNNING};
use dictate_gtk_kit::panel::CallErr;
use dictate_guard::SecretText;
use dictate_socket::client::{self, ClientErr, Endpoint, Intermediate, SocketErr};
use dictate_socket::panel::wipe_value;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

/// The override variable of the program's socket (as for the daemon and the overlay)
pub const SOCKET_ENV: &str = "DICTATE_DIAGNOSE_SOCKET";
/// The socket of the program in `$XDG_RUNTIME_DIR`
pub const SOCKET_NAME: &str = "dictate-diagnose.sock";
/// How long the clear is repeated after the panel closed; the overlay goes on after that
pub const CLEAR_FOR: Duration = Duration::from_secs(60);
/// First and longest pause between two attempts of the clear
const CLEAR_PAUSE: (Duration, Duration) = (Duration::from_millis(200), Duration::from_secs(5));

/// Does a call still belong to the open panel?
pub type Still = Arc<dyn Fn() -> bool + Send + Sync>;

/// Where the program is: the endpoint of the environment, or why there is none (the text for the panel)
pub fn endpoint() -> Result<Endpoint, String> {
    Endpoint::from_env(SOCKET_ENV, SOCKET_NAME).map_err(|e| match e {
        SocketErr::RelativeOverride => format!("{SOCKET_ENV} is not an absolute path"),
        SocketErr::NoRuntimeDir => "dictate-diagnose cannot be reached: XDG_RUNTIME_DIR or HOME is not set".to_string(),
    })
}

/// A value of the program; wiped when it drops (it may carry the report, names and clear text)
pub struct Wiped(Value);

impl Wiped {
    pub fn value_mut(&mut self) -> &mut Value {
        &mut self.0
    }
}

impl Drop for Wiped {
    fn drop(&mut self) {
        wipe_value(&mut self.0);
    }
}

/// Messages to the main thread
pub enum DiagMsg {
    /// A progress line of a collection or a check
    Progress {
        gen: u64,
        seq: u64,
        line: Wiped,
    },
    Reply {
        gen: u64,
        seq: u64,
        res: Result<Wiped, CallErr>,
    },
}

/// The clipboard for Copy (the overlay over the panel session; a fake in the tests)
pub trait Clip: Send + 'static {
    fn copy(&self, text: SecretText, still: Still) -> Result<(), String>;
}

struct Job {
    gen: u64,
    seq: u64,
    call: Call,
}

/// What is running, for the hang-up from the main thread
#[derive(Default)]
struct Line {
    /// The running call from its start and, once the connection stands, a clone of its socket (entered from the start: a
    /// hang-up while the connection opens would be lost otherwise)
    current: Option<(u64, Option<UnixStream>)>,
    /// The running call was hung up
    current_hung: bool,
    /// Set with `current_hung`: a connect that waits for a full queue stops at once
    current_cancel: Arc<AtomicBool>,
    /// The highest `seq` the thread has begun (calls come in ascending order)
    started: u64,
    /// Hung up before they began
    hung: HashSet<u64>,
}

fn lock(l: &Mutex<Line>) -> MutexGuard<'_, Line> {
    l.lock().unwrap_or_else(|e| e.into_inner())
}

/// Takes the running call out on every way out (the clone of the socket would stay open otherwise, and the program would
/// never see the hang-up)
struct Registered<'a>(&'a Mutex<Line>);

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        let mut l = lock(self.0);
        l.current = None;
        l.current_hung = false;
    }
}

/// The handle of the main thread
pub struct Diag {
    tx: std::sync::mpsc::Sender<Job>,
    /// `gen` of the current opening: a call of an older one is not even begun
    gen: Arc<AtomicU64>,
    line: Arc<Mutex<Line>>,
    thread: std::thread::JoinHandle<()>,
}

impl Diag {
    /// `back` hands a message to the main thread. When nobody listens any more the calls go on all the same: the clear must
    /// reach the program
    pub fn spawn(ep: Result<Endpoint, String>, clip: impl Clip, back: impl Fn(DiagMsg) + Send + 'static) -> Diag {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        let gen = Arc::new(AtomicU64::new(0));
        let line = Arc::new(Mutex::new(Line::default()));
        let (g2, l2) = (gen.clone(), line.clone());
        let thread = std::thread::Builder::new()
            .name("diag".into())
            .spawn(move || {
                for job in rx {
                    worker(job, &ep, &clip, &g2, &l2, &back);
                }
            })
            .expect("thread");
        Diag { tx, gen, line, thread }
    }

    /// The current opening (before and after every step of the automaton)
    pub fn set_gen(&self, gen: u64) {
        self.gen.store(gen, Ordering::SeqCst);
    }

    pub fn call(&self, gen: u64, seq: u64, call: Call) {
        let _ = self.tx.send(Job { gen, seq, call });
    }

    /// Hang up call `seq`: if it runs, at once (`shutdown` on the clone); if it has not begun, it is skipped; if it is done,
    /// nothing happens
    pub fn hangup(&self, seq: u64) {
        let mut l = lock(&self.line);
        match &l.current {
            Some((s, sock)) if *s == seq => {
                // without a clone: the connection is just opening; `exec` sees `current_hung` afterwards and hangs up itself
                if let Some(Err(e)) = sock.as_ref().map(client::hang_up) {
                    debug!("diag: hangup: {e}");
                }
                l.current_hung = true;
                l.current_cancel.store(true, Ordering::SeqCst);
            }
            _ if seq > l.started => {
                l.hung.insert(seq);
            }
            _ => {}
        }
    }

    /// The thread after the last call: it ends when the queue is empty, so when the clear is confirmed or given up
    pub fn finish(self) -> std::thread::JoinHandle<()> {
        self.thread
    }
}

/// One job
fn worker(job: Job, ep: &Result<Endpoint, String>, clip: &dyn Clip, gen: &Arc<AtomicU64>, line: &Mutex<Line>, back: &dyn Fn(DiagMsg)) {
    let Job { gen: g, seq, call } = job;
    let name = call.name();
    // `diag_cancel` and `diag_clear` always (they come with the old `gen` when the panel closes)
    let always = matches!(call, Call::Cancel { .. } | Call::Clear { .. });
    if !always && gen.load(Ordering::SeqCst) != g {
        let mut l = lock(line);
        l.started = l.started.max(seq);
        l.hung.remove(&seq);
        debug!("diag {name} skipped (panel closed before it started)");
        return;
    }
    let t = Instant::now();
    let mut progress = 0usize;
    let gen = gen.clone();
    let current: Still = Arc::new(move || gen.load(Ordering::SeqCst) == g);
    let mut once = || {
        exec(seq, &call, ep, clip, line, current.clone(), &mut |v| {
            progress += 1;
            back(DiagMsg::Progress { gen: g, seq, line: v });
        })
    };
    let res = if matches!(call, Call::Clear { .. }) { clear_until(Instant::now() + CLEAR_FOR, &mut once) } else { once() };
    let ms = t.elapsed().as_millis();
    match &res {
        Ok(_) if progress > 0 => info!("diag {name}: ok after {ms} ms, {progress} progress lines"),
        Ok(_) => info!("diag {name}: ok after {ms} ms"),
        Err(e) => info!("diag {name}: {} after {ms} ms", e.kind()),
    }
    back(DiagMsg::Reply { gen: g, seq, res });
}

/// Repeats the clear until the program confirms it, no program is there (then there is no report either) or `end` has passed
fn clear_until(end: Instant, once: &mut dyn FnMut() -> Result<Wiped, CallErr>) -> Result<Wiped, CallErr> {
    let mut pause = CLEAR_PAUSE.0;
    loop {
        let res = once();
        let gone = matches!(&res, Err(CallErr::Failed(m)) if m == MISSING || m == NOT_RUNNING);
        if res.is_ok() || gone || Instant::now() + pause >= end {
            if res.is_err() && !gone {
                warn!("diag clear: not confirmed, the overlay goes on");
            }
            return res;
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(CLEAR_PAUSE.1);
    }
}

/// The error of a failed exchange as the panel shows it
fn call_err(e: ClientErr, hung: bool) -> CallErr {
    if hung {
        return CallErr::Cancelled;
    }
    match e {
        ClientErr::Missing => CallErr::Failed(MISSING.into()),
        ClientErr::NotRunning => CallErr::Failed(NOT_RUNNING.into()),
        ClientErr::NoAnswer => CallErr::Failed("dictate-diagnose did not answer in time".into()),
        ClientErr::Cancelled => CallErr::Cancelled,
        ClientErr::OtherUser => CallErr::Failed("The socket of dictate-diagnose belongs to another user".into()),
        ClientErr::OtherConfig => CallErr::Failed("dictate-diagnose reads another configuration file than this session".into()),
        // the program ended in the middle of the call (a restart, a crash)
        ClientErr::Other(m) if m == client::NO_REPLY => CallErr::Failed(CLOSED.into()),
        ClientErr::Other(m) => CallErr::Failed(format!("dictate-diagnose: {m}")),
    }
}

/// Runs a call; `current`: does it still belong to the open panel (checked before the clipboard is filled)
fn exec(
    seq: u64,
    call: &Call,
    ep: &Result<Endpoint, String>,
    clip: &dyn Clip,
    line: &Mutex<Line>,
    current: Still,
    on_progress: &mut dyn FnMut(Wiped),
) -> Result<Wiped, CallErr> {
    let cancel;
    let _registered = {
        let mut l = lock(line);
        l.started = l.started.max(seq);
        if l.hung.remove(&seq) {
            return Err(CallErr::Cancelled);
        }
        l.current = Some((seq, None));
        l.current_hung = false;
        l.current_cancel = Arc::default();
        cancel = l.current_cancel.clone();
        Registered(line)
    };
    let ep = ep.as_ref().map_err(|m| CallErr::Failed(m.clone()))?;
    // one deadline for the connect, the write and the read
    let deadline = Instant::now() + call.timeout();
    let stream = client::connect_until(ep.socket.path(), dictate_socket::own_uid(), deadline, Some(&cancel)).map_err(|e| call_err(e, false))?;
    let handle = stream.try_clone().map_err(|e| CallErr::Failed(format!("Cannot reach dictate-diagnose: {e}")))?;
    {
        let mut l = lock(line);
        // hung up while the connection opened: send nothing (the connection closes when it drops)
        if l.current_hung {
            return Err(CallErr::Cancelled);
        }
        l.current = Some((seq, Some(handle)));
    }
    let hung = || lock(line).current_hung;
    let mut req = call.request();
    ep.name_config(&mut req);
    let mut relay = |text: &str| {
        if let Ok(v) = serde_json::from_str::<Value>(text) {
            on_progress(Wiped(v));
        }
        true
    };
    let lines = matches!(call, Call::Collect { .. } | Call::Check { .. });
    let r = client::exchange_by(stream, &req, deadline, None, if lines { Some((Intermediate::Progress, &mut relay)) } else { None });
    wipe_value(&mut req);
    let mut v = Wiped(r.map_err(|e| call_err(e, hung()))?);
    if v.0["ok"] != true {
        return Err(CallErr::from_reply(&v.0));
    }
    if matches!(call, Call::Copy { .. }) {
        return copy(&mut v.0, clip, current);
    }
    Ok(v)
}

/// The report of a `diag_copy` reply into the clipboard; back comes only the number of characters
fn copy(v: &mut Value, clip: &dyn Clip, current: Still) -> Result<Wiped, CallErr> {
    let text = match v["text"].take() {
        Value::String(s) => SecretText::new(s),
        _ => return Err(CallErr::Failed("Unexpected answer from dictate-diagnose".into())),
    };
    let chars = text.as_str().chars().count();
    if !current() {
        return Err(CallErr::Failed("The panel was closed".into()));
    }
    clip.copy(text, current).map_err(|e| CallErr::Failed(format!("Cannot copy: {e}")))?;
    info!("diag copy: {chars} chars");
    Ok(Wiped(json!({"ok": true, "chars": chars})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::mpsc;

    /// Fake-Programm: nimmt Verbindungen an, liest die Zeile und antwortet je Befehl; `diag_units` hängt, bis der Client
    /// auflegt, und meldet das
    struct Fake {
        dir: PathBuf,
        seen: mpsc::Receiver<String>,
        /// While a test holds it, the reply of `diag_copy` waits
        copy: Arc<Mutex<()>>,
    }

    impl Fake {
        /// Only the folder
        fn empty() -> Fake {
            static N: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!("dictate-diagnose-panel-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
            std::fs::create_dir_all(&dir).unwrap();
            Fake { dir, seen: mpsc::channel().1, copy: Arc::default() }
        }

        fn endpoint(&self) -> Result<Endpoint, String> {
            Endpoint::resolve(Some(self.sock().into()), None, SOCKET_NAME, None, None).map_err(|_| "no endpoint".into())
        }

        fn start() -> Fake {
            let mut fake = Fake::empty();
            let listener = UnixListener::bind(fake.sock()).unwrap();
            let (tx, seen) = mpsc::channel();
            let copy = fake.copy.clone();
            std::thread::spawn(move || {
                for s in listener.incoming() {
                    let Ok(s) = s else { return };
                    let (tx, copy) = (tx.clone(), copy.clone());
                    std::thread::spawn(move || serve(s, &tx, &copy));
                }
            });
            fake.seen = seen;
            fake
        }

        fn sock(&self) -> PathBuf {
            self.dir.join("sock")
        }

        fn next(&self) -> String {
            self.seen.recv_timeout(Duration::from_secs(5)).expect("fake daemon saw nothing")
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn serve(mut s: UnixStream, seen: &mpsc::Sender<String>, copy: &Mutex<()>) {
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut l = String::new();
        if r.read_line(&mut l).unwrap_or(0) == 0 {
            return;
        }
        let v: Value = serde_json::from_str(l.trim()).unwrap();
        let cmd = v["cmd"].as_str().unwrap_or("").to_string();
        let _ = seen.send(cmd.clone());
        let reply = match cmd.as_str() {
            "diag_units" => {
                // hängt bis zum Auflegen; danach liest der Fake das Ende
                let mut rest = Vec::new();
                let _ = r.read_to_end(&mut rest);
                let _ = seen.send("hung up".into());
                return;
            }
            "diag_collect" => {
                for i in 1..=2 {
                    writeln!(s, "{}", json!({"progress": {"id": "4", "phase": "start", "index": i, "total": 2, "probe": "mem", "params": "secret-name"}}))
                        .unwrap();
                }
                json!({"ok": true, "id": "4", "text": "report"})
            }
            "diag_copy" => {
                drop(copy.lock().unwrap());
                json!({"ok": true, "text": "Diagnostic report äöü", "bytes": 24, "preview": 1})
            }
            "diag_send" => json!({"ok": false, "error": "AI server changed since the preview"}),
            _ => json!({"ok": true}),
        };
        let _ = writeln!(s, "{reply}");
    }

    struct FakeClip(Arc<Mutex<Vec<String>>>);

    impl Clip for FakeClip {
        fn copy(&self, text: SecretText, still: Still) -> Result<(), String> {
            assert!(still());
            self.0.lock().unwrap().push(text.as_str().to_string());
            Ok(())
        }
    }

    fn spawn(f: &Fake) -> (Diag, mpsc::Receiver<DiagMsg>, Arc<Mutex<Vec<String>>>) {
        let (tx, rx) = mpsc::channel();
        let clipped = Arc::new(Mutex::new(Vec::new()));
        let d = Diag::spawn(f.endpoint(), FakeClip(clipped.clone()), move |m| drop(tx.send(m)));
        (d, rx, clipped)
    }

    /// Nächste Antwort (Zwischenzeilen gezählt)
    fn reply(rx: &mpsc::Receiver<DiagMsg>) -> (u64, Result<Wiped, CallErr>, usize) {
        let mut progress = 0;
        loop {
            match rx.recv_timeout(Duration::from_secs(5)).expect("no reply") {
                DiagMsg::Progress { .. } => progress += 1,
                DiagMsg::Reply { seq, res, .. } => return (seq, res, progress),
            }
        }
    }

    #[test]
    fn stale_calls_are_skipped_but_cancel_and_clear_always_run() {
        let f = Fake::start();
        let (d, rx, _) = spawn(&f);
        d.set_gen(2);
        d.call(1, 1, Call::Plan { profile: None, unit: None, container: None });
        d.call(1, 2, Call::Cancel { id: "4".into() });
        d.call(1, 3, Call::Clear { id: None });
        d.call(2, 4, Call::Plan { profile: None, unit: None, container: None });
        assert_eq!([f.next(), f.next(), f.next()], ["diag_cancel", "diag_clear", "diag_plan"]);
        let seqs: Vec<u64> = (0..3).map(|_| reply(&rx).0).collect();
        assert_eq!(seqs, [2, 3, 4], "the stale plan sends no reply");
    }

    #[test]
    fn progress_lines_and_the_reply_reach_the_main_thread() {
        let f = Fake::start();
        let (d, rx, _) = spawn(&f);
        d.set_gen(1);
        d.call(1, 1, Call::Collect { profile: "now".into(), unit: None, container: None, skip: vec![] });
        let mut lines = vec![];
        let res = loop {
            match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                DiagMsg::Progress { mut line, .. } => lines.push(line.value_mut()["progress"]["index"].as_u64()),
                DiagMsg::Reply { res, .. } => break res,
            }
        };
        assert_eq!(lines, [Some(1), Some(2)]);
        let mut v = res.ok().unwrap();
        assert_eq!(v.value_mut()["text"], "report");
        // ok:false wird ein Fehler mit der Meldung des Daemons
        d.call(1, 2, Call::Send { id: "4".into(), preview: 1 });
        let (_, res, _) = reply(&rx);
        assert_eq!(res.err(), Some(CallErr::Failed("AI server changed since the preview".into())));
    }

    #[test]
    fn hangup_ends_a_blocked_call_and_the_daemon_sees_it() {
        let f = Fake::start();
        let (d, rx, _) = spawn(&f);
        d.set_gen(1);
        d.call(1, 1, Call::Units);
        assert_eq!(f.next(), "diag_units");
        let t = Instant::now();
        d.hangup(1);
        let (seq, res, _) = reply(&rx);
        assert_eq!((seq, res.err()), (1, Some(CallErr::Cancelled)));
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        assert_eq!(f.next(), "hung up");
        // die Reihe läuft weiter
        d.call(1, 2, Call::Clear { id: None });
        assert_eq!(f.next(), "diag_clear");
        assert!(reply(&rx).1.is_ok());
    }

    #[test]
    fn a_call_hung_up_before_it_started_is_skipped() {
        let f = Fake::start();
        let (d, rx, _) = spawn(&f);
        d.set_gen(1);
        d.call(1, 1, Call::Units);
        d.call(1, 2, Call::Plan { profile: None, unit: None, container: None });
        assert_eq!(f.next(), "diag_units");
        // erst den wartenden, dann den laufenden auflegen (wie `close`: aufsteigend, aber der wartende kommt hier zuerst)
        d.hangup(2);
        d.hangup(1);
        assert_eq!(reply(&rx).1.err(), Some(CallErr::Cancelled));
        assert_eq!(reply(&rx).1.err(), Some(CallErr::Cancelled));
        assert_eq!(f.next(), "hung up");
        d.call(1, 3, Call::Clear { id: None });
        assert_eq!(f.next(), "diag_clear", "the plan never reached the daemon");
        // ein Auflegen nach dem Ende merkt sich nichts
        let _ = reply(&rx);
        d.hangup(3);
        assert!(lock(&d.line).hung.is_empty());
    }

    /// Auflegen gleich nach dem Auftrag trifft den Aufruf in jeder Lage (vor, während oder nach dem Öffnen der
    /// Verbindung); vorher ging es zwischen dem Beginn und dem Eintragen des Klons verloren (der Aufruf lief weiter)
    #[test]
    fn a_hangup_right_after_the_call_is_never_lost() {
        let f = Fake::start();
        let (d, rx, _) = spawn(&f);
        d.set_gen(1);
        for seq in 1..=300 {
            d.call(1, seq, Call::Units);
            if seq % 3 == 0 {
                std::thread::yield_now();
            }
            d.hangup(seq);
            let (got, res, _) = reply(&rx);
            assert_eq!((got, res.err()), (seq, Some(CallErr::Cancelled)), "call {seq}");
        }
    }

    #[test]
    fn copy_sets_the_clipboard_and_reports_only_the_count() {
        let f = Fake::start();
        let (d, rx, clipped) = spawn(&f);
        d.set_gen(1);
        d.call(1, 1, Call::Copy { id: "4".into() });
        let (_, res, _) = reply(&rx);
        let mut v = res.ok().unwrap();
        assert_eq!(*v.value_mut(), json!({"ok": true, "chars": 21}));
        assert_eq!(*clipped.lock().unwrap(), ["Diagnostic report äöü"]);
        assert_eq!(f.next(), "diag_copy");
        // the panel closes (a new `gen`) while the program still answers: the report comes, and is not copied
        let held = f.copy.lock().unwrap();
        d.call(1, 2, Call::Copy { id: "4".into() });
        assert_eq!(f.next(), "diag_copy");
        d.set_gen(2);
        drop(held);
        let (seq, res, _) = reply(&rx);
        assert_eq!((seq, res.err()), (2, Some(CallErr::Failed("The panel was closed".into()))));
        assert_eq!(clipped.lock().unwrap().len(), 1);
        // and a call that had not begun when the panel closed does not even reach the program
        d.call(1, 3, Call::Copy { id: "4".into() });
        d.call(2, 4, Call::Copy { id: "4".into() });
        assert_eq!(reply(&rx).0, 4);
        assert_eq!(f.next(), "diag_copy");
        assert!(f.seen.try_recv().is_err());
        assert_eq!(clipped.lock().unwrap().len(), 2);
    }

    /// Security review of PR 111: a clear that fails is repeated until the program confirms it, also when nobody listens to
    /// the replies any more (the window is gone); without a program there is nothing to clear and no repetition
    #[test]
    fn a_clear_is_repeated_until_it_is_confirmed() {
        let dir = Fake::empty();
        let listener = UnixListener::bind(dir.sock()).unwrap();
        let (tx, seen) = mpsc::channel();
        let t = std::thread::spawn(move || {
            // a program that hangs up, one that is busy, and then the answer
            for reply in [None, Some(json!({"ok": false, "error": "busy"})), Some(json!({"ok": true}))] {
                let (mut s, _) = listener.accept().unwrap();
                let mut l = String::new();
                BufReader::new(s.try_clone().unwrap()).read_line(&mut l).unwrap();
                tx.send(serde_json::from_str::<Value>(&l).unwrap()).unwrap();
                if let Some(r) = reply {
                    writeln!(s, "{r}").unwrap();
                }
            }
        });
        let d = Diag::spawn(dir.endpoint(), FakeClip(Arc::default()), |_| {});
        d.set_gen(9);
        d.call(1, 1, Call::Clear { id: Some("4".into()) });
        d.finish().join().unwrap();
        t.join().unwrap();
        let got: Vec<Value> = seen.try_iter().collect();
        assert_eq!(got, vec![json!({"cmd": "diag_clear", "id": "4"}); 3]);
        // no program: one attempt
        let t = Instant::now();
        let d = Diag::spawn(
            Endpoint::resolve(Some(dir.dir.join("none").into()), None, SOCKET_NAME, None, None).map_err(|_| String::new()),
            FakeClip(Arc::default()),
            |_| {},
        );
        d.call(1, 1, Call::Clear { id: None });
        d.finish().join().unwrap();
        assert!(t.elapsed() < CLEAR_PAUSE.0, "{:?}", t.elapsed());
    }

    #[test]
    fn the_clear_gives_up_at_its_end() {
        let mut n = 0;
        let t = Instant::now();
        let r = clear_until(t + Duration::from_millis(700), &mut || {
            n += 1;
            Err(CallErr::Failed("busy".into()))
        });
        assert!(r.is_err() && n >= 2 && t.elapsed() < Duration::from_millis(900), "{n} {:?}", t.elapsed());
    }

    /// What the panel says when the program is missing, not running or ends in the middle of a call
    #[test]
    fn a_program_that_is_not_there_is_named() {
        let dir = Fake::empty();
        let ask = |sock: PathBuf| {
            let (tx, rx) = mpsc::channel();
            let ep = Endpoint::resolve(Some(sock.into()), None, SOCKET_NAME, None, None).map_err(|_| String::new());
            let d = Diag::spawn(ep, FakeClip(Arc::default()), move |m| drop(tx.send(m)));
            d.set_gen(1);
            d.call(1, 1, Call::Units);
            reply(&rx).1.err()
        };
        assert_eq!(ask(dir.sock()), Some(CallErr::Failed(MISSING.into())));
        drop(UnixListener::bind(dir.sock()).unwrap());
        assert_eq!(ask(dir.sock()), Some(CallErr::Failed(NOT_RUNNING.into())));
        let gone = dir.dir.join("gone");
        let l = UnixListener::bind(&gone).unwrap();
        let t = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            BufReader::new(&s).read_line(&mut String::new()).unwrap();
        });
        assert_eq!(ask(gone), Some(CallErr::Failed(CLOSED.into())));
        t.join().unwrap();
    }
}
