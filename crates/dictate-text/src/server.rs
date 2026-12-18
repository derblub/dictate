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
//! connection one after the other. Only the user who runs the program may connect: the socket has mode 0600 and every
//! connection is checked with `SO_PEERCRED`; one of another uid gets a fixed error and is closed. A request is handled
//! on the thread of its connection; if the client hangs up during a provider call, the call is cancelled (the cancel flag
//! of `dictate-ai`), as dictation cancels a session. A rewrite ends at the AI timeout of the call, for all its attempts
//! together.
//!
//! Limits (review of block 8, N4): at most [`MAX_CONNECTIONS`] connections at a time, one deadline ([`IDLE`]) for each
//! whole request line however its bytes arrive, a write timeout for each reply.

use dictate_ai::{AiError, CancelFlag};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

/// Longest request line in bytes (the newline not counted). A dictation session gives far less; a longer line is refused.
pub const MAX_LINE: usize = 1 << 20;
/// Time for each request line, from the moment the server waits for it until its newline; then the connection is closed.
pub const IDLE: Duration = Duration::from_secs(120);
/// Longest wait for the client to take a reply line.
const WRITE: Duration = Duration::from_secs(10);
/// Connections served at the same time; one more gets [`BUSY`] and is closed.
pub const MAX_CONNECTIONS: usize = 16;

/// Fixed answer to a connection of another user.
pub const REFUSED: &str = "refused: dictate-text serves only the user who runs it";
/// Fixed answer to a request that names another configuration file than the one this program reads (field `config`).
pub const OTHER_CONFIG: &str = "refused: dictate-text reads another configuration file than the request names";

/// The same path, or two paths of the same existing file; a path that cannot be resolved here is another file.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// Fixed answer when [`MAX_CONNECTIONS`] are open.
pub const BUSY: &str = "busy: dictate-text serves too many connections";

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
        // SAFETY: getuid has no preconditions
        Options { config, owner: unsafe { libc::getuid() } }
    }
}

/// Binds `path` without socket activation: a lock file next to it (`<path>.lock`, held as long as the returned file lives)
/// makes the program single, and the socket has mode 0600 from the start ([`bind_0600`]). Under the lock a stale socket
/// is replaced, but never a socket that someone listens on (the one of `dictate-text.socket`, whose instance holds no
/// lock) and never anything that is not a socket (review of block 8, N2 and N3).
pub fn bind(path: &Path) -> std::io::Result<(UnixListener, std::fs::File)> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut lock_path = path.as_os_str().to_owned();
    lock_path.push(".lock");
    let lock =
        std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW).open(&lock_path)?;
    // SAFETY: a valid descriptor of the file just opened
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(std::io::Error::other(format!("another dictate-text is running (lock {})", PathBuf::from(lock_path).display())));
    }
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_socket() => {
            // connecting to the socket of dictate-text.socket starts its service once; that one serves an empty connection
            if UnixStream::connect(path).is_ok() {
                return Err(std::io::Error::other(format!(
                    "{} is served already (by dictate-text.socket?); stop that first or pass another --socket",
                    path.display()
                )));
            }
            std::fs::remove_file(path)?;
            debug!("replaced a stale socket {}", path.display());
        }
        Ok(_) => return Err(std::io::Error::other(format!("{} exists and is not a socket; it is not removed", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let listener = bind_0600(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok((listener, lock))
}

/// A listening socket at `path` that has mode 0600 from the moment it exists (review of block 8, N1): the mode is set on
/// the socket before `bind`, and Linux creates the file with that mode less the umask. A umask of 0177 around `bind` would
/// do the same, but the umask belongs to the whole process and would change the files that other threads create meanwhile
/// (the tests run the server inside other programs).
fn bind_0600(path: &Path) -> std::io::Result<UnixListener> {
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: sockaddr_un is plain data; all zero is a valid value
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.is_empty() || bytes.len() >= addr.sun_path.len() || bytes.contains(&0) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "the socket path is empty or too long"));
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (d, s) in addr.sun_path.iter_mut().zip(bytes) {
        *d = *s as libc::c_char;
    }
    let len = (std::mem::size_of::<libc::sa_family_t>() + bytes.len() + 1) as libc::socklen_t;
    // SAFETY: socket has no preconditions; a non-negative result is a new descriptor that nothing else owns
    let raw = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `raw` is the descriptor just created
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: a valid descriptor, and `addr`/`len` describe a valid sockaddr_un with a NUL-terminated path
    let ok = unsafe {
        libc::fchmod(fd.as_raw_fd(), 0o600) == 0 && libc::bind(fd.as_raw_fd(), (&raw const addr).cast(), len) == 0 && libc::listen(fd.as_raw_fd(), 128) == 0
    };
    if !ok {
        return Err(std::io::Error::last_os_error());
    }
    Ok(UnixListener::from(fd))
}

/// The listening socket that systemd passed (`dictate-text.socket`, `LISTEN_PID`/`LISTEN_FDS`, descriptor 3): `Ok(None)`
/// without socket activation (no `LISTEN_PID` of this process). Passed sockets that are not exactly one listening Unix
/// socket are an error: binding the path instead would replace the socket that systemd owns. The variables are removed,
/// so nothing started later sees them.
pub fn activated() -> Result<Option<UnixListener>, String> {
    use std::os::fd::FromRawFd;
    let pid = std::env::var("LISTEN_PID").ok();
    let fds = std::env::var("LISTEN_FDS").ok();
    // SAFETY: the variables are read above and nothing else reads the environment on another thread at start
    unsafe {
        std::env::remove_var("LISTEN_PID");
        std::env::remove_var("LISTEN_FDS");
        std::env::remove_var("LISTEN_FDNAMES");
    }
    // as sd_listen_fds: variables meant for another process (LISTEN_PID differs) are not ours
    if pid.and_then(|p| p.parse::<u32>().ok()) != Some(std::process::id()) {
        return Ok(None);
    }
    if fds.as_deref() != Some("1") {
        return Err(format!("socket activation passed {} sockets, dictate-text takes exactly one", fds.as_deref().unwrap_or("no")));
    }
    // SAFETY: descriptor 3 is the passed socket; getsockopt only reads its type and listening state into valid integers
    unsafe {
        let (mut kind, mut listening): (libc::c_int, libc::c_int) = (0, 0);
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        let ok_kind = libc::getsockopt(3, libc::SOL_SOCKET, libc::SO_DOMAIN, (&raw mut kind).cast(), &mut len) == 0 && kind == libc::AF_UNIX;
        len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        let ok_listen = libc::getsockopt(3, libc::SOL_SOCKET, libc::SO_ACCEPTCONN, (&raw mut listening).cast(), &mut len) == 0 && listening == 1;
        if !(ok_kind && ok_listen) {
            return Err("socket activation passed no listening Unix socket (Accept=no, ListenStream= a path)".into());
        }
        libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC);
        Ok(Some(UnixListener::from_raw_fd(3)))
    }
}

/// Accepts connections until `stop` is set (checked after each connection; [`Running`] wakes the loop with one). Each
/// connection has a thread; beyond [`MAX_CONNECTIONS`] open ones a connection gets [`BUSY`] and is closed.
pub fn serve(listener: UnixListener, opts: Options, stop: Arc<AtomicBool>) {
    let opts = Arc::new(opts);
    let open = Arc::new(AtomicUsize::new(0));
    for conn in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        match conn {
            Ok(stream) => {
                let _ = stream.set_write_timeout(Some(WRITE));
                let Some(slot) = Slot::take(&open) else {
                    warn!("{MAX_CONNECTIONS} connections open, one more refused");
                    let _ = write_line(&stream, &err(BUSY));
                    continue;
                };
                let o = opts.clone();
                if let Err(e) = std::thread::Builder::new().name("dictate-text-conn".into()).spawn(move || {
                    let _slot = slot;
                    connection(stream, &o)
                }) {
                    warn!("no thread for a connection: {e}");
                }
            }
            Err(e) => warn!("accept: {e}"),
        }
    }
}

/// One of the [`MAX_CONNECTIONS`] places, given back when dropped (also when the thread cannot start).
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(open: &Arc<AtomicUsize>) -> Option<Slot> {
        open.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < MAX_CONNECTIONS).then_some(n + 1)).ok().map(|_| Slot(open.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A server on its own thread, for the tests of both sides: stops and removes its socket when dropped.
pub struct Running {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    _lock: std::fs::File,
}

impl Running {
    /// Binds `path` ([`bind`]) and serves with `opts` until dropped.
    pub fn start(path: &Path, opts: Options) -> std::io::Result<Running> {
        let (listener, lock) = bind(path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::Builder::new().name("dictate-text".into()).spawn(move || serve(listener, opts, s))?;
        Ok(Running { path: path.to_path_buf(), stop, thread: Some(thread), _lock: lock })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = UnixStream::connect(&self.path);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let _ = std::fs::remove_file(&self.path);
        let mut lock = self.path.as_os_str().to_owned();
        lock.push(".lock");
        let _ = std::fs::remove_file(lock);
    }
}

/// The uid of the process at the other end (`SO_PEERCRED`).
pub fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for writing and `len` is the size of `cred`
    let rc = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &mut len) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(cred.uid)
}

fn connection(stream: UnixStream, opts: &Options) {
    match peer_uid(&stream) {
        Ok(uid) if uid == opts.owner => {}
        Ok(uid) => {
            info!("refused a connection of uid {uid}");
            let _ = write_line(&stream, &err(REFUSED));
            return;
        }
        Err(e) => {
            warn!("no peer credentials, connection closed: {e}");
            return;
        }
    }
    let Ok(read) = stream.try_clone() else { return };
    let mut lines = Lines { stream: read, pending: Vec::new() };
    loop {
        let mut line = match lines.next(IDLE) {
            Next::Line(l) => l,
            Next::TooLong => {
                let _ = write_line(&stream, &err("request too long"));
                return;
            }
            Next::End => return,
        };
        let reply = handle(&line, opts, || stream.try_clone().ok());
        dictate_guard::wipe_bytes(&mut line);
        match reply {
            Some(r) => {
                if write_line(&stream, &r).is_err() {
                    return;
                }
            }
            // cancelled because the client hung up: nobody to answer
            None => return,
        }
    }
}

/// Request lines of one connection: one deadline per line, counted from the moment the server waits for it, however the
/// client spreads its bytes. Bytes after a newline wait for the next line; everything read is wiped after use.
struct Lines {
    stream: UnixStream,
    pending: Vec<u8>,
}

enum Next {
    /// A line with its newline (without one if the client closed after it)
    Line(Vec<u8>),
    /// Longer than [`MAX_LINE`]
    TooLong,
    /// Closed, an error, or the deadline passed
    End,
}

impl Lines {
    fn next(&mut self, limit: Duration) -> Next {
        let deadline = Instant::now() + limit;
        let mut chunk = vec![0u8; 8192];
        let next = loop {
            if let Some(end) = self.pending.iter().position(|&b| b == b'\n') {
                if end > MAX_LINE {
                    break Next::TooLong;
                }
                let line = self.pending[..=end].to_vec();
                let rest = self.pending[end + 1..].to_vec();
                dictate_guard::wipe_bytes(&mut self.pending);
                self.pending = rest;
                break Next::Line(line);
            }
            if self.pending.len() > MAX_LINE {
                break Next::TooLong;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || self.stream.set_read_timeout(Some(left)).is_err() {
                break Next::End;
            }
            match self.stream.read(&mut chunk) {
                // the last request may come without a newline before the client closes
                Ok(0) if self.pending.is_empty() => break Next::End,
                Ok(0) => break Next::Line(std::mem::take(&mut self.pending)),
                Ok(n) => self.pending.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break Next::End,
            }
        };
        dictate_guard::wipe_bytes(&mut chunk);
        next
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        dictate_guard::wipe_bytes(&mut self.pending);
    }
}

fn write_line(mut stream: &UnixStream, v: &Value) -> std::io::Result<()> {
    let mut s = v.to_string();
    s.push('\n');
    let r = stream.write_all(s.as_bytes());
    dictate_guard::wipe(&mut s);
    r
}

fn err(msg: impl Into<String>) -> Value {
    json!({"ok": false, "error": msg.into()})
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
pub fn handle(line: &[u8], opts: &Options, peer: impl Fn() -> Option<UnixStream>) -> Option<Value> {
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
                (Some(mode), Some(t)) => rewrite(&cmd, &mode, t, opts, &peer),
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
fn rewrite(cmd: &str, mode: &str, text: &str, opts: &Options, peer: &impl Fn() -> Option<UnixStream>) -> Option<Value> {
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
