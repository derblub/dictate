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
use std::sync::OnceLock;

const UNAVAILABLE: &str = "Could not read the settings. Install dictate and dictate-settings together.";

pub struct Connection {
    child: Child,
    stream: BufReader<UnixStream>,
}

impl Connection {
    pub fn open() -> std::io::Result<Self> {
        let exe = std::env::current_exe()?;
        #[cfg(test)]
        let exe = exe.parent().unwrap().parent().unwrap().join("dictate");
        let (local, remote) = UnixStream::pair()?;
        let child = Command::new(exe.with_file_name("dictate"))
            .args(["config", "window"])
            .stdin(OwnedFd::from(remote.try_clone()?))
            .stdout(OwnedFd::from(remote))
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self { child, stream: BufReader::new(local) })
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
        let value = self.exchange(request).map_err(|_| UNAVAILABLE.to_owned())??;
        serde_json::from_value(value).map_err(|_| UNAVAILABLE.to_owned().into())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.stream.get_ref().shutdown(std::net::Shutdown::Both);
        let _ = self.child.wait();
    }
}

pub fn request<T: DeserializeOwned>(request: Request) -> Result<T, FieldError> {
    Connection::open().map_err(|_| UNAVAILABLE.to_owned())?.request(request)
}

pub fn defaults() -> &'static Defaults {
    static DEFAULTS: OnceLock<Defaults> = OnceLock::new();
    DEFAULTS.get_or_init(|| request(Request::Defaults).unwrap_or_default())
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
