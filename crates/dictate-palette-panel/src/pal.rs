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

//! The palette program's side of the panel (block 10c-2; until block 10c-1 this was the daemon side in `dictate-ui`): two
//! lanes like `diag.rs` of the overlay, one thread each, every request on a connection of its own, now straight to
//! `dictate-palette.sock` (not through the daemon's forward). **Resolve** (`pal_resolve`, deadline [`RESOLVE_TIMEOUT`],
//! reading L3: the first call reads programs and projects from the disk) and **Ask** (`pal_ask`, deadline
//! `palette.timeout_ms` plus [`ASK_RESERVE`]) run apart: a local answer may come while the AI computes
//! (`cmdpal::Lane`).
//!
//! **The socket and its rules** are those of the daemon's forward ([`dictate_socket::client`], review of 10c-1, S2): an
//! absolute override or `$XDG_RUNTIME_DIR/dictate-palette.sock`, the default configuration file named in every request to the
//! program of the session, the uid of the program checked before anything is sent, and a reply line of at most 4 MiB.
//!
//! **Exactly one answer per job:** every job answers with [`PalMsg::Reply`], a skipped one as well (old `gen`, hung up
//! before it began: [`CallErr::Cancelled`]). The automaton sends the next local request only after the answer to the
//! running one; if one were missing, the panel would take no input until it is opened again. Answers of an old `gen` are
//! dropped by the automaton.
//!
//! **Hanging up** ([`PalIo::hangup`]) does not go through the queue but straight from the main thread to a clone of the
//! running call's socket (`shutdown(Both)`, pattern of `diag.rs`): the program sees the hang-up and cancels. A job that
//! has not begun is remembered and skipped. Closing hangs up a running `pal_resolve` as well (else the first request of
//! the next opening waited up to 10 s behind it).
//!
//! Input, context (window titles, names), candidates, answers of the AI and target ids are never logged and never in argv:
//! the lines sent are wiped, the values read travel in [`Wiped`]. The log gets only the lane, the duration, the kind of
//! error, the intent and the kind of result.

use crate::cmdpal::Lane;
use dictate_gtk_kit::panel::CallErr;
use dictate_guard::SecretText;
use dictate_socket::client::{self, ClientErr, Endpoint, SocketErr};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

/// The override variable of the program's socket (as for the daemon and the overlay)
pub const SOCKET_ENV: &str = "DICTATE_PALETTE_SOCKET";
/// The socket of the program in `$XDG_RUNTIME_DIR`
pub const SOCKET_NAME: &str = "dictate-palette.sock";

/// Deadline of `pal_resolve` (L3)
pub const RESOLVE_TIMEOUT: Duration = Duration::from_secs(10);
/// Reserve over `palette.timeout_ms` for `pal_ask` (the program reports its own deadline first)
pub const ASK_RESERVE: Duration = Duration::from_secs(10);
/// Default of `palette.timeout_ms` until the program says otherwise (`dictate_config::PALETTE_DEFAULT_TIMEOUT_MS`; the
/// panel reads no configuration: the longest wait is the upper bound of the setting, 60 s, plus the reserve)
pub const ASK_TIMEOUT: Duration = Duration::from_secs(60 + ASK_RESERVE.as_secs());

/// Where the program is: the endpoint of the environment, or why there is none (the text for the panel)
pub fn endpoint() -> Result<Endpoint, String> {
    Endpoint::from_env(SOCKET_ENV, SOCKET_NAME).map_err(|e| match e {
        SocketErr::RelativeOverride => format!("{SOCKET_ENV} is not an absolute path"),
        SocketErr::NoRuntimeDir => "dictate-palette cannot be reached: XDG_RUNTIME_DIR or HOME is not set".to_string(),
    })
}

/// The session's environment that `pal_resolve` and `pal_ask` carry (`dictate_protocol::SessionEnv`, the same wire
/// fields): the service runs under systemd with a shorter environment
fn session_env() -> [(&'static str, Option<String>); 4] {
    let get = |name: &str| std::env::var(name).ok();
    [("path", get("PATH")), ("desktop", get("XDG_CURRENT_DESKTOP")), ("data_dirs", get("XDG_DATA_DIRS")), ("data_home", get("XDG_DATA_HOME"))]
}

/// A reply that wipes its texts when it drops
pub struct Wiped(Value);

impl Wiped {
    pub fn new(v: Value) -> Wiped {
        Wiped(v)
    }

    pub fn value_mut(&mut self) -> &mut Value {
        &mut self.0
    }
}

impl Drop for Wiped {
    fn drop(&mut self) {
        dictate_socket::panel::wipe_value(&mut self.0);
    }
}

/// Messages to the main thread
pub enum PalMsg {
    /// Answer to `pal_resolve` or `pal_ask`
    Reply { lane: Lane, gen: u64, seq: u64, res: Result<Wiped, CallErr> },
}

fn lane_name(l: Lane) -> &'static str {
    match l {
        Lane::Resolve => "pal_resolve",
        Lane::Ask => "pal_ask",
    }
}

struct Job {
    gen: u64,
    seq: u64,
    input: SecretText,
    context: Option<SecretText>,
    timeout: Duration,
}

/// What is running, for the hang-up from the main thread (as `diag.rs`)
#[derive(Default)]
struct Line {
    /// The running call from its start and, once the connection stands, a clone of its socket
    current: Option<(u64, Option<UnixStream>)>,
    current_hung: bool,
    /// Set with `current_hung`: the connect of the running call, which may wait for a full queue, stops at once
    current_cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The highest `seq` the thread has begun (jobs come in ascending order)
    started: u64,
    /// Hung up before they began
    hung: HashSet<u64>,
}

fn lock(l: &Mutex<Line>) -> MutexGuard<'_, Line> {
    l.lock().unwrap_or_else(|e| e.into_inner())
}

/// Takes the running call out on every way out (the clone of the socket would stay open otherwise)
struct Registered<'a>(&'a Mutex<Line>);

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        let mut l = lock(self.0);
        l.current = None;
        l.current_hung = false;
    }
}

/// One lane: one thread, jobs in order, hang-up past the thread
struct Track {
    tx: std::sync::mpsc::Sender<Job>,
    gen: Arc<AtomicU64>,
    line: Arc<Mutex<Line>>,
}

impl Track {
    /// `back` hands an answer to the main thread; `false`: nobody listens any more (the thread ends)
    fn spawn(lane: Lane, ep: Arc<Result<Endpoint, String>>, back: impl Fn(PalMsg) -> bool + Send + 'static) -> Track {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        let gen = Arc::new(AtomicU64::new(0));
        let line = Arc::new(Mutex::new(Line::default()));
        let (g2, l2) = (gen.clone(), line.clone());
        std::thread::Builder::new()
            .name(if lane == Lane::Resolve { "pal-resolve" } else { "pal-ask" }.into())
            .spawn(move || {
                for job in rx {
                    if !worker(lane, job, &ep, &g2, &l2, &back) {
                        return;
                    }
                }
            })
            .expect("thread");
        Track { tx, gen, line }
    }

    fn set_gen(&self, gen: u64) {
        self.gen.store(gen, Ordering::SeqCst);
    }

    fn send(&self, job: Job) {
        let _ = self.tx.send(job);
    }

    /// Hang up job `seq`: if it runs, at once; if it has not begun, it is skipped; else nothing
    fn hangup(&self, seq: u64) {
        let mut l = lock(&self.line);
        match &l.current {
            Some((s, sock)) if *s == seq => {
                // without a clone: the connection is just opening; `exec` sees `current_hung` afterwards and hangs up itself
                if let Some(Err(e)) = sock.as_ref().map(client::hang_up) {
                    debug!("palette: hangup: {e}");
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
}

/// One job; `false`: the main thread is gone
fn worker(lane: Lane, job: Job, ep: &Result<Endpoint, String>, gen: &AtomicU64, line: &Mutex<Line>, back: &dyn Fn(PalMsg) -> bool) -> bool {
    let (g, seq) = (job.gen, job.seq);
    let name = lane_name(lane);
    let res = if gen.load(Ordering::SeqCst) != g {
        // the panel is closed meanwhile (or open anew): do not begin, but answer (module head)
        let mut l = lock(line);
        l.started = l.started.max(seq);
        l.hung.remove(&seq);
        debug!("palette {name} skipped (panel closed before it started)");
        Err(CallErr::Cancelled)
    } else {
        let t = Instant::now();
        let res = exec(lane, job, ep, line);
        let ms = t.elapsed().as_millis();
        // local requests come with every key press: only in the debug log
        match (&res, lane) {
            (Ok(_), Lane::Resolve) => debug!("palette {name}: ok after {ms} ms"),
            (Ok(_), Lane::Ask) => info!("palette {name}: ok after {ms} ms"),
            (Err(e), _) => info!("palette {name}: {} after {ms} ms", e.kind()),
        }
        res
    };
    back(PalMsg::Reply { lane, gen: g, seq, res })
}

/// The request as the program reads it (`docs/interfaces/palette.md`): `input`, the context as the object it is, and the
/// session's environment. A context that is no object is not sent. The caller wipes the value
fn request_value(lane: Lane, input: &SecretText, context: Option<&SecretText>) -> Option<Value> {
    let mut m = Map::new();
    m.insert("cmd".into(), json!(lane_name(lane)));
    m.insert("input".into(), Value::String(input.as_str().to_owned()));
    if let Some(c) = context {
        m.insert("context".into(), serde_json::from_str::<Value>(c.as_str()).ok().filter(Value::is_object)?);
    }
    for (key, value) in session_env() {
        if let Some(v) = value {
            m.insert(key.into(), Value::String(v));
        }
    }
    Some(Value::Object(m))
}

/// The error of a failed exchange as the panel shows it
fn call_err(e: ClientErr, hung: bool) -> CallErr {
    if hung {
        return CallErr::Cancelled;
    }
    match e {
        ClientErr::Missing | ClientErr::NotRunning => CallErr::DaemonDown,
        ClientErr::NoAnswer => CallErr::Timeout,
        ClientErr::Cancelled => CallErr::Cancelled,
        ClientErr::OtherUser => CallErr::Failed("The socket of dictate-palette belongs to another user".into()),
        ClientErr::OtherConfig => CallErr::Failed("dictate-palette reads another configuration file than this session".into()),
        ClientErr::Other(m) => CallErr::Failed(m),
    }
}

/// Run the call; input and context are wiped with the job (`SecretText`)
fn exec(lane: Lane, job: Job, ep: &Result<Endpoint, String>, line: &Mutex<Line>) -> Result<Wiped, CallErr> {
    let Job { seq, input, context, timeout, .. } = job;
    let cancel;
    let _registered = {
        let mut l = lock(line);
        l.started = l.started.max(seq);
        if l.hung.remove(&seq) {
            return Err(CallErr::Cancelled);
        }
        l.current = Some((seq, None));
        l.current_hung = false;
        l.current_cancel = std::sync::Arc::default();
        cancel = l.current_cancel.clone();
        Registered(line)
    };
    let ep = ep.as_ref().map_err(|m| CallErr::Failed(m.clone()))?;
    // one deadline for the connect, the write and the read; a hang-up ends the wait for a full queue at once
    let deadline = Instant::now() + timeout;
    let stream = client::connect_until(ep.socket.path(), dictate_socket::own_uid(), deadline, Some(&cancel)).map_err(|e| call_err(e, false))?;
    let handle = stream.try_clone().map_err(|e| CallErr::Failed(format!("Cannot reach dictate-palette: {e}")))?;
    {
        let mut l = lock(line);
        // hung up while the connection opened: send nothing
        if l.current_hung {
            return Err(CallErr::Cancelled);
        }
        l.current = Some((seq, Some(handle)));
    }
    let hung = || lock(line).current_hung;
    let Some(mut req) = request_value(lane, &input, context.as_ref()) else {
        return Err(CallErr::Failed("The context of the windows is not valid".into()));
    };
    drop((input, context));
    ep.name_config(&mut req);
    let r = client::exchange_by(stream, &req, deadline, None, None);
    dictate_socket::panel::wipe_value(&mut req);
    let mut v = r.map_err(|e| call_err(e, hung()))?;
    if v["ok"] != true {
        let e = CallErr::from_reply(&v);
        dictate_socket::panel::wipe_value(&mut v);
        return Err(e);
    }
    Ok(Wiped::new(v))
}

/// The handle of the main thread
pub struct PalIo {
    resolve: Track,
    ask: Track,
    ep: Arc<Result<Endpoint, String>>,
    /// `palette.timeout_ms` is not known here: the upper bound of the setting plus the reserve ([`ASK_TIMEOUT`])
    ask_timeout: Duration,
}

impl PalIo {
    pub fn spawn(ep: Result<Endpoint, String>, back: async_channel::Sender<crate::Msg>) -> PalIo {
        let ep = Arc::new(ep);
        let to_main = |tx: async_channel::Sender<crate::Msg>| move |m| tx.send_blocking(crate::Msg::Pal(m)).is_ok();
        PalIo {
            resolve: Track::spawn(Lane::Resolve, ep.clone(), to_main(back.clone())),
            ask: Track::spawn(Lane::Ask, ep.clone(), to_main(back)),
            ep,
            ask_timeout: ASK_TIMEOUT,
        }
    }

    /// The current opening (before and after each step of the automaton)
    pub fn set_gen(&self, gen: u64) {
        self.resolve.set_gen(gen);
        self.ask.set_gen(gen);
    }

    /// The endpoint, for the `pal_chosen` of an execution
    pub fn endpoint(&self) -> Arc<Result<Endpoint, String>> {
        self.ep.clone()
    }

    pub fn request(&self, lane: Lane, gen: u64, seq: u64, input: String, context: Option<SecretText>) {
        let (track, timeout) = match lane {
            Lane::Resolve => (&self.resolve, RESOLVE_TIMEOUT),
            Lane::Ask => (&self.ask, self.ask_timeout),
        };
        track.send(Job { gen, seq, input: SecretText::new(input), context, timeout });
    }

    pub fn hangup(&self, lane: Lane, seq: u64) {
        match lane {
            Lane::Resolve => self.resolve.hangup(seq),
            Lane::Ask => self.ask.hangup(seq),
        }
    }
}

/// `pal_chosen` on a connection of its own (the frequency in the program); the log gets only the kind of an error, never
/// the target
pub fn chosen(ep: &Result<Endpoint, String>, intent: &'static str, target_id: &str) {
    let r = ep.as_ref().map_err(|_| "no socket of dictate-palette").and_then(|ep| client::record_chosen(ep, intent, target_id));
    match r {
        Ok(()) => debug!("palette: pal_chosen {intent} recorded"),
        Err(why) => {
            if why == "cannot reach dictate-palette" {
                warn!("palette: pal_chosen {intent}: {why}");
            } else {
                info!("palette: pal_chosen {intent}: {why}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::mpsc;

    /// Fake-Daemon: liest die Zeile, meldet Befehl und Eingabe; Eingabe `hang` wartet, bis der Client auflegt, `slow`
    /// antwortet nie (Frist), `off` wie die ausgeschaltete Palette
    struct Fake {
        dir: PathBuf,
        seen: mpsc::Receiver<String>,
    }

    impl Fake {
        fn start() -> Fake {
            static N: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!("dictate-ui-pal-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
            std::fs::create_dir_all(&dir).unwrap();
            let listener = UnixListener::bind(dir.join("sock")).unwrap();
            let (tx, seen) = mpsc::channel();
            std::thread::spawn(move || {
                for s in listener.incoming() {
                    let Ok(s) = s else { return };
                    let tx = tx.clone();
                    std::thread::spawn(move || serve(s, &tx));
                }
            });
            Fake { dir, seen }
        }

        fn sock(&self) -> PathBuf {
            self.dir.join("sock")
        }

        fn next(&self) -> String {
            self.seen.recv_timeout(Duration::from_secs(5)).expect("fake daemon saw nothing")
        }

        fn quiet(&self) -> bool {
            self.seen.recv_timeout(Duration::from_millis(200)).is_err()
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn serve(mut s: UnixStream, seen: &mpsc::Sender<String>) {
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut l = String::new();
        if r.read_line(&mut l).unwrap_or(0) == 0 {
            return;
        }
        let v: Value = serde_json::from_str(l.trim()).unwrap();
        let cmd = v["cmd"].as_str().unwrap_or("").to_string();
        let input = v["input"].as_str().unwrap_or("").to_string();
        let ctx = if v["context"].is_object() { "ctx" } else { "no-ctx" };
        let _ = seen.send(format!("{cmd} {input} {ctx}"));
        let reply = match input.as_str() {
            "hang" | "slow" => {
                // wartet bis zum Auflegen (bzw. bis die Frist des Clients abläuft) und meldet es
                let mut rest = Vec::new();
                let _ = r.read_to_end(&mut rest);
                let _ = seen.send("hung up".into());
                return;
            }
            "off" => json!({"ok": false, "error": "The command palette is off (Settings › Tools › Command palette)"}),
            _ if cmd == "pal_chosen" => json!({"ok": true, "recorded": true}),
            _ => json!({"ok": true, "candidates": [], "confident": false, "web_search_url": "https://example.org/?q={query}"}),
        };
        let _ = writeln!(s, "{reply}");
    }

    fn own(sock: PathBuf) -> Arc<Result<Endpoint, String>> {
        Arc::new(Ok(Endpoint { socket: client::Socket::Own(sock), config: None }))
    }

    fn track(f: &Fake, lane: Lane) -> (Track, mpsc::Receiver<PalMsg>) {
        let (tx, rx) = mpsc::channel();
        (Track::spawn(lane, own(f.sock()), move |m| tx.send(m).is_ok()), rx)
    }

    fn job(gen: u64, seq: u64, input: &str, timeout: Duration) -> Job {
        Job { gen, seq, input: SecretText::new(input.into()), context: Some(SecretText::new("{\"windows\":[]}".into())), timeout }
    }

    fn reply(rx: &mpsc::Receiver<PalMsg>) -> (Lane, u64, u64, Result<Value, CallErr>) {
        match rx.recv_timeout(Duration::from_secs(5)).expect("no reply") {
            PalMsg::Reply { lane, gen, seq, res } => (lane, gen, seq, res.map(|mut w| w.value_mut().take())),
        }
    }

    #[test]
    fn a_reply_carries_its_lane_gen_and_seq() {
        let f = Fake::start();
        for (lane, cmd) in [(Lane::Resolve, "pal_resolve"), (Lane::Ask, "pal_ask")] {
            let (t, rx) = track(&f, lane);
            t.set_gen(3);
            t.send(job(3, 7, "fire", RESOLVE_TIMEOUT));
            assert_eq!(f.next(), format!("{cmd} fire ctx"));
            let (l, gen, seq, res) = reply(&rx);
            assert_eq!((l, gen, seq), (lane, 3, 7));
            assert!(matches!(res, Ok(v) if v["web_search_url"] == "https://example.org/?q={query}"));
        }
    }

    #[test]
    fn errors_of_the_daemon_arrive_as_failed() {
        let f = Fake::start();
        let (t, rx) = track(&f, Lane::Resolve);
        t.send(job(0, 1, "off", RESOLVE_TIMEOUT));
        f.next();
        assert!(matches!(reply(&rx).3, Err(CallErr::Failed(m)) if m == "The command palette is off (Settings › Tools › Command palette)"));
    }

    #[test]
    fn hanging_up_a_blocked_call_answers_cancelled() {
        let f = Fake::start();
        let (t, rx) = track(&f, Lane::Ask);
        t.send(job(0, 1, "hang", Duration::from_secs(30)));
        assert_eq!(f.next(), "pal_ask hang ctx");
        t.hangup(1);
        assert_eq!(f.next(), "hung up");
        assert!(matches!(reply(&rx).3, Err(CallErr::Cancelled)));
        // die Bahn läuft weiter
        t.send(job(0, 2, "next", RESOLVE_TIMEOUT));
        assert_eq!(f.next(), "pal_ask next ctx");
        assert_eq!(reply(&rx).2, 2);
    }

    #[test]
    fn hanging_up_before_the_start_skips_the_call_but_answers() {
        let f = Fake::start();
        let (t, rx) = track(&f, Lane::Ask);
        t.send(job(0, 1, "hang", Duration::from_secs(30)));
        f.next();
        // 2 wartet hinter 1; aufgelegt, bevor sie beginnt
        t.send(job(0, 2, "never", RESOLVE_TIMEOUT));
        t.hangup(2);
        t.hangup(1);
        assert_eq!(f.next(), "hung up");
        let r1 = reply(&rx);
        let r2 = reply(&rx);
        assert!(matches!(r1, (_, _, 1, Err(CallErr::Cancelled))));
        assert!(matches!(r2, (_, _, 2, Err(CallErr::Cancelled))));
        assert!(f.quiet(), "a call hung up before its start reached the daemon");
    }

    #[test]
    fn a_job_of_an_old_opening_is_not_started_but_answered() {
        let f = Fake::start();
        let (t, rx) = track(&f, Lane::Resolve);
        t.set_gen(5);
        t.send(job(4, 1, "old", RESOLVE_TIMEOUT));
        assert!(matches!(reply(&rx), (Lane::Resolve, 4, 1, Err(CallErr::Cancelled))));
        assert!(f.quiet());
    }

    #[test]
    fn deadline_and_missing_daemon() {
        let f = Fake::start();
        let (t, rx) = track(&f, Lane::Resolve);
        t.send(job(0, 1, "slow", Duration::from_millis(200)));
        f.next();
        assert!(matches!(reply(&rx).3, Err(CallErr::Timeout)));
        assert_eq!(f.next(), "hung up", "the client closes the connection after its deadline");
        let gone = Fake::start();
        let sock = gone.sock();
        drop(gone);
        let (tx, rx) = mpsc::channel();
        let t = Track::spawn(Lane::Resolve, own(sock), move |m| tx.send(m).is_ok());
        t.send(job(0, 1, "x", RESOLVE_TIMEOUT));
        assert!(matches!(reply(&rx).3, Err(CallErr::DaemonDown)));
    }

    #[test]
    fn chosen_sends_intent_and_target() {
        let f = Fake::start();
        chosen(&own(f.sock()), "launch_app", "firefox.desktop");
        assert_eq!(f.next(), "pal_chosen  no-ctx");
        // without the program: no panic, only an entry in the log
        chosen(&own(std::env::temp_dir().join("dictate-ui-pal-none/sock")), "lock", "lock");
        chosen(&Err("no socket".into()), "lock", "lock");
    }
}
