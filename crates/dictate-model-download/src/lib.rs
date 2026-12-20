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

//! Model transfers for the settings window and the daemon. Only the pinned encoder pair
//! may be added automatically to a previously installed catalog bundle.

use dictate_models::{
    self as models,
    verification::{hash_catalog_file, hex, write_receipt, HashError, VerifiedFile, ENCODER_ID},
};
use dictate_net as http;
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions, TryLockError};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// A remote Content-Length cannot raise a known catalog limit.
fn size_limit(expected: u64, content_length: u64) -> u64 {
    const UNKNOWN: u64 = 4 * 1024 * 1024 * 1024;
    let n = if expected > 0 { expected } else { content_length };
    if n == 0 {
        return UNKNOWN;
    }
    n.saturating_add(n / 100)
}

/// Connect timeout including DNS and TLS.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Bound idle time even before response headers. Large models have no overall deadline.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Follow HTTPS redirects through the shared client, without credentials.
fn get_following_https(url: &str, lim: &http::Limits) -> Result<http::Response, DlError> {
    let resp = http::get_following_https(url, &[], lim)?;
    if !(200..300).contains(&resp.status) {
        let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        return Err(DlError::Failed(format!("HTTP {} from {host}", resp.status)));
    }
    Ok(resp)
}

#[derive(Debug)]
pub enum DlError {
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

pub fn fail<E: std::fmt::Display>(e: E) -> DlError {
    DlError::Failed(e.to_string())
}

pub fn download_file(
    url: &str,
    sha256: &str,
    expected: u64,
    final_path: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<VerifiedFile, DlError> {
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(fail("invalid SHA-256"));
    }
    static NEXT_FILE: AtomicU64 = AtomicU64::new(0);
    let mut name = final_path.as_os_str().to_os_string();
    name.push(format!(".part-{}-{}", std::process::id(), NEXT_FILE.fetch_add(1, Ordering::Relaxed)));
    let part = PathBuf::from(name);
    let lim = http::Limits::transfer(CONNECT_TIMEOUT, IDLE_TIMEOUT, Some(cancel));
    let mut resp = get_following_https(url, &lim)?;
    let content_length = resp.content_length().unwrap_or(0);
    let limit = size_limit(expected, content_length);
    let total = if content_length > 0 { content_length } else { expected };
    let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part).map_err(fail)?;
    let result = (|| {
        let mut hasher = Sha256::new();
        let mut done = 0u64;
        while let Some(buf) = resp.next(&lim)? {
            done += buf.len() as u64;
            if done > limit {
                return Err(DlError::Failed(format!("download is larger than expected (more than {limit} bytes), aborted")));
            }
            hasher.update(&buf);
            f.write_all(&buf).map_err(fail)?;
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

pub fn check_cancel(cancel: &AtomicBool) -> Result<(), DlError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(DlError::Cancelled);
    }
    Ok(())
}

/// Keep the lock file in place so every installer locks the same inode.
pub fn lock_bundle(dir: &Path, entry: &models::CatalogEntry) -> Result<fs::File, DlError> {
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(format!(".{}.download.lock", entry.id)))
        .map_err(fail)?;
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => DlError::Failed(format!("Another download for {} is running", entry.id)),
        TryLockError::Error(error) => fail(error),
    })?;

    Ok(lock)
}

/// Hold the same lock as the base installer. On failure int8 stays usable, including after
/// a crash between files. Each subsequent attempt can reuse any file that passes its hash.
pub fn upgrade(models_dir: &Path, cancel: &AtomicBool, progress: impl FnMut(u64)) -> Result<(), DlError> {
    let entry = models::find(models::PARAKEET_INT8_ID).unwrap();
    let _lock = lock_bundle(models_dir, entry)?;
    if !models::is_entry_installed_in(entry, models_dir) {
        return Err(fail("Parakeet base model missing"));
    }
    install_pair(&models_dir.join(entry.id), &models::FP32_ENCODER, cancel, progress)
}

fn install_pair(dir: &Path, files: &[models::CatalogFile; 2], cancel: &AtomicBool, mut progress: impl FnMut(u64)) -> Result<(), DlError> {
    let mut records = Vec::new();
    let mut done = 0;
    for file in files {
        check_cancel(cancel)?;
        let path = dir.join(file.name);
        // Only clean stale transfer files for this component, while holding the model lock.
        let prefix = format!("{}.part-", file.name);
        for item in fs::read_dir(dir).map_err(fail)? {
            let item = item.map_err(fail)?;
            if item
                .file_name()
                .to_str()
                .and_then(|name| name.strip_prefix(&prefix))
                .and_then(|suffix| suffix.split_once('-'))
                .is_some_and(|(pid, seq)| pid.parse::<u32>().is_ok() && seq.parse::<u64>().is_ok())
                && item.file_type().map_err(fail)?.is_file()
            {
                fs::remove_file(item.path()).map_err(fail)?;
            }
        }
        let record = match hash_catalog_file(&path, file, cancel) {
            Ok(record) => record,
            Err(HashError::Cancelled) => return Err(DlError::Cancelled),
            Err(HashError::Missing | HashError::Mismatch | HashError::NotExpected) => {
                if path.symlink_metadata().is_ok_and(|m| !m.is_file()) {
                    return Err(fail("invalid encoder file"));
                }
                download_file(file.url, file.sha256, file.size, &path, cancel, |bytes, _| progress(done + bytes.min(file.size)))?
            }
            Err(error) => return Err(fail(error.reason())),
        };
        records.push(record);
        done += file.size;
        progress(done);
    }
    check_cancel(cancel)?;
    write_receipt(dir, ENCODER_ID, records).map_err(fail)
}

#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::io::Read;

    #[test]
    fn size_limit_is_bounded_even_if_the_server_claims_more() {
        assert_eq!(size_limit(1000, 0), 1010);
        assert_eq!(size_limit(1000, 2000), 1010);
        assert_eq!(size_limit(2000, 1000), 2020);
        assert_eq!(size_limit(0, 0), 4 * 1024 * 1024 * 1024);
    }

    fn component(name: &'static str, body: &'static [u8]) -> models::CatalogFile {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            let _ = client.read(&mut [0; 1024]);
            write!(client, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").unwrap();
            client.write_all(body).unwrap();
        });
        models::CatalogFile {
            name,
            url: Box::leak(format!("http://{addr}/{name}").into_boxed_str()),
            sha256: Box::leak(hex(&Sha256::digest(body)).into_boxed_str()),
            size: body.len() as u64,
        }
    }

    #[test]
    fn bad_second_hash_keeps_int8_and_retry_reuses_first_file() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-pair-{}", std::process::id())));
        fs::create_dir(&dir).unwrap();
        let base = dir.join("encoder-model.int8.onnx");
        fs::write(&base, b"working").unwrap();
        let model = component("encoder-model.onnx", b"model");
        let mut bad = component("encoder-model.onnx.data", b"oops");
        bad.sha256 = model.sha256;
        let cancel = AtomicBool::new(false);
        let receipt = dir.join(".dictate-fp32-verified.json");
        assert!(matches!(install_pair(&dir,&[model,bad],&cancel,|_|{}), Err(DlError::Failed(m)) if m.contains("SHA-256")));
        assert!(!dir.join(bad.name).exists());
        assert!(!receipt.exists());
        let data = component(bad.name, b"data");
        let mut done = 0;
        install_pair(&dir, &[model, data], &cancel, |n| done = n).unwrap();
        assert_eq!(done, 9);
        assert!(receipt.is_file());
        assert_eq!(fs::read(base).unwrap(), b"working");
        assert_eq!(fs::read(dir.join(data.name)).unwrap(), b"data");
    }
}
