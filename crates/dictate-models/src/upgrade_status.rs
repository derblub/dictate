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

//! What the download helper (`dictate-model-download`) tells dictation about the fp32 encoder: one small private file next to
//! the model, `.dictate-fp32-status.json`, and a lock that the helper holds as long as it lives.
//!
//! The file crosses a border between two programs, so the reader takes nothing from it but one of the eight states and a
//! number: no text, no path. It opens the file without following links, wants a private regular file of its own user with at
//! most [`LIMIT`] bytes, and limits the number to the size of the encoder pair. The file never decides which encoder is
//! loaded; only the verification receipt does.

use crate::FP32_BYTES;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const STATUS: &str = ".dictate-fp32-status.json";
const PART: &str = ".dictate-fp32-status.part";
const LOCK: &str = ".dictate-fp32-status.lock";
const LIMIT: u64 = 256;
/// A finished helper may have ended before the daemon it was started with looked at the clock.
const START_SKEW: Duration = Duration::from_secs(30);
/// Between two reports of the same download.
const REPORT_EVERY: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "bytes", rename_all = "snake_case", deny_unknown_fields)]
pub enum State {
    /// Another installer (the settings window) works on the same model.
    Waiting,
    Checking,
    /// Bytes of the encoder pair that are done.
    Downloading(u64),
    Ready,
    /// A failure less than 15 minutes ago: the next start may try again.
    Deferred,
    Failed,
    /// This try ended before anything was transferred (no network, no free space). The unit tries again by itself.
    Retrying,
    /// Ended before it was done, by a stop or a crash. The next start goes on.
    Stopped,
}

impl State {
    pub fn running(self) -> bool {
        matches!(self, Self::Waiting | Self::Checking | Self::Downloading(_))
    }
}

fn open_lock(dir: &Path, create: bool) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(create)
        .create(create)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(LOCK))
}

/// The helper's side. Lives as long as the helper works; the last state is written before the lock goes.
pub struct Reporter {
    dir: PathBuf,
    last: Option<(State, Instant)>,
    _lock: File,
}

impl Reporter {
    /// `None`: another helper is at work and reports.
    pub fn open(dir: &Path) -> io::Result<Option<Self>> {
        let lock = open_lock(dir, true)?;
        // A reader holds the lock for a moment while it asks, so one refusal means nothing.
        let until = Instant::now() + Duration::from_millis(500);
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
                Err(TryLockError::WouldBlock) => return Ok(None),
                Err(TryLockError::Error(error)) => return Err(error),
            }
        }
        let mut reporter = Self { dir: dir.to_owned(), last: None, _lock: lock };
        reporter.set(State::Checking);
        Ok(Some(reporter))
    }

    /// A report that cannot be written never ends the download; the old one goes, so nothing outdated is shown.
    pub fn set(&mut self, state: State) {
        if let Some((last, at)) = self.last {
            let same_kind = matches!((last, state), (State::Downloading(_), State::Downloading(_)));
            if last == state || (same_kind && at.elapsed() < REPORT_EVERY) {
                return;
            }
        }
        self.last = Some((state, Instant::now()));
        if self.write(state).is_err() {
            let _ = fs::remove_file(self.dir.join(PART));
            let _ = fs::remove_file(self.dir.join(STATUS));
        }
    }

    fn write(&self, state: State) -> io::Result<()> {
        let part = self.dir.join(PART);
        // Left by a helper that was killed while it wrote; only the owner of the lock gets here.
        let _ = fs::remove_file(&part);
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
        file.write_all(&serde_json::to_vec(&state)?)?;
        fs::rename(part, self.dir.join(STATUS))
    }
}

/// Whether a helper is at work. The lock ends with its process, however that ends.
fn alive(dir: &Path) -> bool {
    open_lock(dir, false).is_ok_and(|lock| matches!(lock.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

fn load(dir: &Path) -> Option<(State, SystemTime)> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(dir.join(STATUS)).ok()?;
    let meta = file.metadata().ok()?;
    // SAFETY: geteuid has no arguments, touches no memory and cannot fail.
    let own = unsafe { libc::geteuid() };
    if !meta.is_file() || meta.uid() != own || meta.mode() & 0o077 != 0 || meta.nlink() != 1 || meta.len() > LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(LIMIT).read_to_end(&mut bytes).ok()?;
    let state = match serde_json::from_slice(&bytes).ok()? {
        State::Downloading(done) => State::Downloading(done.min(FP32_BYTES)),
        state => state,
    };
    Some((state, meta.modified().ok()?))
}

/// The state of the helper for a daemon that runs since `since`. `None`: no helper has worked for this daemon.
pub fn read(dir: &Path, since: SystemTime) -> Option<State> {
    // The lock first: a helper that ends in between has written its last state before the lock went.
    if alive(dir) {
        return Some(load(dir).map(|(state, _)| state).filter(|state| state.running()).unwrap_or(State::Checking));
    }
    let (state, written) = load(dir)?;
    if state.running() {
        // Either a helper that has just started, or one that was killed.
        return Some(if alive(dir) { state } else { State::Stopped }).filter(|state| state.running() || recent(written, since));
    }
    recent(written, since).then_some(state)
}

fn recent(written: SystemTime, since: SystemTime) -> bool {
    written + START_SKEW >= since
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("dictate-upgrade-status-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn plant(dir: &Path, text: &str) {
        let path = dir.join(STATUS);
        let _ = fs::remove_file(&path);
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn a_running_state_counts_only_while_the_helper_lives() {
        let dir = Dir::new("alive");
        let now = SystemTime::now();
        assert_eq!(read(&dir.0, now), None);
        let mut reporter = Reporter::open(&dir.0).unwrap().unwrap();
        assert_eq!(read(&dir.0, now), Some(State::Checking));
        assert!(Reporter::open(&dir.0).unwrap().is_none(), "one helper at a time");
        reporter.set(State::Downloading(7));
        assert_eq!(read(&dir.0, now), Some(State::Downloading(7)));
        // A helper at work counts however long ago it wrote.
        assert_eq!(read(&dir.0, now + Duration::from_secs(3600)), Some(State::Downloading(7)));
        drop(reporter);
        assert_eq!(read(&dir.0, now), Some(State::Stopped), "killed in the middle of a download");
        assert_eq!(read(&dir.0, now + Duration::from_secs(3600)), None, "an earlier daemon's helper");
        let mut reporter = Reporter::open(&dir.0).unwrap().unwrap();
        reporter.set(State::Failed);
        drop(reporter);
        assert_eq!(read(&dir.0, now), Some(State::Failed));
        assert_eq!(read(&dir.0, now + Duration::from_secs(3600)), None);
    }

    #[test]
    fn the_file_is_private_and_replaces_what_a_killed_helper_left() {
        let dir = Dir::new("private");
        let outside = dir.0.join("outside");
        fs::write(&outside, b"untouched").unwrap();
        symlink(&outside, dir.0.join(PART)).unwrap();
        symlink(&outside, dir.0.join(STATUS)).unwrap();
        drop(Reporter::open(&dir.0).unwrap().unwrap());
        for name in [STATUS, LOCK] {
            let meta = dir.0.join(name).symlink_metadata().unwrap();
            assert!(meta.is_file(), "{name}");
            assert_eq!(meta.mode() & 0o777, 0o600, "{name}");
        }
        assert!(!dir.0.join(PART).exists());
        assert_eq!(fs::read(outside).unwrap(), b"untouched");
    }

    #[test]
    fn a_link_in_place_of_the_lock_is_refused() {
        let dir = Dir::new("lock-link");
        symlink(dir.0.join("elsewhere"), dir.0.join(LOCK)).unwrap();
        assert!(Reporter::open(&dir.0).is_err());
        assert!(!dir.0.join("elsewhere").exists());
        assert!(!alive(&dir.0));
    }

    #[test]
    fn untrusted_content_gives_a_known_state_or_none() {
        let dir = Dir::new("untrusted");
        let now = SystemTime::now();
        plant(&dir.0, r#"{"state":"ready"}"#);
        assert_eq!(read(&dir.0, now), Some(State::Ready));
        for text in [
            "",
            "null",
            "[]",
            r#"{"state":"ready","label":"Run this command"}"#,
            r#"{"state":"unknown"}"#,
            r#"{"state":"downloading"}"#,
            r#"{"state":"downloading","bytes":-1}"#,
            r#"{"state":"downloading","bytes":1e99}"#,
            r#"{"state":"ready"} {"state":"ready"}"#,
        ] {
            plant(&dir.0, text);
            assert_eq!(read(&dir.0, now), None, "{text}");
        }
        plant(&dir.0, &format!(r#"{{"state":"ready"}}{}"#, " ".repeat(LIMIT as usize)));
        assert_eq!(read(&dir.0, now), None, "too long");
        plant(&dir.0, &format!(r#"{{"state":"downloading","bytes":{}}}"#, u64::MAX));
        assert_eq!(load(&dir.0).unwrap().0, State::Downloading(FP32_BYTES));
    }

    #[test]
    fn a_file_that_is_shared_linked_or_no_file_is_not_read() {
        let dir = Dir::new("kind");
        let now = SystemTime::now();
        let status = dir.0.join(STATUS);
        plant(&dir.0, r#"{"state":"ready"}"#);
        fs::set_permissions(&status, fs::Permissions::from_mode(0o620)).unwrap();
        assert_eq!(read(&dir.0, now), None, "writable for others");
        fs::set_permissions(&status, fs::Permissions::from_mode(0o600)).unwrap();
        fs::hard_link(&status, dir.0.join("second")).unwrap();
        assert_eq!(read(&dir.0, now), None, "a second name");
        fs::rename(dir.0.join("second"), dir.0.join("target")).unwrap();
        fs::remove_file(&status).unwrap();
        symlink(dir.0.join("target"), &status).unwrap();
        assert_eq!(read(&dir.0, now), None, "a link");
        fs::remove_file(&status).unwrap();
        fs::create_dir(&status).unwrap();
        assert_eq!(read(&dir.0, now), None, "a folder");
    }
}
