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

//! What a settings window asks other programs: the model list and the test of `dictate-text`, what a page wants of its own
//! program, and the daemon to read the changed file. One thread and one connection per request; the answer wakes the window. The window itself reaches no
//! provider and reads no key.

use dictate_config_files::{ConfigSet, OLD_NAME};
use dictate_socket::client::{default_config_path, exchange_as, socket_for, ClientErr, Socket, SocketErr};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::mpsc::Sender;
use std::time::Duration;

/// An answer, in the words for the user.
pub enum Msg {
    /// The list for the request with this number
    Models(u64, Result<Vec<String>, String>),
    Test(Result<String, String>),
    /// The program of the tool has answered the request of this name
    Called(&'static str, Result<(), String>),
    /// Dictation took the saved settings over, or why not. `None`: it does not run, or runs with other files.
    Reloaded(Option<Result<(), String>>),
}

#[derive(Clone)]
pub struct Net {
    pub ctx: egui::Context,
    pub tx: Sender<Msg>,
    pub set: ConfigSet,
}

impl Net {
    fn spawn(&self, ask: impl FnOnce(&ConfigSet) -> Msg + Send + 'static) {
        let me = self.clone();
        std::thread::spawn(move || {
            if me.tx.send(ask(&me.set)).is_ok() {
                me.ctx.request_repaint();
            }
        });
    }

    /// Makes `dictate-text` send the key to the provider: only when the user asks for the list.
    pub fn models(&self, number: u64) {
        self.spawn(move |set| Msg::Models(number, tool(set, "dictate-text", json!({"cmd": "ai_models"}), Duration::from_secs(15)).map(|v| names(&v))));
    }

    /// `program`: the tool of this window, for which `dictate-text` checks again whether AI is on. `limit_ms` is the AI timeout of
    /// the mode, after which it answers itself.
    pub fn test(&self, program: &'static str, mode: String, text: String, limit_ms: u64) {
        self.spawn(move |set| {
            let r = tool(set, "dictate-text", json!({"cmd": "ai_test", "mode": mode, "text": text, "tool": program}), Duration::from_millis(limit_ms + 2000));
            Msg::Test(r.map(|v| v["text"].as_str().unwrap_or_default().to_string()))
        });
    }

    /// A request without fields to `program`, the tool of this window.
    pub fn call(&self, program: &'static str, cmd: &'static str) {
        self.spawn(move |set| Msg::Called(cmd, tool(set, program, json!({ "cmd": cmd }), Duration::from_secs(10)).map(drop)));
    }

    pub fn reload(&self) {
        self.spawn(|set| Msg::Reloaded(reload(set)));
    }
}

fn names(v: &Value) -> Vec<String> {
    v["models"].as_array().into_iter().flatten().filter_map(|m| m["name"].as_str()).map(str::to_string).collect()
}

/// Whether `set` is the one that the programs of the session read.
fn is_default(set: &ConfigSet) -> bool {
    default_config_path(std::env::var_os("XDG_CONFIG_HOME"), std::env::var_os("HOME")).is_some_and(|d| same(&d, set.base()))
}

fn same(a: &Path, b: &Path) -> bool {
    // the old file may be missing after a migration, its folder is there
    let real = |p: &Path| p.parent().and_then(|d| std::fs::canonicalize(d).ok());
    a == b || a.file_name() == b.file_name() && b.file_name().is_some_and(|n| n == OLD_NAME) && real(a).is_some() && real(a) == real(b)
}

/// Asks `program` over its socket, `dictate-text.sock` or the one that `DICTATE_TEXT_SOCKET` names.
fn tool(set: &ConfigSet, program: &str, mut req: Value, wait: Duration) -> Result<Value, String> {
    let variable = format!("{}_SOCKET", program.replace('-', "_").to_uppercase());
    let sock = socket_for(std::env::var_os(&variable), std::env::var_os("XDG_RUNTIME_DIR"), &format!("{program}.sock")).map_err(|e| match e {
        SocketErr::RelativeOverride => format!("{variable} must be an absolute path"),
        SocketErr::NoRuntimeDir => "XDG_RUNTIME_DIR is not set".into(),
    })?;
    // the program of the session refuses when it reads other files than this window edits; one named by the variable is the
    // choice of the caller
    if let Socket::Session(_) = sock {
        req["config"] = json!(set.base());
    }
    let v = exchange_as(sock.path(), &req, wait, None, dictate_socket::own_uid(), None).map_err(|e| match e {
        ClientErr::Missing => format!("{program}.socket is not enabled (systemctl --user enable --now {program}.socket)"),
        ClientErr::NotRunning => format!("{program} does not run (systemctl --user restart {program}.socket)"),
        ClientErr::NoAnswer => format!("{program} did not answer in time"),
        ClientErr::OtherUser => format!("the socket of {program} belongs to another user, nothing was sent"),
        ClientErr::OtherConfig => format!("{program} reads other configuration files than this window"),
        ClientErr::Cancelled => "cancelled".into(),
        ClientErr::Other(m) => m,
    })?;
    ok(v)
}

fn ok(v: Value) -> Result<Value, String> {
    match v["ok"].as_bool() {
        Some(true) => Ok(v),
        _ => Err(v["error"].as_str().unwrap_or("the request failed").to_string()),
    }
}

/// Dictation reads the names and the timeout of the modes, and which tool has a file of its own, at start and on `reload`.
fn reload(set: &ConfigSet) -> Option<Result<(), String>> {
    let own = std::env::var_os("DICTATE_SOCKET").filter(|p| !p.is_empty());
    if own.is_none() && !is_default(set) {
        return None;
    }
    let sock = socket_for(own, std::env::var_os("XDG_RUNTIME_DIR"), "dictate/control.sock").ok()?;
    match exchange_as(sock.path(), &json!({"cmd": "reload"}), Duration::from_secs(10), None, dictate_socket::own_uid(), None) {
        Ok(v) => Some(ok(v).map(drop)),
        Err(ClientErr::Missing | ClientErr::NotRunning) => None,
        Err(ClientErr::NoAnswer) => Some(Err("no answer".into())),
        Err(ClientErr::OtherUser) => Some(Err("its socket belongs to another user".into())),
        Err(ClientErr::OtherConfig | ClientErr::Cancelled) => Some(Err("refused".into())),
        Err(ClientErr::Other(m)) => Some(Err(m)),
    }
}
