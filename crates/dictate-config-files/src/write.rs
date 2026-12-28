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

use crate::{parse, ConfigSet, File, OLD_NAME, SCHEMA_KEY, SCHEMA_VERSION};
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use toml_edit::DocumentMut;

/// How long a writer waits for another one. A write takes milliseconds, so this only ends when something hangs.
pub const LOCK_WAIT: Duration = Duration::from_secs(5);

/// What the lock file says once `file` was written. Only whether it says something counts ([`ConfigSet::lost`]).
fn written(file: File) -> String {
    let then = match file.section() {
        Some(s) => {
            format!("If only the settings file is deleted, dictate reports it as missing and does not use the section [{s}] of {OLD_NAME}. To go back to that section, delete both.\n")
        }
        None if file == File::Dictate => {
            format!("If only the settings file is deleted, dictation reports it as missing and does not use {OLD_NAME} instead. To go back to {OLD_NAME}, delete both.\n")
        }
        None => String::new(),
    };
    format!("dictate has written {} next to this file.\n{then}", file.name())
}

/// What the lock file says while `file` is written for the first time. If that is interrupted before `file` is there, nobody has
/// seen it, so the old file still holds all of its settings ([`ConfigSet::unfinished`]).
fn begun(file: File) -> String {
    format!("dictate has begun to write {} next to this file.\n", file.name())
}

/// The exact input of the window, including comments and the difference between absent and empty.
/// Do not derive Debug. These texts can hold private values.
#[derive(Default, PartialEq, Eq)]
pub struct Snapshot {
    ai: Option<String>,
    own: Option<String>,
    old: Option<String>,
}

impl Snapshot {
    pub fn read(set: &ConfigSet, own: File) -> Result<Self, String> {
        let ai = set.read(File::Ai)?;
        let tool = set.read(own)?;
        let old = if ai.is_none() || tool.is_none() && own.section().is_some() {
            match std::fs::read_to_string(set.base()) {
                Ok(text) => Some(text),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(format!("reading {}: {e}", set.base().display())),
            }
        } else {
            None
        };
        Ok(Self { ai, own: tool, old })
    }

    pub fn matches(&self, set: &ConfigSet, own: File) -> bool {
        Self::read(set, own).is_ok_and(|now| *self == now)
    }
}

/// The lock on one file, held until it drops (or the process ends). The lock file `<name>.lock` stays: removing it would
/// let two writers hold locks on two different files of the same name. It is empty until the file is written for the first
/// time ([`written`]).
#[derive(Debug)]
pub struct Lock {
    file: std::fs::File,
}

/// The lock of the old file ([`ConfigSet::lock_old`]). Dropping it gives the file free.
#[derive(Debug)]
pub struct OldLock {
    _dir: std::fs::File,
}

/// Waits for the lock on `f`: `false` if somebody else still has it after `wait`.
fn wait_for(f: &std::fs::File, wait: Duration) -> std::io::Result<bool> {
    let end = Instant::now() + wait;
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(true),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
            Err(std::fs::TryLockError::WouldBlock) => return Ok(false),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

fn busy(path: &Path) -> String {
    format!("{} is being saved by another program, nothing written", path.display())
}

impl Lock {
    /// Whether the lock file says that `file` was written ([`written`], or anything else but [`begun`]).
    fn marked(&self, file: File) -> std::io::Result<bool> {
        let text = begun(file);
        let mut start = vec![0; text.len()];
        let len = self.file.metadata()?.len();
        let is_begun = len == text.len() as u64 && self.file.read_exact_at(&mut start, 0).is_ok() && start == text.as_bytes();
        Ok(len > 0 && !is_begun)
    }

    fn empty(&self) -> std::io::Result<bool> {
        Ok(self.file.metadata()?.len() == 0)
    }

    /// Replaces the mark. In between the file is never empty.
    fn mark(&self, text: &str) -> std::io::Result<()> {
        self.file.write_all_at(text.as_bytes(), 0)?;
        self.file.set_len(text.len() as u64)?;
        self.file.sync_all()
    }

    fn clear(&self) -> std::io::Result<()> {
        self.file.set_len(0)?;
        self.file.sync_all()
    }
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
        let lock = self.lock_path(file).unwrap_or_default();
        let failed = |e: std::io::Error| format!("locking {}: {e}", lock.display());
        if std::fs::symlink_metadata(&lock).is_ok_and(|m| !m.is_file()) {
            // the lock file is the mark as well
            let then = match file.section().filter(|_| self.lost(file)) {
                Some(s) => {
                    let provider = if file == File::Ai { " with its provider" } else { "" };
                    format!(". Until the next save the old section [{s}] of {OLD_NAME}{provider} holds again")
                }
                None => String::new(),
            };
            return Err(format!("{} is a link or no regular file. Delete it, a program makes a new one{then}", lock.display()));
        }
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&lock)
            .map_err(failed)?;
        match wait_for(&f, wait) {
            Ok(true) => Ok(Lock { file: f }),
            Ok(false) => Err(busy(&path)),
            Err(e) => Err(failed(e)),
        }
    }

    /// Keeps everybody else from writing the old file, or from splitting it meanwhile. The lock is on the folder itself: a lock file would
    /// be new in the folder of a user who never splits the file. `None`: this file is never split, or its folder
    /// does not exist or cannot be locked, so that a save goes on as it did before there was a split. Whoever wants the
    /// lock of `dictate.toml` as well takes that one first.
    pub fn lock_old(&self) -> Result<Option<OldLock>, String> {
        self.lock_old_within(LOCK_WAIT)
    }

    pub(crate) fn lock_old_within(&self, wait: Duration) -> Result<Option<OldLock>, String> {
        let dir = self.base().parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let Some(dir) = self.path(File::Dictate).and_then(|_| OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(dir).ok()) else {
            return Ok(None);
        };
        match wait_for(&dir, wait) {
            Ok(true) => Ok(Some(OldLock { _dir: dir })),
            Ok(false) => Err(busy(self.base())),
            Err(_) => Ok(None),
        }
    }

    fn lock_path(&self, file: File) -> Option<PathBuf> {
        self.path(file).map(|p| p.with_file_name(format!("{}.lock", file.name())))
    }

    /// Whether a program has written `file` and it is gone. Its lock file remembers that, whatever other files there are, so
    /// that nobody falls back to the old section unnoticed. A file made by hand counts from the first write of a program on.
    pub fn lost(&self, file: File) -> bool {
        !self.has(file) && self.was_written(file)
    }

    /// The lock file that a user deletes to use the old file again, if `dictate.toml` is lost.
    pub fn dictation_is_lost(&self) -> Option<PathBuf> {
        self.lock_path(File::Dictate).filter(|_| self.lost(File::Dictate))
    }

    /// Whether the lock file of `file` has the mark [`written`]. Only an empty regular file or none says that nothing was
    /// written yet. Anything else in its place, such as the link of a dotfile manager, counts as the mark: rather no AI and a
    /// message than an old section that sends to the wrong server.
    pub(crate) fn was_written(&self, file: File) -> bool {
        self.lock_path(file).is_some_and(|p| match std::fs::symlink_metadata(p) {
            Ok(m) => !m.is_file() || m.len() > 0,
            Err(e) => !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
        })
    }

    /// Whether the first write of `file` was interrupted before the file was there ([`begun`]). It counts as lost for the
    /// programs, but the old file still holds all of its settings.
    pub fn unfinished(&self, file: File) -> bool {
        let lock = self.lock_path(file).filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()));
        !self.has(file) && lock.is_some() && self.begun_only(file)
    }

    /// What a user reads about a lost `file` that has a section in the old one, with the ways out that work. Dictation and its
    /// window write none of these settings, the window of the tool does.
    pub fn why_lost(&self, file: File) -> String {
        let shown = |p: Option<PathBuf>| p.unwrap_or_default().display().to_string();
        let (path, lock) = (shown(self.path(file)), shown(self.lock_path(file)));
        let section = file.section().unwrap_or_default();
        if self.unfinished(file) {
            let old = if file == File::Dictate { "the settings".into() } else { format!("the section [{section}]") };
            return format!(
                "{path} is missing: writing it was interrupted. `dictate config migrate --apply` finishes splitting {OLD_NAME}. Or delete {lock} to use {old} of {OLD_NAME} as before"
            );
        }
        if file == File::Dictate {
            return format!(
                "{path} is missing. Put it back, or delete {lock} too to use the settings of dictation in {OLD_NAME}. Its old values then apply again, even a `history` that is switched on"
            );
        }
        let (before, what, tool) = if file == File::Ai { ("AI is off: ", "AI settings", "text") } else { ("", "settings", section) };
        // the old values may protect less than what was saved since
        let even = match file {
            File::Ai => ", even another provider",
            File::Actions => ", even a weaker `secrets`",
            File::Diagnose => ", even a `pseudonymize` that is switched off",
            _ => "",
        };
        format!(
            "{before}{path} is missing. Put it back, save the {what} in `dictate-{tool} settings`, or delete {lock} too to use the section [{section}] of {OLD_NAME}. Its old values then apply again{even}"
        )
    }

    /// The path of `file` if it may be written: a single-file configuration has none, and a link or anything else that is
    /// no regular file is refused (a rename would replace a link, following it would write somewhere else).
    fn writable(&self, file: File) -> Result<PathBuf, String> {
        let path = self.path(file).ok_or_else(|| format!("{} holds every section, there is no {}", self.base().display(), file.name()))?;
        match std::fs::symlink_metadata(&path) {
            Ok(m) if !m.is_file() => Err(format!("{} is a link or no regular file, nothing written", path.display())),
            Ok(_) => Ok(path),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(path),
            Err(e) => Err(format!("reading {}: {e}", path.display())),
        }
    }

    /// Writes `text` as the whole of `file` (0600, atomic). `lock` is the lock of the same file, taken before the content
    /// that `text` is based on was read.
    pub fn write(&self, file: File, text: &str, lock: &Lock) -> Result<(), String> {
        let path = self.writable(file)?;
        let failed = |e: std::io::Error| format!("writing {}: {e}", path.display());
        // a mark before the file, so that there is never a file whose loss would go unnoticed
        let first = lock.empty().map_err(failed)?;
        let marked = lock.marked(file).map_err(failed)?;
        let begin = if first { lock.mark(&begun(file)) } else { Ok(()) };
        point("the mark");
        let result = begin.and_then(|()| dictate_socket::private_file::write_atomic(&path, text.as_bytes()));
        if result.is_err() && first && !self.has(file) {
            // nothing was written, so nothing can be lost
            lock.clear().map_err(failed)?;
        }
        result.map_err(failed)?;
        point("the file");
        if !marked {
            // the file is there; if this fails, the next write does it
            let _ = lock.mark(&written(file));
        }
        Ok(())
    }

    /// Whether the lock file still says [`begun`]: with the file there, the program was interrupted right after writing it.
    pub(crate) fn begun_only(&self, file: File) -> bool {
        self.lock_path(file).is_some_and(|p| std::fs::read(p).is_ok_and(|text| text == begun(file).as_bytes()))
    }

    /// Completes the mark of such a file.
    pub(crate) fn finish_mark(&self, file: File) -> Result<(), String> {
        let lock = self.lock(file)?;
        if !self.has(file) || !self.begun_only(file) {
            return Ok(());
        }
        lock.mark(&written(file)).map_err(|e| format!("writing {}.lock: {e}", file.name()))
    }

    /// Removes `file` if it still holds `text`, together with its mark, so that the old file holds again.
    pub(crate) fn withdraw(&self, file: File, text: &str, lock: &Lock) -> Result<(), String> {
        let path = self.writable(file)?;
        let failed = |e: std::io::Error| format!("removing {}: {e}", path.display());
        match self.read(file)? {
            Some(now) if now != text => return Err(format!("{} was changed meanwhile", path.display())),
            Some(_) => {
                // the mark first: a file without one is an ordinary file, a mark without its file would stop the program
                lock.clear().map_err(failed)?;
                point("the mark is gone");
                if let Err(e) = std::fs::remove_file(&path) {
                    let _ = lock.mark(&written(file));
                    return Err(failed(e));
                }
                dictate_socket::private_file::sync_dir(path.parent().unwrap_or(Path::new(".")));
            }
            None if self.unfinished(file) => lock.clear().map_err(failed)?,
            None if self.lost(file) => return Err(self.why_lost(file)),
            None => {}
        }
        Ok(())
    }

    /// Changes `file`: takes its lock, reads it again, lets `change` edit the document, lets `check` judge the new text,
    /// and writes. So two windows that change different keys lose nothing. A missing file starts with its keys from the
    /// old one ([`ConfigSet::seed`]). Any error writes nothing. The caller has nothing to do for [`ConfigSet::lost`].
    pub fn update(
        &self,
        file: File,
        change: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
        check: impl FnOnce(&str) -> Result<(), String>,
    ) -> Result<(), String> {
        let lock = self.lock(file)?;
        self.update_locked(file, &lock, change, check)
    }

    /// Like [`Self::update`] with the lock of `file` already held. A window editing two files can check both
    /// under their locks before writing either of them.
    pub fn update_locked(
        &self,
        file: File,
        lock: &Lock,
        change: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
        check: impl FnOnce(&str) -> Result<(), String>,
    ) -> Result<(), String> {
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
        if before.as_deref() == Some(after.as_str()) && lock.marked(file).unwrap_or(false) {
            return Ok(());
        }
        self.write(file, &after, lock)
    }
}

/// A step of writing after which the tests interrupt the program.
#[cfg(not(test))]
pub(crate) fn point(_after: &str) {}
#[cfg(test)]
pub(crate) use crate::tests::point;
