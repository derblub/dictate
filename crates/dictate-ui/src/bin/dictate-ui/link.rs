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

//! Verbindungen von `dictate-ui`: Events des Daemons (`subscribe`, eigener Thread mit Wiederverbindung), Befehle an
//! den Daemon (eigener Thread, der Reihe nach: `start` kommt immer vor dem zugehörigen `stop`) und der Steuer-Socket
//! der niri-Kürzel (`ui::ctl`). Alles meldet sich über einen Kanal beim GTK-Hauptthread ([`Msg`]).
//!
//! Ins Log gehen nur Zustände, Befehlsnamen und Längen, nie Mitschrift oder fertiger Text.

use crate::protocol::{self, Cmd, Event, Reply, Request};
use crate::sock_client::connect;
use crate::ui::ctl::{self, UiCmd};
use crate::ui::hold::DaemonCmd;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

/// Nachricht an den Hauptthread
pub enum Msg {
    Event(Event),
    Disconnected,
    /// `max_listen_s` des Daemons
    Limit(u64),
    /// Einstellungen der Textausgabe (beim Verbinden und nach jeder Änderung der Config)
    OutCfg(crate::ui::output::OutCfg),
    /// Ausgabe-Thread: Auftrag fertig
    OutputDone {
        id: u64,
        done: crate::output::Done,
        written_window: Option<u64>,
        /// Something of the job was sent to the window ([`crate::output`], `began`)
        began: bool,
    },
    /// Ausgabe-Thread: Hinweis im Overlay
    OutputNotice(String, crate::ui::view::NoticeKind),
    Ctl(UiCmd),
    /// Befehl an den Daemon gescheitert
    Failed {
        cmd: DaemonCmd,
        /// Laufende Nummer des Befehls ([`Commander::send`]): ein später gescheitertes `start` betrifft nur das Halten,
        /// das es ausgelöst hat
        seq: u64,
        msg: String,
        model_missing: bool,
        profile: Option<String>,
    },
    /// Ob das konfigurierte Modell (bzw. der E6-Parakeet-Rückfall) samt Silero-VAD vorliegt (aus `get_config`),
    /// mit optionalem spezifischem Overlay-Hinweis (z. B. fehlende CUDA-GPU)
    ModelReady {
        ready: bool,
        hint: Option<String>,
    },
    /// SIGTERM, SIGINT oder SIGHUP: geordnet beenden
    Quit,
    ChildExited(u32),
    /// The panels of earlier overlays have ended (`scopes.rs`): the panel that was asked for may open
    OpenPanel,
    TicketExpired(u32),
    WindowDeadline(u64),
    /// Medien pausieren: Zeitgeber und Ergebnisse der Bus-Aufrufe (`mpris.rs`)
    Media(crate::mpris::MediaMsg),
    /// Boot-Hinweis: Antwort auf `diag_boot_hint` (`diagnose::boot_hint`, Hilfsthread)
    BootHint(crate::ui::boot_hint::Answer),
    /// Klick auf einen anklickbaren Hinweis im Overlay (Modell- oder Boot-Hinweis)
    OverlayClick,
    /// Sperr-Erkennung über logind (`lock.rs`)
    Lock(crate::lock::LockEv),
    /// The panel session on this control socket (`panel_link.rs`, block 9c-2b)
    Link(crate::panel_link::LinkMsg),
    /// Tastaturen für das Halten Nummer `gen` sind offen (im Hilfsthread geöffnet)
    Keys {
        gen: u64,
        keys: Box<dyn crate::ui::keys::KeySource>,
    },
}

const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// Eine Anfrage, eine Antwortzeile; `Ok(None)`: kein Daemon
pub fn request(sock: &Path, req: &Request) -> anyhow::Result<Option<Reply>> {
    let Some(mut s) = connect(sock)? else { return Ok(None) };
    request_on(&mut s, req).map(Some)
}

fn request_on(s: &mut std::os::unix::net::UnixStream, req: &Request) -> anyhow::Result<Reply> {
    s.set_read_timeout(Some(REPLY_TIMEOUT))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    writeln!(s, "{}", req.to_line())?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line)?;
    if line.trim().is_empty() {
        anyhow::bail!("the daemon closed the connection without a reply");
    }
    Ok(serde_json::from_str(line.trim())?)
}

/// `start` bzw. `toggle` mit der `app_id` des fokussierten Fensters (Profil je Programm, `profiles.*.match_class`),
/// sonst ohne
fn with_app(c: DaemonCmd) -> Request {
    match (c, crate::niri::focused_app_id()) {
        (DaemonCmd::Start, Some(app)) => Request::Start { app },
        (DaemonCmd::Toggle, Some(app)) => Request::Toggle { app },
        _ => daemon_request(c),
    }
}

/// A separate command connection can reach a restarted service before its event stream is ready.
/// Wake the listener on demand, but never start a delayed recording once the shortcut has been released.
pub struct Subscription {
    peer: Arc<AtomicU32>,
    listener: std::thread::Thread,
}

impl Subscription {
    fn connect(&self, sock: &Path) -> anyhow::Result<Option<UnixStream>> {
        let pid = self.peer.load(Ordering::Acquire);
        if pid != 0 {
            let Some(s) = connect(sock)? else { return Ok(None) };
            if dictate_socket::peer_pid(&s)? == pid && self.peer.load(Ordering::Acquire) == pid {
                return Ok(Some(s));
            }
        }
        self.listener.unpark();
        anyhow::bail!("Reconnecting to the dictation service. Try again in a moment.")
    }
}

fn capture(sock: &Path, cmd: DaemonCmd, target: Target, events: &Subscription) -> anyhow::Result<Option<Reply>> {
    let Some(mut s) = events.connect(sock)? else { return Ok(None) };
    if target == Target::Palette {
        return request_on(&mut s, &Request::PaletteVoice { toggle: cmd == DaemonCmd::Toggle, app: None }).map(Some);
    }
    let reply = request_on(&mut s, &Request::WindowCapture { toggle: cmd == DaemonCmd::Toggle })?;
    if reply.error.as_deref().is_some_and(|err| matches!(err, "unknown command: window_start" | "unknown command: window_toggle")) {
        let Some(mut legacy) = events.connect(sock)? else { return Ok(None) };
        return request_on(&mut legacy, &with_app(cmd)).map(Some);
    }
    if reply.ok && reply.extra.get("focus_pending").and_then(|v| v.as_bool()) == Some(true) {
        // Keep Stop/Cancel on the command thread even while niri is answering.
        if let Err(e) = std::thread::Builder::new().name("dictation-focus".into()).spawn(move || {
            let app = crate::niri::focused_app_id();
            debug!(target: "dictate_capture", stage = "ui_focus_resolved");
            if let Ok(line) = serde_json::to_string(&app) {
                let _ = writeln!(s, "{line}");
            }
        }) {
            warn!("cannot start dictation focus lookup: {e}");
        }
    }
    Ok(Some(reply))
}

fn daemon_request(c: DaemonCmd) -> Request {
    Request::Cmd(match c {
        DaemonCmd::Start => Cmd::Start,
        DaemonCmd::Stop => Cmd::Stop,
        DaemonCmd::Cancel => Cmd::Cancel,
        DaemonCmd::Toggle => Cmd::Toggle,
    })
}

/// `dictate-ui cancel` ohne laufende Oberfläche: direkt an den Daemon (eine Aufnahme muss sich immer abbrechen lassen)
pub fn cancel_direct() -> ExitCode {
    let sock = match protocol::socket_path() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("dictate-ui: {e}");
            return ExitCode::from(2);
        }
    };
    match request(&sock, &daemon_request(DaemonCmd::Cancel)) {
        Ok(Some(r)) if r.ok => ExitCode::SUCCESS,
        Ok(Some(r)) => {
            eprintln!("dictate-ui: {}", r.error.as_deref().unwrap_or("cancel failed"));
            ExitCode::from(1)
        }
        Ok(None) => {
            eprintln!("dictate-ui: neither dictate-ui nor the daemon is running (no socket at {})", sock.display());
            ExitCode::from(2)
        }
        Err(e) => {
            eprintln!("dictate-ui: {e:#}");
            ExitCode::from(1)
        }
    }
}

/// Ziel eines `start`/`toggle`: das fokussierte Fenster (mit seiner `app_id`) oder die Eingabezeile der Befehlspalette
/// (ohne `app`: fokussiert ist das Panel selbst, L23)
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Window,
    Palette,
}

/// Befehle an den Daemon, der Reihe nach in einem eigenen Thread (der Hauptthread blockiert nie am Socket)
pub struct Commander {
    tx: std::sync::mpsc::Sender<(DaemonCmd, Target, u64)>,
    seq: std::cell::Cell<u64>,
}

impl Commander {
    pub fn spawn(sock: PathBuf, back: async_channel::Sender<Msg>, events: Subscription) -> Commander {
        let (tx, rx) = std::sync::mpsc::channel::<(DaemonCmd, Target, u64)>();
        std::thread::Builder::new()
            .name("daemon-cmd".into())
            .spawn(move || {
                for (c, target, seq) in rx {
                    let t = Instant::now();
                    if matches!(c, DaemonCmd::Start | DaemonCmd::Toggle) {
                        debug!(target: "dictate_capture", stage = "ui_prepare_request", seq);
                    }
                    if matches!(c, DaemonCmd::Start | DaemonCmd::Toggle) {
                        debug!(target: "dictate_capture", stage = "ui_daemon_request", seq);
                    }
                    let result = match c {
                        DaemonCmd::Start | DaemonCmd::Toggle => capture(&sock, c, target, &events),
                        _ => request(&sock, &daemon_request(c)),
                    };
                    let (msg, model_missing, profile) = match result {
                        Ok(Some(r)) if r.ok => {
                            debug!("daemon {c:?}{}: ok in {} ms", if target == Target::Palette { " (palette)" } else { "" }, t.elapsed().as_millis());
                            continue;
                        }
                        Ok(Some(r)) => (
                            r.error.unwrap_or_else(|| "command failed".into()),
                            r.extra.get("model_missing").and_then(|v| v.as_bool()).unwrap_or(false),
                            r.extra.get("profile").and_then(|v| v.as_str()).map(str::to_string),
                        ),
                        Ok(None) => ("The dictate daemon is not running".into(), false, None),
                        Err(e) => (format!("{e:#}"), false, None),
                    };
                    warn!("daemon {c:?} failed: {msg}");
                    if back.send_blocking(Msg::Failed { cmd: c, seq, msg, model_missing, profile }).is_err() {
                        return;
                    }
                }
            })
            .expect("thread");
        Commander { tx, seq: std::cell::Cell::new(0) }
    }

    /// Befehl einreihen; liefert seine laufende Nummer
    pub fn send(&self, c: DaemonCmd) -> u64 {
        self.queue(c, Target::Window)
    }

    /// `start` (`toggle = false`) oder `toggle` mit `target:"palette"` einreihen (die Aufnahme gehört der Eingabezeile
    /// der Befehlspalette, `ui::voice_owner`); liefert die laufende Nummer (ein `Msg::Failed` trägt sie)
    pub fn send_palette(&self, toggle: bool) -> u64 {
        self.queue(if toggle { DaemonCmd::Toggle } else { DaemonCmd::Start }, Target::Palette)
    }

    fn queue(&self, c: DaemonCmd, target: Target) -> u64 {
        let seq = self.seq.get() + 1;
        self.seq.set(seq);
        info!("daemon command {c:?}{}", if target == Target::Palette { " for the palette" } else { "" });
        let _ = self.tx.send((c, target, seq));
        seq
    }
}

/// Events des Daemons: verbinden, `subscribe`, Zeilen lesen; bei Verbindungsende neu mit Wartezeit 1 s bis 30 s
/// (wie `start_listener` in `init.lua`)
pub fn spawn_listener(sock: PathBuf, tx: async_channel::Sender<Msg>) -> Subscription {
    let peer = Arc::new(AtomicU32::new(0));
    let subscribed = peer.clone();
    let worker = std::thread::Builder::new()
        .name("daemon-events".into())
        .spawn(move || {
            let mut backoff = Duration::from_secs(1);
            let mut up = false;
            loop {
                let started = Instant::now();
                match connect(&sock) {
                    Ok(Some(mut s)) => {
                        send_config(&sock, &tx);
                        if writeln!(s, "{}", Request::Subscribe.to_line()).is_ok() {
                            let pid = dictate_socket::peer_pid(&s).unwrap_or_default();
                            for line in BufReader::new(s).lines() {
                                let Ok(line) = line else { break };
                                // Antwortzeile auf `subscribe` und unbekannte Zeilen überspringen
                                let Ok(ev) = serde_json::from_str::<Event>(&line) else { continue };
                                // `terminals` kommt beim Abonnieren und nach jeder Änderung der Config: dann auch die
                                // Einstellungen der Ausgabe neu holen
                                // The initial state, not the write of the request, confirms registration.
                                if !up && matches!(ev, Event::State { .. }) {
                                    up = true;
                                    subscribed.store(pid, Ordering::Release);
                                    info!("connected to the daemon at {}", sock.display());
                                }
                                let changed = matches!(ev, Event::Terminals { .. });
                                if tx.send_blocking(Msg::Event(ev)).is_err() {
                                    return;
                                }
                                if changed {
                                    send_config(&sock, &tx);
                                }
                            }
                        }
                        if started.elapsed() >= Duration::from_secs(5) {
                            backoff = Duration::from_secs(1);
                        }
                    }
                    Ok(None) => {}
                    Err(e) => warn!("daemon socket: {e:#}"),
                }
                if up {
                    subscribed.store(0, Ordering::Release);
                    up = false;
                    info!("lost the daemon connection");
                    if tx.send_blocking(Msg::Disconnected).is_err() {
                        return;
                    }
                }
                std::thread::park_timeout(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(30));
                if tx.is_closed() {
                    return;
                }
            }
        })
        .expect("thread");
    Subscription { peer, listener: worker.thread().clone() }
}

/// `get_config`: Höchstdauer und Einstellungen der Ausgabe an den Hauptthread (ein älterer Daemon ohne die neuen
/// Schlüssel liefert die Vorgaben)
fn send_config(sock: &Path, tx: &async_channel::Sender<Msg>) {
    match request(sock, &Request::GetConfig) {
        Ok(Some(r)) => {
            let Some(c) = r.extra.get("config") else { return };
            if let Some(n) = c["max_listen_s"].as_u64() {
                let _ = tx.send_blocking(Msg::Limit(n));
            }
            let _ = tx.send_blocking(Msg::OutCfg(crate::ui::output::OutCfg::from_config_json(c)));
            if let Some(ready) = r.extra.get("model_ready").and_then(|v| v.as_bool()) {
                let hint = r.extra.get("model_hint").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string);
                let _ = tx.send_blocking(Msg::ModelReady { ready, hint });
            }
        }
        Ok(None) => {}
        Err(e) => warn!("get_config: {e:#}"),
    }
}

/// Steuer-Socket der Kürzel, Ordner und Sperre. Eine Sperrdatei neben dem Socket (`flock`, solange der Prozess lebt)
/// macht die Oberfläche einmalig: erst mit der Sperre wird ein alter Socket ersetzt, und nur der Inhaber entfernt ihn
/// beim Beenden (kein Wettlauf zweier gleichzeitig startender Instanzen). Der Ordner muss dem User gehören und darf für
/// andere nicht zugänglich sein (angelegt mit 0700, ein fremder oder offener Ordner ist ein Fehler); Socket 0600
pub struct CtlServer {
    path: PathBuf,
    _lock: std::fs::File,
}

impl CtlServer {
    pub fn bind(path: PathBuf, tx: async_channel::Sender<Msg>) -> Result<CtlServer, String> {
        CtlServer::bind_for(path, tx, protocol::peer::own_uid())
    }

    /// [`CtlServer::bind`] for clients of `uid` only: a command of another uid is answered with
    /// `error` and [`protocol::peer::REFUSED`] and never executed (re-check of block 8; tests pass another uid)
    pub fn bind_for(path: PathBuf, tx: async_channel::Sender<Msg>, uid: u32) -> Result<CtlServer, String> {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;
        protocol::peer::private_dir(protocol::peer::parent_dir(&path))?;
        let mut lock_path = path.clone().into_os_string();
        lock_path.push(".lock");
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(&lock_path)
            .map_err(|e| format!("{}: {e}", PathBuf::from(&lock_path).display()))?;
        // SAFETY: gültiger Deskriptor der eben geöffneten Datei
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(format!("another dictate-ui is running (lock {})", PathBuf::from(&lock_path).display()));
        }
        // Mit der Sperre gehört ein vorhandener Socket keiner laufenden Oberfläche mehr. Only a socket is removed, as in the
        // daemon (review of block 9a, N3): a file or a link at the path is an error and stays
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_socket() => {
                std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                debug!("replaced a stale socket {}", path.display());
            }
            Ok(_) => return Err(format!("{} exists and is not a socket; it is not removed", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
        let l = UnixListener::bind(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("{}: {e}", path.display()))?;
        std::thread::Builder::new()
            .name("ctl".into())
            .spawn(move || {
                for s in l.incoming() {
                    let Ok(s) = s else { continue };
                    let _ = s.set_read_timeout(Some(ctl::TIMEOUT));
                    let _ = s.set_write_timeout(Some(ctl::TIMEOUT));
                    if protocol::peer::check(&s, uid).is_err() {
                        warn!("refused a command of another user");
                        let _ = writeln!(&s, "error {}", protocol::peer::REFUSED);
                        continue;
                    }
                    let Some((mut line, too_long)) = first_line(&s, FIRST_LINE_MAX, ctl::TIMEOUT) else { continue };
                    // a JSON line is a request of a panel (only `panel_open` starts a session, block 9c-2b). The bytes
                    // after the first line stay in the socket for the reader of the session
                    if line.starts_with('{') {
                        if too_long {
                            let _ = dictate_socket::server::write_line(&s, &dictate_socket::server::err(dictate_socket::panel::NO_SESSION));
                            dictate_guard::wipe(&mut line);
                        } else {
                            crate::panel_link::accept(s, &mut line, &tx);
                        }
                        continue;
                    }
                    let (cmd, mut reply) = ctl::answer(&line);
                    dictate_guard::wipe(&mut line);
                    if let Some(c) = cmd {
                        if matches!(c, UiCmd::Hold | UiCmd::Toggle) {
                            debug!(target: "dictate_capture", stage = "ui_hotkey_ipc");
                        }
                        if tx.send_blocking(Msg::Ctl(c)).is_err() {
                            reply = "error shutting down".into();
                        }
                    }
                    let _ = writeln!(&s, "{reply}");
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(CtlServer { path, _lock: lock })
    }
}

/// The longest first line of a connection to the control socket, with its newline, in bytes: a command of the shortcuts
/// is a few bytes, and the `panel_open` of a panel program is about 50 bytes plus the one-time secret that block 9c-2b-2
/// adds (at most 256 bytes of printable ASCII, so that nothing needs escaping). A longer line is cut at this length: a
/// panel program gets `no panel session`, a command an error. Further lines of a session are limited by
/// `dictate_socket::server::MAX_LINE` (1 MiB)
pub const FIRST_LINE_MAX: usize = 1024;

/// The first line of `s` (with its newline) or what came before the end of the connection, at most `max` bytes, within
/// `within` in all, and whether it was cut at `max`; `None` if the line did not end in time (or the connection broke) or
/// it is no UTF-8 text. Read byte by byte, so that nothing after the newline is taken from the socket (a panel that sends `read` right after `panel_open` is served by the session's
/// reader) and no buffer outlives the line; the bytes are wiped here when they are no line, the caller wipes the string.
fn first_line(s: &UnixStream, max: usize, within: Duration) -> Option<(String, bool)> {
    let deadline = Instant::now() + within;
    let mut bytes = Vec::with_capacity(max);
    let mut byte = [0u8; 1];
    let complete = loop {
        if bytes.len() >= max {
            break true;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || s.set_read_timeout(Some(left)).is_err() {
            break false;
        }
        match (&*s).read(&mut byte) {
            Ok(0) => break !bytes.is_empty(),
            Ok(_) => {
                bytes.push(byte[0]);
                if byte[0] == b'\n' {
                    break true;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break false,
        }
    };
    if !complete {
        dictate_guard::wipe_bytes(&mut bytes);
        return None;
    }
    // cut at `max` without its newline: too long (a line that ends at the end of the connection is no longer than `max`)
    let too_long = bytes.len() >= max && bytes.last() != Some(&b'\n');
    match String::from_utf8(bytes) {
        Ok(line) => Some((line, too_long)),
        Err(e) => {
            dictate_guard::wipe_bytes(&mut e.into_bytes());
            None
        }
    }
}

impl Drop for CtlServer {
    fn drop(&mut self) {
        // noch mit der Sperre: der Socket ist sicher der eigene
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Beim Beenden (SIGTERM, Sitzungsende): läuft eine Aufnahme, wird sie abgebrochen, statt bis `max_listen_s` weiter
/// aufzunehmen (ohne Oberfläche käme der Text nirgends an)
pub fn cancel_on_exit() {
    if let Ok(sock) = protocol::socket_path() {
        let _ = request(&sock, &daemon_request(DaemonCmd::Cancel));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    /// The control socket of the overlay executes no command of another uid (re-check of block 8): the server serves
    /// only another uid than the one of this test, so the command of the test counts as one of another user. The socket
    /// has mode 0600 in a directory of mode 0700.
    #[test]
    fn a_command_of_another_user_is_refused_and_not_executed() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-ui-ctl-other-{}", std::process::id())));
        let path = dir.join("ui.sock");
        let (tx, rx) = async_channel::unbounded::<Msg>();
        let server = CtlServer::bind_for(path.clone(), tx, protocol::peer::own_uid().wrapping_add(1)).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600, "the socket");
        assert_eq!(mode(&dir), 0o700, "its directory");
        let sent = ctl::send(&path, UiCmd::Hold).unwrap();
        assert_eq!(sent, ctl::Sent::Refused(protocol::peer::REFUSED.to_string()));
        assert!(rx.try_recv().is_err(), "a refused command must not reach the main thread");
        drop(server);
    }

    /// Only a stale socket at the path is replaced (review of block 9a, N3): a file or a link there is an error and stays.
    #[test]
    fn a_file_at_the_control_socket_path_is_never_removed() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-ui-ctl-file-{}", std::process::id())));
        protocol::peer::private_dir(&dir).unwrap();
        let file = dir.join("ui.sock");
        std::fs::write(&file, "data").unwrap();
        let link = dir.join("link.sock");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        for path in [&file, &link] {
            let (tx, _rx) = async_channel::unbounded::<Msg>();
            let e = CtlServer::bind(path.clone(), tx).err().expect("refused");
            assert_eq!(e, format!("{} exists and is not a socket; it is not removed", path.display()));
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "data");
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        // a stale socket is replaced
        let stale = dir.join("stale.sock");
        drop(UnixListener::bind(&stale).unwrap());
        let (tx, _rx) = async_channel::unbounded::<Msg>();
        drop(CtlServer::bind(stale.clone(), tx).unwrap());
    }

    #[test]
    fn regression_start_needs_subscription() {
        let dir = TestDir::new("ui-subscribe");
        let path = dir.join("server.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let (tx, rx) = async_channel::unbounded();
        let events = Subscription { peer: Arc::new(AtomicU32::new(0)), listener: std::thread::current() };
        let cmd = Commander::spawn(path, tx, events);
        cmd.send(DaemonCmd::Start);
        drop(cmd);
        let events: Vec<_> = std::iter::from_fn(|| rx.recv_blocking().ok()).collect();
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_err());
        assert!(matches!(events.as_slice(), [Msg::Failed { cmd: DaemonCmd::Start, .. }]));
    }
}
