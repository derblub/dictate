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

//! Fokussiertes Fenster über niri-IPC (`$NIRI_SOCKET`, Anfrage `FocusedWindow`): `app_id` für die Terminal-Erkennung
//! der Ausgabe und das Profil beim `start` (PLAN-wayland.md 3.4, 6c Punkt 5). Eigene kurze Fristen statt
//! `niri_ipc::socket::Socket` (das blockiert ohne Frist): hängt niri, gilt der Fokus als unbekannt, und die Ausgabe
//! tippt (im Zweifel tippen, Regel 4.8).
//!
//! Der einzige Start über niri des Overlays ([`spawn_at`], `Spawn`, nie `SpawnSh`; für das Einstellungsfenster). Die Abfragen
//! und Aktionen der Befehlspalette liegen seit Block 10c-2 in `dictate-palette-panel`; Höhe und Lage eines Panels setzt
//! jedes Panel-Programm selbst (seit Block 11b hat das Overlay kein eigenes Fenster mehr). Alles nur in der `_at`-Form mit einem
//! Socket-Pfad; [`socket`] liefert in den Unit-Tests keinen (die Shell läuft oft in der echten Sitzung).

use dictate_gtk_kit::programs::Launch;
use niri_ipc::{Action, Request, Response};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;
use tracing::{info, warn};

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

/// `app_id` des fokussierten Fensters; `None`: kein Fenster fokussiert, keine `app_id`, kein niri oder Fehler
pub fn focused_app_id() -> Option<String> {
    focused().and_then(|f| f.app_id)
}

/// Das fokussierte Fenster; `None`: keins fokussiert, kein niri oder Fehler
pub fn focused() -> Option<Focus> {
    ask_focus(1).ok()?.1
}

/// niri gave no usable answer: the focus is unknown. That is not the answer "no window has the focus"
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoAnswer;

/// The focused window for the text output (block 11c): a missing answer is asked for once more ([`TIMEOUT`] each) and is
/// never taken for "no window"
pub fn focus() -> Result<Option<Focus>, NoAnswer> {
    ask_focus(2).map(|(_, focus)| focus)
}

pub fn focus_session() -> Option<(FocusSession, Focus)> {
    let (session, focus) = ask_focus(2).ok()?;
    Some((session, focus?))
}

/// A short-lived event stream catches focus changes away and back between
/// the two window queries. An incomplete snapshot never authorizes deletion.
pub struct FocusWatch(BufReader<UnixStream>);

impl FocusWatch {
    pub fn start() -> Option<Self> {
        let mut stream = UnixStream::connect(socket().ok()?).ok()?;
        stream.set_write_timeout(Some(TIMEOUT)).ok()?;
        stream.set_read_timeout(Some(TIMEOUT)).ok()?;
        writeln!(stream, "{}", serde_json::to_string(&Request::EventStream).ok()?).ok()?;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.by_ref().take(MAX_REPLY).read_line(&mut line).ok()?;
        if !matches!(serde_json::from_str::<niri_ipc::Reply>(&line), Ok(Ok(Response::Handled))) {
            return None;
        }
        reader.get_ref().set_nonblocking(true).ok()?;
        Some(Self(reader))
    }

    pub fn confirmed(mut self, window: u64, session: &FocusSession) -> Option<u64> {
        // Query after flushing the output, then drain the intervening events.
        if session.focused().ok()??.id != window {
            return None;
        }
        let mut snapshot = false;
        let mut line = String::new();
        let mut events = self.0.by_ref().take(MAX_REPLY);
        loop {
            line.clear();
            match events.read_line(&mut line) {
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && line.is_empty() && snapshot => return Some(window),
                Ok(_) if line.ends_with('\n') => {}
                _ => return None,
            }
            use niri_ipc::Event;
            match serde_json::from_str::<Event>(&line).ok()? {
                Event::WindowsChanged { windows } => {
                    if !windows.iter().any(|w| w.id == window && w.is_focused) {
                        return None;
                    }
                    snapshot = true;
                }
                Event::WindowFocusChanged { id } if id != Some(window) => return None,
                Event::WindowClosed { id } if id == window => return None,
                Event::WindowOpenedOrChanged { window: w } if w.is_focused != (w.id == window) => return None,
                _ => {}
            }
        }
    }
}

/// niri 26.04 and 26.12 allocate mapped window IDs from a process-wide u64 counter
/// (src/window/mapped.rs, src/utils/id.rs). Keep the original request socket
/// for undo: handle_client in src/ipc/server.rs accepts repeated queries.
pub struct FocusSession(UnixStream);

impl FocusSession {
    fn connect_at(path: &Path) -> Result<Self, String> {
        connect(path).map(Self)
    }

    pub fn focused(&self) -> Result<Option<Focus>, String> {
        match ask_on(&self.0, &Request::FocusedWindow, MAX_REPLY)? {
            Response::FocusedWindow(w) => Ok(w.map(|w| Focus { id: w.id, app_id: w.app_id.filter(|a| !a.is_empty()) })),
            _ => Err("unexpected reply".into()),
        }
    }
}

fn ask_focus(tries: u32) -> Result<(FocusSession, Option<Focus>), NoAnswer> {
    let Ok(path) = socket() else {
        log_once(false, "NIRI_SOCKET is not set: focus unknown, text output types instead of pasting");
        return Err(NoAnswer);
    };
    let f = ask_focus_at(&path, tries)?;
    log_once(true, "niri IPC available");
    Ok(f)
}

fn ask_focus_at(path: &Path, tries: u32) -> Result<(FocusSession, Option<Focus>), NoAnswer> {
    for _ in 0..tries {
        match FocusSession::connect_at(path).and_then(|session| session.focused().map(|focus| (session, focus))) {
            Ok(f) => return Ok(f),
            Err(e) => warn!("niri IPC: {e}"),
        }
    }
    Err(NoAnswer)
}

/// Zustand fürs Log (0 unbekannt, 1 da, 2 fehlt): Verfügbarkeit nur beim Wechsel melden
static STATE: AtomicU8 = AtomicU8::new(0);

fn log_once(up: bool, msg: &str) {
    let new = if up { 1 } else { 2 };
    if STATE.swap(new, Ordering::Relaxed) != new {
        info!("{msg}");
    }
}

/// Eine Anfrage, eine Antwort. Fehler ohne Inhalte der Antwort (serde zitiert sonst Werte, etwa Fenstertitel)
fn ask(path: &Path, req: &Request, max: u64) -> Result<Response, String> {
    ask_on(&connect(path)?, req, max)
}

fn connect(path: &Path) -> Result<UnixStream, String> {
    let s = UnixStream::connect(path).map_err(|e| format!("{}: {e}", path.display()))?;
    s.set_read_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
    Ok(s)
}

fn ask_on(mut s: &UnixStream, req: &Request, max: u64) -> Result<Response, String> {
    let mut line = serde_json::to_string(req).map_err(|e| e.to_string())?;
    line.push('\n');
    s.write_all(line.as_bytes()).map_err(|e| format!("write: {e}"))?;
    let mut line = String::new();
    BufReader::new(s.take(max)).read_line(&mut line).map_err(|e| format!("read: {e}"))?;
    if !line.ends_with('\n') {
        return Err("incomplete niri reply".into());
    }
    let reply: niri_ipc::Reply = serde_json::from_str(line.trim()).map_err(|e| format!("unexpected reply ({:?} at line {})", e.classify(), e.line()))?;
    reply.map_err(|_| "niri answered with an error".to_string())
}

#[cfg(test)]
fn focused_at(path: &Path) -> Result<Option<Focus>, String> {
    FocusSession::connect_at(path)?.focused()
}

/// Has the window of process `pid` with `app_id` the focus? The check of the panel session before it reads the
/// selection (`panel_link.rs`): only a visible, focused panel window of the session's own process counts
pub fn focus_is(app_id: &str, pid: u32) -> Result<bool, String> {
    focus_is_at(&socket()?, app_id, pid)
}

fn focus_is_at(path: &Path, app_id: &str, pid: u32) -> Result<bool, String> {
    match ask(path, &Request::FocusedWindow, MAX_REPLY)? {
        Response::FocusedWindow(w) => Ok(w.is_some_and(|w| w.app_id.as_deref() == Some(app_id) && w.pid.and_then(|p| u32::try_from(p).ok()) == Some(pid))),
        _ => Err("unexpected reply".into()),
    }
}

/// Socket der niri-Sitzung aus `$NIRI_SOCKET`. In den Unit-Tests nie (dort läuft die Shell oft in der echten Sitzung):
/// Tests nehmen die `_at`-Formen mit einem falschen niri im Temp-Ordner
pub fn socket() -> Result<std::path::PathBuf, String> {
    #[cfg(not(test))]
    return std::env::var_os(niri_ipc::socket::SOCKET_PATH_ENV).map(Into::into).ok_or_else(|| "NIRI_SOCKET is not set".to_string());
    #[cfg(test)]
    Err("no niri session in tests".to_string())
}

fn handled(path: &Path, action: Action) -> Result<(), String> {
    match ask(path, &Request::Action(action), MAX_REPLY)? {
        Response::Handled => Ok(()),
        _ => Err("unexpected reply".into()),
    }
}

/// Der einzige Start über niri (`Spawn`, Vorlage E10; nie `SpawnSh`): `argv[0]` ist ein absoluter Pfad aus
/// `dictate_gtk_kit::programs::Programs`. niri meldet einen Startfehler nicht (`Handled` auch ohne Programm, Spike E10)
pub fn spawn_at(path: &Path, launch: Launch) -> Result<(), String> {
    handled(path, Action::Spawn { command: launch.into_argv() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::{TestDir, TestPath};
    use std::os::unix::net::UnixListener;

    /// Ein falsches niri im Temp-Ordner (nie das echte `$NIRI_SOCKET`): beantwortet eine Anfrage mit `reply`
    /// The socket lies in a directory of the test ([`TestPath`]), removed when the returned guard drops.
    fn fake(reply: &'static str) -> (TestPath, std::thread::JoinHandle<String>) {
        // one folder per call: two tests with the same reply run at the same time
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = TestDir::new(&format!("niri-test-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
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

    // Nested niri recordings: Outputs, the snapshot window wrapped as a FocusedWindow reply,
    // then the initial event stream after Handled. Window metadata is synthetic.
    #[test]
    fn focus_watch_accepts_both_niri_snapshots_and_rejects_intervening_focus_changes() {
        for recording in [include_str!("../../../../../tests/fixtures/niri/26.04.ndjson"), include_str!("../../../../../tests/fixtures/niri/26.12.ndjson")] {
            let (outputs, rest) = recording.split_once('\n').unwrap();
            let (focus, events) = rest.split_once('\n').unwrap();
            let Ok(Response::Outputs(outputs)) = serde_json::from_str::<niri_ipc::Reply>(outputs).unwrap() else { panic!("expected Outputs") };
            assert_eq!(outputs["winit"].logical.as_ref().unwrap().height, 1329);

            for (extra, expected) in [("", Some(2)), (r#"{"WindowFocusChanged":{"id":null}}"#, None)] {
                let (client, mut server) = UnixStream::pair().unwrap();
                writeln!(server, "{focus}").unwrap();
                let session = FocusSession(client);
                let (stream, mut sender) = UnixStream::pair().unwrap();
                stream.set_nonblocking(true).unwrap();
                sender.write_all(events.as_bytes()).unwrap();
                if !extra.is_empty() {
                    writeln!(sender, "{extra}").unwrap();
                }
                let watch = FocusWatch(BufReader::new(stream));
                assert_eq!(watch.confirmed(2, &session), expected);
            }
        }
    }

    #[test]
    fn undo_does_not_follow_a_reopened_window_id_into_a_new_session() {
        let reply = r#"{"Ok":{"FocusedWindow":{"id":3,"title":"t","app_id":"Alacritty","pid":1,"workspace_id":1,"is_focused":true,"is_floating":false,"is_urgent":false,"layout":{"pos_in_scrolling_layout":null,"tile_size":[1.0,1.0],"window_size":[1,1],"tile_pos_in_workspace_view":null,"window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null}}}
"#;
        let (path, first) = fake(reply);
        let session = FocusSession::connect_at(&path).unwrap();
        let original = session.focused().unwrap().unwrap();
        first.join().unwrap(); // The first window and its compositor are gone.
        std::fs::remove_file(&path).unwrap();
        let replacement = UnixListener::bind(&path).unwrap();
        let second = std::thread::spawn(move || {
            let (mut client, _) = replacement.accept().unwrap();
            BufReader::new(&client).read_line(&mut String::new()).unwrap();
            client.write_all(reply.as_bytes()).unwrap();
        });
        assert!(session.focused().is_err(), "undo must stay with the original compositor");
        assert_eq!(focused_at(&path).unwrap(), Some(original));
        second.join().unwrap();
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
    fn the_focus_check_needs_app_id_and_pid() {
        let focused = |app: &str, pid: u32| -> &'static str {
            Box::leak(
                format!(
                    r#"{{"Ok":{{"FocusedWindow":{{"id":3,"title":"t","app_id":"{app}","pid":{pid},"workspace_id":1,"is_focused":true,"is_floating":true,"is_urgent":false,"layout":{{"pos_in_scrolling_layout":null,"tile_size":[1.0,1.0],"window_size":[1,1],"tile_pos_in_workspace_view":null,"window_offset_in_tile":[0.0,0.0]}},"focus_timestamp":null}}}}}}
"#
                )
                .into_boxed_str(),
            )
        };
        for (reply, want) in [
            (focused("dictate-panel", 42), true),
            (focused("dictate-panel", 43), false),
            (focused("firefox", 42), false),
            ("{\"Ok\":{\"FocusedWindow\":null}}\n", false),
        ] {
            let (p, h) = fake(reply);
            assert_eq!(focus_is_at(&p, "dictate-panel", 42), Ok(want));
            assert_eq!(h.join().unwrap().trim(), r#""FocusedWindow""#);
        }
    }

    /// Block 11c: "no window" is an answer, a missing answer is asked for once more and then stays unknown
    #[test]
    fn a_missing_answer_is_not_no_window() {
        let (p, h) = fake("{\"Ok\":{\"FocusedWindow\":null}}\n");
        assert_eq!(ask_focus_at(&p, 2).map(|(_, focus)| focus), Ok(None));
        h.join().unwrap();
        assert_eq!(ask_focus_at(Path::new("/nonexistent/niri.sock"), 2).map(|(_, focus)| focus), Err(NoAnswer));
        // the first connection is closed without an answer, the second one is answered
        let dir = TestDir::new("niri-twice");
        let path = dir.join("niri.sock");
        let l = UnixListener::bind(&path).unwrap();
        let h = std::thread::spawn(move || {
            drop(l.accept().unwrap());
            let (s, _) = l.accept().unwrap();
            BufReader::new(&s).read_line(&mut String::new()).unwrap();
            (&s).write_all(b"{\"Ok\":{\"FocusedWindow\":null}}\n").unwrap();
        });
        assert_eq!(ask_focus_at(&path, 2).map(|(_, focus)| focus), Ok(None));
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
