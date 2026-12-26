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

//! Medien pausieren, solange aufgenommen wird (F2, `PLAN-features.md`): der Session-Bus (MPRIS) über gio. Entschieden
//! wird in `ui::media` (rein, getestet); hier laufen nur die Aufrufe, alle asynchron im Hauptthread (Kontext von GTK) mit
//! knapper Frist je Aufruf ([`CALL_MS`]) und einer Gesamtfrist je Auftrag ([`DEADLINE`]): ein Player, der nicht
//! antwortet, hält weder das Diktat noch `dictate-ui` auf. Ihre Ergebnisse gehen als [`MediaMsg`] an den Hauptthread.
//!
//! **Was gelesen und gerufen wird:** `org.freedesktop.DBus.ListNames`/`GetNameOwner`, `Properties.Get(PlaybackStatus)` und
//! `Pause`/`Play` der Schnittstelle `org.mpris.MediaPlayer2.Player`. Nie `GetAll`, nie `Metadata`, nie ein Abo auf
//! `PropertiesChanged` der Player (beide trügen Titel und Künstler): Titel, Künstler, Namen und Zustände stehen nirgends
//! im Log, nur Zahlen. Alle Aufrufe mit `NO_AUTO_START` (nie einen Dienst starten) und an den eindeutigen Namen des
//! Besitzers, den der Automat sich merkt: ein neuer Prozess unter demselben Namen wird nie angefasst.
//!
//! **Kein Bus:** Ohne `DBUS_SESSION_BUS_ADDRESS` und ohne `$XDG_RUNTIME_DIR/bus` wird nicht verbunden (gio fiele sonst auf
//! `dbus-launch` zurück und startete ein Kind); dann tut die Funktion nichts. Kein `playerctl` als Kindprozess (Kinder erben die
//! Sandbox der Unit, `docs/systemd-hardening.md`).
//!
//! **Beenden:** SIGTERM während einer Aufnahme: [`Mpris::shutdown`] setzt nach dem Ende der Hauptschleife synchron fort
//! (höchstens [`SHUTDOWN_BUDGET`]); ein Absturz lässt die Wiedergabe pausiert (akzeptiert, README).

use crate::link::Msg;
use crate::ui::media::{Held, Media, Out, TimerKind};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tracing::{debug, info};

/// Frist je Aufruf an den Bus
const CALL_MS: i32 = 400;
/// Gesamtfrist je Auftrag (pausieren bzw. fortsetzen); was bis dahin pausiert wurde, zählt
const DEADLINE: Duration = Duration::from_millis(2500);
/// Höchstdauer des synchronen Fortsetzens beim Beenden
const SHUTDOWN_BUDGET: Duration = Duration::from_millis(1200);
/// Frist je Aufruf beim Beenden
const SHUTDOWN_CALL_MS: i32 = 300;

const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";

/// Ergebnisse an den Hauptthread
pub enum MediaMsg {
    /// Zeitgeber des Automaten
    Timer(TimerKind, u64),
    /// Pause finished or timed out. The players stay in Mpris until this message is handled.
    Paused,
    /// Auftrag „fortsetzen“ fertig
    Resumed,
}

pub struct Mpris {
    media: Media,
    tx: async_channel::Sender<Msg>,
    // Media serializes bus jobs. Quit can stop dispatch before either the job or its
    // completion message runs, so shutdown must also own the unfinished work.
    pending: Rc<RefCell<VecDeque<Held>>>,
}

impl Mpris {
    pub fn new(tx: async_channel::Sender<Msg>) -> Mpris {
        Mpris { media: Media::default(), tx, pending: Rc::default() }
    }

    /// `features.pause_media` (beim Verbinden und nach jeder Änderung der Config)
    pub fn set_enabled(&mut self, on: bool) {
        let outs = self.media.set_enabled(on);
        self.run(outs);
    }

    /// Läuft eine Aufnahme (`loading`/`listening`)? Auch die der Befehlspalette: das Mikrofon hört die Musik so oder so.
    pub fn recording(&mut self, rec: bool) {
        let outs = self.media.recording(rec);
        self.run(outs);
    }

    pub fn on(&mut self, msg: MediaMsg) {
        let outs = match msg {
            MediaMsg::Timer(kind, gen) => self.media.timer(kind, gen),
            MediaMsg::Paused => {
                let players = self.pending.take();
                if !players.is_empty() {
                    info!("media: paused {} player(s)", players.len());
                }
                self.media.paused(players.into())
            }
            MediaMsg::Resumed => {
                self.pending.borrow_mut().clear();
                self.media.resumed()
            }
        };
        self.run(outs);
    }

    fn take_for_shutdown(&mut self) -> Vec<Held> {
        let mut held = self.media.shutdown();
        for player in self.pending.take() {
            // A follow-up recording may have paused the same owner again.
            if !held.iter().any(|h| h.owner == player.owner) {
                held.push(player);
            }
        }
        held
    }

    /// `dictate-ui` endet: alles, was wir pausiert haben, synchron und knapp fortsetzen
    pub fn shutdown(&mut self) {
        let held = self.take_for_shutdown();
        if held.is_empty() {
            return;
        }
        let started = Instant::now();
        let Some(conn) = session_bus_sync() else { return };
        let mut resumed = 0;
        for h in &held {
            if started.elapsed() >= SHUTDOWN_BUDGET {
                debug!("media: shutdown budget used up");
                break;
            }
            if status_sync(&conn, &h.owner).as_deref() == Some("Paused") && call_sync(&conn, &h.owner, PLAYER_IFACE, "Play", None, "()").is_some() {
                resumed += 1;
            }
        }
        info!("media: resumed {resumed} player(s) on exit");
    }

    fn run(&self, outs: Vec<Out>) {
        for o in outs {
            match o {
                Out::Timer { kind, gen, after } => {
                    let tx = self.tx.clone();
                    glib::timeout_add_local_once(after, move || {
                        let _ = tx.send_blocking(Msg::Media(MediaMsg::Timer(kind, gen)));
                    });
                }
                Out::Pause => {
                    let tx = self.tx.clone();
                    let pending = self.pending.clone();
                    glib::spawn_future_local(async move {
                        debug!("media: pause check started");
                        if glib::future_with_timeout(DEADLINE, pause_playing(pending)).await.is_err() {
                            debug!("media: pausing hit the deadline");
                        }
                        debug!("media: pause check finished");
                        let _ = tx.send_blocking(Msg::Media(MediaMsg::Paused));
                    });
                }
                Out::Resume(players) => {
                    let tx = self.tx.clone();
                    self.pending.replace(players.into());
                    let pending = self.pending.clone();
                    glib::spawn_future_local(async move {
                        let done = Rc::new(RefCell::new(0usize));
                        if glib::future_with_timeout(DEADLINE, resume_paused(pending, done.clone())).await.is_err() {
                            debug!("media: resuming hit the deadline");
                        }
                        let n = *done.borrow();
                        if n > 0 {
                            info!("media: resumed {n} player(s)");
                        }
                        let _ = tx.send_blocking(Msg::Media(MediaMsg::Resumed));
                    });
                }
            }
        }
    }
}

/// Gibt es einen Session-Bus, den gio ohne `dbus-launch` erreicht?
pub fn bus_configured() -> bool {
    let env = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().filter(|a| !a.is_empty());
    env.is_some() || std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|d| std::path::Path::new(&d).join("bus").exists())
}

async fn session_bus() -> Option<gio::DBusConnection> {
    if !bus_configured() {
        debug!("media: no session bus configured");
        return None;
    }
    match gio::bus_get_future(gio::BusType::Session).await {
        Ok(c) => Some(c),
        Err(_) => {
            debug!("media: session bus not reachable");
            None
        }
    }
}

fn session_bus_sync() -> Option<gio::DBusConnection> {
    if !bus_configured() {
        return None;
    }
    gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()
}

/// Ein Aufruf mit Frist; Fehler und Fristablauf ergeben `None` (der Text des Fehlers kann Namen tragen, er wird nie geloggt)
async fn call(
    conn: &gio::DBusConnection,
    dest: &str,
    path: &str,
    iface: &str,
    method: &str,
    args: Option<glib::Variant>,
    reply: &str,
) -> Option<glib::Variant> {
    let ty = glib::VariantTy::new(reply).ok()?;
    conn.call_future(Some(dest), path, iface, method, args.as_ref(), Some(ty), gio::DBusCallFlags::NO_AUTO_START, CALL_MS).await.ok()
}

async fn list_players(conn: &gio::DBusConnection) -> Vec<String> {
    let Some(r) = call(conn, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "ListNames", None, "(as)").await else {
        return vec![];
    };
    let names: Vec<String> = r.child_value(0).get().unwrap_or_default();
    names.into_iter().filter(|n| n.starts_with(MPRIS_PREFIX)).collect()
}

async fn owner_of(conn: &gio::DBusConnection, name: &str) -> Option<String> {
    let r = call(conn, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetNameOwner", Some((name,).to_variant()), "(s)").await?;
    r.child_value(0).get::<String>()
}

/// `PlaybackStatus` (nur diese eine Eigenschaft, nie `GetAll`)
async fn status_of(conn: &gio::DBusConnection, owner: &str) -> Option<String> {
    let args = (PLAYER_IFACE, "PlaybackStatus").to_variant();
    let r = call(conn, owner, MPRIS_PATH, "org.freedesktop.DBus.Properties", "Get", Some(args), "(v)").await?;
    r.child_value(0).as_variant()?.get::<String>()
}

/// Die spielenden Player pausieren. Ein Player steht in `held`, **bevor** `Pause` gesendet wird: kommt die Antwort
/// zu spät oder gar nicht, ist er trotzdem vorgemerkt (fortgesetzt wird nur, was dann `Paused` meldet).
async fn pause_playing(held: Rc<RefCell<VecDeque<Held>>>) {
    let Some(conn) = session_bus().await else { return };
    for name in list_players(&conn).await {
        let Some(owner) = owner_of(&conn, &name).await else { continue };
        if status_of(&conn, &owner).await.as_deref() != Some("Playing") {
            continue;
        }
        held.borrow_mut().push_back(Held { name, owner: owner.clone() });
        call(&conn, &owner, MPRIS_PATH, PLAYER_IFACE, "Pause", None, "()").await;
    }
}

/// Die vorgemerkten Player fortsetzen, aber nur, was noch `Paused` ist (hat der User ihn zwischendurch selbst
/// gestartet, wird er nicht noch einmal gestartet; ist er weg oder neu, schlägt der Aufruf an den alten Besitzer fehl)
async fn resume_paused(players: Rc<RefCell<VecDeque<Held>>>, done: Rc<RefCell<usize>>) {
    let Some(conn) = session_bus().await else { return };
    // Drop the borrow before awaiting, but keep the owner queued until its turn is over.
    let next_owner = || players.borrow().front().map(|h| h.owner.clone());
    while let Some(owner) = next_owner() {
        if status_of(&conn, &owner).await.as_deref() == Some("Paused") && call(&conn, &owner, MPRIS_PATH, PLAYER_IFACE, "Play", None, "()").await.is_some() {
            *done.borrow_mut() += 1;
        }
        players.borrow_mut().pop_front();
    }
}

/// Beenden: synchroner Aufruf mit knapper Frist; `None` bei Fehler
fn call_sync(conn: &gio::DBusConnection, owner: &str, iface: &str, method: &str, args: Option<glib::Variant>, reply: &str) -> Option<glib::Variant> {
    let ty = glib::VariantTy::new(reply).ok()?;
    conn.call_sync(Some(owner), MPRIS_PATH, iface, method, args.as_ref(), Some(ty), gio::DBusCallFlags::NO_AUTO_START, SHUTDOWN_CALL_MS, gio::Cancellable::NONE)
        .ok()
}

fn status_sync(conn: &gio::DBusConnection, owner: &str) -> Option<String> {
    let args = (PLAYER_IFACE, "PlaybackStatus").to_variant();
    call_sync(conn, owner, "org.freedesktop.DBus.Properties", "Get", Some(args), "(v)")?.child_value(0).as_variant()?.get::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(owner: &str) -> Held {
        Held { name: "test".into(), owner: owner.into() }
    }

    #[test]
    fn shutdown_collects_previous_and_pending_pauses_once_per_owner() {
        let mut m = Mpris::new(async_channel::unbounded().0);
        m.media.recording(true);
        m.pending.borrow_mut().push_back(player(":1.1"));
        m.on(MediaMsg::Paused);
        assert!(m.pending.borrow().is_empty());
        m.pending.borrow_mut().extend([player(":1.1"), player(":1.2")]);
        assert_eq!(m.take_for_shutdown(), [player(":1.1"), player(":1.2")]);
        assert!(m.take_for_shutdown().is_empty());
    }

    #[test]
    fn shutdown_covers_resume_before_its_first_poll() {
        // Never iterate this context: the bus job must not run.
        glib::MainContext::new()
            .with_thread_default(|| {
                let mut m = Mpris::new(async_channel::unbounded().0);
                m.run(vec![Out::Resume(vec![player(":1.1")])]);
                assert_eq!(m.take_for_shutdown(), [player(":1.1")]);
            })
            .unwrap();
    }
}
