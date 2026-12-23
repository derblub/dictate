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

//! The socket server of the tools (`dictate-text` since block 8, `dictate-actions` and the later tools on the same
//! code): JSON lines, one reply line per request, several requests per connection one after the other. Only the user who
//! runs the program may connect: the socket has mode 0600 from the moment it exists and lies in a private directory
//! ([`crate::private_dir`]), and every connection is checked with `SO_PEERCRED`; one of another uid gets the program's
//! fixed refusal and is closed. A request is handled on the thread of its connection by the program's [`Handler`].
//!
//! A program that holds private data may name requests that are served even when all connections are taken
//! ([`Handler::urgent`], security review of PR 111): a few places in reserve read one line and answer only those.
//!
//! Limits (review of block 8, N4): at most [`MAX_CONNECTIONS`] connections at a time, one deadline ([`IDLE`]) for each
//! whole request line however its bytes arrive, a write timeout for each reply. Lines are wiped after use, and nothing of
//! a request or reply is logged here.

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

/// Longest request line in bytes (the newline not counted); a longer line is refused.
pub const MAX_LINE: usize = 1 << 20;
/// Time for each request line, from the moment the server waits for it until its newline; then the connection is closed.
pub const IDLE: Duration = Duration::from_secs(120);
/// Longest wait for the client to take a reply line.
const WRITE: Duration = Duration::from_secs(10);
/// Connections served at the same time; one more gets [`Service::busy`] and is closed.
pub const MAX_CONNECTIONS: usize = 16;
/// Places beyond [`MAX_CONNECTIONS`] for a program with urgent requests ([`Handler::has_urgent`]).
pub const RESERVE: usize = 4;
/// Time for the one request line on a place in reserve: short, so that a silent client cannot hold the reserve.
pub const RESERVE_WAIT: Duration = Duration::from_secs(2);

/// What a program answers to one request line.
pub trait Handler: Send + Sync + 'static {
    /// The reply to `line` (a JSON object with `ok`), or `None` if the client hung up during the work and nobody is left to
    /// answer. `peer` gives a copy of the connection, for a watch that notices the hang-up. The line is wiped by the
    /// server after this returns; the handler wipes what it copied.
    fn handle(&self, line: &[u8], peer: &dyn Fn() -> Option<UnixStream>) -> Option<Value>;

    /// Does the program have requests that must be served beyond [`MAX_CONNECTIONS`] ([`Handler::urgent`])? Without them
    /// one connection too many is refused at once and nothing is read from it.
    fn has_urgent(&self) -> bool {
        false
    }

    /// The reply to `line` if it is an urgent request (one that ends work or deletes data and never starts any), `None` for
    /// every other: that one gets [`Service::busy`]. The line is wiped by the server.
    fn urgent(&self, _line: &[u8]) -> Option<Value> {
        None
    }
}

/// The program behind a socket: its name in messages and thread names, the only uid it serves, and its fixed answers.
#[derive(Debug, Clone)]
pub struct Service {
    /// Program name, as in `dictate-text` (also the stem of its socket unit, `<name>.socket`)
    pub name: &'static str,
    /// The only uid that may connect (the uid of the process)
    pub owner: u32,
    /// The answer to a connection of another uid, such as "refused: dictate-text serves only the user who runs it"
    pub refused: &'static str,
    /// The answer when [`MAX_CONNECTIONS`] are open
    pub busy: &'static str,
}

/// The error of [`bind`] for an empty path.
pub const EMPTY_PATH: &str = "the socket path is empty";

/// Binds `path` without socket activation: the directory must be private ([`crate::private_dir`]), a lock file next to
/// the socket (`<path>.lock`, held as long as the returned file lives) makes the program single, and the socket has mode
/// 0600 from the start ([`bind_0600`]). Under the lock a stale socket is replaced, but never a socket that someone listens
/// on (the one of `<name>.socket`, whose instance holds no lock) and never anything that is not a socket (review of block
/// 8, N2 and N3).
pub fn bind(path: &Path, name: &str) -> std::io::Result<(UnixListener, std::fs::File)> {
    use std::os::unix::fs::OpenOptionsExt;
    // an empty path would put the lock file `.lock` into the working directory before the socket fails (review of
    // block 9b-1, V1)
    if path.as_os_str().is_empty() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, EMPTY_PATH));
    }
    crate::private_dir(crate::parent_dir(path)).map_err(std::io::Error::other)?;
    let mut lock_path = path.as_os_str().to_owned();
    lock_path.push(".lock");
    let lock =
        std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW).open(&lock_path)?;
    // SAFETY: a valid descriptor of the file just opened
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(std::io::Error::other(format!("another {name} is running (lock {})", PathBuf::from(lock_path).display())));
    }
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_socket() => {
            // connecting to the socket of <name>.socket starts its service once; that one serves an empty connection
            if UnixStream::connect(path).is_ok() {
                return Err(std::io::Error::other(format!(
                    "{} is served already (by {name}.socket?); stop that first or pass another --socket",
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
pub fn bind_0600(path: &Path) -> std::io::Result<UnixListener> {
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

/// The listening socket that systemd passed (`<name>.socket`, `LISTEN_PID`/`LISTEN_FDS`, descriptor 3): `Ok(None)`
/// without socket activation (no `LISTEN_PID` of this process). Passed sockets that are not exactly one listening Unix
/// socket are an error: binding the path instead would replace the socket that systemd owns. The variables are removed,
/// so nothing started later sees them.
pub fn activated(name: &str) -> Result<Option<UnixListener>, String> {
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
        return Err(format!("socket activation passed {} sockets, {name} takes exactly one", fds.as_deref().unwrap_or("no")));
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
/// connection has a thread; beyond [`MAX_CONNECTIONS`] open ones a connection gets [`Service::busy`] and is closed.
pub fn serve<H: Handler>(listener: UnixListener, service: Service, handler: Arc<H>, stop: Arc<AtomicBool>) {
    let service = Arc::new(service);
    let open = Arc::new(AtomicUsize::new(0));
    let reserve = Arc::new(AtomicUsize::new(0));
    for conn in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        match conn {
            Ok(stream) => {
                let _ = stream.set_write_timeout(Some(WRITE));
                let Some(slot) = Slot::take(&open, MAX_CONNECTIONS) else {
                    match Slot::take(&reserve, RESERVE).filter(|_| handler.has_urgent()) {
                        Some(slot) => in_reserve(stream, slot, service.clone(), handler.clone()),
                        None => {
                            warn!("{MAX_CONNECTIONS} connections open, one more refused");
                            if let Some(answer) = over_limit(&stream, &service) {
                                let _ = write_line(&stream, &err(answer));
                            }
                        }
                    }
                    continue;
                };
                let (s, h) = (service.clone(), handler.clone());
                if let Err(e) = std::thread::Builder::new().name(format!("{}-conn", s.name)).spawn(move || {
                    let _slot = slot;
                    connection(stream, &s, h.as_ref())
                }) {
                    warn!("no thread for a connection: {e}");
                }
            }
            Err(e) => warn!("accept: {e}"),
        }
    }
}

/// A connection beyond [`MAX_CONNECTIONS`] on a place in reserve: after the uid check one line within [`RESERVE_WAIT`],
/// answered if it is urgent ([`Handler::urgent`]) and with [`Service::busy`] if not (also when no line came), then closed.
fn in_reserve<H: Handler>(stream: UnixStream, slot: Slot, service: Arc<Service>, handler: Arc<H>) {
    let spawned = std::thread::Builder::new().name(format!("{}-reserve", service.name)).spawn(move || {
        let _slot = slot;
        let Some(answer) = over_limit(&stream, &service) else { return };
        let mut reply = None;
        if answer == service.busy {
            let Ok(read) = stream.try_clone() else { return };
            if let Next::Line(mut line) = Lines::new(read).next(RESERVE_WAIT) {
                reply = handler.urgent(&line);
                dictate_guard::wipe_bytes(&mut line);
            }
        }
        if reply.is_none() {
            warn!("{MAX_CONNECTIONS} connections open, one more refused");
        }
        let _ = write_line(&stream, &reply.unwrap_or_else(|| err(answer)));
    });
    if let Err(e) = spawned {
        warn!("no thread for a connection: {e}");
    }
}

/// The answer to a connection beyond [`MAX_CONNECTIONS`]: [`Service::busy`] only for the owner, [`Service::refused`]
/// for another uid, nothing when the uid cannot be read. So no byte goes to another user before its uid is checked, also
/// not the busy line (review of block 9b-1, V2).
fn over_limit(stream: &UnixStream, service: &Service) -> Option<&'static str> {
    match crate::peer_uid(stream) {
        Ok(uid) if uid == service.owner => Some(service.busy),
        Ok(uid) => {
            info!("refused a connection of uid {uid}");
            Some(service.refused)
        }
        Err(e) => {
            warn!("no peer credentials, connection closed: {e}");
            None
        }
    }
}

/// One of the [`MAX_CONNECTIONS`] places (or of the [`RESERVE`]), given back when dropped (also when the thread cannot start).
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(open: &Arc<AtomicUsize>, max: usize) -> Option<Slot> {
        open.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < max).then_some(n + 1)).ok().map(|_| Slot(open.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A server on its own thread, for the tests of the programs and of their clients: stops and removes its socket and lock
/// file when dropped.
pub struct Running {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    _lock: std::fs::File,
}

impl Running {
    /// Binds `path` ([`bind`]) and serves `service` with `handler` until dropped.
    pub fn start<H: Handler>(path: &Path, service: Service, handler: H) -> std::io::Result<Running> {
        let (listener, lock) = bind(path, service.name)?;
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let handler = Arc::new(handler);
        let thread = std::thread::Builder::new().name(service.name.into()).spawn(move || serve(listener, service, handler, s))?;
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

fn connection(stream: UnixStream, service: &Service, handler: &dyn Handler) {
    match crate::peer_uid(&stream) {
        Ok(uid) if uid == service.owner => {}
        Ok(uid) => {
            info!("refused a connection of uid {uid}");
            let _ = write_line(&stream, &err(service.refused));
            return;
        }
        Err(e) => {
            warn!("no peer credentials, connection closed: {e}");
            return;
        }
    }
    let Ok(read) = stream.try_clone() else { return };
    let mut lines = Lines::new(read);
    loop {
        let mut line = match lines.next(IDLE) {
            Next::Line(l) => l,
            Next::TooLong => {
                let _ = write_line(&stream, &err("request too long"));
                return;
            }
            Next::End => return,
        };
        let reply = handler.handle(&line, &|| stream.try_clone().ok());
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
/// client spreads its bytes. Bytes after a newline wait for the next line; everything read is wiped after use. Also the
/// reader of both ends of the panel session ([`crate::panel`]).
pub struct Lines {
    stream: UnixStream,
    pending: Vec<u8>,
}

pub enum Next {
    /// A line with its newline (without one if the client closed after it)
    Line(Vec<u8>),
    /// Longer than [`MAX_LINE`]
    TooLong,
    /// Closed, an error, or the deadline passed
    End,
}

impl Lines {
    /// Lines read from `stream` (its read timeout is set for each read)
    pub fn new(stream: UnixStream) -> Lines {
        Lines { stream, pending: Vec::new() }
    }

    /// The next line, within `limit`
    pub fn next(&mut self, limit: Duration) -> Next {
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

/// Writes `v` as one line and wipes the written copy.
pub fn write_line(mut stream: &UnixStream, v: &Value) -> std::io::Result<()> {
    let mut s = v.to_string();
    s.push('\n');
    let r = stream.write_all(s.as_bytes());
    dictate_guard::wipe(&mut s);
    r
}

/// The error reply `{"ok": false, "error": msg}`.
pub fn err(msg: impl Into<String>) -> Value {
    json!({"ok": false, "error": msg.into()})
}

#[cfg(test)]
mod tests;
