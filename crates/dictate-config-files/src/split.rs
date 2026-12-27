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

//! Splitting the old file into the new ones, and the way back. This module knows the order of the steps, not the content.
//!
//! The order keeps every setting at every point: the manifest that names what is about to be written, a backup, the files of
//! the tools and `dictate.toml` last. Each file holds what its section says, so it does not matter to a reader which of them
//! are there already. Running it again finishes it. The way back goes in the opposite order.

use crate::write::point;
use crate::{parse, ConfigSet, File, Lock, OLD_NAME, SCHEMA_KEY};
use dictate_socket::private_file::{sync_dir, write_atomic, write_new};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use toml::{Table, Value};

/// Next to the old file: what the last split has written, for the way back. It holds no more than the new files do.
pub const MANIFEST_NAME: &str = "config.toml.migration";
const MANIFEST_VERSION: i64 = 1;

/// A new file and all of its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub file: File,
    pub text: String,
}

impl Planned {
    /// Compare all bytes including values hidden from the preview, without sending those values to the window.
    pub fn digest(files: &[Self]) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        for p in files {
            hash.update(p.file.name());
            hash.update([0]);
            hash.update((p.text.len() as u64).to_le_bytes());
            hash.update(&p.text);
        }
        hash.finalize().into()
    }
}

/// What [`ConfigSet::apply_split`] has done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub written: Vec<File>,
    pub backup: PathBuf,
}

/// What [`ConfigSet::undo_split`] has done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Undone {
    pub removed: Vec<File>,
    /// The backup, if it stays because the old file is another one now
    pub backup: Option<PathBuf>,
}

struct Manifest {
    backup: String,
    files: Vec<Planned>,
}

impl Manifest {
    fn read(path: &Path) -> Result<Option<Manifest>, String> {
        let at = |e: &str| format!("{}: {e}", path.display());
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Ok(m) if !m.is_file() => return Err(at("is a link or no regular file")),
            _ => {}
        }
        let t = parse(&std::fs::read_to_string(path).map_err(|e| at(&e.to_string()))?).map_err(|e| at(&e))?;
        let read = || {
            let backup = t.get("backup")?.as_str().filter(|b| b.starts_with(&backup_start()) && !b.contains('/'))?;
            let file = |v: &Value| {
                let file = File::ALL.into_iter().find(|f| Some(f.name()) == v.get("name").and_then(Value::as_str))?;
                Some(Planned { file, text: v.get("text")?.as_str()?.into() })
            };
            let files = t.get("files")?.as_array()?.iter().map(file).collect::<Option<_>>()?;
            (t.get(SCHEMA_KEY)?.as_integer()? == MANIFEST_VERSION).then(|| Manifest { backup: backup.into(), files })
        };
        read().map(Some).ok_or_else(|| at("was not written by this version of dictate"))
    }

    fn text(&self) -> Result<String, String> {
        let mut t = Table::new();
        t.insert(SCHEMA_KEY.into(), Value::Integer(MANIFEST_VERSION));
        t.insert("backup".into(), self.backup.clone().into());
        let file = |p: &Planned| Value::Table([("name".into(), p.file.name().into()), ("text".into(), p.text.clone().into())].into_iter().collect());
        t.insert("files".into(), Value::Array(self.files.iter().map(file).collect()));
        let text = toml::to_string(&t).map_err(|_| format!("cannot write {MANIFEST_NAME}"))?;
        Ok(format!("# What `dictate config migrate --apply` has written. `dictate config migrate --rollback` needs it.\n{text}"))
    }
}

fn backup_start() -> String {
    format!("{OLD_NAME}.bak-")
}

/// Now in UTC as `20261224T183000Z`.
fn timestamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, s) = ((secs / 86_400) as i64, secs % 86_400);
    // the civil calendar in years that begin in March, so that a leap day comes last
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

impl ConfigSet {
    fn beside(&self, name: &str) -> PathBuf {
        self.base().with_file_name(name)
    }

    /// The old file must be as it was when the split was planned. Programs up to 0.4.0 and editors write it without the lock.
    fn unchanged(&self, old: &str) -> Result<(), String> {
        match std::fs::read(self.base()) {
            Ok(now) if now == old.as_bytes() => Ok(()),
            Ok(_) => Err(format!("{} was changed meanwhile. Look at the preview again", self.base().display())),
            Err(e) => Err(format!("reading {}: {e}", self.base().display())),
        }
    }

    /// Recover a lost reply using the recorded plan and the actual files. An interrupted split can have a
    /// manifest before it has any files. Only check the parts in this preview, including on a resumed split.
    pub fn matches_split(&self, names: &[String], digest: [u8; 32]) -> Result<bool, String> {
        let path = self.beside(MANIFEST_NAME);
        if names.is_empty() || !path.exists() {
            return Ok(false);
        }
        let _own = self.lock(File::Dictate)?;
        let Some(manifest) = Manifest::read(&path)? else { return Ok(false) };
        let mut files = Vec::new();
        for name in names {
            let Some(p) = manifest.files.iter().find(|p| p.file.name() == name) else { return Ok(false) };
            if !std::fs::symlink_metadata(self.beside(name)).is_ok_and(|m| m.is_file()) || self.read(p.file)?.as_deref() != Some(&p.text) {
                return Ok(false);
            }
            files.push(p.clone());
        }
        Ok(Planned::digest(&files) == digest)
    }

    /// Writes `files`, in this order, made from the old file with the content `old`. A file that is there already is never
    /// replaced, the old file never changed. After an error or an interruption what is written counts, nothing is lost, and
    /// another call with the rest finishes it. `None`: there was nothing to write.
    pub fn apply_split(&self, old: &str, files: &[Planned]) -> Result<Option<Applied>, String> {
        for file in File::ALL.into_iter().filter(|f| self.has(*f) && self.begun_only(*f)) {
            self.finish_mark(file)?;
        }
        if files.is_empty() {
            return Ok(None);
        }
        // held to the end, so that there is one split at a time
        let own = self.lock(File::Dictate)?;
        // dictation writes the old file until `dictate.toml` is there: a save in between waits and goes to the new file
        let _old = self.lock_old()?;
        self.unchanged(old)?;
        for p in files {
            self.is_free(p.file)?;
        }
        let path = self.beside(MANIFEST_NAME);
        let before = Manifest::read(&path)?;
        // the manifest names the backup before it is there: an interruption in between leaves no copy that nobody knows of
        let is_ours = |name: &String| match std::fs::symlink_metadata(self.beside(name)) {
            Ok(m) => m.is_file() && std::fs::read(self.beside(name)).is_ok_and(|b| b == old.as_bytes()),
            Err(e) => e.kind() == ErrorKind::NotFound,
        };
        let backup = match before.as_ref().map(|m| m.backup.clone()).filter(is_ours) {
            Some(name) => name,
            None => self.backup_name()?,
        };
        // what an interrupted split has written belongs to this one
        let mut all: Vec<Planned> = before.map(|m| m.files).unwrap_or_default();
        all.retain(|b| self.has(b.file) && files.iter().all(|p| p.file != b.file));
        all.extend(files.iter().cloned());
        let manifest = Manifest { backup: backup.clone(), files: all };
        write_atomic(&path, manifest.text()?.as_bytes()).map_err(|e| format!("writing {}: {e}", path.display()))?;
        point("the manifest");
        match write_new(&self.beside(&backup), old.as_bytes()) {
            Ok(()) => sync_dir(self.base().parent().unwrap_or(Path::new("."))),
            Err(e) if e.kind() == ErrorKind::AlreadyExists && is_ours(&backup) => {}
            Err(e) => return Err(format!("writing {}: {e}. No new file is written", self.beside(&backup).display())),
        }
        point("the backup");
        let mut written = Vec::new();
        for p in files {
            self.write_part(p, old, &own).map_err(|e| {
                let names: Vec<&str> = written.iter().map(|f: &File| f.name()).collect();
                let so_far = if names.is_empty() { "No new file is written".into() } else { format!("Written so far: {}", names.join(", ")) };
                format!("{e}. {so_far}. Every setting still holds, and running it again writes the rest")
            })?;
            written.push(p.file);
        }
        Ok(Some(Applied { written, backup: self.beside(&backup) }))
    }

    fn write_part(&self, p: &Planned, old: &str, own: &Lock) -> Result<(), String> {
        let lock = if p.file == File::Dictate { None } else { Some(self.lock(p.file)?) };
        // somebody may have saved it while this was waiting for the lock
        self.is_free(p.file)?;
        self.unchanged(old)?;
        self.write(p.file, &p.text, lock.as_ref().unwrap_or(own))
    }

    /// Whether `file` may be made from its old section: it is not there, and no program has written it before.
    fn is_free(&self, file: File) -> Result<(), String> {
        if self.has(file) {
            return Err(format!("{} is there meanwhile. Look at the preview again", self.path(file).unwrap_or_default().display()));
        }
        if self.lost(file) && !self.unfinished(file) {
            return Err(self.why_lost(file));
        }
        Ok(())
    }

    /// A name for the backup that is free. A second one in the same second gets a number.
    fn backup_name(&self) -> Result<String, String> {
        let name = format!("{}{}", backup_start(), timestamp());
        let mut names = std::iter::once(name.clone()).chain((1..100).map(|n| format!("{name}-{n}")));
        let free = |n: &String| std::fs::symlink_metadata(self.beside(n)).is_err_and(|e| e.kind() == ErrorKind::NotFound);
        names.find(free).ok_or_else(|| format!("no free name for the backup {}", self.beside(&name).display()))
    }

    /// Removes the files of the last split if all of them are as it has written them, so that the old file holds again.
    /// Otherwise nothing is removed. After an interruption another call finishes it. `None`: there is no split to undo.
    pub fn undo_split(&self) -> Result<Option<Undone>, String> {
        let path = self.beside(MANIFEST_NAME);
        if self.path(File::Dictate).is_none() || Manifest::read(&path)?.is_none() {
            return Ok(None);
        }
        let own = self.lock(File::Dictate)?;
        let _old = self.lock_old()?;
        let Some(manifest) = Manifest::read(&path)? else { return Ok(None) };
        let old = std::fs::read(self.base()).map_err(|e| {
            format!("reading {}: {e}. Nothing is removed: without it the defaults would apply. The backup is {}", self.base().display(), manifest.backup)
        })?;
        let mut changed = Vec::new();
        for p in &manifest.files {
            let same = match self.read(p.file)? {
                Some(now) => now == p.text && self.path(p.file).is_some_and(|f| std::fs::symlink_metadata(f).is_ok_and(|m| m.is_file())),
                None => !self.lost(p.file) || self.unfinished(p.file),
            };
            if !same {
                changed.push(p.file.name());
            }
        }
        if !changed.is_empty() {
            let names = changed.join(", ");
            return Err(format!(
                "Changed since the split: {names}. Nothing is removed, because the changes are only there. To go back without them, move each of these files and its .lock file to another folder and run this again"
            ));
        }
        let mut removed = Vec::new();
        for p in manifest.files.iter().rev() {
            let there = self.has(p.file);
            let lock = if p.file == File::Dictate { None } else { Some(self.lock(p.file)?) };
            self.withdraw(p.file, &p.text, lock.as_ref().unwrap_or(&own))?;
            point("a file is gone");
            if there {
                removed.push(p.file);
            }
        }
        let backup = self.beside(&manifest.backup);
        let is_copy = std::fs::read(&backup).is_ok_and(|b| b == old);
        if is_copy {
            std::fs::remove_file(&backup).map_err(|e| format!("removing {}: {e}", backup.display()))?;
        }
        point("the backup is gone");
        std::fs::remove_file(&path).map_err(|e| format!("removing {}: {e}", path.display()))?;
        sync_dir(path.parent().unwrap_or(Path::new(".")));
        Ok(Some(Undone { removed, backup: Some(backup).filter(|b| !is_copy && b.exists()) }))
    }
}
