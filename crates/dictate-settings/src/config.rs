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

//! The installed sibling owns validation, locked writes and migration. No PATH lookup, named socket or running daemon.
//! Requests and responses use the two ends of a private socket pair. Only the operation name appears in argv.

pub use dictate_config_files::ConfigSet;
pub use dictate_models::{default_model, default_vad_model};
pub use dictate_protocol::limits;
use dictate_protocol::window::{Defaults, Display, FieldError, Preview, Reply, Request};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, OnceLock,
};
use std::time::Duration;

const UNAVAILABLE: &str = "Could not read the settings. Install dictate and dictate-settings together.";

pub struct Connection {
    #[cfg(test)]
    pid: i32,
    limit: Duration,
    watch: mpsc::Sender<Option<Duration>>,
    expired: Arc<AtomicBool>,
    stream: BufReader<UnixStream>,
}

impl Connection {
    pub fn open() -> std::io::Result<Self> {
        let exe = std::env::current_exe()?;
        #[cfg(test)]
        let exe = exe.parent().unwrap().parent().unwrap().join("dictate");
        let (local, remote) = UnixStream::pair()?;
        let (watch, commands) = mpsc::channel();
        let expired = Arc::new(AtomicBool::new(false));
        let flag = expired.clone();
        let socket = local.try_clone()?;
        // Keep ownership until the supervisor is running, including if thread creation fails.
        let (owner, receive) = mpsc::sync_channel::<Child>(1);
        std::thread::Builder::new().name("settings-helper".into()).spawn(move || {
            let Ok(mut child) = receive.recv() else { return };
            // An idle preview has no deadline. Each request gets one wall-clock budget for writing and reading together.
            while let Ok(command) = commands.recv() {
                if let Some(limit) = command {
                    match commands.recv_timeout(limit) {
                        Ok(None) => continue,
                        Err(mpsc::RecvTimeoutError::Timeout) => flag.store(true, Ordering::Release),
                        _ => {}
                    }
                    break;
                }
            }
            let _ = socket.shutdown(std::net::Shutdown::Both);
            // Allow normal EOF cleanup on Close. Only the supervisor waits, and only for its own child.
            if !flag.load(Ordering::Acquire) {
                for _ in 0..10 {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        })?;
        let child = Command::new(exe.with_file_name("dictate"))
            .args(["config", "window"])
            .stdin(OwnedFd::from(remote.try_clone()?))
            .stdout(OwnedFd::from(remote))
            .stderr(Stdio::null())
            .spawn()?;
        #[cfg(test)]
        let pid = child.id() as i32;
        if let Err(mpsc::SendError(mut child)) = owner.send(child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other(UNAVAILABLE));
        }
        Ok(Self {
            #[cfg(test)]
            pid,
            limit: Duration::from_secs(12),
            watch,
            expired,
            stream: BufReader::new(local),
        })
    }

    fn exchange(&mut self, request: Request) -> std::io::Result<Reply> {
        let mut bytes = serde_json::to_vec(&request)?;
        bytes.push(b'\n');
        self.stream.get_mut().write_all(&bytes)?;
        let mut line = Vec::new();
        self.stream.read_until(b'\n', &mut line)?;
        Ok(serde_json::from_slice(&line)?)
    }

    pub fn request<T: DeserializeOwned>(&mut self, request: Request) -> Result<T, FieldError> {
        // A save may wait for the existing five-second file lock.
        self.watch.send(Some(self.limit)).map_err(|_| UNAVAILABLE.to_owned())?;
        let reply = self.exchange(request);
        let _ = self.watch.send(None);
        if self.expired.load(Ordering::Acquire) {
            return Err("The settings helper stopped responding. Your edits are still here. Check the files before trying again.".to_owned().into());
        }
        let value = reply.map_err(|_| UNAVAILABLE.to_owned())??;
        serde_json::from_value(value).map_err(|_| UNAVAILABLE.to_owned().into())
    }
}

pub fn request<T: DeserializeOwned>(request: Request) -> Result<T, FieldError> {
    Connection::open().map_err(|_| UNAVAILABLE.to_owned())?.request(request)
}

static DEFAULTS: OnceLock<Defaults> = OnceLock::new();

pub fn load_defaults() {
    DEFAULTS.get_or_init(|| request(Request::Defaults).unwrap_or_default());
}

pub fn defaults() -> &'static Defaults {
    // The disabled form exists before the worker has returned its first reply.
    #[cfg(test)]
    load_defaults();
    static PLACEHOLDER: OnceLock<Defaults> = OnceLock::new();
    DEFAULTS.get().unwrap_or_else(|| PLACEHOLDER.get_or_init(Defaults::default))
}

pub fn field_label(field: &str) -> String {
    request(Request::Label(field.to_owned())).unwrap_or_else(|_| field.to_owned())
}

pub fn display(ai: &Value) -> Result<Display, String> {
    // The provider summary needs no prompts, key path or other settings.
    let fields = ["preset", "provider", "endpoint", "model"].map(|key| (key.to_owned(), ai[key].clone()));
    request(Request::Display(Value::Object(fields.into_iter().collect()))).map_err(|e| e.msg)
}

pub fn is_possible(path: &Path) -> bool {
    ConfigSet::of(path).can_split()
}

pub struct Plan {
    connection: Connection,
    preview: Preview,
}

impl Plan {
    pub fn new(path: &Path) -> Result<Self, String> {
        let mut connection = Connection::open().map_err(|_| UNAVAILABLE.to_owned())?;
        let preview = connection.request(Request::Preview { path: path.as_os_str().as_bytes().to_vec() }).map_err(|e| e.msg)?;
        Ok(Self { connection, preview })
    }

    #[cfg(test)]
    pub fn suspend(&self) -> i32 {
        let pid = self.connection.pid;
        // SAFETY: this PID belongs to the open connection. No pointer is passed to kill.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
        let mut status = 0;
        // SAFETY: status is writable and the child cannot be reaped by the owner before drop.
        assert_eq!(unsafe { libc::waitpid(pid, &mut status, libc::WUNTRACED) }, pid);
        assert!(libc::WIFSTOPPED(status));
        pid
    }

    pub fn is_empty(&self) -> bool {
        self.preview.files.is_empty()
    }

    pub fn files(&self) -> impl Iterator<Item = (&str, &str)> {
        self.preview.files.iter().map(|(name, text)| (name.as_str(), text.as_str()))
    }

    pub fn notes(&self) -> &[String] {
        &self.preview.notes
    }

    pub fn apply(mut self) -> Result<Option<Vec<String>>, String> {
        self.connection.request(Request::Apply).map_err(|e| e.msg)
    }
}

#[cfg(test)]
pub fn merge_changes(before: &Value, wanted: &Value, now: &Value) -> Result<Value, String> {
    request(Request::Merge { before: before.clone(), wanted: wanted.clone(), now: now.clone() }).map_err(|e| e.msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_stalled_request_cannot_block_a_large_write() {
        let dir = crate::test_dir::TestDir::new("stalled-write");
        let path = dir.join("config.toml");
        std::fs::write(&path, "threads = 3\n").unwrap();
        let mut plan = Plan::new(&path).unwrap();
        plan.suspend();
        plan.connection.limit = Duration::from_millis(250);
        let error = plan.connection.request::<String>(Request::Label("a".repeat(4 * 1024 * 1024))).unwrap_err();
        assert!(error.msg.contains("stopped responding"));
        assert!(!dir.join("dictate.toml").exists());
    }

    // Suspend only the child that has just produced the preview. The fallback keeps a broken implementation
    // from hanging the suite and never signals a process that has already been reaped.
    #[test]
    fn closing_a_stalled_preview_returns_promptly_and_reaps_the_child() {
        let dir = crate::test_dir::TestDir::new("stalled-preview");
        let path = dir.join("config.toml");
        std::fs::write(&path, "threads = 3\n").unwrap();
        let plan = Plan::new(&path).unwrap();
        let pid = plan.suspend();
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            drop(plan);
            let _ = tx.send(());
        });
        let returned = rx.recv_timeout(Duration::from_millis(500)).is_ok();
        let child = Path::new("/proc").join(pid.to_string());
        for _ in 0..100 {
            if !child.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let reaped = !child.exists();
        if !returned && !reaped {
            // SAFETY: the owner is still waiting for this stopped child.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
        thread.join().unwrap();
        assert!(returned && reaped, "closing the preview blocked or left its helper behind");
        assert!(!dir.join("dictate.toml").exists());
    }
}
