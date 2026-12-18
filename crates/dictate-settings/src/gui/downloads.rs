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

//! Modell-Downloads im Hintergrund-Thread: Fortschritt, SHA-256-Prüfung, erst in `.part`, dann umbenennen.

use super::model_verification::{hash_catalog_file, hex, write_receipt, HashError, VerifiedFile};
use super::net::Msg;
use dictate_models as models;
use dictate_net as http;
use sha2::{Digest, Sha256};
use std::ffi::CString;
use std::fs::{self, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum DlState {
    Running,
    Done,
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct Progress {
    pub id: String,
    pub done: u64,
    pub total: u64,
    pub state: DlState,
}

pub struct Job {
    pub cancel: Arc<AtomicBool>,
}

/// Zielverzeichnis für Modelle.
pub fn models_dir() -> PathBuf {
    models::models_dir()
}

/// Dateiname aus der URL (letztes Pfadsegment ohne Query und Fragment). Erlaubt ist nur `[A-Za-z0-9._-]+\.bin`, der
/// Name beginnt nicht mit einem Punkt; alles andere (Pfadtricks, Prozentkodierung, andere Endungen) ergibt `None`.
pub fn file_name_from_url(url: &str) -> Option<String> {
    let last = url.split(['?', '#']).next()?.rsplit('/').next()?;
    let ok = last.len() > ".bin".len()
        && last.ends_with(".bin")
        && !last.starts_with('.')
        && last.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    ok.then(|| last.to_string())
}

/// Genau 64 Hexzeichen.
pub fn sha256_valid(s: &str) -> bool {
    s.trim().len() == 64 && s.trim().bytes().all(|b| b.is_ascii_hexdigit())
}

/// Größtes zulässiges Volumen: das Größere aus erwarteter Größe und `Content-Length`, plus 1 %. Ist beides unbekannt,
/// gilt eine feste Obergrenze.
fn size_limit(expected: u64, content_length: u64) -> u64 {
    const UNKNOWN: u64 = 4 * 1024 * 1024 * 1024;
    let n = expected.max(content_length);
    if n == 0 {
        return UNKNOWN;
    }
    n.saturating_add(n / 100)
}

/// Verbindungsaufbau (Namensauflösung, TCP, TLS) höchstens so lange
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// So lange darf kein Byte kommen (auch vor dem Antwortkopf); eine Gesamtfrist gibt es nicht (große Modelle)
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// GET über den eigenen Client mit sicher verfolgten Weiterleitungen ([`http::get_following_https`]: nur zu
/// `https://`, höchstens 5, ohne Zugangsdaten). Abbruch über `cancel` wirkt nach spätestens ~50 ms, auch während
/// Namensauflösung, Verbindungsaufbau und Warten auf Daten. Nur Status 2xx gilt als Erfolg.
fn get_following_https(url: &str, lim: &http::Limits) -> Result<http::Response, DlError> {
    let resp = http::get_following_https(url, &[], lim)?;
    if !(200..300).contains(&resp.status) {
        let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        return Err(DlError::Failed(format!("HTTP {} from {host}", resp.status)));
    }
    Ok(resp)
}

pub fn start(id: String, url: String, sha256: String, expected: u64, dest_dir: PathBuf, tx: Sender<Msg>, ctx: egui::Context) -> Job {
    let source = match models::find(&id).filter(|entry| entry.files.len() > 1) {
        Some(entry) => DlSource::Entry(entry),
        None => DlSource::Single { id, url, sha256, expected },
    };
    start_source(source, dest_dir, tx, ctx)
}

/// Startet den Download eines Katalogeintrags (Einzeldatei oder Mehrdateien-Ordner).
pub fn start_entry(entry: &'static models::CatalogEntry, dest_dir: PathBuf, tx: Sender<Msg>, ctx: egui::Context) -> Job {
    start_source(DlSource::Entry(entry), dest_dir, tx, ctx)
}

enum DlSource {
    Single { id: String, url: String, sha256: String, expected: u64 },
    Entry(&'static models::CatalogEntry),
}

fn start_source(source: DlSource, dest_dir: PathBuf, tx: Sender<Msg>, ctx: egui::Context) -> Job {
    let id = match &source {
        DlSource::Single { id, .. } => id.clone(),
        DlSource::Entry(entry) => entry.id.to_string(),
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    std::thread::Builder::new()
        .name(format!("download-{id}"))
        .spawn(move || {
            let send = |done: u64, total: u64, state: DlState| {
                if tx.send(Msg::Download(Progress { id: id.clone(), done, total, state })).is_ok() {
                    ctx.request_repaint();
                }
            };
            let mut last_report = std::time::Instant::now();
            let total = match &source {
                DlSource::Single { expected, .. } => *expected,
                DlSource::Entry(entry) => entry.disk_bytes(),
            };
            let mut last = (0u64, total);
            let report = |done, total| {
                last = (done, total);
                if last_report.elapsed().as_millis() >= 100 {
                    last_report = std::time::Instant::now();
                    send(done, total, DlState::Running);
                }
            };
            let res = match source {
                DlSource::Single { id, url, sha256, expected } => download(&id, &url, &sha256, expected, &dest_dir, &c2, report),
                DlSource::Entry(entry) => match entry.files {
                    [file] => download(entry.id, file.url, file.sha256, file.size, &dest_dir, &c2, report),
                    _ => download_bundle(entry, &dest_dir, &c2, report),
                },
            };
            match res {
                Ok(()) => send(last.1.max(last.0), last.1.max(last.0), DlState::Done),
                Err(DlError::Cancelled) => send(last.0, last.1, DlState::Cancelled),
                Err(DlError::Failed(m)) => send(last.0, last.1, DlState::Failed(m)),
            }
        })
        .expect("thread");
    Job { cancel }
}

enum DlError {
    Cancelled,
    Failed(String),
}

impl From<http::Error> for DlError {
    fn from(e: http::Error) -> DlError {
        match e {
            http::Error::Cancelled => DlError::Cancelled,
            e => DlError::Failed(e.to_string()),
        }
    }
}

fn fail<E: std::fmt::Display>(e: E) -> DlError {
    DlError::Failed(e.to_string())
}

fn download(id: &str, url: &str, sha256: &str, expected: u64, dir: &Path, cancel: &AtomicBool, progress: impl FnMut(u64, u64)) -> Result<(), DlError> {
    // Ohne gültige Prüfsumme gibt es keinen Download
    if !sha256_valid(sha256) {
        return Err(DlError::Failed("no valid SHA-256 for this file, refusing to download".into()));
    }
    let sha256 = sha256.trim();
    let name = file_name_from_url(url).ok_or_else(|| DlError::Failed("bad file name in URL (only letters, digits, . _ - and the extension .bin)".into()))?;
    std::fs::create_dir_all(dir).map_err(fail)?;
    let path = dir.join(&name);
    let file = download_file(url, sha256, expected, &path, cancel, progress)?;
    write_receipt(&path, id, vec![file]).map_err(fail)
}

fn download_file(
    url: &str,
    sha256: &str,
    expected: u64,
    final_path: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<VerifiedFile, DlError> {
    static NEXT_FILE: AtomicU64 = AtomicU64::new(0);
    let mut name = final_path.as_os_str().to_os_string();
    name.push(format!(".part-{}-{}", std::process::id(), NEXT_FILE.fetch_add(1, Ordering::Relaxed)));
    let part = PathBuf::from(name);
    let lim = http::Limits::transfer(CONNECT_TIMEOUT, IDLE_TIMEOUT, Some(cancel));
    let mut resp = get_following_https(url, &lim)?;
    let content_length = resp.content_length().unwrap_or(0);
    let limit = size_limit(expected, content_length);
    let total = if content_length > 0 { content_length } else { expected };
    let mut f = OpenOptions::new().write(true).create_new(true).open(&part).map_err(fail)?;
    let result = (|| {
        let mut hasher = Sha256::new();
        let mut done = 0u64;
        while let Some(buf) = resp.next(&lim)? {
            hasher.update(&buf);
            f.write_all(&buf).map_err(fail)?;
            done += buf.len() as u64;
            if done > limit {
                return Err(DlError::Failed(format!("download is larger than expected (more than {limit} bytes), aborted")));
            }
            progress(done, total);
        }
        f.sync_all().map_err(fail)?;
        let got = hex(&hasher.finalize());
        if !got.eq_ignore_ascii_case(sha256) {
            return Err(DlError::Failed(format!("SHA-256 mismatch (expected {}…, got {}…)", &sha256[..8], &got[..8])));
        }
        check_cancel(cancel)?;
        let verified = VerifiedFile::new(final_path, &got, &f.metadata().map_err(fail)?);
        std::fs::rename(&part, final_path).map_err(fail)?;
        Ok(verified)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// Der Zielordner erscheint erst nach der Prüfung aller Komponenten.
fn download_bundle(entry: &models::CatalogEntry, dir: &Path, cancel: &AtomicBool, mut progress: impl FnMut(u64, u64)) -> Result<(), DlError> {
    check_cancel(cancel)?;
    fs::create_dir_all(dir).map_err(fail)?;

    // Die Sperrdatei bleibt liegen, damit parallele Prozesse immer denselben Inode sperren.
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join(format!(".{}.download.lock", entry.id)))
        .map_err(fail)?;
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => DlError::Failed(format!("Another download for {} is running", entry.id)),
        TryLockError::Error(error) => fail(error),
    })?;

    let prefix = format!(".{}.part-", entry.id);
    for item in fs::read_dir(dir).map_err(fail)? {
        let item = item.map_err(fail)?;
        let name = item.file_name();
        // Nur eigene alte Staging-Ordner (PID und laufende Nummer) unter der Modellsperre entfernen.
        if name
            .to_str()
            .and_then(|name| name.strip_prefix(&prefix))
            .is_some_and(|suffix| suffix.split_once('-').is_some_and(|(pid, seq)| pid.parse::<u32>().is_ok() && seq.parse::<u64>().is_ok()))
            && item.file_type().map_err(fail)?.is_dir()
        {
            fs::remove_dir_all(item.path()).map_err(fail)?;
        }
    }

    let target = dir.join(entry.id);
    let total = entry.disk_bytes();
    match fs::symlink_metadata(&target) {
        Ok(meta) if meta.is_dir() => {
            let mut done = 0;
            for file in entry.files {
                verify_existing(&target, file, cancel)?;
                done += file.size;
                progress(done, total);
            }
            return check_cancel(cancel);
        }
        Ok(_) => return Err(existing_error(&target, "the path is not a directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(fail(error)),
    }

    static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
    let stage = dir.join(format!("{prefix}{}-{seq}", std::process::id()));
    fs::create_dir(&stage).map_err(fail)?;
    let result = (|| {
        let mut done = 0;
        let mut verified = Vec::with_capacity(entry.files.len());
        for file in entry.files {
            check_cancel(cancel)?;
            if !sha256_valid(file.sha256) {
                return Err(DlError::Failed(format!("{}: no valid SHA-256", file.name)));
            }
            let receipt = download_file(file.url, file.sha256, file.size, &stage.join(file.name), cancel, |bytes, _| {
                progress(done + bytes.min(file.size), total);
            })
            .map_err(|error| match error {
                DlError::Failed(message) => DlError::Failed(format!("{}: {message}", file.name)),
                DlError::Cancelled => DlError::Cancelled,
            })?;
            done += file.size;
            verified.push(receipt);
        }
        check_cancel(cancel)?;
        write_receipt(&stage, entry.id, verified).map_err(fail)?;
        check_cancel(cancel)?;
        rename_bundle(&stage, &target)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), DlError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(DlError::Cancelled);
    }
    Ok(())
}

fn existing_error(dir: &Path, reason: &str) -> DlError {
    DlError::Failed(format!("Existing model folder {}: {reason}. Move or remove the folder, then download again.", dir.display()))
}

fn verify_existing(dir: &Path, file: &models::CatalogFile, cancel: &AtomicBool) -> Result<VerifiedFile, DlError> {
    check_cancel(cancel)?;
    hash_catalog_file(&dir.join(file.name), file, cancel).map_err(|error| match error {
        HashError::Cancelled => DlError::Cancelled,
        other => existing_error(dir, &format!("{} {}", file.name, other.reason())),
    })
}

fn rename_bundle(stage: &Path, target: &Path) -> Result<(), DlError> {
    let src = CString::new(stage.as_os_str().as_bytes()).map_err(fail)?;
    let dst = CString::new(target.as_os_str().as_bytes()).map_err(fail)?;
    // SAFETY: beide C-Strings sind gültig und bleiben bis zum Ende des Aufrufs am Leben.
    let result = unsafe { libc::renameat2(libc::AT_FDCWD, src.as_ptr(), libc::AT_FDCWD, dst.as_ptr(), libc::RENAME_NOREPLACE) };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::AlreadyExists {
        return Err(existing_error(target, "the path appeared during the download"));
    }
    Err(fail(error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn name_from_url() {
        assert_eq!(file_name_from_url("https://h/x/ggml-a.bin?download=true").as_deref(), Some("ggml-a.bin"));
        assert_eq!(file_name_from_url("https://h/").as_deref(), None);
        assert_eq!(file_name_from_url("https://h/x/ggml-silero-v5.1.2.bin#frag").as_deref(), Some("ggml-silero-v5.1.2.bin"));
        // nur [A-Za-z0-9._-]+\.bin, nicht mit Punkt am Anfang
        for bad in [
            "https://h/.hidden.bin",
            "https://h/..bin",
            "https://h/a.txt",
            "https://h/a.bin.sh",
            "https://h/%2e%2e%2fx.bin",
            "https://h/a b.bin",
            "https://h/a%20b.bin",
            "https://h/ä.bin",
            "https://h/.bin",
            "https://h/a:b.bin",
            "https://h/a\\b.bin",
        ] {
            assert_eq!(file_name_from_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn sha_and_limit_rules() {
        assert!(sha256_valid(&"a".repeat(64)) && sha256_valid(&"AB12".repeat(16)));
        for bad in ["", "abc", &"a".repeat(63), &"a".repeat(65), &"g".repeat(64)] {
            assert!(!sha256_valid(bad), "{bad}");
        }
        assert_eq!(size_limit(1000, 0), 1010);
        assert_eq!(size_limit(1000, 2000), 2020);
        assert_eq!(size_limit(2000, 1000), 2020);
        assert_eq!(size_limit(0, 0), 4 * 1024 * 1024 * 1024);
    }

    /// Lokaler HTTP-Server mit einer Testdatei: Download, SHA-256-Prüfung, Umbenennen.
    fn serve(body: Vec<u8>) -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut buf = [0u8; 1024];
                let _ = c.read(&mut buf);
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = c.write_all(&body);
            }
        });
        port
    }

    fn sha(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    #[test]
    fn download_verifies_and_renames() {
        let body = vec![7u8; 600_000];
        let port = serve(body.clone());
        let dir = std::env::temp_dir().join(format!("dictate-dl-ok-{}", std::process::id()));
        let url = format!("http://127.0.0.1:{port}/m.bin");
        let cancel = AtomicBool::new(false);
        let mut last = 0;
        assert!(download("fixture", &url, &sha(&body), 0, &dir, &cancel, |d, _| last = d).is_ok());
        assert_eq!(last, 600_000);
        assert_eq!(std::fs::read(dir.join("m.bin")).unwrap().len(), 600_000);
        assert!(dir.join(".m.bin.dictate-verified.json").is_file());
        assert!(fs::read_dir(&dir).unwrap().all(|entry| !entry.unwrap().file_name().to_string_lossy().contains(".part-")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn download_with_wrong_sum_leaves_nothing() {
        let port = serve(vec![1u8; 1000]);
        let dir = std::env::temp_dir().join(format!("dictate-dl-bad-{}", std::process::id()));
        let url = format!("http://127.0.0.1:{port}/m.bin");
        let cancel = AtomicBool::new(false);
        let r = download("fixture", &url, &"0".repeat(64), 0, &dir, &cancel, |_, _| {});
        assert!(matches!(r, Err(DlError::Failed(m)) if m.contains("SHA-256")));
        assert!(!dir.join("m.bin").exists());
        assert!(!dir.join("m.bin.part").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Erneuter Download über eine Datei, die nicht zur Prüfsumme passt (Seite Model, „Download again“): scheitert er, bleibt
    /// die vorhandene Datei, wie sie ist; gelingt er, ersetzt die geprüfte Datei sie samt Nachweis.
    #[test]
    fn download_over_a_file_that_fails_verification_replaces_it_only_after_the_check() {
        let dir = std::env::temp_dir().join(format!("dictate-dl-again-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = vec![0u8; 5000];
        std::fs::write(dir.join("m.bin"), &old).unwrap();
        let cancel = AtomicBool::new(false);
        let body = vec![3u8; 5000];

        // Der Server liefert etwas anderes als die Prüfsumme: Fehler, die vorhandene Datei bleibt unangetastet
        let port = serve(vec![4u8; 5000]);
        let url = format!("http://127.0.0.1:{port}/m.bin");
        assert!(matches!(download("fixture", &url, &sha(&body), 5000, &dir, &cancel, |_, _| {}), Err(DlError::Failed(m)) if m.contains("SHA-256")));
        assert_eq!(std::fs::read(dir.join("m.bin")).unwrap(), old);
        assert!(fs::read_dir(&dir).unwrap().all(|entry| !entry.unwrap().file_name().to_string_lossy().contains(".part-")));

        // Passt die Antwort, ersetzt sie die Datei und der Nachweis stimmt
        let port = serve(body.clone());
        let url = format!("http://127.0.0.1:{port}/m.bin");
        assert!(download("fixture", &url, &sha(&body), 5000, &dir, &cancel, |_, _| {}).is_ok());
        assert_eq!(std::fs::read(dir.join("m.bin")).unwrap(), body);
        assert!(dir.join(".m.bin.dictate-verified.json").is_file());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Server mit festen Kopfzeilen, zählt die Verbindungen.
    fn serve_raw(head: &'static str, body: Vec<u8>) -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h2 = hits.clone();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                h2.fetch_add(1, Ordering::Relaxed);
                let mut buf = [0u8; 1024];
                let _ = c.read(&mut buf);
                let _ = c.write_all(head.as_bytes());
                let _ = c.write_all(&body);
            }
        });
        (port, hits)
    }

    fn tmpdir(n: &str) -> PathBuf {
        std::env::temp_dir().join(format!("dictate-dl-{n}-{}", std::process::id()))
    }

    fn bundle_fixture(second: &[u8]) -> (models::CatalogEntry, [Arc<std::sync::atomic::AtomicUsize>; 2]) {
        let file = |name, body: &[u8], expected: &[u8]| {
            let (port, hits) = serve_raw("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n", body.to_vec());
            (
                models::CatalogFile {
                    name,
                    url: Box::leak(format!("http://{}:{port}/{name}", std::net::Ipv4Addr::LOCALHOST).into_boxed_str()),
                    sha256: Box::leak(sha(expected).into_boxed_str()),
                    size: expected.len() as u64,
                },
                hits,
            )
        };
        let (first, first_hits) = file("encoder.onnx", b"encoder", b"encoder");
        let (second, second_hits) = file("vocab.txt", second, b"vocab");
        let entry = models::CatalogEntry { id: "fixture", files: Box::leak(Box::new([first, second])), ..*models::find("parakeet-tdt-0.6b-v3-int8").unwrap() };
        (entry, [first_hits, second_hits])
    }

    fn assert_no_stage(dir: &Path) {
        assert!(fs::read_dir(dir).unwrap().all(|item| !item.unwrap().file_name().to_string_lossy().starts_with(".fixture.part-")));
    }

    #[test]
    fn bundle_publishes_all_files_and_reuses_verified_folder() {
        let (entry, hits) = bundle_fixture(b"vocab");
        let dir = tmpdir("bundle-ok");
        let stale = dir.join(".fixture.part-12-34");
        fs::create_dir_all(&stale).unwrap();
        fs::write(stale.join("encoder.onnx.part"), b"stale").unwrap();
        let other = dir.join(".other.part-12-34");
        fs::create_dir(&other).unwrap();
        let target = dir.join(entry.id);
        let mut last = 0;
        let cancel = AtomicBool::new(false);
        assert!(download_bundle(&entry, &dir, &cancel, |done, total| {
            assert!(!target.exists());
            assert!(done >= last && done <= total);
            assert_eq!(total, 12);
            last = done;
        })
        .is_ok());
        assert_eq!(last, 12);
        assert_eq!(fs::read(target.join("encoder.onnx")).unwrap(), b"encoder");
        assert_eq!(fs::read(target.join("vocab.txt")).unwrap(), b"vocab");
        assert!(target.join(".dictate-verified.json").is_file());
        assert_no_stage(&dir);
        assert!(other.is_dir());
        assert!(download_bundle(&entry, &dir, &cancel, |_, _| {}).is_ok());
        assert!(hits.iter().all(|hits| hits.load(Ordering::Relaxed) == 1));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bundle_wrong_second_checksum_leaves_no_model_or_stage() {
        let (entry, hits) = bundle_fixture(b"wrong");
        let dir = tmpdir("bundle-bad");
        let result = download_bundle(&entry, &dir, &AtomicBool::new(false), |_, _| {});
        assert!(matches!(result, Err(DlError::Failed(m)) if m.contains("vocab.txt: SHA-256 mismatch")));
        assert!(hits.iter().all(|hits| hits.load(Ordering::Relaxed) == 1));
        assert!(!dir.join(entry.id).exists());
        assert_no_stage(&dir);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bundle_cancellation_cleans_staging_and_keeps_target_absent() {
        let (entry, hits) = bundle_fixture(b"vocab");
        let dir = tmpdir("bundle-cancel");
        let cancel = AtomicBool::new(false);
        let result = download_bundle(&entry, &dir, &cancel, |done, _| {
            if done > entry.files[0].size {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert!(matches!(result, Err(DlError::Cancelled)));
        assert!(hits.iter().all(|hits| hits.load(Ordering::Relaxed) == 1));
        assert!(!dir.join(entry.id).exists());
        assert_no_stage(&dir);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bundle_keeps_incomplete_or_changed_existing_folder() {
        let (entry, hits) = bundle_fixture(b"vocab");
        let dir = tmpdir("bundle-existing");
        let target = dir.join(entry.id);
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("encoder.onnx"), b"encoder").unwrap();
        let verify = || download_bundle(&entry, &dir, &AtomicBool::new(false), |_, _| {});
        let assert_error = |result, reason| {
            assert!(matches!(result, Err(DlError::Failed(m))
                if m.contains(target.to_str().unwrap()) && m.contains(reason) && m.contains("Move or remove")));
        };
        assert_error(verify(), "vocab.txt is missing");
        assert!(!target.join("vocab.txt").exists());
        fs::write(target.join("vocab.txt"), b"wrong").unwrap();
        assert_error(verify(), "vocab.txt has a different SHA-256 checksum");
        assert_eq!(fs::read(target.join("encoder.onnx")).unwrap(), b"encoder");
        assert_eq!(fs::read(target.join("vocab.txt")).unwrap(), b"wrong");
        assert!(hits.iter().all(|hits| hits.load(Ordering::Relaxed) == 0));
        assert_no_stage(&dir);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bundle_never_replaces_a_target_created_during_download() {
        let (entry, _) = bundle_fixture(b"vocab");
        let dir = tmpdir("bundle-race");
        let target = dir.join(entry.id);
        let result = download_bundle(&entry, &dir, &AtomicBool::new(false), |done, total| {
            if done == total && !target.exists() {
                fs::create_dir(&target).unwrap();
            }
        });
        assert!(matches!(result, Err(DlError::Failed(m)) if m.contains("appeared during the download")));
        assert_eq!(fs::read_dir(target).unwrap().count(), 0);
        assert_no_stage(&dir);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_download_without_a_valid_checksum() {
        let (port, hits) = serve_raw("HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n", b"data".to_vec());
        let dir = tmpdir("nosum");
        let url = format!("http://127.0.0.1:{port}/m.bin");
        let cancel = AtomicBool::new(false);
        for bad in ["", "abc", &"z".repeat(64), &"a".repeat(63)] {
            let r = download("fixture", &url, bad, 4, &dir, &cancel, |_, _| {});
            assert!(matches!(r, Err(DlError::Failed(ref m)) if m.contains("SHA-256")), "{bad}");
        }
        assert_eq!(hits.load(Ordering::Relaxed), 0, "no request without a checksum");
        assert!(!dir.join("m.bin").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn oversized_download_is_aborted() {
        // kein Content-Length, 5000 Bytes gegen erwartete 1000 (Grenze 1010)
        let (port, _) = serve_raw("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n", vec![9u8; 5000]);
        let dir = tmpdir("big");
        let url = format!("http://127.0.0.1:{port}/m.bin");
        let cancel = AtomicBool::new(false);
        let mut seen = 0;
        let r = download("fixture", &url, &sha(&[9u8; 5000]), 1000, &dir, &cancel, |d, _| seen = d);
        assert!(
            matches!(r, Err(DlError::Failed(ref m)) if m.contains("larger than expected")),
            "{:?}",
            r.err().map(|e| match e {
                DlError::Failed(m) => m,
                DlError::Cancelled => "cancelled".into(),
            })
        );
        assert!(seen <= 1010, "{seen}");
        assert!(!dir.join("m.bin").exists() && !dir.join("m.bin.part").exists());
        // genau erwartete Größe plus 1 % geht noch
        let body = vec![5u8; 1010];
        let (port, _) = serve_raw("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n", body.clone());
        let url = format!("http://127.0.0.1:{port}/m.bin");
        assert!(download("fixture", &url, &sha(&body), 1000, &dir, &cancel, |_, _| {}).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn redirects_to_http_are_refused() {
        let (target, thits) = serve_raw("HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n", b"data".to_vec());
        let head: &'static str = Box::leak(
            format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{target}/m.bin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_boxed_str(),
        );
        let (port, _) = serve_raw(head, Vec::new());
        let dir = tmpdir("redir");
        let cancel = AtomicBool::new(false);
        let r = download("fixture", &format!("http://127.0.0.1:{port}/m.bin"), &sha(b"data"), 4, &dir, &cancel, |_, _| {});
        assert!(matches!(r, Err(DlError::Failed(ref m)) if m.contains("refusing redirect")));
        assert_eq!(thits.load(Ordering::Relaxed), 0, "the http target must not be contacted");
        // relative Weiterleitung bleibt http und wird ebenfalls abgelehnt
        let (port, _) = serve_raw("HTTP/1.1 301 Moved\r\nLocation: /other.bin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", Vec::new());
        assert!(download("fixture", &format!("http://127.0.0.1:{port}/m.bin"), &sha(b"data"), 4, &dir, &cancel, |_, _| {}).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cancel_ends_a_stalled_download_at_once() {
        // Kopf und ein Teil der Daten, dann Stille: vorher hielt erst die 30-s-Lesefrist von ureq den Download an
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut c, _)) = l.accept() {
                let mut buf = [0u8; 1024];
                let _ = c.read(&mut buf);
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\npart");
                std::thread::sleep(std::time::Duration::from_secs(5));
            }
        });
        let dir = tmpdir("cancel");
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        let mut seen = 0;
        let t = std::time::Instant::now();
        let r = download("fixture", &format!("http://127.0.0.1:{port}/m.bin"), &sha(b"x"), 1000, &dir, &cancel, |d, _| {
            seen = d;
            c2.store(true, Ordering::Relaxed);
        });
        assert!(matches!(r, Err(DlError::Cancelled)));
        assert_eq!(seen, 4);
        assert!(t.elapsed() < std::time::Duration::from_millis(500), "{:?}", t.elapsed());
        assert!(!dir.join("m.bin").exists() && !dir.join("m.bin.part").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn error_status_is_a_failure() {
        let (port, _) = serve_raw("HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found", Vec::new());
        let dir = tmpdir("404");
        let cancel = AtomicBool::new(false);
        let r = download("fixture", &format!("http://127.0.0.1:{port}/m.bin"), &sha(b"not found"), 9, &dir, &cancel, |_, _| {});
        assert!(matches!(r, Err(DlError::Failed(ref m)) if m == "HTTP 404 from 127.0.0.1"));
        assert!(!dir.join("m.bin").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bad_file_names_never_touch_the_disk() {
        let dir = tmpdir("name");
        let cancel = AtomicBool::new(false);
        let r = download("fixture", "http://127.0.0.1:9/..%2f..%2fevil.bin", &sha(b"x"), 1, &dir, &cancel, |_, _| {});
        assert!(matches!(r, Err(DlError::Failed(ref m)) if m.contains("file name")));
        assert!(!dir.exists(), "the directory is not even created");
    }

    #[test]
    fn hex_encodes() {
        assert_eq!(hex(&[0, 255, 16]), "00ff10");
    }

    #[test]
    fn start_entry_downloads_bundle_and_vad_with_receipts() {
        let (bundle, _) = bundle_fixture(b"vocab");
        let bundle_entry: &'static models::CatalogEntry = Box::leak(Box::new(bundle));
        let vad_body = b"silero-vad-fixture".to_vec();
        let vad_port = serve(vad_body.clone());
        let vad_entry: &'static models::CatalogEntry = Box::leak(Box::new(models::CatalogEntry {
            id: "silero-fixture",
            files: Box::leak(Box::new([models::CatalogFile {
                name: "ggml-silero-fixture.bin",
                url: Box::leak(format!("http://127.0.0.1:{vad_port}/ggml-silero-fixture.bin").into_boxed_str()),
                sha256: Box::leak(sha(&vad_body).into_boxed_str()),
                size: vad_body.len() as u64,
            }])),
            ..*models::default_vad_entry()
        }));

        let dir = tmpdir("start-entry");
        let _ = fs::remove_dir_all(&dir);
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = egui::Context::default();
        let _bundle_job = start_entry(bundle_entry, dir.clone(), tx.clone(), ctx.clone());
        let _vad_job = start_entry(vad_entry, dir.clone(), tx, ctx);

        let mut done_ids = Vec::new();
        while done_ids.len() < 2 {
            let Msg::Download(p) = rx.recv_timeout(Duration::from_secs(5)).expect("download progress") else {
                continue;
            };
            match p.state {
                DlState::Done => {
                    assert_eq!(p.done, p.total);
                    done_ids.push(p.id);
                }
                DlState::Failed(msg) => panic!("unexpected failure for {}: {msg}", p.id),
                DlState::Running | DlState::Cancelled => {}
            }
        }
        done_ids.sort();
        assert_eq!(done_ids, vec!["fixture", "silero-fixture"]);
        assert!(models::is_entry_installed_in(bundle_entry, &dir));
        assert!(models::is_entry_installed_in(vad_entry, &dir));
        assert!(dir.join(bundle_entry.id).join(".dictate-verified.json").is_file());
        assert!(dir.join(".ggml-silero-fixture.bin.dictate-verified.json").is_file());
        let _ = fs::remove_dir_all(dir);
    }
}
