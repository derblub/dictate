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

//! The overlay as a client of `dictate-diagnose` (block 11b): the question whether the last boot ended uncleanly
//! ([`boot_hint`]), and the end of a report ([`Clearer`]). The panel is a program of its own (`dictate-diagnose-panel`) and
//! holds the report; it deletes it at `dictate-diagnose` when it closes. The overlay does it too, because a panel that was
//! killed cannot (security review of PR 111: a lost `diag_clear` left the report in memory for up to 30 minutes).
//!
//! The same resolver and the same bounded exchange as the panels ([`dictate_socket::client`]). Nothing of a reply is logged but
//! its kind.

use crate::ui::boot_hint::Answer;
use dictate_socket::client::{self, ClientErr, Endpoint, SocketErr};
use dictate_socket::panel::wipe_value;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

/// The override variable of the program's socket (as for the daemon and the panel)
pub const SOCKET_ENV: &str = "DICTATE_DIAGNOSE_SOCKET";
/// The socket of the program in `$XDG_RUNTIME_DIR`
pub const SOCKET_NAME: &str = "dictate-diagnose.sock";
/// Longest wait for the answer to `diag_boot_hint`: the program reads the journal of the last boot (as a collection)
const BOOT_WAIT: Duration = Duration::from_secs(40);
/// One attempt of the clear; the program only takes a lock for it
const CLEAR_WAIT: Duration = Duration::from_secs(3);
/// First and longest pause between two attempts
const PAUSE: (Duration, Duration) = (Duration::from_millis(200), Duration::from_secs(15));
/// How long the clear is repeated: after 30 minutes the program has deleted the report itself (`SESSION_TTL`)
const CLEAR_FOR: Duration = Duration::from_secs(31 * 60);

pub type Target = Arc<Result<Endpoint, SocketErr>>;

/// Where the program is, from the environment of the overlay
pub fn endpoint() -> Target {
    Arc::new(Endpoint::from_env(SOCKET_ENV, SOCKET_NAME))
}

/// One request without private data; the reply only as long as `then` looks at it
fn ask<T>(ep: &Endpoint, cmd: &str, wait: Duration, then: impl FnOnce(&Value) -> T) -> Result<T, ClientErr> {
    let mut req = json!({"cmd": cmd});
    ep.name_config(&mut req);
    let mut v = client::exchange_as(ep.socket.path(), &req, wait, None, dictate_socket::own_uid(), None)?;
    let out = then(&v);
    wipe_value(&mut v);
    Ok(out)
}

/// `diag_boot_hint` (`ui::boot_hint`), blocking (on a helper thread). The reply carries only `show` and `reason`
pub fn boot_hint(ep: &Target) -> Answer {
    let Ok(ep) = ep.as_ref() else { return Answer::No };
    match ask(ep, "diag_boot_hint", BOOT_WAIT, |v| if v["ok"] == true { Answer::from_reply(v) } else { Answer::No }) {
        Ok(a) => a,
        // the program is not there, or it was restarted during the question: asked again later
        Err(ClientErr::Missing | ClientErr::NotRunning) => Answer::NotRunning,
        Err(ClientErr::Other(m)) if m == client::NO_REPLY => Answer::NotRunning,
        Err(e) => {
            info!("boot hint: {}", if e == ClientErr::NoAnswer { "no answer in time" } else { "no usable answer" });
            Answer::No
        }
    }
}

/// How one attempt of the clear ended
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cleared {
    Yes,
    /// No program behind the socket, so no report either
    NoProgram,
    Again,
}

fn clear_once(ep: &Target) -> Cleared {
    let Ok(ep) = ep.as_ref() else { return Cleared::NoProgram };
    match ask(ep, "diag_clear", CLEAR_WAIT, |v| v["ok"] == true) {
        Ok(true) => Cleared::Yes,
        Err(ClientErr::Missing | ClientErr::NotRunning) => Cleared::NoProgram,
        Ok(false) | Err(_) => Cleared::Again,
    }
}

/// Deletes the report, repeated on a thread of its own until the program confirms it. Only the newest order repeats
pub struct Clearer {
    ep: Target,
    /// Counts the orders and the stops: a thread whose number is old ends
    order: Arc<AtomicU64>,
    /// An order is not confirmed yet
    open: Arc<AtomicBool>,
}

impl Clearer {
    pub fn new(ep: Target) -> Clearer {
        Clearer { ep, order: Arc::default(), open: Arc::default() }
    }

    pub fn endpoint(&self) -> Target {
        self.ep.clone()
    }

    /// Delete whatever report there is
    pub fn clear(&self) {
        let mine = self.order.fetch_add(1, Ordering::SeqCst) + 1;
        self.open.store(true, Ordering::SeqCst);
        let (ep, order, open) = (self.ep.clone(), self.order.clone(), self.open.clone());
        let spawned = std::thread::Builder::new().name("diag-clear".into()).spawn(move || {
            let current = || order.load(Ordering::SeqCst) == mine;
            if repeat(Instant::now() + CLEAR_FOR, &current, &mut || clear_once(&ep)) && current() {
                open.store(false, Ordering::SeqCst);
            }
        });
        if let Err(e) = spawned {
            warn!("diag clear: cannot start the thread: {e}");
        }
    }

    /// End a repetition that still runs (a new panel of the diagnosis has opened)
    pub fn stop(&self) {
        self.order.fetch_add(1, Ordering::SeqCst);
        self.open.store(false, Ordering::SeqCst);
    }

    /// The end of the overlay: one last attempt on this thread, if a panel is open or an order is not confirmed
    pub fn at_exit(&self, diagnosing: bool) {
        if (diagnosing || self.open.load(Ordering::SeqCst)) && clear_once(&self.ep) == Cleared::Again {
            warn!("diag clear on exit: not confirmed");
        }
    }
}

/// `once` until it is done, `end` has passed or the order is not `current` any more; is the report gone?
fn repeat(end: Instant, current: &dyn Fn() -> bool, once: &mut dyn FnMut() -> Cleared) -> bool {
    let mut pause = PAUSE.0;
    while current() {
        match once() {
            Cleared::Yes => {
                debug!("diag clear: ok");
                return true;
            }
            Cleared::NoProgram => return true,
            Cleared::Again if Instant::now() + pause >= end => break,
            Cleared::Again => std::thread::sleep(pause),
        }
        pause = (pause * 2).min(PAUSE.1);
    }
    if current() {
        warn!("diag clear: not confirmed");
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::Path;
    use std::sync::mpsc;

    fn target(sock: &Path) -> Target {
        Arc::new(Endpoint::resolve(Some(sock.into()), None, SOCKET_NAME, None, None))
    }

    /// A program that answers one connection after the other from the list (`None`: it hangs up) and reports the requests
    fn fake(sock: &Path, replies: Vec<Option<Value>>) -> mpsc::Receiver<Value> {
        let l = UnixListener::bind(sock).unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for r in replies {
                let (mut s, _) = l.accept().unwrap();
                let mut line = String::new();
                BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
                let _ = tx.send(serde_json::from_str(&line).unwrap());
                if let Some(r) = r {
                    writeln!(s, "{r}").unwrap();
                }
            }
        });
        rx
    }

    fn next(rx: &mpsc::Receiver<Value>) -> Value {
        rx.recv_timeout(Duration::from_secs(5)).expect("the program saw nothing")
    }

    #[test]
    fn the_boot_hint_asks_the_program_and_names_a_missing_one() {
        let dir = TestDir::new("diagnose-hint");
        let sock = dir.path().join("d.sock");
        let seen = fake(&sock, vec![Some(json!({"ok": true, "show": true, "reason": "unclean"})), Some(json!({"ok": false, "error": "off"})), None]);
        assert_eq!([boot_hint(&target(&sock)), boot_hint(&target(&sock)), boot_hint(&target(&sock))], [Answer::Show, Answer::No, Answer::NotRunning]);
        assert_eq!(next(&seen), json!({"cmd": "diag_boot_hint"}));
        assert_eq!(boot_hint(&target(&dir.path().join("none"))), Answer::NotRunning);
        assert_eq!(boot_hint(&Arc::new(Err(SocketErr::RelativeOverride))), Answer::No);
    }

    #[test]
    fn a_clear_is_repeated_until_it_is_confirmed() {
        let dir = TestDir::new("diagnose-clear");
        let sock = dir.path().join("d.sock");
        let seen = fake(&sock, vec![None, Some(json!({"ok": false, "error": "busy"})), Some(json!({"ok": true}))]);
        let c = Clearer::new(target(&sock));
        c.clear();
        for _ in 0..3 {
            assert_eq!(next(&seen), json!({"cmd": "diag_clear"}), "whatever session there is");
        }
        let t = Instant::now();
        while c.open.load(Ordering::SeqCst) {
            assert!(t.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(seen.recv_timeout(Duration::from_millis(500)).is_err(), "nothing after the confirmation");
    }

    #[test]
    fn a_new_panel_stops_the_repetition_and_an_exit_tries_once_more() {
        let dir = TestDir::new("diagnose-stop");
        let sock = dir.path().join("d.sock");
        let seen = fake(&sock, vec![None, Some(json!({"ok": true}))]);
        let c = Clearer::new(target(&sock));
        c.clear();
        next(&seen);
        c.stop();
        assert!(seen.recv_timeout(Duration::from_millis(500)).is_err(), "the order was stopped");
        c.at_exit(false);
        assert!(seen.try_recv().is_err(), "nothing is open");
        c.at_exit(true);
        assert_eq!(next(&seen), json!({"cmd": "diag_clear"}));
    }

    #[test]
    fn the_repetition_ends_without_a_program_and_at_its_end() {
        let mut n = 0;
        assert!(repeat(Instant::now() + CLEAR_FOR, &|| true, &mut || {
            n += 1;
            Cleared::NoProgram
        }));
        assert_eq!(n, 1);
        let t = Instant::now();
        assert!(!repeat(t + Duration::from_millis(500), &|| true, &mut || Cleared::Again));
        assert!(t.elapsed() < Duration::from_millis(700), "{:?}", t.elapsed());
    }
}
