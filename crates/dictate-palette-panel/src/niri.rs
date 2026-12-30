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

//! niri-IPC des Panels der Befehlspalette (block 10c-2; the overlay's `niri.rs` keeps the focus and the sizing of its own
//! panels, this one the queries and actions of the palette). Eigene kurze Fristen statt `niri_ipc::socket::Socket` (das
//! blockiert ohne Frist).
//!
//! Einzige Aktionen (Entscheidung 13, W3): die Höhe des **eigenen** Panels setzen (`SetWindowHeight` mit fester ID)
//! und es hochschieben, wenn es nach dem Wachsen unten aus dem Ausgang ragte (`MoveFloatingWindow`, nur relativ, W4).
//! Die ID kommt aus `Windows`, nur ein Fenster mit `app_id` `dictate-panel` **und** der PID dieses Prozesses gilt
//! ([`own_window`], vor dem Schieben noch einmal in [`placement`]); ohne Treffer wird nichts geändert. Nie eine Aktion
//! ohne ID (die träfe das fokussierte Fenster).
//!
//! Lage (Befund Block C, W4): niri behält beim Wachsen die Oberkante, wo es das schwebende Fenster beim Öffnen mittig
//! platziert hat, und klemmt es nicht auf den Ausgang. Darum nach jeder Höhenänderung: Lage aus `Windows`
//! (`tile_pos_in_workspace_view`, gilt sofort nach einer Aktion, auch mit Animationen; Spike im verschachtelten niri),
//! Ausgang aus `Workspaces`, logische Höhe aus `Outputs`; nur bei Überstand um genau diesen hoch ([`dictate_gtk_kit::panel::shift_into_view`]),
//! nie nach unten, also kein Springen beim Streaming. Relativ (`AdjustFixed`), weil `SetFixed` im Arbeitsbereich zählt,
//! den niri über IPC nicht nennt (Leisten). Eine Leiste unten (exklusive Zone) kennt die Rechnung nicht.
//!
//! Befehlspalette (W5, Block B): Abfragen `Windows`/`Workspaces` für Kontext und Ausführer und die geschlossene Liste
//! der Aktionen `ui::pal_exec::NiriOp` ([`run_op_at`], jede mit der festen ID aus dem Kandidaten, wo niri eine kennt),
//! dazu der einzige Start über niri ([`spawn_at`], `Spawn`, nie `SpawnSh`). Alles nur in der `_at`-Form mit einem
//! Socket-Pfad; [`socket`] liefert in den Unit-Tests keinen (die Shell läuft oft in der echten Sitzung).

use crate::pal_context::{NiriWindow, NiriWorkspace};
use crate::pal_exec::{ColumnDisplay, NiriOp, NO_ANSWER};
use dictate_gtk_kit::panel::Placement;
use dictate_gtk_kit::programs::Launch;
use niri_ipc::{Action, Request, Response, WorkspaceReferenceArg};
use std::io::Read;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

/// Frist je Anfrage; unter Last antwortete das verschachtelte niri in bis zu 960 ms. Eine unbekannte Antwort heißt
/// tippen statt einfügen und beendet die Ausgabe bei der Fokusprüfung, darum lieber etwas länger warten
pub const TIMEOUT: Duration = Duration::from_millis(1500);
/// Längste Antwortzeile (ein Fenster mit Titel; Titel können lang sein)
const MAX_REPLY: u64 = 256 * 1024;

/// Das fokussierte Fenster: niri-ID und `app_id` (leer = keine)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Focus {
    pub id: u64,
    pub app_id: Option<String>,
}

/// Text of the error of an action that the revocation of the session stopped
pub const REVOKED: &str = "The command palette was closed";

/// Eine Anfrage, eine Antwort. Fehler ohne Inhalte der Antwort (serde zitiert sonst Werte, etwa Fenstertitel). Eine
/// Frist für das Ganze: Verbinden (ein volles Warteschlangen-Limit von niri hält den Aufrufer nicht), Schreiben und Lesen
/// der Antwort. Ist `revoked` gesetzt, geht nichts mehr hinaus (nicht beim Verbinden, nicht vor dem ersten und nicht
/// zwischen zwei Teilstücken des Schreibens) und das Warten auf die Antwort endet sofort (review of PR 110, finding 1 and
/// third round). Was niri schon angenommen hat, wird nicht zurückgeholt
fn ask(path: &Path, req: &Request, max: u64, revoked: Option<&AtomicBool>) -> Result<Response, String> {
    ask_by(path, req, max, revoked, Instant::now() + TIMEOUT)
}

/// How long one read of the reply may block: the longest time a revocation can go unnoticed while niri is silent
const READ_SLICE: Duration = Duration::from_millis(50);

fn ask_by(path: &Path, req: &Request, max: u64, revoked: Option<&AtomicBool>, deadline: Instant) -> Result<Response, String> {
    use dictate_socket::client::{connect_until, write_until, ClientErr};
    let stop = |e: ClientErr| match e {
        ClientErr::Cancelled => REVOKED.to_string(),
        ClientErr::NoAnswer => NO_ANSWER.to_string(),
        ClientErr::Missing | ClientErr::NotRunning => format!("{}: niri is not reachable", path.display()),
        _ => format!("{}: cannot connect", path.display()),
    };
    let mut s = connect_until(path, dictate_socket::own_uid(), deadline, revoked).map_err(stop)?;
    let mut line = serde_json::to_string(req).map_err(|e| e.to_string())?;
    line.push('\n');
    write_until(&mut s, line.as_bytes(), deadline, revoked).map_err(stop)?;
    let reply = read_line_until(&mut s, max, deadline, revoked).map_err(|e| match e {
        ReadEnd::Revoked => REVOKED.to_string(),
        ReadEnd::Late => NO_ANSWER.to_string(),
        ReadEnd::Io(e) => format!("read: {e}"),
    })?;
    let reply: niri_ipc::Reply = serde_json::from_slice(&reply).map_err(|e| format!("unexpected reply ({:?} at line {})", e.classify(), e.line()))?;
    reply.map_err(|_| "niri answered with an error".to_string())
}

enum ReadEnd {
    Revoked,
    Late,
    Io(std::io::Error),
}

/// One reply line of at most `max` bytes, read in slices so that the deadline and a revocation end the wait whatever
/// niri does (a peer that accepts and never answers, or trickles bytes)
fn read_line_until(s: &mut UnixStream, max: u64, deadline: Instant, revoked: Option<&AtomicBool>) -> Result<Vec<u8>, ReadEnd> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        if revoked.is_some_and(|r| r.load(std::sync::atomic::Ordering::SeqCst)) {
            return Err(ReadEnd::Revoked);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ReadEnd::Late);
        }
        s.set_read_timeout(Some(READ_SLICE.min(left))).map_err(ReadEnd::Io)?;
        match s.read(&mut chunk) {
            // the end of the connection: what came is the line (a reply without newline fails to parse)
            Ok(0) => return Ok(buf),
            Ok(n) => {
                if let Some(end) = chunk[..n].iter().position(|b| *b == b'\n') {
                    buf.extend_from_slice(&chunk[..end]);
                    buf.truncate(usize::try_from(max).unwrap_or(usize::MAX));
                    return Ok(buf);
                }
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() as u64 >= max {
                    buf.truncate(usize::try_from(max).unwrap_or(usize::MAX));
                    return Ok(buf);
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => {}
            Err(e) => return Err(ReadEnd::Io(e)),
        }
    }
}

pub fn focused_at(path: &Path) -> Result<Option<Focus>, String> {
    match ask(path, &Request::FocusedWindow, MAX_REPLY, None)? {
        Response::FocusedWindow(w) => Ok(w.map(|w| Focus { id: w.id, app_id: w.app_id.filter(|a| !a.is_empty()) })),
        _ => Err("unexpected reply".into()),
    }
}

/// Längste Antwort auf `Windows` (alle Fenster samt Titeln)
const MAX_WINDOWS_REPLY: u64 = 8 * 1024 * 1024;

/// Socket der niri-Sitzung aus `$NIRI_SOCKET`. In den Unit-Tests nie (dort läuft die Shell oft in der echten Sitzung):
/// Tests nehmen die `_at`-Formen mit einem falschen niri im Temp-Ordner
pub fn socket() -> Result<std::path::PathBuf, String> {
    #[cfg(not(test))]
    return std::env::var_os(niri_ipc::socket::SOCKET_PATH_ENV).map(Into::into).ok_or_else(|| "NIRI_SOCKET is not set".to_string());
    #[cfg(test)]
    Err("no niri session in tests".to_string())
}

/// niri-ID des eigenen Fensters mit `app_id` (und der PID dieses Prozesses); `None`: keins (noch nicht gemappt)
pub fn own_window(app_id: &str) -> Result<Option<u64>, String> {
    own_window_at(&socket()?, app_id, std::process::id())
}

fn own_window_at(path: &Path, app_id: &str, pid: u32) -> Result<Option<u64>, String> {
    match ask(path, &Request::Windows, MAX_WINDOWS_REPLY, None)? {
        Response::Windows(ws) => {
            Ok(ws.iter().find(|w| w.app_id.as_deref() == Some(app_id) && w.pid.and_then(|p| u32::try_from(p).ok()) == Some(pid)).map(|w| w.id))
        }
        _ => Err("unexpected reply".into()),
    }
}

/// Höhe (logische Pixel) des Fensters `id` setzen; nur für das eigene Panel ([`own_window`])
pub fn set_window_height(id: u64, height: i32) -> Result<(), String> {
    let req = Request::Action(niri_ipc::Action::SetWindowHeight { id: Some(id), change: niri_ipc::SizeChange::SetFixed(height) });
    match ask(&socket()?, &req, MAX_REPLY, None)? {
        Response::Handled => Ok(()),
        _ => Err("unexpected reply".into()),
    }
}

/// Lage des eigenen Fensters `id` (`app_id` und PID wie bei [`own_window`]); `None`: nicht da, nicht schwebend oder
/// Ausgang unbekannt
pub fn placement(id: u64, app_id: &str) -> Result<Option<Placement>, String> {
    placement_at(&socket()?, id, app_id, std::process::id())
}

fn placement_at(path: &Path, id: u64, app_id: &str, pid: u32) -> Result<Option<Placement>, String> {
    let w = match ask(path, &Request::Windows, MAX_WINDOWS_REPLY, None)? {
        Response::Windows(ws) => {
            ws.into_iter().find(|w| w.id == id && w.app_id.as_deref() == Some(app_id) && w.pid.and_then(|p| u32::try_from(p).ok()) == Some(pid))
        }
        _ => return Err("unexpected reply".into()),
    };
    let Some(w) = w.filter(|w| w.is_floating) else { return Ok(None) };
    let (Some((_, top)), Some(ws)) = (w.layout.tile_pos_in_workspace_view, w.workspace_id) else { return Ok(None) };
    let output = match ask(path, &Request::Workspaces, MAX_WINDOWS_REPLY, None)? {
        Response::Workspaces(all) => all.into_iter().find(|x| x.id == ws).and_then(|x| x.output),
        _ => return Err("unexpected reply".into()),
    };
    let Some(output) = output else { return Ok(None) };
    let height = match ask(path, &Request::Outputs, MAX_WINDOWS_REPLY, None)? {
        Response::Outputs(all) => all.get(&output).and_then(|o| o.logical.as_ref()).map(|l| f64::from(l.height)),
        _ => return Err("unexpected reply".into()),
    };
    Ok(height.map(|output_height| Placement { top, frame: w.layout.tile_size.1 - f64::from(w.layout.window_size.1), output_height }))
}

/// Das schwebende Fenster `id` um `dy` logische Pixel senkrecht verschieben; nur für das eigene Panel ([`placement`])
pub fn move_window_by(id: u64, dy: f64) -> Result<(), String> {
    let req = Request::Action(niri_ipc::Action::MoveFloatingWindow {
        id: Some(id),
        x: niri_ipc::PositionChange::AdjustFixed(0.0),
        y: niri_ipc::PositionChange::AdjustFixed(dy),
    });
    match ask(&socket()?, &req, MAX_REPLY, None)? {
        Response::Handled => Ok(()),
        _ => Err("unexpected reply".into()),
    }
}

// --- Befehlspalette (W5, PLAN-wayland.md 6g, Block B) -------------------------------------------------------------

/// Alle Fenster (samt Titeln; nie loggen)
pub fn windows_at(path: &Path) -> Result<Vec<niri_ipc::Window>, String> {
    match ask(path, &Request::Windows, MAX_WINDOWS_REPLY, None)? {
        Response::Windows(ws) => Ok(ws),
        _ => Err("unexpected reply".into()),
    }
}

/// Alle Arbeitsflächen
pub fn workspaces_at(path: &Path) -> Result<Vec<niri_ipc::Workspace>, String> {
    match ask(path, &Request::Workspaces, MAX_WINDOWS_REPLY, None)? {
        Response::Workspaces(ws) => Ok(ws),
        _ => Err("unexpected reply".into()),
    }
}

/// Fenster in der Form des Kontexts (`ui::pal_context`)
pub fn context_window(w: niri_ipc::Window) -> NiriWindow {
    NiriWindow { id: w.id, app_id: w.app_id, title: w.title, pid: w.pid, workspace_id: w.workspace_id, focus_ts: w.focus_timestamp.map(|t| (t.secs, t.nanos)) }
}

/// Arbeitsfläche in der Form des Kontexts
pub fn context_workspace(w: niri_ipc::Workspace) -> NiriWorkspace {
    NiriWorkspace { id: w.id, idx: w.idx, name: w.name, output: w.output, active: w.is_active, focused: w.is_focused }
}

/// Die Aktionen des Ausführers (geschlossene Liste `NiriOp`): jede mit der festen ID aus dem Kandidaten, wo niri eine
/// kennt. `SetColumnDisplay`, `FocusWorkspacePrevious` und die Aufnahmen von Bildschirm und Auswahl wirken auf den
/// Fokus (der Ausführer prüft ihn vorher, `ui::pal_exec`). Aufnahmen wie Print, Ctrl+Print und Alt+Print (Vorgaben
/// von niri: auf die Platte und in die Zwischenablage, mit Zeiger)
fn action_of(op: NiriOp) -> Action {
    match op {
        NiriOp::FocusWindow(id) => Action::FocusWindow { id },
        NiriOp::CloseWindow(id) => Action::CloseWindow { id: Some(id) },
        NiriOp::FocusWorkspace(id) => Action::FocusWorkspace { reference: WorkspaceReferenceArg::Id(id), skip_animation: false },
        NiriOp::FocusWorkspacePrevious => Action::FocusWorkspacePrevious { skip_animation: false },
        NiriOp::MoveWindowToWorkspace { window, workspace } => {
            Action::MoveWindowToWorkspace { window_id: Some(window), reference: WorkspaceReferenceArg::Id(workspace), focus: false }
        }
        NiriOp::ToggleFloating(id) => Action::ToggleWindowFloating { id: Some(id) },
        NiriOp::Fullscreen(id) => Action::FullscreenWindow { id: Some(id) },
        NiriOp::Maximize(id) => Action::MaximizeWindowToEdges { id: Some(id) },
        NiriOp::SetColumnDisplay(d) => Action::SetColumnDisplay {
            display: match d {
                ColumnDisplay::Normal => niri_ipc::ColumnDisplay::Normal,
                ColumnDisplay::Tabbed => niri_ipc::ColumnDisplay::Tabbed,
            },
        },
        NiriOp::ScreenshotArea => Action::Screenshot { show_pointer: true, send_notification: true, path: None },
        NiriOp::ScreenshotScreen => Action::ScreenshotScreen { write_to_disk: true, show_pointer: true, send_notification: true, path: None },
        NiriOp::ScreenshotWindow(id) => Action::ScreenshotWindow { id: Some(id), write_to_disk: true, show_pointer: true, send_notification: true, path: None },
        NiriOp::Quit => Action::Quit { skip_confirmation: true },
    }
}

fn handled(path: &Path, action: Action, revoked: Option<&AtomicBool>) -> Result<(), String> {
    match ask(path, &Request::Action(action), MAX_REPLY, revoked)? {
        Response::Handled => Ok(()),
        _ => Err("unexpected reply".into()),
    }
}

/// Eine Aktion des Ausführers, die nach dem Widerruf der Sitzung nicht mehr abgeschickt wird
pub fn run_op_until_revoked(path: &Path, op: NiriOp, revoked: &AtomicBool) -> Result<(), String> {
    handled(path, action_of(op), Some(revoked))
}

/// Eine Aktion des Ausführers
pub fn run_op_at(path: &Path, op: NiriOp) -> Result<(), String> {
    handled(path, action_of(op), None)
}

/// Der einzige Start über niri (`Spawn`, Vorlage E10; nie `SpawnSh`): `argv[0]` ist ein absoluter Pfad aus
/// `dictate_gtk_kit::programs::Programs`. niri meldet einen Startfehler nicht (`Handled` auch ohne Programm, Spike E10)
pub fn spawn_at(path: &Path, launch: Launch, revoked: Option<&AtomicBool>) -> Result<(), String> {
    handled(path, Action::Spawn { command: launch.into_argv() }, revoked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::{TestDir, TestPath};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};

    /// Ein falsches niri im Temp-Ordner (nie das echte `$NIRI_SOCKET`): beantwortet eine Anfrage mit `reply`
    /// The socket lies in a directory of the test ([`TestPath`]), removed when the returned guard drops.
    fn fake(reply: &'static str) -> (TestPath, std::thread::JoinHandle<String>) {
        let dir = TestDir::new(&format!("niri-test-{}", reply.len()));
        let path = dir.join("niri.sock");
        let l = UnixListener::bind(&path).unwrap();
        let h = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&s).read_line(&mut line).unwrap();
            (&s).write_all(reply.as_bytes()).unwrap();
            line
        });
        (TestPath { path, _dir: dir }, h)
    }

    /// Review of PR 110 (second re-check), finding 1: a revocation that arrives while the connect to niri waits (its queue
    /// is full) prevents the action. When niri accepts later, no connection carries a byte. Not a matter of timing: the
    /// revocation is set while the connect still waits, and the bytes are looked for after niri has taken every
    /// connection
    #[test]
    fn a_revocation_during_the_connect_sends_no_action() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Instant;
        let dir = TestDir::new("niri-revoked-connect");
        let path = dir.join("niri.sock");
        let l = UnixListener::bind(&path).unwrap();
        // a short queue: the default one holds more connections than a process may have files open (often 1024)
        // SAFETY: `listen` on a socket that is open and listens already only sets the length of its queue
        assert_eq!(unsafe { libc::listen(std::os::fd::AsRawFd::as_raw_fd(&l), 4) }, 0);
        // fill the queue: niri does not accept
        let mut held = Vec::new();
        let far = Instant::now() + Duration::from_millis(200);
        while let Ok(s) = dictate_socket::client::connect_until(&path, dictate_socket::own_uid(), far, None) {
            held.push(s);
            assert!(held.len() < 100, "the queue never filled");
        }
        assert!(!held.is_empty());
        let revoked = std::sync::Arc::new(AtomicBool::new(false));
        let (flag, p) = (revoked.clone(), path.clone());
        let (done_tx, done) = std::sync::mpsc::channel();
        let action = std::thread::spawn(move || {
            let r = run_op_until_revoked(&p, NiriOp::Quit, &flag);
            let _ = done_tx.send(());
            r
        });
        // the connect waits; then the session is revoked
        std::thread::sleep(Duration::from_millis(150));
        assert!(done.try_recv().is_err(), "the connect should still wait");
        revoked.store(true, Ordering::SeqCst);
        // niri takes every connection after that (the queue is full); the action thread is given a moment, not an
        // exact point in time. Whatever it sent is read after the accepting is over
        l.set_nonblocking(true).unwrap();
        let mut conns = Vec::new();
        let until = Instant::now() + Duration::from_millis(600);
        while Instant::now() < until {
            match l.accept() {
                Ok((conn, _)) => conns.push(conn),
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        let mut bytes = 0;
        for conn in &mut conns {
            conn.set_nonblocking(true).unwrap();
            let mut buf = [0u8; 256];
            if let Ok(n) = Read::read(conn, &mut buf) {
                bytes += n;
            }
        }
        let r = action.join().unwrap();
        assert!(r.is_err(), "the action reported success after the revocation");
        assert_eq!(bytes, 0, "niri received an action after the revocation");
        drop(held);
    }

    /// A peer that accepts and never answers: the read ends at the one deadline of the call, and a revocation ends it at once.
    /// The fake has a time limit of its own, so the test cannot hang
    #[test]
    fn a_silent_niri_ends_at_the_deadline_and_at_a_revocation() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Instant;
        let silent = |tag: &str| {
            let dir = TestDir::new(tag);
            let path = dir.join("niri.sock");
            let l = UnixListener::bind(&path).unwrap();
            l.set_nonblocking(true).unwrap();
            let t = std::thread::spawn(move || {
                // takes the one connection, reads the request, then says nothing for at most three seconds
                let limit = Instant::now() + Duration::from_secs(3);
                let mut conn = loop {
                    match l.accept() {
                        Ok((c, _)) => break c,
                        Err(_) if Instant::now() < limit => std::thread::sleep(Duration::from_millis(5)),
                        Err(_) => return,
                    }
                };
                conn.set_nonblocking(false).unwrap();
                conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut buf = [0u8; 256];
                let _ = Read::read(&mut conn, &mut buf);
                // the caller hangs up when it gives up: that ends the wait, the limit is the safety net
                let _ = Read::read(&mut conn, &mut buf);
            });
            (TestPath { path, _dir: dir }, t)
        };
        // the deadline
        let (p, t) = silent("niri-silent-deadline");
        let started = Instant::now();
        let r = ask_by(&p, &Request::Windows, MAX_REPLY, None, Instant::now() + Duration::from_millis(300));
        assert_eq!(r.err().as_deref(), Some(NO_ANSWER));
        assert!(started.elapsed() < Duration::from_millis(1200), "{:?}", started.elapsed());
        t.join().unwrap();
        // a revocation while niri is silent: the wait ends within a slice, long before a deadline of ten seconds
        let (p, t) = silent("niri-silent-revoked");
        let revoked = std::sync::Arc::new(AtomicBool::new(false));
        let flag = revoked.clone();
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            flag.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        let r = ask_by(&p, &Request::Action(Action::Quit { skip_confirmation: true }), MAX_REPLY, Some(&revoked), Instant::now() + Duration::from_secs(10));
        canceller.join().unwrap();
        assert_eq!(r.err().as_deref(), Some(REVOKED));
        assert!(started.elapsed() < Duration::from_millis(1200), "{:?}", started.elapsed());
        t.join().unwrap();
    }

    /// The same end for a revocation that is set before the call: nothing connects, nothing is sent
    #[test]
    fn a_revocation_before_the_call_sends_no_action() {
        let (p, h) = fake("{\"Ok\":\"Handled\"}\n");
        let revoked = std::sync::atomic::AtomicBool::new(true);
        assert!(run_op_until_revoked(&p, NiriOp::Quit, &revoked).is_err());
        // the fake waits for one connection: give it one that says nothing and ends, so that its thread ends
        drop(UnixStream::connect(&*p));
        let _ = h.join();
    }

    #[test]
    fn asks_for_the_focused_window() {
        let (p, h) = fake(
            r#"{"Ok":{"FocusedWindow":{"id":3,"title":"t","app_id":"Alacritty","pid":1,"workspace_id":1,"is_focused":true,"is_floating":false,"is_urgent":false,"layout":{"pos_in_scrolling_layout":null,"tile_size":[1.0,1.0],"window_size":[1,1],"tile_pos_in_workspace_view":null,"window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null}}}
"#,
        );
        assert_eq!(focused_at(&p), Ok(Some(Focus { id: 3, app_id: Some("Alacritty".into()) })));
        assert_eq!(h.join().unwrap().trim(), r#""FocusedWindow""#);
    }

    #[test]
    fn own_window_needs_app_id_and_pid() {
        let w = |id: u64, app: &str, pid: u32| {
            format!(
                r#"{{"id":{id},"title":"t","app_id":"{app}","pid":{pid},"workspace_id":1,"is_focused":false,"is_floating":true,"is_urgent":false,"layout":{{"pos_in_scrolling_layout":null,"tile_size":[1.0,1.0],"window_size":[1,1],"tile_pos_in_workspace_view":null,"window_offset_in_tile":[0.0,0.0]}},"focus_timestamp":null}}"#
            )
        };
        let me = std::process::id();
        let reply = format!("{{\"Ok\":{{\"Windows\":[{},{},{}]}}}}\n", w(1, "dictate-panel", me + 1), w(2, "other", me), w(3, "dictate-panel", me));
        let reply: &'static str = Box::leak(reply.into_boxed_str());
        let (p, h) = fake(reply);
        assert_eq!(own_window_at(&p, "dictate-panel", me), Ok(Some(3)));
        assert_eq!(h.join().unwrap().trim(), r#""Windows""#);
        let (p, h) = fake("{\"Ok\":{\"Windows\":[]}}\n");
        assert_eq!(own_window_at(&p, "dictate-panel", me), Ok(None));
        h.join().unwrap();
    }

    /// Ein falsches niri, das nacheinander je Verbindung eine Antwort aus `replies` gibt; liefert die Anfragen
    fn fake_seq(tag: &str, replies: Vec<String>) -> (TestPath, std::thread::JoinHandle<Vec<String>>) {
        let dir = TestDir::new(&format!("niri-seq-{tag}"));
        let path = dir.join("niri.sock");
        let l = UnixListener::bind(&path).unwrap();
        let h = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for r in replies {
                let (s, _) = l.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&s).read_line(&mut line).unwrap();
                (&s).write_all(r.as_bytes()).unwrap();
                asked.push(line.trim().to_string());
            }
            asked
        });
        (TestPath { path, _dir: dir }, h)
    }

    fn window(id: u64, app: &str, pid: u32, floating: bool, top: f64, tile_h: f64, win_h: i32) -> String {
        format!(
            r#"{{"id":{id},"title":"t","app_id":"{app}","pid":{pid},"workspace_id":7,"is_focused":true,"is_floating":{floating},"is_urgent":false,"layout":{{"pos_in_scrolling_layout":null,"tile_size":[800.0,{tile_h}],"window_size":[800,{win_h}],"tile_pos_in_workspace_view":[400.0,{top}],"window_offset_in_tile":[0.0,0.0]}},"focus_timestamp":null}}"#
        )
    }

    const WORKSPACES: &str = r#"{"Ok":{"Workspaces":[{"id":3,"idx":1,"name":null,"output":"DP-1","is_urgent":false,"is_active":true,"is_focused":false,"active_window_id":null},{"id":7,"idx":2,"name":null,"output":"DP-4","is_urgent":false,"is_active":true,"is_focused":true,"active_window_id":2}]}}"#;

    fn outputs() -> String {
        let o = |name: &str, h: u32| {
            format!(
                r#""{name}":{{"name":"{name}","make":"m","model":"m","serial":null,"physical_size":null,"modes":[],"current_mode":null,"is_custom_mode":false,"vrr_supported":false,"vrr_enabled":false,"logical":{{"x":0,"y":0,"width":1600,"height":{h},"scale":1.625,"transform":"Normal"}}}}"#
            )
        };
        format!("{{\"Ok\":{{\"Outputs\":{{{},{}}}}}}}\n", o("DP-1", 500), o("DP-4", 899))
    }

    #[test]
    fn placement_reads_the_output_of_the_own_window() {
        let me = std::process::id();
        let wins = format!(
            "{{\"Ok\":{{\"Windows\":[{},{}]}}}}\n",
            window(1, "dictate-panel", me + 1, true, 0.0, 10.0, 10),
            window(2, "dictate-panel", me, true, 150.0, 602.0, 600)
        );
        let (p, h) = fake_seq("place", vec![wins, format!("{WORKSPACES}\n"), outputs()]);
        assert_eq!(placement_at(&p, 2, "dictate-panel", me), Ok(Some(Placement { top: 150.0, frame: 2.0, output_height: 899.0 })));
        assert_eq!(h.join().unwrap(), vec![r#""Windows""#, r#""Workspaces""#, r#""Outputs""#]);
    }

    #[test]
    fn placement_only_for_the_own_floating_window() {
        let me = std::process::id();
        // fremde PID mit derselben ID: nichts, keine weitere Anfrage
        let wins = format!("{{\"Ok\":{{\"Windows\":[{}]}}}}\n", window(2, "dictate-panel", me + 1, true, 150.0, 600.0, 600));
        let (p, h) = fake_seq("foreign", vec![wins]);
        assert_eq!(placement_at(&p, 2, "dictate-panel", me), Ok(None));
        assert_eq!(h.join().unwrap().len(), 1);
        // gekachelt: nichts verschieben
        let wins = format!("{{\"Ok\":{{\"Windows\":[{}]}}}}\n", window(2, "dictate-panel", me, false, 150.0, 600.0, 600));
        let (p, h) = fake_seq("tiled", vec![wins]);
        assert_eq!(placement_at(&p, 2, "dictate-panel", me), Ok(None));
        h.join().unwrap();
    }

    #[test]
    fn no_window_or_error() {
        let (p, h) = fake("{\"Ok\":{\"FocusedWindow\":null}}\n");
        assert_eq!(focused_at(&p), Ok(None));
        h.join().unwrap();
        let (p, h) = fake("{\"Err\":\"nope\"}\n");
        assert!(focused_at(&p).is_err());
        h.join().unwrap();
        // Fehler zitieren keine Werte der Antwort (Fenstertitel)
        let (p, h) = fake("{\"Ok\":{\"FocusedWindow\":{\"id\":\"geheimer Titel\"}}}\n");
        let e = focused_at(&p).unwrap_err();
        assert!(!e.contains("geheim"), "{e}");
        h.join().unwrap();
        assert!(focused_at(Path::new("/nonexistent/niri.sock")).is_err());
    }
}
