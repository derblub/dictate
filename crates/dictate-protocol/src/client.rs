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

//! Client-Seite des Steuer-Sockets: Verbindung und Antwortzeile (mit Zwischenzeilen vor der Antwort).
//!
//! Nur `dictate-ui` bindet diese Datei per Pfad ein (W4/W5 nutzen sie für Diagnose und Palette mit); bis W7 teilten sie
//! sich die CLI-Clients für AwesomeWM. Darum nur `protocol` und `dictate-guard` (früher `actions::store`) als Abhängigkeiten, nie `engine`,
//! `daemon`, `pipeline` oder `http` (`dictate-ui` linkt weder Whisper noch CUDA).

use crate::DELTA_KEY;
use anyhow::{Context, Result};
use dictate_guard::{wipe, SecretText};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

/// Verbindung zum Socket; `None`, wenn kein Daemon lauscht (Socket fehlt oder lehnt ab). Only to a process of this user
/// ([`crate::peer::connect`]): a socket of another user is an error, and nothing is sent to it.
pub fn connect(sock: &Path) -> Result<Option<UnixStream>> {
    connect_as(sock, crate::peer::own_uid())
}

/// [`connect`] to a process that must run as `uid` (tests pass another uid than their own to see the refusal).
pub fn connect_as(sock: &Path, uid: u32) -> Result<Option<UnixStream>> {
    match crate::peer::connect_as(sock, uid) {
        Ok(s) => Ok(Some(s)),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) => Ok(None),
        Err(e) => Err(e).with_context(|| format!("connecting to {}", sock.display())),
    }
}

/// Verbindung für eine Folge von Anfragen
pub struct Conn {
    w: UnixStream,
    r: BufReader<UnixStream>,
    /// The first reply line, read by [`Conn::send`] after its write failed because the daemon had already answered and
    /// closed (a refusal); [`Conn::reply_with`] hands it out before it reads
    early: Option<String>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        if let Some(e) = self.early.as_mut() {
            wipe(e);
        }
    }
}

/// How long [`Conn::send`] waits for the reply of a daemon that has closed the connection: it is queued already
const CLOSED_PEER_REPLY: Duration = Duration::from_secs(1);

pub enum ReadErr {
    Timeout(Duration),
    Closed,
    Other(anyhow::Error),
}

impl From<anyhow::Error> for ReadErr {
    fn from(e: anyhow::Error) -> ReadErr {
        ReadErr::Other(e)
    }
}

impl ReadErr {
    pub fn message(&self) -> String {
        match self {
            ReadErr::Timeout(d) => format!("No answer from the daemon within {} s", d.as_secs_f64().ceil() as u64),
            ReadErr::Closed => "The daemon closed the connection without a reply".into(),
            ReadErr::Other(e) => format!("{e:#}"),
        }
    }
}

/// Antwortzeile (mit `"ok"`); die rohe Zeile und die Texte des gelesenen Werts werden beim Freigeben überschrieben, sie
/// können Text enthalten
pub struct ReplyLine {
    pub line: SecretText,
    pub v: Value,
}

/// Überschreibt alle Texte in einem JSON-Wert ([`wipe`]); Schlüssel sind Namen des Protokolls und bleiben.
pub fn wipe_value(v: &mut Value) {
    match v {
        Value::String(s) => wipe(s),
        Value::Array(a) => a.iter_mut().for_each(wipe_value),
        Value::Object(m) => m.values_mut().for_each(wipe_value),
        _ => {}
    }
}

impl Drop for ReplyLine {
    fn drop(&mut self) {
        // die gelesene Antwort kann Bericht, Klartext der Platzhalter (`diag send`) oder eine Markierung enthalten (Review I5)
        wipe_value(&mut self.v);
    }
}

impl ReplyLine {
    pub fn ok(&self) -> bool {
        self.v["ok"] == true
    }
    pub fn error(&self) -> &str {
        self.v["error"].as_str().unwrap_or("command failed")
    }
}

impl Conn {
    pub fn open(sock: &Path) -> Result<Option<Conn>> {
        Conn::open_as(sock, crate::peer::own_uid())
    }

    /// [`Conn::open`] to a process that must run as `uid` ([`connect_as`]).
    pub fn open_as(sock: &Path, uid: u32) -> Result<Option<Conn>> {
        let Some(s) = connect_as(sock, uid)? else { return Ok(None) };
        s.set_write_timeout(Some(Duration::from_secs(5)))?;
        Ok(Some(Conn { r: BufReader::new(s.try_clone()?), w: s, early: None }))
    }

    /// Sends one request line. A daemon that refuses the client (another user, [`crate::peer::accept`]) writes its refusal
    /// and closes without reading, so this write can fail with `BrokenPipe` or `ConnectionReset` while the refusal is
    /// already queued: it is read here and handed out by the next [`Conn::reply`], as a normal reply. Without a reply the
    /// write error is the result; any other write error ends the exchange at once.
    pub fn send(&mut self, line: &str) -> Result<()> {
        let written = self.w.write_all(line.as_bytes()).and_then(|_| self.w.write_all(b"\n")).and_then(|_| self.w.flush());
        let write_error = crate::peer::after_write(written).context("sending to the daemon")?;
        let Some(e) = write_error else { return Ok(()) };
        self.w.set_read_timeout(Some(CLOSED_PEER_REPLY)).context("setting the read timeout")?;
        let mut raw = String::new();
        let read = self.r.read_line(&mut raw);
        if let Err(e) = crate::peer::settle_write(Some(e), read) {
            wipe(&mut raw);
            return Err(e).context("sending to the daemon");
        }
        self.early = Some(raw);
        Ok(())
    }

    /// Liest bis zur ersten Zeile mit `"ok"` (der Antwort). Davor stehende `{"delta":"…"}`-Zeilen gehen an
    /// `on_delta` (rohe Zeile, Text), andere Zeilen ohne `"ok"` werden übergangen (siehe `protocol`).
    pub fn reply(&mut self, deadline: Instant, on_delta: &mut dyn FnMut(&str, &str) -> std::io::Result<()>) -> Result<ReplyLine, ReadErr> {
        self.reply_with(deadline, &mut |raw, v| match v.get(DELTA_KEY).and_then(|d| d.as_str()) {
            Some(d) => on_delta(raw, d),
            None => Ok(()),
        })
    }

    /// Klon des Sockets: ein anderer Thread kann damit auflegen (`shutdown(Both)`), während dieser blockierend liest; der
    /// Leser bekommt dann [`ReadErr::Closed`], der Daemon sieht das Auflegen und bricht ab (Test
    /// `shutdown_on_a_clone_hangs_up_a_blocked_call` in `tests/daemon_diagnose.rs`)
    pub fn hangup_handle(&self) -> std::io::Result<UnixStream> {
        self.w.try_clone()
    }

    /// Wie [`Conn::reply`], gibt aber jede Zwischenzeile ohne `"ok"` (roh und gelesen) an `on_line` (Fortschritt der
    /// Diagnose: `{"progress":{…}}`). `on_line` darf den Wert herausnehmen; was bleibt, wird danach überschrieben wie die
    /// rohe Zeile (Zwischenzeilen tragen Parameter mit Namen).
    pub fn reply_with(&mut self, deadline: Instant, on_line: &mut dyn FnMut(&str, &mut Value) -> std::io::Result<()>) -> Result<ReplyLine, ReadErr> {
        let total = deadline.saturating_duration_since(Instant::now());
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ReadErr::Timeout(total));
            }
            self.w.set_read_timeout(Some(left)).context("setting the read timeout")?;
            let mut raw = String::new();
            let read = match self.early.take() {
                Some(early) => {
                    raw = early;
                    Ok(raw.len())
                }
                None => self.r.read_line(&mut raw),
            };
            match read {
                Ok(0) => return Err(ReadErr::Closed),
                Ok(_) => {}
                Err(e) => {
                    wipe(&mut raw);
                    return Err(match e.kind() {
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => ReadErr::Timeout(total),
                        _ => ReadErr::Other(anyhow::Error::new(e).context("reading the daemon's reply")),
                    });
                }
            }
            while raw.ends_with(['\n', '\r']) {
                raw.pop();
            }
            let line = SecretText::new(raw);
            if line.as_str().trim().is_empty() {
                continue;
            }
            let mut v: Value = serde_json::from_str(line.as_str()).map_err(|e| ReadErr::Other(anyhow::anyhow!("bad reply from daemon: {e}")))?;
            if v.get("ok").is_some() {
                return Ok(ReplyLine { line, v });
            }
            let r = on_line(line.as_str(), &mut v);
            wipe_value(&mut v);
            r.context("writing the output")?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::io::{BufRead, Read, Write};
    use std::os::unix::net::UnixListener;

    /// The shared client of the overlay (events, panels, `cancel_direct`) sends nothing to a process of another uid (review
    /// of block 9a, S1): with another uid than the one of the listener, both entries fail and the listener reads end of
    /// file and nothing else.
    #[test]
    fn the_shared_client_sends_nothing_to_a_process_of_another_user() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-client-other-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("control.sock");
        let l = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            (0..2)
                .map(|_| {
                    let (mut s, _) = l.accept().unwrap();
                    let mut got = Vec::new();
                    s.read_to_end(&mut got).unwrap();
                    got
                })
                .collect::<Vec<_>>()
        });
        let other = crate::peer::own_uid().wrapping_add(1);
        let e = connect_as(&sock, other).unwrap_err();
        assert!(format!("{e:#}").contains(crate::peer::OTHER_USER), "{e:#}");
        let e = Conn::open_as(&sock, other).err().expect("refused");
        assert!(format!("{e:#}").contains(crate::peer::OTHER_USER), "{e:#}");
        assert!(server.join().unwrap().iter().all(Vec::is_empty), "nothing may reach a process of another user");
        // the own uid: connected
        let l = std::thread::spawn({
            let _ = std::fs::remove_file(&sock);
            let l = UnixListener::bind(&sock).unwrap();
            move || drop(l.accept().unwrap())
        });
        assert!(connect(&sock).unwrap().is_some());
        l.join().unwrap();
    }

    fn conn_of(s: UnixStream) -> Conn {
        Conn { r: BufReader::new(s.try_clone().unwrap()), w: s, early: None }
    }

    fn reply_of(c: &mut Conn) -> Result<ReplyLine, ReadErr> {
        c.reply(Instant::now() + Duration::from_secs(5), &mut |_, _| Ok(()))
    }

    /// The daemon of another user writes its refusal and closes before the request is written (it never reads): the
    /// write fails with `BrokenPipe`, and the client still gets the refusal as its reply. The peer is closed before the
    /// client writes, so every run takes this path (a loaded machine reached it only by chance).
    #[test]
    fn a_refusal_that_arrives_before_the_request_is_still_replied() {
        let (client, server) = UnixStream::pair().unwrap();
        writeln!(&server, "{}", serde_json::json!({"ok": false, "error": crate::peer::REFUSED})).unwrap();
        drop(server);
        let mut c = conn_of(client);
        c.send(r#"{"cmd":"status"}"#).unwrap();
        let r = reply_of(&mut c).ok().expect("the refusal");
        assert!(!r.ok());
        assert_eq!(r.error(), crate::peer::REFUSED);
    }

    /// Without any reply the write error is what the caller gets: no refusal is invented.
    #[test]
    fn a_daemon_that_closes_without_a_reply_is_a_write_error() {
        let (client, server) = UnixStream::pair().unwrap();
        drop(server);
        let mut c = conn_of(client);
        let e = c.send(r#"{"cmd":"status"}"#).unwrap_err();
        let io = e.downcast_ref::<std::io::Error>().expect("the write error");
        assert_eq!(io.kind(), std::io::ErrorKind::BrokenPipe, "{e:#}");
        assert!(format!("{e:#}").contains("sending to the daemon"), "{e:#}");
    }

    /// A daemon that closes after reading the request, without a reply, is still "closed without a reply" as before.
    #[test]
    fn a_daemon_that_reads_and_closes_gives_no_reply() {
        let (client, server) = UnixStream::pair().unwrap();
        let t = std::thread::spawn(move || {
            let mut line = String::new();
            BufReader::new(&server).read_line(&mut line).unwrap();
            line
        });
        let mut c = conn_of(client);
        c.send(r#"{"cmd":"status"}"#).unwrap();
        assert_eq!(t.join().unwrap(), "{\"cmd\":\"status\"}\n");
        assert!(matches!(reply_of(&mut c), Err(ReadErr::Closed)));
    }
}
