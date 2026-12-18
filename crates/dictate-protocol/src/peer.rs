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

/// Without an absolute `XDG_RUNTIME_DIR` there is no private place for the sockets; [`no_runtime_dir`] adds the variable
/// that names a path instead.
pub const NO_RUNTIME_DIR: &str = "XDG_RUNTIME_DIR is not set or not an absolute path: dictate keeps its sockets only there";

/// [`NO_RUNTIME_DIR`] with the variable `var` that names the path of this program instead (`DICTATE_SOCKET`,
/// `DICTATE_UI_SOCKET`, `DICTATE_SETTINGS_LOCK`).
pub fn no_runtime_dir(var: &str) -> String {
    format!("{NO_RUNTIME_DIR} (start it in the user session, or set {var} to a path in a directory of mode 0700 that you own)")
}
/// A client found a process of another user behind the socket and sent nothing.
pub const OTHER_USER: &str = "the socket belongs to a process of another user, nothing was sent";
/// The only line a server writes to a client of another user before it closes the connection.
pub const REFUSED: &str = "refused: dictate serves only the user who runs it";

/// `$XDG_RUNTIME_DIR/dictate`, the directory of the control sockets, from the environment; the error names `var`
/// ([`no_runtime_dir`]).
pub fn runtime_dir(var: &str) -> Result<PathBuf, String> {
    runtime_dir_from(std::env::var_os("XDG_RUNTIME_DIR"), var)
}

/// [`runtime_dir`] from the value of `XDG_RUNTIME_DIR`: only an absolute path counts, never a fallback.
pub fn runtime_dir_from(xdg_runtime_dir: Option<OsString>, var: &str) -> Result<PathBuf, String> {
    match xdg_runtime_dir.map(PathBuf::from).filter(|d| d.is_absolute()) {
        Some(d) => Ok(d.join("dictate")),
        None => Err(no_runtime_dir(var)),
    }
}

/// A socket path: the value of the override variable `var` (`own`) if set and not empty (tests and private instances name
/// their own), else `name` in [`runtime_dir_from`].
pub fn socket_path_from(var: &str, own: Option<OsString>, xdg_runtime_dir: Option<OsString>, name: &str) -> Result<PathBuf, String> {
    if let Some(p) = own.filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    runtime_dir_from(xdg_runtime_dir, var).map(|d| d.join(name))
}

/// The directory a socket or lock file at `path` lies in; a bare file name lies in the working directory `.` (review of
/// block 9a, N2), which is checked like any other.
pub fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    }
}

/// The directory of a socket or lock file of dictate: created with mode 0700 if missing, else it must be a directory (not a
/// symbolic link) that this user owns and that is closed to everyone else (mode 0700 or narrower). Anything else is an
/// error and the directory is not used: in a directory that another user owns or may write, that user could place or
/// replace the socket, or a link in place of a lock file (review of block 9a, N1). The daemon, the overlay and the
/// settings window all check their directory here.
pub fn private_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let refused = || format!("{} must be a directory owned by you with mode 0700 (it is not used)", dir.display());
    let m = match std::fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
            std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?
        }
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    if !m.is_dir() || m.uid() != own_uid() || m.mode() & 0o077 != 0 {
        return Err(refused());
    }
    Ok(())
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
        let v = "DICTATE_SOCKET";
        assert_eq!(runtime_dir_from(run.clone(), v).unwrap(), PathBuf::from("/run/user/1000/dictate"));
        assert_eq!(socket_path_from(v, None, run.clone(), "control.sock").unwrap(), PathBuf::from("/run/user/1000/dictate/control.sock"));
        assert_eq!(socket_path_from(v, Some(OsString::from("/x/c.sock")), None, "control.sock").unwrap(), PathBuf::from("/x/c.sock"));
        assert_eq!(socket_path_from(v, Some(OsString::new()), run, "ui.sock").unwrap(), PathBuf::from("/run/user/1000/dictate/ui.sock"));
        for bad in [None, Some(OsString::new()), Some(OsString::from("relative/run"))] {
            // the message names the variable of this program
            let e = socket_path_from("DICTATE_UI_SOCKET", None, bad.clone(), "ui.sock").unwrap_err();
            assert!(e.starts_with(NO_RUNTIME_DIR) && e.contains("set DICTATE_UI_SOCKET to") && !e.contains("DICTATE_SOCKET"), "{e}");
            assert_eq!(runtime_dir_from(bad, "DICTATE_SETTINGS_LOCK").unwrap_err(), no_runtime_dir("DICTATE_SETTINGS_LOCK"));
        }
    }

    /// The directory of a socket or lock file (review of block 9a, N1 and N2): created with 0700, used only if this user
    /// owns it, it is no link and nobody else may enter it; a bare file name lies in `.`, which is checked too.
    #[test]
    fn a_socket_directory_is_private_or_not_used() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("private");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        // missing: created with 0700, the missing parents too
        let new = d.join("a/b");
        private_dir(&new).unwrap();
        assert_eq!(mode(&new), 0o700);
        // open to others: refused and left as it is
        let open = d.join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(private_dir(&open).unwrap_err(), format!("{} must be a directory owned by you with mode 0700 (it is not used)", open.display()));
        assert_eq!(mode(&open), 0o755);
        // a link to a private directory, and a file: refused
        let link = d.join("link");
        std::os::unix::fs::symlink(&new, &link).unwrap();
        assert!(private_dir(&link).is_err());
        let file = d.join("file");
        std::fs::write(&file, "").unwrap();
        assert!(private_dir(&file).is_err());
        // a directory of another user (root's `/`, unless the test runs as root)
        if own_uid() != 0 {
            assert!(private_dir(Path::new("/")).is_err());
        }
        // a bare file name lies in the working directory
        assert_eq!(parent_dir(Path::new("c.sock")), Path::new("."));
        assert_eq!(parent_dir(Path::new("/x/c.sock")), Path::new("/x"));
        assert_eq!(parent_dir(Path::new("x/c.sock")), Path::new("x"));
        std::fs::remove_dir_all(&d).unwrap();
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
