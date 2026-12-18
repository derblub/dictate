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

//! Who is at the other end of a socket of dictate (review of block 8 and its re-check): the daemon's control socket and
//! the control socket of the overlay lie in `$XDG_RUNTIME_DIR/dictate` (mode 0700), never in a shared directory such as
//! `/tmp`, and both sides of a connection check the uid of the other process (`SO_PEERCRED`) before they read or write a
//! line. A client sends nothing to a process of another user, a server answers a client of another user only with
//! [`REFUSED`] and closes the connection.

use std::ffi::OsString;
use std::io::{Error, ErrorKind};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

/// Without an absolute `XDG_RUNTIME_DIR` there is no private place for the sockets.
pub const NO_RUNTIME_DIR: &str =
    "XDG_RUNTIME_DIR is not set or not an absolute path: dictate keeps its sockets only there (start it in the user session, or set DICTATE_SOCKET and DICTATE_UI_SOCKET)";
/// A client found a process of another user behind the socket and sent nothing.
pub const OTHER_USER: &str = "the socket belongs to a process of another user, nothing was sent";
/// The only line a server writes to a client of another user before it closes the connection.
pub const REFUSED: &str = "refused: dictate serves only the user who runs it";

/// `$XDG_RUNTIME_DIR/dictate`, the directory of the control sockets, from the environment.
pub fn runtime_dir() -> Result<PathBuf, String> {
    runtime_dir_from(std::env::var_os("XDG_RUNTIME_DIR"))
}

/// [`runtime_dir`] from the value of `XDG_RUNTIME_DIR`: only an absolute path counts, never a fallback.
pub fn runtime_dir_from(xdg_runtime_dir: Option<OsString>) -> Result<PathBuf, String> {
    match xdg_runtime_dir.map(PathBuf::from).filter(|d| d.is_absolute()) {
        Some(d) => Ok(d.join("dictate")),
        None => Err(NO_RUNTIME_DIR.into()),
    }
}

/// A socket path: the value of the override variable if set and not empty (tests and private instances name their own),
/// else `name` in [`runtime_dir_from`].
pub fn socket_path_from(own: Option<OsString>, xdg_runtime_dir: Option<OsString>, name: &str) -> Result<PathBuf, String> {
    if let Some(p) = own.filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    runtime_dir_from(xdg_runtime_dir).map(|d| d.join(name))
}

/// The uid of this process.
pub fn own_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail
    unsafe { libc::getuid() }
}

/// The uid of the process at the other end of a connection (`SO_PEERCRED`).
pub fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for writing and `len` is the size of `cred`
    let rc = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &mut len) };
    if rc != 0 {
        return Err(Error::last_os_error());
    }
    Ok(cred.uid)
}

/// `Ok` if the process at the other end runs as `uid`; an error of kind `PermissionDenied` ([`OTHER_USER`]) if not,
/// and the error of `getsockopt` if the credentials cannot be read (then nothing is trusted either).
pub fn check(stream: &UnixStream, uid: u32) -> std::io::Result<()> {
    if peer_uid(stream)? == uid {
        Ok(())
    } else {
        Err(Error::new(ErrorKind::PermissionDenied, OTHER_USER))
    }
}

/// Connects to `sock` and checks that the process behind it runs as this user ([`connect_as`] with [`own_uid`]).
pub fn connect(sock: &Path) -> std::io::Result<UnixStream> {
    connect_as(sock, own_uid())
}

/// Connects to `sock` and checks that the process behind it runs as `uid` before anything is written. Tests pass another
/// uid than their own to see the refusal.
pub fn connect_as(sock: &Path, uid: u32) -> std::io::Result<UnixStream> {
    let s = UnixStream::connect(sock)?;
    check(&s, uid)?;
    Ok(s)
}

/// Server side: `true` if the client runs as `uid`. Otherwise the client gets the line `{"ok":false,"error":REFUSED}`
/// (a JSON line, so clients of both control sockets can show it) and the caller closes the connection.
pub fn accept(stream: &UnixStream, uid: u32) -> bool {
    if check(stream, uid).is_ok() {
        return true;
    }
    use std::io::Write;
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(1)));
    let _ = writeln!(&mut &*stream, "{}", serde_json::json!({"ok": false, "error": REFUSED}));
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixListener;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dictate-peer-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_sockets_lie_only_in_the_runtime_directory() {
        let run = Some(OsString::from("/run/user/1000"));
        assert_eq!(runtime_dir_from(run.clone()).unwrap(), PathBuf::from("/run/user/1000/dictate"));
        assert_eq!(socket_path_from(None, run.clone(), "control.sock").unwrap(), PathBuf::from("/run/user/1000/dictate/control.sock"));
        assert_eq!(socket_path_from(Some(OsString::from("/x/c.sock")), None, "control.sock").unwrap(), PathBuf::from("/x/c.sock"));
        assert_eq!(socket_path_from(Some(OsString::new()), run, "ui.sock").unwrap(), PathBuf::from("/run/user/1000/dictate/ui.sock"));
        for bad in [None, Some(OsString::new()), Some(OsString::from("relative/run"))] {
            assert_eq!(socket_path_from(None, bad.clone(), "control.sock").unwrap_err(), NO_RUNTIME_DIR);
            assert!(runtime_dir_from(bad).is_err());
        }
    }

    /// A client that finds a process of another uid behind the socket sends nothing: the server reads end of file.
    #[test]
    fn a_client_sends_nothing_to_a_process_of_another_user() {
        let d = dir("client");
        let sock = d.join("s.sock");
        let l = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut got = Vec::new();
            s.read_to_end(&mut got).unwrap();
            got
        });
        let e = connect_as(&sock, own_uid().wrapping_add(1)).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::PermissionDenied);
        assert_eq!(e.to_string(), OTHER_USER);
        assert!(server.join().unwrap().is_empty(), "nothing may reach the server");
        // the own uid passes
        let _l = UnixListener::bind(d.join("t.sock")).unwrap();
        assert!(connect(&d.join("t.sock")).is_ok());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A server answers a client of another uid only with the refusal and reads nothing from it.
    #[test]
    fn a_server_refuses_a_client_of_another_user() {
        let (a, b) = UnixStream::pair().unwrap();
        assert!(!accept(&a, own_uid().wrapping_add(1)));
        drop(a);
        let mut line = String::new();
        BufReader::new(&b).read_line(&mut line).unwrap();
        assert_eq!(line.trim(), format!(r#"{{"error":"{REFUSED}","ok":false}}"#));
        let (a, mut b) = UnixStream::pair().unwrap();
        assert!(accept(&a, own_uid()));
        b.write_all(b"x").unwrap();
    }
}
