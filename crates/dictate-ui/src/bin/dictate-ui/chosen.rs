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

//! The frequency of a palette choice that went on to another panel (block 10c-2): the palette panel hands the choice
//! over (`ask`, a text action, the diagnosis) and ends; the overlay records `pal_chosen` at `dictate-palette` when that
//! other panel succeeded. The overlay is a client of the program like the panel: the same resolver, the same bounded
//! exchange ([`dictate_socket::client`]), with the configuration file named. Nothing of the choice is logged but its
//! kind.

use dictate_guard::SecretText;
use dictate_socket::client::{self, Endpoint, SocketErr};
use tracing::{debug, info, warn};

/// The override variable of the program's socket (as for the daemon and the panel)
pub const SOCKET_ENV: &str = "DICTATE_PALETTE_SOCKET";
/// The socket of the program in `$XDG_RUNTIME_DIR`
pub const SOCKET_NAME: &str = "dictate-palette.sock";

/// Records `pal_chosen` on a thread of its own: nothing waits for it, and a failure changes nothing for the user. The
/// target is wiped when the thread ends
pub fn later(intent: &'static str, target_id: SecretText) {
    std::thread::spawn(move || {
        record(Endpoint::from_env(SOCKET_ENV, SOCKET_NAME), intent, &target_id);
    });
}

/// The recording on this thread; the log gets the kind of an error, never the target
fn record(ep: Result<Endpoint, SocketErr>, intent: &str, target_id: &SecretText) {
    let r = match ep {
        Ok(ep) => client::record_chosen(&ep, intent, target_id.as_str()),
        Err(SocketErr::RelativeOverride) => Err("the override of the socket is not an absolute path"),
        Err(SocketErr::NoRuntimeDir) => Err("no runtime directory"),
    };
    match r {
        Ok(()) => debug!("palette: pal_chosen {intent} recorded"),
        Err("cannot reach dictate-palette") => warn!("palette: pal_chosen {intent}: cannot reach dictate-palette"),
        Err(why) => info!("palette: pal_chosen {intent}: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use serde_json::{json, Value};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;

    /// A fake `dictate-palette.sock`: answers `ok` to one request and reports the line it read
    fn fake(dir: &std::path::Path, reply: Value) -> (std::path::PathBuf, mpsc::Receiver<Value>) {
        let sock = dir.join("dictate-palette.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
            tx.send(serde_json::from_str(&line).unwrap()).unwrap();
            writeln!(s, "{reply}").unwrap();
        });
        (sock, rx)
    }

    fn endpoint(sock: &std::path::Path) -> Result<Endpoint, SocketErr> {
        Endpoint::resolve(Some(sock.into()), None, SOCKET_NAME, None, None)
    }

    #[test]
    fn the_choice_is_recorded_at_the_program() {
        let dir = TestDir::new("chosen-ok");
        let (sock, seen) = fake(dir.path(), json!({"ok": true}));
        record(endpoint(&sock), "ask", &SecretText::new("target-1".into()));
        let req = seen.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!((req["cmd"].as_str(), req["intent"].as_str(), req["target_id"].as_str()), (Some("pal_chosen"), Some("ask"), Some("target-1")));
        // a program that a caller named by an override reads its own configuration file: none is named
        assert!(req.get("config").is_none(), "{req}");
    }

    #[test]
    fn the_program_of_the_session_gets_the_configuration_file_named() {
        let dir = TestDir::new("chosen-config");
        let (sock, seen) = fake(dir.path(), json!({"ok": true}));
        // the socket of the session: `$XDG_RUNTIME_DIR/dictate-palette.sock`, the default configuration file under `$HOME`
        let ep = Endpoint::resolve(None, Some(dir.path().into()), SOCKET_NAME, None, Some("/home/someone".into()));
        let _ = sock;
        record(ep, "text_action", &SecretText::new("t".into()));
        let req = seen.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(req["config"], "/home/someone/.config/dictate/config.toml");
    }

    #[test]
    fn a_relative_override_is_refused_and_nothing_is_sent() {
        assert!(matches!(Endpoint::resolve(Some("palette.sock".into()), None, SOCKET_NAME, None, None), Err(SocketErr::RelativeOverride)));
        // the way of the log: a fixed text for it, never the path
        let r = std::panic::catch_unwind(|| record(Err(SocketErr::RelativeOverride), "ask", &SecretText::new("t".into())));
        assert!(r.is_ok());
    }

    #[test]
    fn a_program_that_does_not_run_changes_nothing() {
        let dir = TestDir::new("chosen-down");
        let sock = dir.path().join("dictate-palette.sock");
        record(endpoint(&sock), "ask", &SecretText::new("t".into()));
    }
}
