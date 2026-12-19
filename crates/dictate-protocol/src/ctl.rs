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

//! Steuer-Socket von `dictate-ui` für die niri-Kürzel (`dictate-binds.kdl`): `dictate-ui hold|toggle|cancel|actions|diagnose|palette|paste-last`.
//!
//! niri ruft bei einem Kürzel nur ein Programm auf (`spawn` mit Argumentliste). Das Halten muss aber der langlebige
//! Prozess `dictate-ui` beobachten (Tastenzustand, Overlay, später die Stimme der Palette), darum schickt der kurze
//! Aufruf den Befehl als eine Zeile an `$XDG_RUNTIME_DIR/dictate/ui.sock` (`DICTATE_UI_SOCKET` überschreibt) und
//! wartet auf `ok`. Läuft `dictate-ui` nicht, geht nur `cancel` direkt an den Daemon (eine Aufnahme muss sich immer
//! abbrechen lassen); `hold` und `toggle` melden den Fehler (ohne Oberfläche käme der Text nirgends an).
//!
//! `actions` (Mod+I) öffnet bzw. schließt das Panel der Textaktionen; das zweite Mod+I kommt so als Befehl, nicht als
//! Taste im Panel. `diagnose` (Mod+Shift+I, Kürzel ab Block W4-C) öffnet bzw. schließt das Diagnose-Panel; ein offenes
//! Panel jeder Quelle schließt es nur (ein Panel zur Zeit). `palette` (Mod+Alt+Space, W5) öffnet bzw. schließt die
//! Befehlspalette, ebenso nach der Regel „ein Panel zur Zeit“. `paste-last` (Mod+Alt+E, `PLAN-features.md` F1) gibt das
//! letzte Diktat noch einmal aus ([`crate::ui::last_text`]).
//!
//! Zeilen: Anfrage `hold`, `toggle`, `cancel`, `actions`, `diagnose`, `palette` oder `paste-last`; Antwort `ok` oder `error <text>`.
//! A first line that is a JSON object belongs to the panel session of a panel program (block 9c-2b): its wire types are
//! `dictate_socket::panel`, its contract is `docs/interfaces/actions.md`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Frist für Verbindung, Schreiben und Antwort (die Oberfläche antwortet sofort, bevor sie den Befehl ausführt)
pub const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiCmd {
    Hold,
    Toggle,
    Cancel,
    /// Panel der Textaktionen öffnen oder schließen
    Actions,
    /// Diagnose-Panel öffnen oder schließen
    Diagnose,
    /// Befehlspalette öffnen oder schließen
    Palette,
    /// Letztes Diktat noch einmal ausgeben
    PasteLast,
}

impl UiCmd {
    pub fn name(self) -> &'static str {
        match self {
            UiCmd::Hold => "hold",
            UiCmd::Toggle => "toggle",
            UiCmd::Cancel => "cancel",
            UiCmd::Actions => "actions",
            UiCmd::Diagnose => "diagnose",
            UiCmd::Palette => "palette",
            UiCmd::PasteLast => "paste-last",
        }
    }

    pub fn parse(line: &str) -> Option<UiCmd> {
        Some(match line.trim() {
            "hold" => UiCmd::Hold,
            "toggle" => UiCmd::Toggle,
            "cancel" => UiCmd::Cancel,
            "actions" => UiCmd::Actions,
            "diagnose" => UiCmd::Diagnose,
            "palette" => UiCmd::Palette,
            "paste-last" => UiCmd::PasteLast,
            _ => return None,
        })
    }
}

/// `$DICTATE_UI_SOCKET`, else `$XDG_RUNTIME_DIR/dictate/ui.sock` (next to the daemon's socket); without either an error
/// ([`crate::peer::NO_RUNTIME_DIR`]), never `/tmp`.
pub fn socket_path() -> Result<PathBuf, String> {
    crate::peer::socket_path_from("DICTATE_UI_SOCKET", std::env::var_os("DICTATE_UI_SOCKET"), std::env::var_os("XDG_RUNTIME_DIR"), "ui.sock")
}

/// Ergebnis von [`send`]
#[derive(Debug, PartialEq, Eq)]
pub enum Sent {
    Ok,
    /// Die Oberfläche hat abgelehnt (Text der Antwort)
    Refused(String),
    /// Keine Oberfläche erreichbar (Socket fehlt oder lehnt ab)
    NotRunning,
}

/// Befehl an die laufende Oberfläche
pub fn send(sock: &Path, cmd: UiCmd) -> std::io::Result<Sent> {
    send_as(sock, cmd, crate::peer::own_uid())
}

/// [`send`], only to a process that runs as `uid` (the uid check of [`crate::peer::connect_as`]; tests pass another uid)
pub fn send_as(sock: &Path, cmd: UiCmd, uid: u32) -> std::io::Result<Sent> {
    let s = match crate::peer::connect_as(sock, uid) {
        Ok(s) => s,
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) => return Ok(Sent::NotRunning),
        Err(e) => return Err(e),
    };
    s.set_read_timeout(Some(TIMEOUT))?;
    s.set_write_timeout(Some(TIMEOUT))?;
    exchange(s, cmd)
}

/// One command and its reply on a connected stream. A server of another user refuses at once, without reading, and
/// closes: the refusal is then already waiting for us when our write fails with `BrokenPipe` (the server closed first)
/// or `ConnectionReset`. Such a write error is not reported before the reply was read, so the user sees "refused" and
/// not "Broken pipe". Without a reply the write error stays the result; any other error ends the exchange at once.
fn exchange(mut s: UnixStream, cmd: UiCmd) -> std::io::Result<Sent> {
    use std::io::ErrorKind::{BrokenPipe, ConnectionReset};
    let write_error = match writeln!(s, "{}", cmd.name()) {
        Ok(()) => None,
        Err(e) if matches!(e.kind(), BrokenPipe | ConnectionReset) => Some(e),
        Err(e) => return Err(e),
    };
    let mut line = String::new();
    let read = BufReader::new(s).read_line(&mut line);
    match write_error {
        None => {
            read?;
        }
        Some(e) if !matches!(read, Ok(n) if n > 0) => return Err(e),
        Some(_) => {}
    }
    Ok(match line.trim() {
        "ok" => Sent::Ok,
        "" => Sent::Refused("no reply".into()),
        other => Sent::Refused(other.strip_prefix("error ").unwrap_or(other).to_string()),
    })
}

/// Exit status and diagnostics shared by both hotkey entry points.
pub fn client(cmd: UiCmd, cancel_direct: impl FnOnce() -> std::process::ExitCode) -> std::process::ExitCode {
    use std::process::ExitCode;

    let path = match socket_path() {
        Ok(p) => p,
        // straight to the daemon, which names its own missing variable if it cannot be reached either (one message)
        Err(_) if cmd == UiCmd::Cancel => return cancel_direct(),
        Err(e) => {
            eprintln!("dictate-ui: {e}");
            return ExitCode::from(2);
        }
    };
    match send(&path, cmd) {
        Ok(Sent::Ok) => ExitCode::SUCCESS,
        Ok(Sent::Refused(e)) => {
            eprintln!("dictate-ui: {e}");
            ExitCode::from(1)
        }
        Ok(Sent::NotRunning) if cmd == UiCmd::Cancel => cancel_direct(),
        Ok(Sent::NotRunning) => {
            eprintln!("dictate-ui: not running (no socket at {})", path.display());
            ExitCode::from(2)
        }
        Err(e) => {
            eprintln!("dictate-ui: {e}");
            ExitCode::from(1)
        }
    }
}

/// Antwortzeile des Servers auf eine Anfragezeile (ohne Zeilenende); `None` bei unbekanntem Befehl
pub fn answer(line: &str) -> (Option<UiCmd>, String) {
    match UiCmd::parse(line) {
        Some(c) => (Some(c), "ok".into()),
        None => (None, "error unknown command (expected hold, toggle, cancel, actions, diagnose, palette or paste-last)".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::os::unix::net::UnixListener;

    #[test]
    fn names_roundtrip() {
        for c in [UiCmd::Hold, UiCmd::Toggle, UiCmd::Cancel, UiCmd::Actions, UiCmd::Diagnose, UiCmd::Palette, UiCmd::PasteLast] {
            assert_eq!(UiCmd::parse(c.name()), Some(c));
            assert_eq!(UiCmd::parse(&format!(" {}\n", c.name())), Some(c));
        }
        assert_eq!(UiCmd::parse("start"), None);
        assert_eq!(answer("bogus").0, None);
        assert!(answer("bogus").1.starts_with("error "));
    }

    #[test]
    fn send_to_server_and_to_nothing() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-ctl-test-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("ui.sock");
        assert_eq!(send(&sock, UiCmd::Hold).unwrap(), Sent::NotRunning);
        let l = UnixListener::bind(&sock).unwrap();
        let t = std::thread::spawn(move || {
            let mut got = vec![];
            for _ in 0..2 {
                let (s, _) = l.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&s).read_line(&mut line).unwrap();
                let (cmd, reply) = answer(&line);
                got.push(cmd);
                writeln!(&s, "{reply}").unwrap();
            }
            got
        });
        assert_eq!(send(&sock, UiCmd::Cancel).unwrap(), Sent::Ok);
        assert_eq!(send(&sock, UiCmd::Toggle).unwrap(), Sent::Ok);
        assert_eq!(t.join().unwrap(), vec![Some(UiCmd::Cancel), Some(UiCmd::Toggle)]);
    }

    /// The hotkey client sends no command to a process of another uid (re-check of block 8): the server reads nothing.
    #[test]
    fn no_command_goes_to_a_process_of_another_user() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-ctl-other-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("ui.sock");
        let l = UnixListener::bind(&sock).unwrap();
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut got = String::new();
            std::io::Read::read_to_string(&mut s, &mut got).unwrap();
            got
        });
        let e = send_as(&sock, UiCmd::Hold, crate::peer::own_uid().wrapping_add(1)).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(t.join().unwrap(), "");
    }

    /// The server of another user writes its refusal and closes before the command is written (it never reads): the
    /// write fails with `BrokenPipe`, and the client still reports the refusal. The peer is closed before the client
    /// writes, so every run takes this path (a loaded machine reached it only by chance, as a flaky test in `dictate-ui`).
    #[test]
    fn a_refusal_that_arrives_before_the_command_is_still_reported() {
        let (client, server) = UnixStream::pair().unwrap();
        writeln!(&server, "error {}", crate::peer::REFUSED).unwrap();
        drop(server);
        assert_eq!(exchange(client, UiCmd::Hold).unwrap(), Sent::Refused(crate::peer::REFUSED.to_string()));
    }

    /// Without any reply the write error is what the user gets: no refusal is invented.
    #[test]
    fn a_server_that_closes_without_a_reply_is_a_write_error() {
        let (client, server) = UnixStream::pair().unwrap();
        drop(server);
        let e = exchange(client, UiCmd::Hold).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe);
    }

    /// A server that closes after reading the command, without a reply, is still "no reply" as before.
    #[test]
    fn a_server_that_reads_and_closes_gives_no_reply() {
        let (client, server) = UnixStream::pair().unwrap();
        let t = std::thread::spawn(move || {
            let mut line = String::new();
            BufReader::new(&server).read_line(&mut line).unwrap();
            line
        });
        assert_eq!(exchange(client, UiCmd::Toggle).unwrap(), Sent::Refused("no reply".into()));
        assert_eq!(t.join().unwrap(), "toggle\n");
    }
}
