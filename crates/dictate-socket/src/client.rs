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

//! The client side of a tool socket that every program of dictate shares (review of block 10c-1, S2): where the socket
//! of a tool is, one request line and its reply, and the file name of the configuration the request names.
//!
//! The daemon, the overlay and the palette panel reach `dictate-palette.sock` the same
//! way, with the same three rules:
//!
//! - **The socket** is the override the caller names (an absolute path) or `$XDG_RUNTIME_DIR/<name>` (an absolute
//!   directory); never a path relative to the working folder, never a shared directory ([`socket_for`]).
//! - **The configuration file:** a request to the program *of the session* names the configuration file the caller uses
//!   (`config`), and the program refuses another one ([`Endpoint::name_config`]); the caller computes the default file from
//!   its own environment ([`default_config_path`]). A program that a caller named by an override reads its own file.
//! - **The reply** is read up to [`MAX_REPLY`] bytes a line and until one deadline, and wiped after use ([`exchange_as`]);
//!   the uid of the process behind the socket is checked before anything is sent.

use serde_json::Value;
use std::ffi::OsString;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Longest reply line that is read (an answer of a provider is far shorter).
pub const MAX_REPLY: usize = 4 << 20;

/// Where the socket of a tool is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Socket {
    /// An instance the caller named by an override variable (an absolute path): it reads its own configuration file
    Own(PathBuf),
    /// The program of the session at `$XDG_RUNTIME_DIR/<name>`: it reads the default configuration file
    Session(PathBuf),
}

impl Socket {
    pub fn path(&self) -> &Path {
        match self {
            Socket::Own(p) | Socket::Session(p) => p,
        }
    }
}

/// Why no socket can be named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketErr {
    /// The override is not an absolute path: it would resolve against the working folder of the caller
    RelativeOverride,
    /// No override and no absolute `XDG_RUNTIME_DIR`: there is no private place (a shared directory is never used)
    NoRuntimeDir,
}

/// The socket named by an override (`own`, used as given when it is set and not empty, and only when absolute) or
/// `<runtime_dir>/<name>` (only when `runtime_dir` is absolute).
pub fn socket_for(own: Option<OsString>, runtime_dir: Option<OsString>, name: &str) -> Result<Socket, SocketErr> {
    if let Some(p) = own.filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return if p.is_absolute() { Ok(Socket::Own(p)) } else { Err(SocketErr::RelativeOverride) };
    }
    match runtime_dir.map(PathBuf::from).filter(|d| d.is_absolute()) {
        Some(dir) => Ok(Socket::Session(dir.join(name))),
        None => Err(SocketErr::NoRuntimeDir),
    }
}

/// The default configuration file, `$XDG_CONFIG_HOME/dictate/config.toml` or `$HOME/.config/dictate/config.toml` (both
/// absolute), from the values of the two variables: the same place as `Config::default_path` of `dictate-config`
/// (pinned by `tests/palette_config_agreement.rs`) for a process that has `HOME`. `None` without either.
pub fn default_config_path(xdg_config_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let base = xdg_config_home
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home.filter(|h| !h.is_empty()).map(PathBuf::from).filter(|h| h.is_absolute()).map(|h| h.join(".config")))?;
    Some(base.join("dictate/config.toml"))
}

/// A socket and, for the program of the session, the configuration file that each request names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub socket: Socket,
    /// The file named in every request to the program of the session (`None` for an override)
    pub config: Option<PathBuf>,
}

impl Endpoint {
    /// The endpoint of the tool whose socket is called `name`, from the values of the environment: `own` is the
    /// override variable of the tool; the session's program is reached with the default configuration file
    /// ([`default_config_path`], canonical where it exists). An error when no socket can be named, and also when the
    /// program of the session would be used without a configuration file to name.
    pub fn resolve(
        own: Option<OsString>,
        runtime_dir: Option<OsString>,
        name: &str,
        xdg_config_home: Option<OsString>,
        home: Option<OsString>,
    ) -> Result<Endpoint, SocketErr> {
        let socket = socket_for(own, runtime_dir, name)?;
        let config = match &socket {
            Socket::Own(_) => None,
            Socket::Session(_) => {
                let c = default_config_path(xdg_config_home, home).ok_or(SocketErr::NoRuntimeDir)?;
                Some(std::fs::canonicalize(&c).unwrap_or(c))
            }
        };
        Ok(Endpoint { socket, config })
    }

    /// [`Endpoint::resolve`] from the environment of this process.
    pub fn from_env(own_var: &str, name: &str) -> Result<Endpoint, SocketErr> {
        Endpoint::resolve(std::env::var_os(own_var), std::env::var_os("XDG_RUNTIME_DIR"), name, std::env::var_os("XDG_CONFIG_HOME"), std::env::var_os("HOME"))
    }

    /// Puts the file `config` into the request when the program of the session gets it.
    pub fn name_config(&self, req: &mut Value) {
        if let (Some(c), Some(o)) = (&self.config, req.as_object_mut()) {
            o.insert("config".into(), Value::String(c.to_string_lossy().into_owned()));
        }
    }
}

/// Why an exchange gave no reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientErr {
    /// The socket is missing
    Missing,
    /// Connection refused: a socket file without a program behind it
    NotRunning,
    /// Connected, but no answer before the deadline
    NoAnswer,
    /// The process behind the socket runs as another user: nothing was sent
    OtherUser,
    /// The program reads another configuration file than the request names: nothing was done
    OtherConfig,
    /// The caller cancelled
    Cancelled,
    /// Anything else (a local error, never text of the request)
    Other(String),
}

/// The text of [`ClientErr::Other`] when the program closed the connection before its reply (it ended, or was restarted)
pub const NO_REPLY: &str = "the connection closed without an answer";

/// Connects to `sock` and checks that the process behind it runs as `own_uid`, before anything is sent. Waits as long as
/// the system does when the queue of the socket is full; [`connect_until`] has a deadline
pub fn connect(sock: &Path, own_uid: u32) -> Result<UnixStream, ClientErr> {
    let stream = match UnixStream::connect(sock) {
        Ok(s) => s,
        Err(e) => return Err(connect_err(&e)),
    };
    check_peer(stream, own_uid)
}

fn connect_err(e: &std::io::Error) -> ClientErr {
    match e.kind() {
        ErrorKind::NotFound => ClientErr::Missing,
        ErrorKind::ConnectionRefused => ClientErr::NotRunning,
        _ => ClientErr::Other(e.to_string()),
    }
}

fn check_peer(stream: UnixStream, own_uid: u32) -> Result<UnixStream, ClientErr> {
    match crate::check(&stream, own_uid) {
        Ok(()) => Ok(stream),
        Err(e) if e.kind() == ErrorKind::PermissionDenied => Err(ClientErr::OtherUser),
        Err(e) => Err(ClientErr::Other(format!("no peer credentials: {e}"))),
    }
}

/// One attempt to connect without blocking: a socket whose queue is full answers `WouldBlock` at once instead of holding the
/// caller (`connect` of a blocking socket waits for room). The stream that comes back blocks again
fn connect_nonblocking(sock: &Path) -> std::io::Result<UnixStream> {
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    let bytes = sock.as_os_str().as_bytes();
    // SAFETY: sockaddr_un is plain data; all zero is a valid value
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.is_empty() || bytes.len() >= addr.sun_path.len() || bytes.contains(&0) {
        return Err(std::io::Error::new(ErrorKind::InvalidInput, "the socket path is empty or too long"));
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (d, s) in addr.sun_path.iter_mut().zip(bytes) {
        *d = *s as libc::c_char;
    }
    let len = (std::mem::size_of::<libc::sa_family_t>() + bytes.len() + 1) as libc::socklen_t;
    // SAFETY: socket has no preconditions; a non-negative result is a new descriptor that nothing else owns
    let raw = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, 0) };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `raw` is the descriptor just created
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: a valid descriptor, and `addr`/`len` describe a valid sockaddr_un with a NUL-terminated path
    if unsafe { libc::connect(std::os::fd::AsRawFd::as_raw_fd(&fd), (&raw const addr).cast(), len) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let stream = UnixStream::from(fd);
    stream.set_nonblocking(false)?;
    Ok(stream)
}

/// [`connect`] that gives up at `deadline` (or when `cancel` is set): a full queue is retried every few milliseconds, and no
/// thread is left behind that could connect and send later. Nothing is sent before the peer is checked
pub fn connect_until(sock: &Path, own_uid: u32, deadline: Instant, cancel: Option<&AtomicBool>) -> Result<UnixStream, ClientErr> {
    loop {
        // before every attempt, the first one included: a cancel that is set already connects to nothing
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err(ClientErr::Cancelled);
        }
        match connect_nonblocking(sock) {
            Ok(stream) => return check_peer(stream, own_uid),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                if Instant::now() >= deadline {
                    return Err(ClientErr::NoAnswer);
                }
                std::thread::sleep(CONNECT_STEP.min(deadline.saturating_duration_since(Instant::now())));
            }
            Err(e) => return Err(connect_err(&e)),
        }
    }
}

/// How long [`connect_until`] waits between two attempts at a socket whose queue is full
const CONNECT_STEP: Duration = Duration::from_millis(10);

/// The one shape of the lines that a request may get before its reply. The caller names it for each request, so a program
/// cannot answer a request that streams text with progress, or the other way round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intermediate {
    /// `{"delta":"…"}`: a piece of a streamed answer (`act_run`)
    Delta,
    /// `{"progress":{…}}`: how far the probes are (`diag_collect`, `diag_check`)
    Progress,
}

impl Intermediate {
    /// The line for the client, written anew with exactly the one key, whatever spacing the program used; `None` for a
    /// value of any other shape. `v` is wiped.
    fn line_of(self, mut v: Value) -> Option<String> {
        let fits = match self {
            Intermediate::Delta => v["delta"].is_string(),
            Intermediate::Progress => v["progress"].is_object(),
        };
        let line = (fits && v.as_object().is_some_and(|m| m.len() == 1)).then(|| v.to_string());
        crate::panel::wipe_value(&mut v);
        line
    }

    /// The error for a line of another shape (it never quotes the line).
    fn unexpected(self) -> &'static str {
        match self {
            Intermediate::Delta => "the program sent a line that is neither a delta nor a reply",
            Intermediate::Progress => "the program sent a line that is neither progress nor a reply",
        }
    }
}

/// Where the lines before the reply go: their shape, and the receiver, which returns `false` when the client is gone.
pub type Relay<'a> = (Intermediate, &'a mut dyn FnMut(&str) -> bool);

/// Sends one request line to the program at `sock` (a process of the user `own_uid`, checked before anything is sent) and
/// returns its whole reply object, `ok` true or false with all its fields. With `relay`, the lines before the reply that
/// have the named shape ([`Intermediate`]) go to the receiver one by one as they come; any other line without `ok` is an
/// error, so the program cannot put lines of another shape (such as events) into the stream of a client. When the receiver
/// returns `false` (the client is gone), the connection is
/// closed and the program cancels its call. Without `relay`, the first line is the reply. A reply that says the program
/// reads another configuration file is [`ClientErr::OtherConfig`]. Waits at most `wait` for the reply and gives up at once
/// when `cancel` is set. The lines read are wiped after use.
pub fn exchange_as(sock: &Path, req: &Value, wait: Duration, cancel: Option<&AtomicBool>, own_uid: u32, relay: Option<Relay<'_>>) -> Result<Value, ClientErr> {
    // one deadline for the whole exchange: connect, write and read (review of PR 110, finding 6)
    let deadline = Instant::now() + wait;
    let stream = connect_until(sock, own_uid, deadline, cancel)?;
    exchange_by(stream, req, deadline, cancel, relay)
}

/// Hangs up a connection of [`connect`] from another thread (both directions): the program sees the end of the line and
/// cancels its call, and a blocked read of the owner ends. For the programs whose sources may not name `std::net`
pub fn hang_up(stream: &UnixStream) -> std::io::Result<()> {
    stream.shutdown(std::net::Shutdown::Both)
}

/// Deadline of `pal_chosen` (only the frequency; a failure changes nothing about what the user did)
pub const CHOSEN_WAIT: Duration = Duration::from_secs(2);

/// `pal_chosen` of `intent` for `target_id` at the program behind `ep`, on a connection of its own: the overlay (after a
/// handoff that succeeded) and the palette panel (after an execution) record the frequency the same way. `target_id` is
/// read, never kept; the request is wiped after use. The error is a fixed text that names no content
pub fn record_chosen(ep: &Endpoint, intent: &str, target_id: &str) -> Result<(), &'static str> {
    let mut req = serde_json::json!({"cmd": "pal_chosen", "intent": intent, "target_id": target_id});
    ep.name_config(&mut req);
    // one deadline for connect, write and read: nothing is left running behind it (review of PR 110, finding 6)
    let r = exchange_as(ep.socket.path(), &req, CHOSEN_WAIT, None, crate::own_uid(), None);
    crate::panel::wipe_value(&mut req);
    match r {
        Ok(mut v) => {
            let ok = v["ok"] == true;
            crate::panel::wipe_value(&mut v);
            if ok {
                Ok(())
            } else {
                Err("refused")
            }
        }
        Err(ClientErr::NoAnswer) => Err("no answer in time"),
        Err(ClientErr::Missing | ClientErr::NotRunning) => Err("dictate-palette not running"),
        Err(_) => Err("cannot reach dictate-palette"),
    }
}

/// [`exchange_as`] on a connection that [`connect`] made (the caller may keep a clone of it to hang up from another
/// thread: a reply that never comes then ends with `Other("the connection closed without an answer")`).
pub fn exchange_on(stream: UnixStream, req: &Value, wait: Duration, cancel: Option<&AtomicBool>, relay: Option<Relay<'_>>) -> Result<Value, ClientErr> {
    exchange_by(stream, req, Instant::now() + wait, cancel, relay)
}

/// How long one attempt of [`write_until`] may block: the longest time a cancel can go unnoticed while bytes are on their way
const WRITE_SLICE: Duration = Duration::from_millis(50);

/// Writes all of `bytes`, bounded as a whole: before every attempt (the first one too) a set `cancel` ends it with
/// [`ClientErr::Cancelled`] and a passed `deadline` with [`ClientErr::NoAnswer`]; one attempt blocks for at most
/// [`WRITE_SLICE`], so a reader that takes a little at a time cannot stretch the write past the deadline, and a cancel
/// takes effect between two slices. What was written before an end stays written; the caller drops the connection
pub fn write_until(stream: &mut UnixStream, bytes: &[u8], deadline: Instant, cancel: Option<&AtomicBool>) -> Result<(), ClientErr> {
    let mut done = 0;
    while done < bytes.len() {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err(ClientErr::Cancelled);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ClientErr::NoAnswer);
        }
        stream.set_write_timeout(Some(WRITE_SLICE.min(left))).map_err(|e| ClientErr::Other(e.to_string()))?;
        match stream.write(&bytes[done..]) {
            Ok(0) => return Err(ClientErr::Other("the connection closed during the write".into())),
            Ok(n) => done += n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            Err(e) => return Err(ClientErr::Other(e.to_string())),
        }
    }
    Ok(())
}

/// [`exchange_on`] with the deadline of the whole exchange as a point in time: the write is bounded by it as well
pub fn exchange_by(
    mut stream: UnixStream,
    req: &Value,
    deadline: Instant,
    cancel: Option<&AtomicBool>,
    mut relay: Option<Relay<'_>>,
) -> Result<Value, ClientErr> {
    // the one copy of the request line, sized exactly, wiped when it drops (every way out of this function)
    let line = RequestLine::new(req);
    write_until(&mut stream, line.bytes(), deadline, cancel)?;
    let mut reader = Lines { stream, buf: Vec::new(), deadline };
    loop {
        let mut raw = reader.next(cancel)?;
        let parsed = serde_json::from_slice::<Value>(&raw);
        let v = match parsed {
            Ok(v) => v,
            Err(_) => {
                dictate_guard::wipe_bytes(&mut raw);
                return Err(ClientErr::Other("the answer is not a JSON line".into()));
            }
        };
        let intermediate = v.is_object() && v.get("ok").is_none();
        match relay.as_mut() {
            Some((kind, relay)) if intermediate => {
                dictate_guard::wipe_bytes(&mut raw);
                let Some(mut text) = kind.line_of(v) else {
                    return Err(ClientErr::Other(kind.unexpected().into()));
                };
                let alive = relay(&text);
                dictate_guard::wipe(&mut text);
                if !alive {
                    return Err(ClientErr::Cancelled);
                }
            }
            _ => {
                dictate_guard::wipe_bytes(&mut raw);
                // the program reads another configuration file than the one the request names: nothing was done
                if v.get("other_config") == Some(&Value::Bool(true)) {
                    return Err(ClientErr::OtherConfig);
                }
                return Ok(v);
            }
        }
    }
}

/// The request line (the request as JSON and a newline) in one buffer that never grows while it is written, and is wiped
/// when it drops (review of 10a, S3). `Value::to_string` starts with an empty `String` and doubles it while serde writes,
/// so each growth freed the old block with a prefix of the request (`input`, window titles) unwiped, and `push('\n')`
/// could reallocate once more. Here the size is counted first, so exactly one block ever holds the request.
struct RequestLine(Vec<u8>);

#[cfg(test)]
thread_local! {
    /// How many request lines this thread has built (tests only): proves that `exchange_on` sends through `RequestLine`
    /// and not through a growing `String` (review of 10a, re-check R1)
    static LINES_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl RequestLine {
    fn new(req: &Value) -> RequestLine {
        #[cfg(test)]
        LINES_BUILT.with(|n| n.set(n.get() + 1));
        let mut buf = Vec::with_capacity(request_line_len(req));
        RequestLine::write_into(&mut buf, req);
        RequestLine(buf)
    }

    /// Writes the line into `buf`, which holds `request_line_len(req)` bytes of capacity already: no reallocation
    fn write_into(buf: &mut Vec<u8>, req: &Value) {
        // a `Value` always serialises: its keys are strings
        let _ = serde_json::to_writer(&mut *buf, req);
        buf.push(b'\n');
    }

    fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for RequestLine {
    fn drop(&mut self) {
        dictate_guard::wipe_bytes(&mut self.0);
    }
}

/// Bytes of the request line: the JSON of `req` counted without storing it, plus the newline.
fn request_line_len(req: &Value) -> usize {
    struct Count(usize);
    impl Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut n = Count(0);
    let _ = serde_json::to_writer(&mut n, req);
    n.0 + 1
}

/// The reply lines of one request: one deadline for all of them; polls in short steps so that a cancel takes effect at
/// once (dropping the stream closes the connection, and the program cancels its call when it sees the hang-up).
struct Lines {
    stream: UnixStream,
    buf: Vec<u8>,
    deadline: Instant,
}

impl Lines {
    fn next(&mut self, cancel: Option<&AtomicBool>) -> Result<Vec<u8>, ClientErr> {
        let mut chunk = vec![0u8; 8192];
        let r = loop {
            if let Some(end) = self.buf.iter().position(|&b| b == b'\n') {
                // the end of the line may arrive in the same block as the bytes that make it too long: the line counts,
                // not only the buffer (review of PR 110, finding 6)
                if end > MAX_REPLY {
                    break Err(ClientErr::Other("the answer is too long".into()));
                }
                let line = self.buf[..end].to_vec();
                let rest = self.buf[end + 1..].to_vec();
                dictate_guard::wipe_bytes(&mut self.buf);
                self.buf = rest;
                break Ok(line);
            }
            if self.buf.len() > MAX_REPLY {
                break Err(ClientErr::Other("the answer is too long".into()));
            }
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                break Err(ClientErr::Cancelled);
            }
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break Err(ClientErr::NoAnswer);
            }
            let _ = self.stream.set_read_timeout(Some(left.min(Duration::from_millis(50))));
            match self.stream.read(&mut chunk) {
                Ok(0) => break Err(ClientErr::Other(NO_REPLY.into())),
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(e) => break Err(ClientErr::Other(e.to_string())),
            }
        };
        dictate_guard::wipe_bytes(&mut chunk);
        r
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        dictate_guard::wipe_bytes(&mut self.buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::BufRead;
    use std::io::BufReader;
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::net::UnixListener;

    /// A private directory of a test (mode 0700), removed with everything in it when the guard drops.
    struct PrivateDir(PathBuf);

    impl Drop for PrivateDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A program that reads one request and writes `lines`, then closes (its thread returns the request line it read).
    fn program(tag: &str, lines: Vec<String>) -> (PathBuf, PrivateDir, std::thread::JoinHandle<String>) {
        let dir = std::env::temp_dir().join(format!("dictate-client-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let guard = PrivateDir(dir.clone());
        let sock = dir.join("p.sock");
        let l = UnixListener::bind(&sock).unwrap();
        let t = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut req = String::new();
            BufReader::new(s.try_clone().unwrap()).read_line(&mut req).unwrap();
            for line in lines {
                if writeln!(&s, "{line}").is_err() {
                    break;
                }
            }
            req
        });
        (sock, guard, t)
    }

    /// Only the one key of the named shape passes, written anew; everything else is nothing.
    #[test]
    fn a_line_before_the_reply_has_exactly_the_named_shape() {
        use Intermediate::{Delta, Progress};
        let steps = json!({"progress": {"n": 1, "of": 3, "label": "Memory \"x\""}});
        assert_eq!(Delta.line_of(json!({"delta": "a\"b"})).as_deref(), Some(r#"{"delta":"a\"b"}"#));
        assert_eq!(serde_json::from_str::<Value>(&Progress.line_of(steps.clone()).unwrap()).unwrap(), steps);
        for bad in [json!({}), json!({"event": "state"}), json!({"delta": 5}), json!({"progress": 5}), json!({"progress": "geheim"}), json!([1]), json!(null)] {
            assert_eq!((Delta.line_of(bad.clone()), Progress.line_of(bad.clone())), (None, None), "{bad}");
        }
        for (kind, bad) in [
            (Delta, steps),
            (Progress, json!({"delta": "a"})),
            (Delta, json!({"delta": "a", "event": "final"})),
            (Progress, json!({"progress": {}, "event": "final"})),
        ] {
            assert_eq!(kind.line_of(bad.clone()), None, "{kind:?} {bad}");
            assert!(!kind.unexpected().contains("geheim"));
        }
    }

    fn os(s: &str) -> Option<OsString> {
        Some(OsString::from(s))
    }

    /// Review of 10c-1, S2 (3): an override is used as given only when it is absolute; a relative one resolves against
    /// the working folder of the caller and is refused, and so is a relative runtime directory.
    #[test]
    fn the_socket_is_an_absolute_override_or_in_the_runtime_directory() {
        let name = "dictate-palette.sock";
        assert_eq!(socket_for(os("/x/own.sock"), None, name), Ok(Socket::Own(PathBuf::from("/x/own.sock"))));
        assert_eq!(socket_for(os("/x/own.sock"), os("/run/user/1000"), name), Ok(Socket::Own(PathBuf::from("/x/own.sock"))));
        assert_eq!(socket_for(None, os("/run/user/1000"), name), Ok(Socket::Session(PathBuf::from("/run/user/1000/dictate-palette.sock"))));
        assert_eq!(socket_for(os(""), os("/run/user/1000"), name), Ok(Socket::Session(PathBuf::from("/run/user/1000/dictate-palette.sock"))));
        for relative in ["own.sock", "./own.sock", "../own.sock", "a/b/own.sock"] {
            assert_eq!(socket_for(os(relative), os("/run/user/1000"), name), Err(SocketErr::RelativeOverride), "{relative}");
            assert_eq!(socket_for(os(relative), None, name), Err(SocketErr::RelativeOverride), "{relative}");
        }
        assert_eq!(socket_for(None, None, name), Err(SocketErr::NoRuntimeDir), "no private place: never /tmp");
        assert_eq!(socket_for(None, os("relative"), name), Err(SocketErr::NoRuntimeDir));
    }

    /// The default configuration file is computed like `dirs::config_dir` for a process that has `HOME`.
    #[test]
    fn the_default_configuration_file_follows_the_xdg_rules() {
        let f = |x, h| default_config_path(x, h);
        assert_eq!(f(os("/cfg"), os("/home/u")), Some(PathBuf::from("/cfg/dictate/config.toml")));
        assert_eq!(f(None, os("/home/u")), Some(PathBuf::from("/home/u/.config/dictate/config.toml")));
        assert_eq!(f(os("relative"), os("/home/u")), Some(PathBuf::from("/home/u/.config/dictate/config.toml")), "a relative XDG_CONFIG_HOME is ignored");
        assert_eq!(f(None, os("relative")), None);
        assert_eq!(f(None, os("")), None);
        assert_eq!(f(None, None), None);
    }

    /// Review of 10c-1, S2 (1): a request to the program of the session names the default configuration file, a request to
    /// an instance that the caller named by an override does not.
    #[test]
    fn a_request_to_the_session_names_the_configuration_file() {
        let ep = Endpoint::resolve(None, os("/run/user/1000"), "p.sock", None, os("/home/u")).unwrap();
        assert_eq!(ep.socket, Socket::Session(PathBuf::from("/run/user/1000/p.sock")));
        let mut req = json!({"cmd": "pal_chosen"});
        ep.name_config(&mut req);
        assert_eq!(req["config"], "/home/u/.config/dictate/config.toml");
        let own = Endpoint::resolve(os("/x/own.sock"), os("/run/user/1000"), "p.sock", None, os("/home/u")).unwrap();
        assert_eq!(own.config, None);
        let mut req = json!({"cmd": "pal_chosen"});
        own.name_config(&mut req);
        assert!(req.get("config").is_none(), "an instance of the caller's own reads its own file");
        // the session's program is not reached without a file to name, and an override must be absolute
        assert!(Endpoint::resolve(None, os("/run/user/1000"), "p.sock", None, None).is_err());
        assert_eq!(Endpoint::resolve(os("rel.sock"), os("/run/user/1000"), "p.sock", None, os("/home/u")), Err(SocketErr::RelativeOverride));
    }

    /// The program's refusal because of another configuration file is told apart from any reply.
    #[test]
    fn a_reply_that_names_another_configuration_file_is_refused() {
        let (sock, _dir, t) = program("other-config", vec![r#"{"ok":false,"error":"x","other_config":true}"#.into()]);
        let r = exchange_as(&sock, &json!({"cmd": "pal_chosen"}), Duration::from_secs(5), None, crate::own_uid(), None);
        t.join().unwrap();
        assert_eq!(r, Err(ClientErr::OtherConfig));
    }

    /// Another user behind the socket gets nothing.
    #[test]
    fn the_uid_of_the_program_is_checked_before_anything_is_sent() {
        let (sock, _dir, t) = program("other-user", vec![r#"{"ok":true}"#.into()]);
        let r = exchange_as(&sock, &json!({"cmd": "x"}), Duration::from_millis(500), None, crate::own_uid().wrapping_add(1), None);
        assert_eq!(r, Err(ClientErr::OtherUser));
        drop(t);
    }

    /// The request line is written into one buffer of exactly the needed size: capacity and address are the same before
    /// and after the write, so no earlier block with a prefix of the request was freed unwiped (review of 10a, S3).
    #[test]
    fn the_request_line_is_written_without_reallocation() {
        let req = json!({"cmd": "pal_resolve", "input": "x".repeat(12000), "context": {"windows": (0..200).map(|i| json!({"id": i, "title": format!("window title number {i}")})).collect::<Vec<_>>()}});
        let expected = {
            let mut s = req.to_string();
            s.push('\n');
            s
        };
        let n = request_line_len(&req);
        assert_eq!(n, expected.len());
        assert!(n > 16 << 10, "big enough that a growing String would have reallocated several times");
        let mut buf = Vec::with_capacity(n);
        let (cap, ptr) = (buf.capacity(), buf.as_ptr());
        RequestLine::write_into(&mut buf, &req);
        assert_eq!(buf, expected.as_bytes());
        assert_eq!((buf.capacity(), buf.as_ptr()), (cap, ptr), "the write reallocated");
        // the type itself: the buffer has exactly the size of the line
        let line = RequestLine::new(&req);
        assert_eq!((line.bytes().len(), line.0.capacity()), (n, n));
    }

    /// `exchange_as` sends the request through `RequestLine`: exactly one line is built per call, and the program receives
    /// the bytes of the request and a newline, compared with what it read. A revert to `req.to_string()` builds none and fails here, not only in clippy
    /// as dead code (review of 10a, re-check R1).
    #[test]
    fn exchange_as_sends_the_request_through_the_sized_line() {
        let (sock, _dir, t) = program("sized-line", vec![r#"{"ok":true}"#.to_string()]);
        let before = LINES_BUILT.with(|n| n.get());
        let req = json!({"cmd": "pal_ask", "input": "x".repeat(20000)});
        let r = exchange_as(&sock, &req, Duration::from_secs(5), None, crate::own_uid(), None);
        let received = t.join().unwrap();
        assert!(r.is_ok());
        // the bytes that arrive are the request and a newline, as `serde_json` writes them (review of 10b-1, F6)
        assert_eq!(received, serde_json::to_string(&req).unwrap() + "\n");
        assert_eq!(LINES_BUILT.with(|n| n.get()) - before, 1, "exchange_as did not build its line with RequestLine");
    }

    /// A program that answers its first connection with `chunks` of bytes, in the order given, and keeps the connection open
    /// until the daemon's side hangs up (at most `hold`). Writes that fail (the daemon hung up) end it quietly.
    fn raw_program(tag: &str, chunks: Vec<Vec<u8>>, hold: Duration) -> (PathBuf, PrivateDir, std::thread::JoinHandle<()>) {
        let dir = std::env::temp_dir().join(format!("dictate-tool-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let guard = PrivateDir(dir.clone());
        let sock = dir.join("p.sock");
        let l = UnixListener::bind(&sock).unwrap();
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut req = String::new();
            BufReader::new(s.try_clone().unwrap()).read_line(&mut req).unwrap();
            for c in chunks {
                if s.write_all(&c).is_err() {
                    return;
                }
            }
            // keep the connection open: only the hang-up of the other side (or `hold`) ends it
            let _ = s.set_read_timeout(Some(hold));
            let mut sink = [0u8; 16];
            let _ = std::io::Read::read(&mut s, &mut sink);
        });
        (sock, guard, t)
    }

    /// Review of 10b-2, S2: a reply that grows without a newline is cut at `MAX_REPLY`, long before the deadline, and not
    /// buffered until a newline or the deadline arrives (a program that is compromised or broken must not make the daemon
    /// hold gigabytes). The check is per line: one line over the limit fails, however it ends, and many short `delta` lines
    /// that together exceed it do not.
    #[test]
    fn a_reply_over_the_limit_is_cut_and_never_buffered_without_a_bound() {
        // the bytes go out in blocks, so the reader is at the limit long before the writer is done
        let block = vec![b'a'; 64 * 1024];
        let mut chunks: Vec<Vec<u8>> = vec![block; MAX_REPLY / (64 * 1024) + 1];
        chunks.push(vec![b'a'; 1]);
        let (sock, _dir, t) = raw_program("reply-no-newline", chunks, Duration::from_secs(20));
        let started = Instant::now();
        // a deadline of 20 s: the answer must come from the limit
        let r = exchange_as(&sock, &json!({"cmd": "pal_resolve"}), Duration::from_secs(20), None, crate::own_uid(), None);
        assert_eq!(r, Err(ClientErr::Other("the answer is too long".into())));
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        t.join().unwrap();

        // one line over the limit that ends with a newline fails as well (the newline arrives after the limit)
        let mut long = vec![b'a'; MAX_REPLY + 64 * 1024];
        long.push(b'\n');
        let (sock, _dir, t) = raw_program("reply-long-line", vec![long], Duration::from_secs(20));
        let r = exchange_as(&sock, &json!({"cmd": "pal_resolve"}), Duration::from_secs(20), None, crate::own_uid(), None);
        assert_eq!(r, Err(ClientErr::Other("the answer is too long".into())));
        t.join().unwrap();

        // review of PR 110, finding 6: the end of the line may come in the same block as the bytes that make it too
        // long. A line of exactly `MAX_REPLY` bytes is the largest that is read; one byte more is refused, however the
        // newline and what follows it are cut into blocks
        let line_of = |n: usize| -> Vec<u8> {
            let head = b"{\"ok\":true,\"pad\":\"";
            let tail = b"\"}";
            let mut v = head.to_vec();
            v.extend(std::iter::repeat_n(b'a', n - head.len() - tail.len()));
            v.extend_from_slice(tail);
            assert_eq!(v.len(), n);
            v
        };
        for (extra, ok) in [(0usize, true), (1, false), (5, false)] {
            let mut bytes = line_of(MAX_REPLY + extra);
            bytes.push(b'\n');
            bytes.extend_from_slice(b"more bytes behind the line that arrive with its end");
            let (sock, _dir, t) = raw_program("reply-limit-edge", vec![bytes], Duration::from_secs(20));
            let r = exchange_as(&sock, &json!({"cmd": "pal_resolve"}), Duration::from_secs(20), None, crate::own_uid(), None);
            if ok {
                assert_eq!(r.map(|v| v["ok"].clone()), Ok(json!(true)), "{extra}");
            } else {
                assert_eq!(r, Err(ClientErr::Other("the answer is too long".into())), "{extra}");
            }
            t.join().unwrap();
        }

        // short `delta` lines over the limit together are fine: the limit is per line
        let line = format!("{{\"delta\":\"{}\"}}\n", "d".repeat(1000));
        let n = MAX_REPLY / line.len() + 8;
        let mut lines = vec![line.as_bytes().repeat(n)];
        lines.push(b"{\"ok\":true}\n".to_vec());
        let (sock, _dir, t) = raw_program("reply-many-deltas", lines, Duration::from_millis(200));
        let mut relayed = 0usize;
        let mut relay = |_: &str| {
            relayed += 1;
            true
        };
        let r = exchange_as(&sock, &json!({"cmd": "act_run"}), Duration::from_secs(20), None, crate::own_uid(), Some((Intermediate::Delta, &mut relay)));
        assert_eq!(r, Ok(json!({"ok": true})));
        assert_eq!(relayed, n);
        t.join().unwrap();
    }

    /// Review of PR 110, finding 6 (recheck): a socket whose queue is full holds nobody. The connect gives up at the
    /// deadline, no thread is left that could connect later, and when the program finally accepts, no request is found
    /// on any connection
    #[test]
    fn a_full_queue_ends_at_the_deadline_and_nothing_is_sent_later() {
        let dir = std::env::temp_dir().join(format!("dictate-tool-test-{}-fullqueue", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let _guard = PrivateDir(dir.clone());
        let sock = dir.join("p.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        // a short queue: the default one holds more connections than a process may have files open (often 1024)
        // SAFETY: `listen` on a socket that is open and listens already only sets the length of its queue
        assert_eq!(unsafe { libc::listen(std::os::fd::AsRawFd::as_raw_fd(&listener), 4) }, 0);
        // fill the queue: the program never accepts
        let mut held = Vec::new();
        let far = Instant::now() + Duration::from_millis(200);
        while let Ok(s) = connect_until(&sock, crate::own_uid(), far, None) {
            held.push(s);
            assert!(held.len() < 100, "the queue never filled");
        }
        assert!(!held.is_empty());
        // the exchange with a full queue: one deadline, no answer, and nobody is left behind
        let started = Instant::now();
        let r = exchange_as(&sock, &json!({"cmd": "pal_chosen", "target_id": "geheim"}), Duration::from_millis(300), None, crate::own_uid(), None);
        assert_eq!(r, Err(ClientErr::NoAnswer));
        assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
        // nothing runs behind the deadline: the client starts no thread at all
        let src = include_str!("client.rs");
        assert!(!src[..src.find("#[cfg(test)]\nmod tests {").unwrap()].contains("spawn("), "the client starts no thread");
        // a cancel ends it as well
        let cancel = AtomicBool::new(true);
        let r = connect_until(&sock, crate::own_uid(), Instant::now() + Duration::from_secs(5), Some(&cancel));
        assert_eq!(r.err(), Some(ClientErr::Cancelled));
        // the program wakes up: every connection that it accepts is silent, none carries the request
        listener.set_nonblocking(true).unwrap();
        let mut seen = 0;
        std::thread::sleep(Duration::from_millis(200));
        while let Ok((mut conn, _)) = listener.accept() {
            conn.set_nonblocking(true).unwrap();
            let mut buf = [0u8; 64];
            assert!(std::io::Read::read(&mut conn, &mut buf).is_err() || buf.iter().all(|b| *b == 0), "a request was sent");
            seen += 1;
        }
        assert!(seen >= held.len());
    }

    /// A program that accepts and reads `slice` bytes every `pause` until the connection ends; counts what it got
    fn slow_reader(tag: &str, slice: usize, pause: Duration) -> (PathBuf, PrivateDir, std::thread::JoinHandle<usize>) {
        let dir = std::env::temp_dir().join(format!("dictate-tool-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let guard = PrivateDir(dir.clone());
        let sock = dir.join("p.sock");
        let l = UnixListener::bind(&sock).unwrap();
        l.set_nonblocking(true).unwrap();
        let t = std::thread::spawn(move || {
            // bounded: a client that never connects must not hang the test
            let limit = Instant::now() + Duration::from_secs(3);
            let mut s = loop {
                match l.accept() {
                    Ok((s, _)) => break s,
                    Err(_) if Instant::now() < limit => std::thread::sleep(Duration::from_millis(10)),
                    Err(_) => return 0,
                }
            };
            s.set_nonblocking(false).unwrap();
            // bounded as well: the client hangs up when it is done
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut got = 0;
            let mut buf = vec![0u8; slice];
            loop {
                std::thread::sleep(pause);
                match std::io::Read::read(&mut s, &mut buf) {
                    Ok(0) | Err(_) => return got,
                    Ok(n) => got += n,
                }
            }
        });
        (sock, guard, t)
    }

    /// Review of PR 110 (second re-check), general client: a cancel that is set before the exchange starts sends nothing,
    /// on a program that accepts at once. Before, the request line went out and only the read noticed the cancel
    #[test]
    fn a_cancel_set_before_the_exchange_sends_nothing() {
        let (sock, _dir, t) = slow_reader("precancel", 1 << 20, Duration::from_millis(50));
        let cancel = AtomicBool::new(true);
        let r = exchange_as(&sock, &json!({"cmd": "x", "text": "geheim"}), Duration::from_secs(3), Some(&cancel), crate::own_uid(), None);
        assert_eq!(r, Err(ClientErr::Cancelled));
        // nothing connected, nothing was read
        assert_eq!(t.join().unwrap(), 0, "a request line was sent although the cancel was set");
    }

    /// Review of PR 110 (second re-check), general client: the deadline binds the whole write, not each attempt. A reader
    /// that takes a little every few milliseconds lets every attempt make progress; the request still ends at the deadline
    #[test]
    fn a_large_request_to_a_slow_reader_ends_at_the_deadline_of_the_whole_exchange() {
        let (sock, _dir, t) = slow_reader("slowwrite", 64 << 10, Duration::from_millis(100));
        let big = "x".repeat(4 << 20);
        let started = Instant::now();
        let r = exchange_as(&sock, &json!({"cmd": "x", "text": big}), Duration::from_millis(600), None, crate::own_uid(), None);
        assert_eq!(r, Err(ClientErr::NoAnswer));
        assert!(started.elapsed() < Duration::from_millis(1500), "{:?}", started.elapsed());
        assert!(t.join().unwrap() < (4 << 20), "the whole request was delivered");
    }

    /// The same write, ended by a cancel that arrives while the bytes are on their way
    #[test]
    fn a_cancel_during_the_write_ends_it_within_a_slice() {
        let (sock, _dir, t) = slow_reader("cancelwrite", 64 << 10, Duration::from_millis(100));
        let big = "x".repeat(4 << 20);
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            c.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        let r = exchange_as(&sock, &json!({"cmd": "x", "text": big}), Duration::from_secs(20), Some(&cancel), crate::own_uid(), None);
        canceller.join().unwrap();
        assert_eq!(r, Err(ClientErr::Cancelled));
        assert!(started.elapsed() < Duration::from_millis(1500), "{:?}", started.elapsed());
        assert!(t.join().unwrap() < (4 << 20));
    }

    /// A missing socket and a socket without a program behind it are named as before
    #[test]
    fn connect_until_names_a_missing_or_dead_socket() {
        let dir = std::env::temp_dir().join(format!("dictate-tool-test-{}-deadsock", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let _guard = PrivateDir(dir.clone());
        let far = Instant::now() + Duration::from_secs(1);
        assert_eq!(connect_until(&dir.join("none.sock"), crate::own_uid(), far, None).err(), Some(ClientErr::Missing));
        drop(UnixListener::bind(dir.join("dead.sock")).unwrap());
        assert_eq!(connect_until(&dir.join("dead.sock"), crate::own_uid(), far, None).err(), Some(ClientErr::NotRunning));
    }

    /// Review of PR 110, finding 6: `pal_chosen` against a program that accepts and never answers ends at its own
    /// deadline, not later
    #[test]
    fn recording_a_choice_is_bounded_by_its_deadline() {
        let (sock, _dir, t) = raw_program("chosen-silent", vec![], Duration::from_secs(4));
        let ep = Endpoint { socket: Socket::Own(sock), config: None };
        let started = Instant::now();
        assert_eq!(record_chosen(&ep, "launch_app", "x"), Err("no answer in time"));
        assert!(started.elapsed() < CHOSEN_WAIT + Duration::from_secs(1), "{:?}", started.elapsed());
        t.join().unwrap();
    }
}
