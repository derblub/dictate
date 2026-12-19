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

//! The socket of `dictate-text`: JSON lines (`docs/interfaces/text.md`), one reply line per request, several requests per
//! connection one after the other. The socket, the uid check, the limits and the line reader are the shared server of
//! the tools ([`dictate_socket::server`], plan block 9): only the user who runs the program may connect, one of another
//! uid gets [`REFUSED`] and is closed. A request is handled here on the thread of its connection; if the client hangs up
//! during a provider call, the call is cancelled (the cancel flag of `dictate-ai`), as dictation cancels a session. A
//! rewrite ends at the AI timeout of the call, for all its attempts together.

use dictate_ai::{AiError, CancelFlag};
use dictate_socket::server::{err, Handler, Service};
pub use dictate_socket::server::{IDLE, MAX_CONNECTIONS, MAX_LINE};
use serde_json::{json, Value};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, info};

/// Name of the program in messages, thread names and the socket unit (`dictate-text.socket`).
pub const NAME: &str = "dictate-text";
/// Fixed answer to a connection of another user.
pub const REFUSED: &str = "refused: dictate-text serves only the user who runs it";
/// Fixed answer to a request that names another configuration file than the one this program reads (field `config`).
pub const OTHER_CONFIG: &str = "refused: dictate-text reads another configuration file than the request names";
/// Fixed answer when [`MAX_CONNECTIONS`] are open.
pub const BUSY: &str = "busy: dictate-text serves too many connections";

/// The same path, or two paths of the same existing file; a path that cannot be resolved here is another file.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// What the server needs besides the socket.
#[derive(Debug, Clone)]
pub struct Options {
    /// Configuration file of dictation; `[ai]` is read from it for every request
    pub config: PathBuf,
    /// The only uid that may connect (the uid of the process)
    pub owner: u32,
}

impl Options {
    /// The file `config` and the uid of this process.
    pub fn new(config: PathBuf) -> Options {
        Options { config, owner: dictate_socket::own_uid() }
    }

    fn service(&self) -> Service {
        Service { name: NAME, owner: self.owner, refused: REFUSED, busy: BUSY }
    }
}

impl Handler for Options {
    fn handle(&self, line: &[u8], peer: &dyn Fn() -> Option<UnixStream>) -> Option<Value> {
        handle(line, self, peer)
    }
}

/// Binds `path` without socket activation ([`dictate_socket::server::bind`]: a private directory, a lock file, mode 0600
/// from the start, only a stale socket replaced).
pub fn bind(path: &Path) -> std::io::Result<(UnixListener, std::fs::File)> {
    dictate_socket::server::bind(path, NAME)
}

/// The listening socket of `dictate-text.socket`, `Ok(None)` without socket activation
/// ([`dictate_socket::server::activated`]).
pub fn activated() -> Result<Option<UnixListener>, String> {
    dictate_socket::server::activated(NAME)
}

/// Serves `listener` until `stop` is set ([`dictate_socket::server::serve`]).
pub fn serve(listener: UnixListener, opts: Options, stop: Arc<AtomicBool>) {
    let service = opts.service();
    dictate_socket::server::serve(listener, service, Arc::new(opts), stop)
}

/// A server on its own thread, for the tests of both sides: stops and removes its socket when dropped.
pub struct Running(dictate_socket::server::Running);

impl Running {
    /// Binds `path` ([`bind`]) and serves with `opts` until dropped.
    pub fn start(path: &Path, opts: Options) -> std::io::Result<Running> {
        let service = opts.service();
        dictate_socket::server::Running::start(path, service, opts).map(Running)
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

/// Takes the string field `key` out of `v` (so that it can be wiped after use).
fn take_str(v: &mut Value, key: &str) -> Option<String> {
    match v.get_mut(key).map(Value::take) {
        Some(Value::String(s)) => Some(s),
        _ => None,
    }
}

/// Answer to one request line, `None` if the provider call was cancelled because the client hung up. `peer` gives a
/// copy of the connection for the hang-up watch.
pub fn handle(line: &[u8], opts: &Options, peer: &dyn Fn() -> Option<UnixStream>) -> Option<Value> {
    // the parse error of serde_json names line and column, never the text
    let mut req: Value = match serde_json::from_slice(line) {
        Ok(v @ Value::Object(_)) => v,
        Ok(_) => return Some(err("a request is a JSON object")),
        Err(e) => return Some(err(format!("invalid request ({:?} error at column {})", e.classify(), e.column()))),
    };
    let cmd = req.get("cmd").and_then(Value::as_str).unwrap_or_default().to_string();
    // The caller names the configuration file it uses: if this program reads another one, nothing goes to a provider (the
    // two sides compute the default file from their own environment; re-check of block 8, R3)
    if let Some(named) = req.get("config") {
        if !named.as_str().is_some_and(|n| same_file(Path::new(n), &opts.config)) {
            if let Some(t) = req.get_mut("text").and_then(|t| match t {
                Value::String(s) => Some(s),
                _ => None,
            }) {
                dictate_guard::wipe(t);
            }
            debug!(target: "dictate_text", "refused: the request names another configuration file");
            return Some(json!({"ok": false, "error": OTHER_CONFIG, "other_config": true}));
        }
    }
    let reply = match cmd.as_str() {
        "rewrite" | "ai_test" => {
            let mode = take_str(&mut req, "mode");
            let mut text = take_str(&mut req, "text");
            let r = match (mode, text.as_deref()) {
                (Some(mode), Some(t)) => rewrite(&cmd, &mode, t, opts, peer),
                _ => Some(err(format!("{cmd} needs the string fields mode and text"))),
            };
            if let Some(t) = text.as_mut() {
                dictate_guard::wipe(t);
            }
            r
        }
        "ai_models" => Some(match crate::config::load(&opts.config) {
            Err(e) => err(format!("configuration: {e}")),
            Ok(cfg) => match dictate_ai::list_models(&cfg) {
                Ok((list, failure)) => {
                    let models: Vec<Value> = list.into_iter().map(|n| json!({"name": n})).collect();
                    let mut v = json!({"ok": true, "models": models});
                    if let Some(e) = failure {
                        v["note"] = json!(format!("static list ({e})"));
                    }
                    v
                }
                Err(e) => err(e.to_string()),
            },
        }),
        "" => Some(err("missing field cmd")),
        _ => Some(err("unknown request")),
    };
    // only the names this program knows: a client could put anything into `cmd`
    let known = ["rewrite", "ai_test", "ai_models"].into_iter().find(|k| *k == cmd).unwrap_or("other request");
    debug!(target: "dictate_text", "{known} done");
    reply
}

/// `rewrite` (the final text of a dictation session) and `ai_test` (the test of the settings window): the same call as
/// before the split (`rewrite_with`), with the error text each caller showed: the event text without server text for
/// `rewrite`, the full text for the settings window. The AI timeout of the call ([`dictate_ai::call_timeout_ms`]) is one
/// deadline for all attempts together (a retry after a refused parameter included), so the answer comes before dictation
/// stops waiting (review of block 8, N5).
fn rewrite(cmd: &str, mode: &str, text: &str, opts: &Options, peer: &dyn Fn() -> Option<UnixStream>) -> Option<Value> {
    let cfg = match crate::config::load(&opts.config) {
        Ok(c) => c,
        Err(e) if cmd == "rewrite" => return Some(err(format!("AI error: configuration: {e}"))),
        Err(e) => return Some(err(format!("configuration: {e}"))),
    };
    let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
    let timeout_ms = dictate_ai::call_timeout_ms(&cfg, mode);
    let started = Instant::now();
    let watch = Watch::start(peer(), cancel.clone(), started + Duration::from_millis(timeout_ms));
    let r = dictate_ai::rewrite_with(&cfg, mode, text, Some(&cancel));
    let r = match r {
        Err(AiError::Cancelled) if watch.as_ref().is_some_and(Watch::timed_out) => Err(AiError::Timeout(timeout_ms)),
        other => other,
    };
    drop(watch);
    debug!(target: "dictate_text", "{cmd}: {} chars in, {} ms", text.chars().count(), started.elapsed().as_millis());
    match r {
        Ok(t) => Some(json!({"ok": true, "text": t})),
        Err(AiError::Cancelled) => {
            info!("{cmd} cancelled, the client hung up");
            None
        }
        Err(e) if cmd == "rewrite" => Some(err(e.event_message())),
        Err(e) => Some(err(e.to_string())),
    }
}

/// Sets the cancel flag while a call runs when the client closes the connection (as the daemon does for `pal_ask`) or
/// when the deadline of the call passes (then [`Watch::timed_out`] is true).
struct Watch {
    done: Arc<AtomicBool>,
    timed_out: Arc<AtomicBool>,
}

impl Watch {
    fn start(stream: Option<UnixStream>, cancel: CancelFlag, deadline: Instant) -> Option<Watch> {
        let (done, timed_out) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (d, t) = (done.clone(), timed_out.clone());
        std::thread::Builder::new().name("dictate-text-watch".into()).spawn(move || watch(stream, &cancel, &d, deadline, &t)).ok()?;
        Some(Watch { done, timed_out })
    }

    fn timed_out(&self) -> bool {
        self.timed_out.load(Ordering::Relaxed)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
    }
}

fn watch(mut stream: Option<UnixStream>, cancel: &CancelFlag, done: &AtomicBool, deadline: Instant, timed_out: &AtomicBool) {
    while !done.load(Ordering::Relaxed) && !cancel.load(Ordering::Relaxed) {
        if Instant::now() >= deadline {
            timed_out.store(true, Ordering::Relaxed);
            cancel.store(true, Ordering::Relaxed);
            return;
        }
        let Some(s) = stream.as_ref() else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        // Without `events`, poll reports only POLLHUP, POLLERR and POLLNVAL: data the client sends early does not wake it,
        // and a closed AF_UNIX connection sets POLLHUP even with unread data.
        let mut p = libc::pollfd { fd: s.as_raw_fd(), events: 0, revents: 0 };
        // SAFETY: a valid pollfd; the connection lives as long as this thread
        let n = unsafe { libc::poll(&mut p, 1, 50) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                stream = None;
            }
            continue;
        }
        if n == 0 {
            continue;
        }
        if p.revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            cancel.store(true, Ordering::Relaxed);
            return;
        }
        // anything else (POLLNVAL): no hang-up to watch any more, the deadline still holds
        stream = None;
    }
}

#[cfg(test)]
mod tests;
