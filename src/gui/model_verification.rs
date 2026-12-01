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

//! Nachweis einer erfolgreichen SHA-256-Prüfung. Die Anzeige liest nur den Nachweis und Dateimetadaten.

use dictate::models::{self, CatalogEntry};
use serde::{Deserialize, Serialize};
use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Deserialize, Serialize)]
pub struct VerifiedFile {
    name: String,
    sha256: String,
    size: u64,
    mtime: i64,
    mtime_nsec: i64,
    device: u64,
    inode: u64,
}

impl VerifiedFile {
    pub fn new(path: &Path, sha256: &str, meta: &Metadata) -> Self {
        Self {
            name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            sha256: sha256.into(),
            size: meta.len(),
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
            device: meta.dev(),
            inode: meta.ino(),
        }
    }

    fn matches(&self, meta: &Metadata) -> bool {
        meta.is_file()
            && self.size == meta.len()
            && self.mtime == meta.mtime()
            && self.mtime_nsec == meta.mtime_nsec()
            && self.device == meta.dev()
            && self.inode == meta.ino()
    }
}

#[derive(Deserialize, Serialize)]
struct Receipt {
    id: String,
    files: Vec<VerifiedFile>,
}

fn receipt_path(target: &Path, bundle: bool) -> PathBuf {
    if bundle {
        return target.join(".dictate-verified.json");
    }
    let mut name = std::ffi::OsString::from(".");
    name.push(target.file_name().unwrap_or_default());
    name.push(".dictate-verified.json");
    target.with_file_name(name)
}

pub fn write_receipt(target: &Path, id: &str, files: Vec<VerifiedFile>) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = receipt_path(target, files.len() > 1);
    let part = path.with_extension(format!("part-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let bytes = serde_json::to_vec(&Receipt { id: id.into(), files })?;
    let mut output = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
    let result = (|| {
        output.write_all(&bytes)?;
        output.sync_all()?;
        fs::rename(&part, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(part);
    }
    result
}

pub fn is_verified(path: &Path) -> bool {
    models::CATALOG.iter().any(|entry| verified_against(path, entry))
}

fn verified_against(path: &Path, entry: &CatalogEntry) -> bool {
    let bundle = entry.files.len() > 1;
    let [first, ..] = entry.files else { return false };
    let expected_name = if bundle { entry.id } else { first.name };
    if path.file_name().is_none_or(|name| name != expected_name) || (bundle && !path.symlink_metadata().is_ok_and(|meta| meta.is_dir())) {
        return false;
    }
    let Ok(input) = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(receipt_path(path, bundle)) else {
        return false;
    };
    const LIMIT: u64 = 8 * 1024;
    if !input.metadata().is_ok_and(|meta| meta.is_file() && meta.len() <= LIMIT) {
        return false;
    }
    let Ok(receipt) = serde_json::from_reader::<_, Receipt>(input.take(LIMIT)) else { return false };
    receipt.id == entry.id
        && receipt.files.len() == entry.files.len()
        && receipt.files.iter().zip(entry.files).all(|(stored, expected)| {
            if stored.name != expected.name || stored.size != expected.size || !stored.sha256.eq_ignore_ascii_case(expected.sha256) {
                return false;
            }
            let file = if bundle { path.join(expected.name) } else { path.to_owned() };
            file.symlink_metadata().is_ok_and(|meta| stored.matches(&meta))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::time::{Duration, SystemTime};

    fn fixture(id: &str) -> (PathBuf, PathBuf, &'static CatalogEntry) {
        let entry = models::find(id).unwrap();
        let dir = std::env::temp_dir().join(format!("dictate-receipt-{id}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let target = if entry.files.len() > 1 {
            let path = dir.join(id);
            fs::create_dir_all(&path).unwrap();
            path
        } else {
            fs::create_dir_all(&dir).unwrap();
            dir.join(entry.files[0].name)
        };
        (dir, target, entry)
    }

    #[test]
    fn legacy_file_needs_receipt_and_changed_mtime_invalidates_it() {
        let (dir, path, entry) = fixture("silero-v5.1.2");
        let file = File::create(&path).unwrap();
        let expected = &entry.files[0];
        file.set_len(expected.size).unwrap();
        // Name und Größe allein genügen auch beim Standardmodell nicht.
        assert!(!is_verified(&path));
        let stamp = VerifiedFile::new(&path, expected.sha256, &file.metadata().unwrap());
        write_receipt(&path, entry.id, vec![stamp]).unwrap();
        assert!(is_verified(&path));
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(60)).unwrap();
        assert!(!is_verified(&path));
        fs::remove_file(receipt_path(&path, false)).unwrap();
        assert!(!is_verified(&path));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bundle_receipt_matches_only_when_every_component_matches() {
        let (dir, path, entry) = fixture("parakeet-tdt-0.6b-v3-int8");
        let records = entry
            .files
            .iter()
            .map(|expected| {
                let component = path.join(expected.name);
                let file = File::create(&component).unwrap();
                file.set_len(expected.size).unwrap();
                VerifiedFile::new(&component, expected.sha256, &file.metadata().unwrap())
            })
            .collect();
        write_receipt(&path, entry.id, records).unwrap();
        assert!(is_verified(&path));
        fs::remove_file(path.join(entry.files.last().unwrap().name)).unwrap();
        assert!(!is_verified(&path));
        fs::remove_dir_all(dir).unwrap();
    }
}
