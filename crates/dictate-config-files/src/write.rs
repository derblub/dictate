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

//! Writing a new file: under a lock, reread under it, owner-only, atomic, and never through a link.

use crate::{parse, ConfigSet, File, SCHEMA_KEY, SCHEMA_VERSION};
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};
use toml_edit::DocumentMut;

/// How long a writer waits for another one. A write takes milliseconds, so this only ends when something hangs.
pub const LOCK_WAIT: Duration = Duration::from_secs(5);

/// The lock on one file, held until it drops (or the process ends). The lock file `<name>.lock` stays: removing it would
/// let two writers hold locks on two different files of the same name.
#[derive(Debug)]
pub struct Lock {
    _file: std::fs::File,
}

impl ConfigSet {
    /// Takes the lock of `file`, waiting at most [`LOCK_WAIT`].
    pub fn lock(&self, file: File) -> Result<Lock, String> {
        self.lock_within(file, LOCK_WAIT)
    }

    pub(crate) fn lock_within(&self, file: File, wait: Duration) -> Result<Lock, String> {
        let path = self.writable(file)?;
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        let lock = path.with_file_name(format!("{}.lock", file.name()));
        let failed = |e: std::io::Error| format!("locking {}: {e}", lock.display());
        let f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&lock)
            .map_err(failed)?;
        let end = Instant::now() + wait;
        loop {
            match f.try_lock() {
                Ok(()) => return Ok(Lock { _file: f }),
                Err(std::fs::TryLockError::WouldBlock) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
                Err(std::fs::TryLockError::WouldBlock) => return Err(format!("{} is being saved by another program, nothing written", path.display())),
                Err(std::fs::TryLockError::Error(e)) => return Err(failed(e)),
            }
        }
    }

    /// The path of `file` if it may be written: a single-file configuration has none, and a link or anything else that is
    /// no regular file is refused (a rename would replace a link, following it would write somewhere else).
    fn writable(&self, file: File) -> Result<std::path::PathBuf, String> {
        let path = self.path(file).ok_or_else(|| format!("{} holds every section, there is no {}", self.base().display(), file.name()))?;
        match std::fs::symlink_metadata(&path) {
            Ok(m) if !m.is_file() => Err(format!("{} is a link or no regular file, nothing written", path.display())),
            Ok(_) => Ok(path),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(path),
            Err(e) => Err(format!("reading {}: {e}", path.display())),
        }
    }

    /// Writes `text` as the whole of `file` (0600, atomic). `_lock` is the lock of the same file, taken before the content
    /// that `text` is based on was read.
    pub fn write(&self, file: File, text: &str, _lock: &Lock) -> Result<(), String> {
        let path = self.writable(file)?;
        dictate_socket::private_file::write_atomic(&path, text.as_bytes()).map_err(|e| format!("writing {}: {e}", path.display()))
    }

    /// Changes `file`: takes its lock, reads it again, lets `change` edit the document, lets `check` judge the new text,
    /// and writes. So two windows that change different keys lose nothing. A missing file starts with its keys from the
    /// old one ([`ConfigSet::seed`]). Any error writes nothing.
    pub fn update(
        &self,
        file: File,
        change: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
        check: impl FnOnce(&str) -> Result<(), String>,
    ) -> Result<(), String> {
        let lock = self.lock(file)?;
        let before = self.read(file)?;
        let text = match &before {
            Some(t) => t.clone(),
            None => toml::to_string_pretty(&self.seed(file)?).map_err(|_| format!("cannot take over the keys of {}", file.name()))?,
        };
        let named = |e: String| format!("{}: {e}", self.base().with_file_name(file.name()).display());
        // first with the parser whose message quotes nothing of the file
        parse(&text).map_err(named)?;
        let mut doc: DocumentMut = text.parse().map_err(|_| named("not a valid TOML file".into()))?;
        change(&mut doc)?;
        if doc.get(SCHEMA_KEY).is_none() {
            doc.insert(SCHEMA_KEY, toml_edit::value(SCHEMA_VERSION));
        }
        let after = doc.to_string();
        check(&after)?;
        if before.as_deref() == Some(after.as_str()) {
            return Ok(());
        }
        self.write(file, &after, &lock)
    }
}
