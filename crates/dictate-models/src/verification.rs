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

//! Nachweis einer erfolgreichen SHA-256-Prüfung. Die Anzeige liest nur den Nachweis und Dateimetadaten. Den Nachweis
//! schreibt der Download, bei Dateien aus der Zeit davor (oder von Hand abgelegt) [`verify_installed_in`]: es hasht die
//! vorhandenen Katalogdateien gegen die Prüfsumme des Katalogs und schreibt den Nachweis nur bei Übereinstimmung.

use crate::{self as models, CatalogEntry, CatalogFile};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Clone, Debug, Deserialize, Serialize)]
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

    pub fn matches(&self, meta: &Metadata) -> bool {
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
    let path = if id == ENCODER_ID { target.join(ENCODER_RECEIPT) } else { receipt_path(target, files.len() > 1) };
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

/// Ob `path` (Datei oder Ordner des Eintrags) einen gültigen Nachweis für `entry` hat.
pub fn verified_against(path: &Path, entry: &CatalogEntry) -> bool {
    let bundle = entry.files.len() > 1;
    let [first, ..] = entry.files else { return false };
    let expected_name = if bundle { entry.id } else { first.name };
    if path.file_name().is_none_or(|name| name != expected_name) || (bundle && !path.symlink_metadata().is_ok_and(|meta| meta.is_dir())) {
        return false;
    }
    records(path, receipt_path(path, bundle), entry.id, entry.files).is_some()
}

// The optional files have their own receipt. Losing it never invalidates the int8 installation.
pub const ENCODER_ID: &str = "parakeet-fp32-encoder";
const ENCODER_RECEIPT: &str = ".dictate-fp32-verified.json";

/// A killed process leaves a nonempty marker. The OS releases its lock, so a
/// service restart can distinguish an interrupted attempt from a normal exit.
/// Keep the inode in place to serialize concurrent starts.
pub struct StartGuard {
    file: fs::File,
    pub repaired: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartBlock {
    Interrupted,
    Busy,
    Inaccessible,
    NotRegular,
    MultipleLinks,
    Malformed,
}

impl From<io::Error> for StartBlock {
    fn from(_: io::Error) -> Self {
        Self::Inaccessible
    }
}

impl StartGuard {
    pub fn begin(dir: &Path) -> Result<Self, StartBlock> {
        Self::at(dir, std::time::SystemTime::now())
    }

    fn at(dir: &Path, now: std::time::SystemTime) -> Result<Self, StartBlock> {
        let path = dir.join(".dictate-fp32-starting");
        // Do not open a FIFO, device or symlink. Check the descriptor again under lock.
        if path.symlink_metadata().is_ok_and(|meta| !meta.is_file()) {
            return Err(StartBlock::NotRegular);
        }
        let file = OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
        file.try_lock().map_err(|error| match error {
            fs::TryLockError::WouldBlock => StartBlock::Busy,
            fs::TryLockError::Error(_) => StartBlock::Inaccessible,
        })?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(StartBlock::NotRegular);
        }
        if meta.nlink() != 1 {
            return Err(StartBlock::MultipleLinks);
        }
        if meta.len() == 1 && now.duration_since(meta.modified()?).is_ok_and(|age| age < std::time::Duration::from_secs(600)) {
            return Err(StartBlock::Interrupted);
        }
        // Only repair a single-link regular file owned by the model directory's owner.
        // Never unlink the locked inode or alter an alias of another file.
        let repaired = meta.len() > 1;
        if repaired {
            if meta.uid() != dir.metadata()?.uid() {
                return Err(StartBlock::Malformed);
            }
            file.set_len(0).map_err(|_| StartBlock::Malformed)?;
        }
        file.set_len(1)?;
        Ok(Self { file, repaired })
    }
}

impl Drop for StartGuard {
    fn drop(&mut self) {
        let _ = self.file.set_len(0);
    }
}

#[test]
fn unsafe_start_markers_are_reported_without_changing_their_target() {
    let dir = crate::test_dir::TestDir::new("fp32-marker");
    let marker = dir.join(".dictate-fp32-starting");
    let other = dir.join("other");
    fs::write(&other, b"keep").unwrap();
    std::os::unix::fs::symlink(&other, &marker).unwrap();
    assert!(matches!(StartGuard::begin(&dir), Err(StartBlock::NotRegular)));
    fs::remove_file(&marker).unwrap();
    fs::hard_link(&other, &marker).unwrap();
    assert!(matches!(StartGuard::begin(&dir), Err(StartBlock::MultipleLinks)));
    assert_eq!(fs::read(&other).unwrap(), b"keep");
    assert!(matches!(StartGuard::begin(&other), Err(StartBlock::Inaccessible)));
}

#[test]
fn interrupted_fp32_start_blocks_an_immediate_restart_but_expires() {
    use std::time::Duration;
    let dir = crate::test_dir::TestDir::new("fp32-restart");
    let guard = StartGuard::begin(&dir).unwrap();
    assert!(matches!(StartGuard::begin(&dir), Err(StartBlock::Busy)));
    drop(guard);
    assert!(StartGuard::begin(&dir).is_ok());
    let path = dir.join(".dictate-fp32-starting");
    fs::write(&path, [1]).unwrap();
    let time = path.metadata().unwrap().modified().unwrap();
    assert!(matches!(StartGuard::at(&dir, time + Duration::from_secs(2)), Err(StartBlock::Interrupted)));
    assert!(StartGuard::at(&dir, time + Duration::from_secs(600)).is_ok());
}

pub fn encoder_records(path: &Path) -> Option<Vec<VerifiedFile>> {
    records(path, path.join(ENCODER_RECEIPT), ENCODER_ID, &models::FP32_ENCODER)
}

fn records(path: &Path, receipt: PathBuf, id: &str, files: &[CatalogFile]) -> Option<Vec<VerifiedFile>> {
    let bundle = files.len() > 1;
    let input = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(receipt).ok()?;
    const LIMIT: u64 = 8 * 1024;
    if !input.metadata().is_ok_and(|meta| meta.is_file() && meta.len() <= LIMIT) {
        return None;
    }
    let receipt: Receipt = serde_json::from_reader(input.take(LIMIT)).ok()?;
    (receipt.id == id
        && receipt.files.len() == files.len()
        && receipt.files.iter().zip(files).all(|(stored, expected)| {
            if stored.name != expected.name || stored.size != expected.size || !stored.sha256.eq_ignore_ascii_case(expected.sha256) {
                return false;
            }
            let file = if bundle { path.join(expected.name) } else { path.to_owned() };
            file.symlink_metadata().is_ok_and(|meta| stored.matches(&meta))
        }))
    .then_some(receipt.files)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|x| format!("{x:02x}")).collect()
}

/// Warum eine vorhandene Katalogdatei nicht als geprüft gilt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashError {
    Missing,
    Open,
    Inspect,
    /// Keine reguläre Datei oder nicht die erwartete Größe
    NotExpected,
    Read,
    /// Die Datei hat sich während des Hashens geändert (Größe, Zeitstempel, Inode)
    Changed,
    /// Anderer SHA-256 als im Katalog
    Mismatch,
    Cancelled,
}

impl HashError {
    /// Zusatz hinter dem Dateinamen in einer Meldung („`vocab.txt` is missing“)
    pub fn reason(self) -> &'static str {
        match self {
            HashError::Missing => "is missing",
            HashError::Open => "cannot be opened for verification",
            HashError::Inspect => "cannot be inspected",
            HashError::NotExpected => "is not a regular file of the expected size",
            HashError::Read => "cannot be read",
            HashError::Changed => "changed while it was being verified",
            HashError::Mismatch => "has a different SHA-256 checksum",
            HashError::Cancelled => "was not verified (cancelled)",
        }
    }
}

/// Hasht die Datei `path` gegen `expected` und liefert den Nachweis aus den Metadaten desselben Deskriptors: kein
/// Symlink (`O_NOFOLLOW`), keine Gerätedatei (`O_NONBLOCK`, nur reguläre Dateien), erwartete Größe, und Größe,
/// Zeitstempel und Inode müssen nach dem Lesen unverändert sein, sonst wäre der Nachweis nicht an den gehashten Inhalt
/// gebunden.
pub fn hash_catalog_file(path: &Path, expected: &CatalogFile, cancel: &AtomicBool) -> Result<VerifiedFile, HashError> {
    let mut input = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            HashError::Missing
        } else {
            HashError::Open
        }
    })?;
    let before = input.metadata().map_err(|_| HashError::Inspect)?;
    if !before.is_file() || before.len() != expected.size {
        return Err(HashError::NotExpected);
    }
    let got = hash_reader(&mut input, cancel)?;
    let after = input.metadata().map_err(|_| HashError::Inspect)?;
    if after.len() != before.len() || after.mtime() != before.mtime() || after.mtime_nsec() != before.mtime_nsec() || after.ino() != before.ino() {
        return Err(HashError::Changed);
    }
    if !got.eq_ignore_ascii_case(expected.sha256) {
        return Err(HashError::Mismatch);
    }
    Ok(VerifiedFile::new(path, &got, &after))
}

/// Hash a stream in bounded chunks so a cancelled upgrade stops before the next read.
pub fn hash_reader(mut input: impl Read, cancel: &AtomicBool) -> Result<String, HashError> {
    let mut hash = Sha256::new();
    let mut buf = [0; 64 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(HashError::Cancelled);
        }
        let n = input.read(&mut buf).map_err(|_| HashError::Read)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hex(&hash.finalize()))
}

/// Ergebnis der Prüfung eines Katalogeintrags durch [`verify_entry_in`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Geprüft, Nachweis geschrieben
    Verified,
    /// Hatte schon einen gültigen Nachweis
    Already,
    /// Nicht (vollständig oder in erwarteter Größe) installiert
    NotInstalled,
    /// Eine Datei hat einen anderen SHA-256 als der Katalog; es gibt keinen Nachweis
    Mismatch,
    /// Nicht lesbar, während der Prüfung geändert oder Nachweis nicht schreibbar
    Failed,
    Cancelled,
}

/// Wohin der Katalogeintrag unter `dir` gehört: der Ordner mit seiner Kennung (mehrere Dateien) oder die Datei.
pub fn entry_target(entry: &CatalogEntry, dir: &Path) -> Option<PathBuf> {
    match entry.files {
        [] => None,
        [file] => Some(dir.join(file.name)),
        _ => Some(dir.join(entry.id)),
    }
}

/// Ob `entry` unter `dir` in erwarteter Größe liegt, aber noch keinen gültigen Nachweis hat (Kandidat für
/// [`verify_entry_in`]); liest nur Metadaten und den Nachweis, hasht nichts.
pub fn needs_verification(entry: &CatalogEntry, dir: &Path) -> bool {
    entry_target(entry, dir).is_some_and(|target| models::is_entry_installed_in(entry, dir) && !verified_against(&target, entry))
}

/// Prüft einen vorhandenen Katalogeintrag unter `dir` gegen die Prüfsummen des Katalogs und schreibt bei
/// Übereinstimmung aller Dateien den Nachweis. Ohne Treffer ändert es nichts (kein Nachweis, nichts gelöscht).
pub fn verify_entry_in(entry: &CatalogEntry, dir: &Path, cancel: &AtomicBool) -> Verdict {
    let Some(target) = entry_target(entry, dir) else { return Verdict::NotInstalled };
    if verified_against(&target, entry) {
        return Verdict::Already;
    }
    if !models::is_entry_installed_in(entry, dir) {
        return Verdict::NotInstalled;
    }
    let mut records = Vec::with_capacity(entry.files.len());
    for file in entry.files {
        let path = if entry.files.len() > 1 { target.join(file.name) } else { target.clone() };
        match hash_catalog_file(&path, file, cancel) {
            Ok(record) => records.push(record),
            Err(HashError::Mismatch) => return Verdict::Mismatch,
            Err(HashError::Cancelled) => return Verdict::Cancelled,
            Err(_) => return Verdict::Failed,
        }
    }
    match write_receipt(&target, entry.id, records) {
        Ok(()) => Verdict::Verified,
        Err(_) => Verdict::Failed,
    }
}

/// Wie [`verify_entry_in`] für jeden Eintrag aus `entries`, die kleinsten zuerst (die Silero-VAD ist sofort fertig,
/// die großen Modelle folgen); `each` bekommt jedes Ergebnis, sobald es feststeht. Läuft im Hintergrund-Thread.
pub fn verify_installed_in(entries: &[CatalogEntry], dir: &Path, cancel: &AtomicBool, mut each: impl FnMut(&CatalogEntry, Verdict)) {
    let mut order: Vec<&CatalogEntry> = entries.iter().collect();
    order.sort_by_key(|entry| entry.disk_bytes());
    for entry in order {
        let verdict = verify_entry_in(entry, dir, cancel);
        each(entry, verdict);
        if verdict == Verdict::Cancelled {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::fs::File;
    use std::time::{Duration, SystemTime};

    fn fixture(id: &str) -> (TestDir, PathBuf, &'static CatalogEntry) {
        let entry = models::find(id).unwrap();
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-receipt-{id}-{}", std::process::id())));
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
        let (_dir, path, entry) = fixture("silero-v5.1.2");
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
    }

    #[test]
    fn bundle_receipt_matches_only_when_every_component_matches() {
        let (_dir, path, entry) = fixture("parakeet-tdt-0.6b-v3-int8");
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
        assert!(encoder_records(&path).is_none());
        let optional = models::FP32_ENCODER
            .iter()
            .map(|expected| {
                let component = path.join(expected.name);
                let file = File::create(&component).unwrap();
                file.set_len(expected.size).unwrap();
                VerifiedFile::new(&component, expected.sha256, &file.metadata().unwrap())
            })
            .collect();
        write_receipt(&path, ENCODER_ID, optional).unwrap();
        assert!(encoder_records(&path).is_some());
        fs::remove_file(path.join(models::FP32_ENCODER[1].name)).unwrap();
        assert!(encoder_records(&path).is_none());
        assert!(is_verified(&path));
        fs::remove_file(path.join(entry.files.last().unwrap().name)).unwrap();
        assert!(!is_verified(&path));
    }

    /// Eintrag mit echter Prüfsumme über synthetische Inhalte (der Katalog selbst ist nicht nachzubauen)
    fn synthetic(id: &'static str, files: &[(&'static str, &[u8])]) -> CatalogEntry {
        let files: Vec<CatalogFile> = files
            .iter()
            .map(|(name, body)| CatalogFile {
                name,
                url: "https://huggingface.co/fixture",
                sha256: Box::leak(hex(&Sha256::digest(body)).into_boxed_str()),
                size: body.len() as u64,
            })
            .collect();
        CatalogEntry { id, files: Box::leak(files.into_boxed_slice()), ..*models::find("silero-v5.1.2").unwrap() }
    }

    fn tmp(name: &str) -> TestDir {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-selfcheck-{name}-{}", std::process::id())));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn existing_file_without_receipt_is_verified_by_its_checksum() {
        let dir = tmp("single");
        let entry = synthetic("fixture-single", &[("ggml-fixture.bin", b"silero fixture")]);
        let path = dir.join("ggml-fixture.bin");
        fs::write(&path, b"silero fixture").unwrap();
        let cancel = AtomicBool::new(false);

        // So liegt die Datei seit dem 22.10. da: richtige Größe und Inhalt, aber kein Nachweis
        assert!(!verified_against(&path, &entry));
        assert!(needs_verification(&entry, &dir));
        assert_eq!(verify_entry_in(&entry, &dir, &cancel), Verdict::Verified);
        assert!(verified_against(&path, &entry));
        assert!(!needs_verification(&entry, &dir));
        // Ein zweiter Lauf hasht nichts mehr
        assert_eq!(verify_entry_in(&entry, &dir, &cancel), Verdict::Already);
    }

    #[test]
    fn wrong_content_gets_no_receipt_and_leaves_the_file_alone() {
        let dir = tmp("mismatch");
        let entry = synthetic("fixture-mismatch", &[("ggml-fixture.bin", b"expected!")]);
        let path = dir.join("ggml-fixture.bin");
        fs::write(&path, b"different").unwrap(); // gleiche Größe, anderer Inhalt
        let cancel = AtomicBool::new(false);
        assert_eq!(verify_entry_in(&entry, &dir, &cancel), Verdict::Mismatch);
        assert!(!verified_against(&path, &entry));
        assert!(!receipt_path(&path, false).exists());
        assert_eq!(fs::read(&path).unwrap(), b"different");
        // Falsche Größe zählt gar nicht als installiert
        fs::write(&path, b"short").unwrap();
        assert_eq!(verify_entry_in(&entry, &dir, &cancel), Verdict::NotInstalled);
        assert!(!needs_verification(&entry, &dir));
    }

    #[test]
    fn symlinks_are_never_followed_or_stamped() {
        let dir = tmp("symlink");
        let entry = synthetic("fixture-link", &[("ggml-fixture.bin", b"content")]);
        let elsewhere = dir.join("elsewhere.bin");
        fs::write(&elsewhere, b"content").unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join("ggml-fixture.bin")).unwrap();
        let cancel = AtomicBool::new(false);
        assert_eq!(verify_entry_in(&entry, &dir, &cancel), Verdict::NotInstalled);
        assert!(!receipt_path(&dir.join("ggml-fixture.bin"), false).exists());
        assert_eq!(hash_catalog_file(&dir.join("ggml-fixture.bin"), &entry.files[0], &cancel).err(), Some(HashError::Open));
    }

    #[test]
    fn bundle_is_verified_only_when_every_component_matches() {
        let dir = tmp("bundle");
        let entry = synthetic("fixture-bundle", &[("encoder.onnx", b"encoder"), ("vocab.txt", b"vocab")]);
        let target = dir.join("fixture-bundle");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("encoder.onnx"), b"encoder").unwrap();
        fs::write(target.join("vocab.txt"), b"VOCAB").unwrap();
        let cancel = AtomicBool::new(false);
        assert_eq!(verify_entry_in(&entry, &dir, &cancel), Verdict::Mismatch);
        assert!(!target.join(".dictate-verified.json").exists());
        fs::write(target.join("vocab.txt"), b"vocab").unwrap();
        assert_eq!(verify_entry_in(&entry, &dir, &cancel), Verdict::Verified);
        assert!(verified_against(&target, &entry));
    }

    #[test]
    fn smallest_entries_come_first_and_cancel_stops_the_run() {
        let dir = tmp("order");
        let big = synthetic("fixture-big", &[("big.bin", &[7u8; 4096])]);
        let small = synthetic("fixture-small", &[("small.bin", b"small")]);
        fs::write(dir.join("big.bin"), [7u8; 4096]).unwrap();
        fs::write(dir.join("small.bin"), b"small").unwrap();
        let entries = [big, small];
        let mut seen = Vec::new();
        verify_installed_in(&entries, &dir, &AtomicBool::new(false), |entry, verdict| seen.push((entry.id, verdict)));
        assert_eq!(seen, [("fixture-small", Verdict::Verified), ("fixture-big", Verdict::Verified)]);

        // Schon geprüfte Einträge brauchen keinen Halt, ein abgebrochener Lauf endet beim ersten, der hashen müsste
        let mut seen = Vec::new();
        verify_installed_in(&entries, &dir, &AtomicBool::new(true), |entry, verdict| seen.push((entry.id, verdict)));
        assert_eq!(seen, [("fixture-small", Verdict::Already), ("fixture-big", Verdict::Already)]);
        for entry in &entries {
            fs::remove_file(receipt_path(&dir.join(entry.files[0].name), false)).unwrap();
        }
        let mut seen = Vec::new();
        verify_installed_in(&entries, &dir, &AtomicBool::new(true), |entry, verdict| seen.push((entry.id, verdict)));
        assert_eq!(seen, [("fixture-small", Verdict::Cancelled)], "the run ends at the first cancelled entry");
    }

    #[test]
    fn cancelled_run_writes_nothing() {
        let dir = tmp("cancel");
        let entry = synthetic("fixture-cancel", &[("c.bin", b"cancel me")]);
        fs::write(dir.join("c.bin"), b"cancel me").unwrap();
        assert_eq!(verify_entry_in(&entry, &dir, &AtomicBool::new(true)), Verdict::Cancelled);
        assert!(!receipt_path(&dir.join("c.bin"), false).exists());
    }
}
