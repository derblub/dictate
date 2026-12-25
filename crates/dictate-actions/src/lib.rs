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

//! `dictate-actions`: the text actions as a program of their own (phase 1, block 9 of `PLAN-phase-1-core-split.md`,
//! decision D1). A client (today the overlay through the daemon of dictation, which forwards the requests) grabs a text
//! (the selection, or from the command palette the clipboard or a question), gets the actions with a preview of the AI
//! target, runs one and fetches its result, over the socket `$XDG_RUNTIME_DIR/dictate-actions.sock`. The interface (JSON
//! lines) is `docs/interfaces/actions.md` with the example lines `docs/interfaces/actions.jsonl`, which both sides test
//! against; neither side links the other's types.
//!
//! - [`server`]: the socket (mode 0600, only connections of the owner's uid) and the five `act_*` requests.
//! - [`config`]: the sections of the configuration file of dictation that the actions read, read-only and again for
//!   every request (which file holds which key: `docs/interfaces/configuration.md`).
//! - [`catalog`]: the menu (built-in actions, then the AI modes) with the finished system prompts.
//! - [`store`]: the one session (the grabbed text, its running call and its result) with its expiry.
//! - [`diff`]: the word diff that marks the changes of a replacing action.
//!
//! PRIMARY only, never CLIPBOARD (the clipboard comes only from the palette's explicit intent, with a preview), nothing
//! sent without a preview, the secret filter before every send. No text reaches a log, also not with `DICTATE_DEBUG` or
//! `DICTATE_LOG=debug`: only sizes, kinds and fixed messages. Texts are wiped after use. The provider key is read by the
//! client of `dictate-ai` from `ai.api_key_file` for each call and goes nowhere but to the provider.

pub mod catalog;
pub use dictate_tool_config::actions as config;
pub mod diff;
pub mod server;
pub mod store;

use std::ffi::OsString;
use std::path::PathBuf;

/// Socket of the program: `DICTATE_ACTIONS_SOCKET` if set, else `$XDG_RUNTIME_DIR/dictate-actions.sock` (the socket unit
/// `dictate-actions.socket` listens there). Without either there is no private place for the socket: an error, never a
/// shared directory such as `/tmp`.
pub fn socket_path() -> Result<PathBuf, String> {
    socket_path_from(std::env::var_os("DICTATE_ACTIONS_SOCKET"), std::env::var_os("XDG_RUNTIME_DIR"))
}

/// [`socket_path`] from the values of `DICTATE_ACTIONS_SOCKET` and `XDG_RUNTIME_DIR`.
pub fn socket_path_from(own: Option<OsString>, runtime_dir: Option<OsString>) -> Result<PathBuf, String> {
    if let Some(p) = own.filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    match runtime_dir.map(PathBuf::from).filter(|d| d.is_absolute()) {
        Some(dir) => Ok(dir.join("dictate-actions.sock")),
        None => Err("XDG_RUNTIME_DIR is not set; start dictate-actions in the user session, or pass --socket PATH".into()),
    }
}

/// The configuration file of dictation, `~/.config/dictate/config.toml` (as `Config::default_path` of `dictate-config`).
pub fn default_config_path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("dictate/config.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_lies_in_the_runtime_directory_and_never_in_a_shared_one() {
        let own = Some(OsString::from("/x/own.sock"));
        let run = Some(OsString::from("/run/user/1000"));
        assert_eq!(socket_path_from(own.clone(), None).unwrap(), PathBuf::from("/x/own.sock"));
        assert_eq!(socket_path_from(own, run.clone()).unwrap(), PathBuf::from("/x/own.sock"));
        assert_eq!(socket_path_from(Some(OsString::new()), run).unwrap(), PathBuf::from("/run/user/1000/dictate-actions.sock"));
        assert!(socket_path_from(None, None).unwrap_err().contains("XDG_RUNTIME_DIR is not set"));
        assert!(socket_path_from(None, Some(OsString::from("relative/dir"))).is_err());
    }
}
