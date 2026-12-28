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

//! Private files written atomically: owner-only folders (0700) and files (0600), temp file in the same folder,
//! `fsync`, rename or hard link. Neutral home for the palette (`frecency.json`) and the diagnosis (boot hint), so neither
//! tool links the other (moved from `palette::sources::frecency` in block 2 of the phase 1 plan, and from the root crate
//! into this leaf crate in block 10a, so that the palette program can write `frecency.json` without linking dictation).
//! Pure `std`: the crate gets no dependency from it.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Legt `path` mit `bytes` an, ohne eine vorhandene Datei zu ersetzen: Temp-Datei im selben Ordner (0600, exklusiv),
/// `fsync`, `hard_link` auf den Zielnamen, Temp-Name entfernen.
///
/// `AlreadyExists` heißt **nur**, dass der Zielname vergeben ist (`hard_link`). Ein vergebener Temp-Name ist kein Ziel: ein
/// Absturz kann einen hinterlassen, und gleiche PID und Zähler beim nächsten Start träfen ihn wieder. Dann kommt der
/// nächste Name an die Reihe, und sind alle [`TEMP_TRIES`] vergeben, ein Fehler anderer Art. Entfernt wird nur ein Temp-Name,
/// den dieser Aufruf selbst angelegt hat, nie ein fremder.
pub fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let (mut f, tmp) = create_temp(path)?;
    let result = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::hard_link(&tmp, path)
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

/// So viele Temp-Namen werden nacheinander versucht, bevor [`write_new`] und [`write_atomic`] aufgeben.
pub const TEMP_TRIES: usize = 16;

/// Legt eine neue Temp-Datei neben `path` an (0600, `create_new`): der erste freie Name aus [`TEMP_TRIES`]. Ein vergebener
/// Name bleibt unberührt.
fn create_temp(path: &Path) -> std::io::Result<(std::fs::File, PathBuf)> {
    for _ in 0..TEMP_TRIES {
        let tmp = temp_name(path);
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp) {
            Ok(f) => return Ok((f, tmp)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other(format!("no free temporary name next to {} after {TEMP_TRIES} tries", path.display())))
}

static TMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Temp-Name neben `path` (`.<name>.tmp-<pid>-<n>`).
fn temp_name(path: &Path) -> PathBuf {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    dir.join(format!(".{name}.tmp-{}-{}", std::process::id(), TMP_COUNTER.fetch_add(1, Ordering::Relaxed)))
}

/// Der Eintrag im Ordner soll einen Absturz überleben; scheitert das, bleibt die Datei trotzdem gültig.
pub fn sync_dir(dir: &Path) {
    let _ = try_sync_dir(dir);
}

/// Wie [`sync_dir`], mit dem Fehler: wer erst nach einem durablen Eintrag etwas Altes löscht (die Übernahme der Häufigkeit
/// im Daemon), muss das Scheitern sehen.
pub fn try_sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

/// Schreibt `bytes` nach `path`: Ordner 0700 anlegen, Temp-Datei im selben Ordner (0600, exklusiv angelegt) schreiben,
/// `fsync`, über `path` umbenennen, Ordner `fsync`en.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let (mut f, tmp) = create_temp(path)?;
    let result = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return result;
    }
    sync_dir(dir);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::os::unix::fs::PermissionsExt;

    fn mode(p: &Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn write_atomic_makes_a_private_folder_and_file_and_replaces() {
        let root = TestDir::new("private-file-atomic");
        let file = root.join("state").join("frecency.json");
        write_atomic(&file, b"one").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"one");
        assert_eq!(mode(&file), 0o600);
        assert_eq!(mode(file.parent().unwrap()), 0o700);
        write_atomic(&file, b"two").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"two");
        // no temp file is left next to it
        assert_eq!(std::fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn write_new_never_replaces_an_existing_file() {
        let root = TestDir::new("private-file-new");
        std::fs::create_dir_all(root.path()).unwrap();
        let file = root.join("hint");
        write_new(&file, b"first").unwrap();
        assert_eq!(mode(&file), 0o600);
        let err = write_new(&file, b"second").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&file).unwrap(), b"first");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1, "the temp name is removed on failure too");
    }

    /// Review of 10b-2, S1: a temporary name that is taken (a leftover of a crash, a planted name) is no target. `write_new`
    /// takes the next name, touches no name it did not create, and `AlreadyExists` still means only the target.
    #[test]
    fn a_taken_temporary_name_is_neither_a_target_nor_removed() {
        let root = TestDir::new("private-file-taken");
        std::fs::create_dir_all(root.path()).unwrap();
        let file = root.join("hint");
        let pid = std::process::id();
        let planted: Vec<_> = (0..4096).map(|n| root.join(format!(".hint.tmp-{pid}-{n}"))).collect();
        // the counter is shared by every test of the process, so plant a long run from 0: every name that is tried is taken
        for p in &planted {
            std::fs::write(p, "foreign").unwrap();
        }
        let err = write_new(&file, b"new").unwrap_err();
        assert_ne!(err.kind(), std::io::ErrorKind::AlreadyExists, "a taken temporary name is no target: {err}");
        assert!(!file.exists(), "nothing was written");
        for p in &planted {
            assert_eq!(std::fs::read(p).unwrap(), b"foreign", "{} was touched", p.display());
        }
        // with a free name after the planted ones it works (the counter moves on)
        let root2 = TestDir::new("private-file-taken-one");
        std::fs::create_dir_all(root2.path()).unwrap();
        let file2 = root2.join("hint");
        let next = TMP_COUNTER.load(Ordering::Relaxed);
        std::fs::write(root2.join(format!(".hint.tmp-{pid}-{next}")), "foreign").unwrap();
        write_new(&file2, b"new").unwrap();
        assert_eq!(std::fs::read(&file2).unwrap(), b"new");
        assert_eq!(std::fs::read(root2.join(format!(".hint.tmp-{pid}-{next}"))).unwrap(), b"foreign");
        // and the target still wins as `AlreadyExists`
        assert_eq!(write_new(&file2, b"again").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        // `write_atomic` leaves a taken name alone as well
        let file3 = root2.join("atomic");
        let next = TMP_COUNTER.load(Ordering::Relaxed);
        std::fs::write(root2.join(format!(".atomic.tmp-{pid}-{next}")), "foreign").unwrap();
        write_atomic(&file3, b"atomic").unwrap();
        assert_eq!(std::fs::read(root2.join(format!(".atomic.tmp-{pid}-{next}"))).unwrap(), b"foreign");
    }

    #[test]
    fn try_sync_dir_reports_what_sync_dir_swallows() {
        let root = TestDir::new("private-file-sync");
        std::fs::create_dir_all(root.path()).unwrap();
        assert!(try_sync_dir(root.path()).is_ok());
        assert!(try_sync_dir(&root.join("missing")).is_err());
        sync_dir(&root.join("missing"));
    }
}
