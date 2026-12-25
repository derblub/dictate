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

//! What every program of dictate needs at a Unix socket (plan, block 9: one leaf crate instead of a copy per tool):
//!
//! - who is at the other end ([`peer_uid`], [`check`]): only the user who runs a program may talk to it, and a client
//!   sends nothing to a process of another user;
//! - where a socket or lock file may lie ([`private_dir`]): only in a directory that this user owns and that nobody else
//!   may enter;
//! - the server of the tools ([`server`]): a socket with mode 0600 from the start, a lock file, socket activation, the
//!   uid check on every connection, a limited number of connections and one deadline per request line.
//! - the hang-up watch of a running request ([`watch`]): the client closed the connection or the deadline passed.
//! - owner-only atomic file writes ([`private_file`], block 10a): the state files of the tools (the palette's
//!   `frecency.json`, the diagnosis boot hint); pure `std`, so the crate gets no dependency from it.
//!
//! The crate links only `dictate-guard` (to wipe lines after use), `serde_json`, `libc` and `tracing`, so that every tool
//! may link it (`scripts/deps-policy.txt`).

use std::io::{Error, ErrorKind};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;

pub mod client;
pub mod clock;
pub mod panel;
pub mod private_file;
pub mod server;
pub mod settings_window;
pub mod watch;
// the guard of the test directories, shared by the tests of every crate (only for tests, std only)
#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;

/// A client found a process of another user behind the socket and sent nothing.
pub const OTHER_USER: &str = "the socket belongs to a process of another user, nothing was sent";

/// No core dump of this process and of the children it starts later: the memory of the programs holds dictated text,
/// reports and keys. The units set `LimitCORE=0`; this covers a start by hand (security review of PR 111). Called first
/// thing in `main`. The limit is the hard one as well, so nothing in the process raises it again
pub fn no_core_dump() {
    let mut now = libc::rlimit { rlim_cur: 1, rlim_max: 1 };
    // SAFETY: getrlimit writes into the valid rlimit it is given
    if unsafe { libc::getrlimit(libc::RLIMIT_CORE, &raw mut now) } == 0 && now.rlim_max == 0 {
        // the unit has set it (its filter of system calls may refuse `setrlimit`)
        return;
    }
    let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: setrlimit reads a valid rlimit; lowering a limit needs no right, and a failure changes nothing
    if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &raw const none) } != 0 {
        tracing::warn!("cannot switch off core dumps: {}", std::io::Error::last_os_error());
    }
}

/// The uid of this process.
pub fn own_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail
    unsafe { libc::getuid() }
}

/// The uid of the process at the other end of a connection (`SO_PEERCRED`).
pub fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
    peer_cred(stream).map(|c| c.uid)
}

/// The process id of the other end of a connection, as it was when the connection was made (`SO_PEERCRED`); the panel
/// session compares it with the process of the focused window ([`panel`]).
pub fn peer_pid(stream: &UnixStream) -> std::io::Result<u32> {
    peer_cred(stream).and_then(|c| pid_of(c.pid))
}

/// A process id of `SO_PEERCRED` as a number: a positive one only. The kernel reports 0 for a process outside of this
/// process's PID namespace, and no window of a compositor has the process id 0, so a session of such a process could
/// never pass the window check; it is refused here instead of by that coincidence (review of block 9c-2b-1, N4).
pub fn pid_of(pid: libc::pid_t) -> std::io::Result<u32> {
    match u32::try_from(pid) {
        Ok(p) if p > 0 => Ok(p),
        _ => Err(Error::new(ErrorKind::InvalidData, "no process id")),
    }
}

fn peer_cred(stream: &UnixStream) -> std::io::Result<libc::ucred> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for writing and `len` is the size of `cred`
    let rc = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &mut len) };
    if rc != 0 {
        return Err(Error::last_os_error());
    }
    Ok(cred)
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

/// The directory a socket or lock file at `path` lies in; a bare file name lies in the working directory `.` (review of
/// block 9a, N2), which is checked like any other.
pub fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    }
}

/// The directory of a socket or lock file of dictate ([`private_dir_for`] this user): created with mode 0700 if missing,
/// else it must be a directory (not a symbolic link) that this user owns and that is closed to everyone else (mode 0700
/// or narrower). Anything else is an error and the directory is not used: in a directory that another user owns or may
/// write, that user could place or replace the socket, or a link in place of a lock file (review of block 9a, N1).
///
/// Only this directory is checked, not the ones above it (review of block 9a, Q2). The default places lie in
/// `$XDG_RUNTIME_DIR`, which logind creates with mode 0700 for the user alone. A path that an override variable names
/// (`DICTATE_SOCKET`, `DICTATE_UI_SOCKET`, `DICTATE_SETTINGS_LOCK`, `DICTATE_TEXT_SOCKET`, `--socket`) under a directory
/// that another user may write, such as `/tmp/theirs/mine/c.sock`, lets that user rename or replace the checked
/// directory between the check and the `bind`. The clients still check the uid of the server and lock files are opened
/// without following links, so the worst outcome is a refused start; the known limit is documented, not checked.
pub fn private_dir(dir: &Path) -> Result<(), String> {
    private_dir_for(dir, own_uid())
}

/// [`private_dir`] for a directory that `uid` must own (tests pass another uid than their own to see the owner check
/// alone, without root; review of block 9a, Q1).
pub fn private_dir_for(dir: &Path, uid: u32) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let m = match std::fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
            std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?
        }
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    if !m.is_dir() || m.uid() != uid || m.mode() & 0o077 != 0 {
        return Err(format!("{} must be a directory owned by you with mode 0700 (it is not used)", dir.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    /// Not created: the tests create it with the mode they need.
    fn dir(tag: &str) -> TestDir {
        TestDir::at(std::env::temp_dir().join(format!("dictate-socket-{tag}-{}", std::process::id())))
    }

    /// The directory of a socket or lock file (review of block 9a, N1, N2 and Q1): created with 0700, used only if the
    /// user owns it, it is no link and nobody else may enter it; a bare file name lies in `.`.
    #[test]
    fn a_socket_directory_is_private_or_not_used() {
        let d = dir("private");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        // missing: created with 0700, the missing parents too
        let new = d.join("a/b");
        private_dir(&new).unwrap();
        assert_eq!(mode(&new), 0o700);
        let refused = |p: &Path| format!("{} must be a directory owned by you with mode 0700 (it is not used)", p.display());
        // the owner alone decides: the same private directory for another uid is refused, on any machine without root
        assert_eq!(private_dir_for(&new, own_uid().wrapping_add(1)).unwrap_err(), refused(&new));
        // open to others: refused and left as it is
        let open = d.join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(private_dir(&open).unwrap_err(), refused(&open));
        assert_eq!(mode(&open), 0o755);
        // a link to a private directory, and a file: refused
        let link = d.join("link");
        std::os::unix::fs::symlink(&new, &link).unwrap();
        assert_eq!(private_dir(&link).unwrap_err(), refused(&link));
        let file = d.join("file");
        std::fs::write(&file, "").unwrap();
        assert_eq!(private_dir(&file).unwrap_err(), refused(&file));
        // a bare file name lies in the working directory
        assert_eq!(parent_dir(Path::new("c.sock")), Path::new("."));
        assert_eq!(parent_dir(Path::new("/x/c.sock")), Path::new("/x"));
        assert_eq!(parent_dir(Path::new("x/c.sock")), Path::new("x"));
    }

    #[test]
    fn the_check_compares_the_uid_of_the_other_end() {
        let d = dir("check");
        private_dir(&d).unwrap();
        let sock = d.join("s.sock");
        let l = UnixListener::bind(&sock).unwrap();
        let c = UnixStream::connect(&sock).unwrap();
        let (s, _) = l.accept().unwrap();
        assert_eq!(peer_uid(&c).unwrap(), own_uid());
        assert_eq!(peer_pid(&s).unwrap(), std::process::id());
        // a peer outside of the PID namespace has the id 0 (and a negative id is no process either)
        assert_eq!(pid_of(1).unwrap(), 1);
        for bad in [0, -1] {
            assert_eq!(pid_of(bad).unwrap_err().kind(), ErrorKind::InvalidData, "{bad}");
        }
        assert!(check(&c, own_uid()).is_ok());
        let e = check(&s, own_uid().wrapping_add(1)).unwrap_err();
        assert_eq!((e.kind(), e.to_string()), (ErrorKind::PermissionDenied, OTHER_USER.to_string()));
    }
}
