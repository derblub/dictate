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

//! `dictate-palette`: the command palette as a program of its own (phase 1, block 10 of `PLAN-phase-1-core-split.md`,
//! decision D1 and the split of block 9c-2b). A client (today the overlay's panel through the daemon of dictation, which
//! forwards the requests) types a text and gets the candidates that fit it, asks the AI for one intent, reports what the
//! user chose and clears the remembered counts, over the socket `$XDG_RUNTIME_DIR/dictate-palette.sock`. The interface
//! (JSON lines) is `docs/interfaces/palette.md` with the example lines `docs/interfaces/palette.jsonl`, which both sides
//! test against; neither side links the other's types.
//!
//! - [`server`]: the socket (mode 0600, only connections of the owner's uid) and the five `pal_*` requests.
//! - [`config`]: the sections of the configuration file of dictation that the palette reads, read-only and again for
//!   every request (which file holds which key: `docs/interfaces/configuration.md`).
//! - [`service`]: the state behind the requests (sources, frecency, the offered candidates); [`catalog`], [`intent`],
//!   [`resolve`], [`sources`], [`widgets`] and [`ai`] are the intents, their validation, the local resolver, the programs,
//!   projects and counts, the detection of the built-in widgets and the AI path.
//!
//! The program is socket-activated (`dictate-palette.socket`), runs with network access (the AI path of the palette), reads
//! the configuration file of dictation and the API key file it names, and, unlike `dictate-actions`, writes one place: its
//! state directory (`StateDirectory=dictate-palette`, `frecency.json`: counts of chosen targets, never input text). It
//! starts no other program: the window and the commands the user chooses run in `dictate-palette-panel`, a child of the
//! overlay. It never touches the state directory of dictation; the daemon moves an old `frecency.json` over
//! ([`STATE_DIR_NAME`], `frecency_migration` in the root package).
//!
//! The model never returns text that is run: only an [`intent::Intent`], which Rust validates ([`intent::parse_validated`])
//! against the catalogue; that check is the only barrier, whatever the provider.
//!
//! No text reaches a log, also not with `DICTATE_DEBUG` or `DICTATE_LOG=debug`: only sizes, kinds and fixed messages.

pub mod ai;
pub mod catalog;
pub use dictate_tool_config::palette as config;
pub mod intent;
pub mod open;
pub mod resolve;
pub mod server;
pub mod service;
pub mod sources;
pub mod widgets;

use std::ffi::OsString;
use std::path::PathBuf;

/// Name of the program in messages and in the units (`dictate-palette.socket`).
pub const NAME: &str = "dictate-palette";

/// Name of the state folder of the program (`StateDirectory=dictate-palette`): `$XDG_STATE_HOME/dictate-palette`. The
/// daemon's migration of an old `frecency.json` names the same folder (`tests/daemon_palette.rs` pins both).
pub const STATE_DIR_NAME: &str = "dictate-palette";

/// Fixed answer of the palette when `palette.enabled` is off (`tests/palette_config_agreement.rs` and
/// `tests/actions_config_agreement.rs` pin it against the text that `dictate-actions` gives for the same switch).
pub const DISABLED: &str = service::DISABLED;

pub use catalog::{Class, Group, IntentSpec};
pub use intent::{parse_validated, Intent, IntentError};
pub use resolve::{resolve, resolve_intent, resolve_intent_with, resolve_with, Candidate, Context, ContextError, Features, NoTarget, Resolution, Target};
pub use service::{Palette, PaletteError, SessionEnv};

/// The state folder of the program: the first entry of `$STATE_DIRECTORY` (set by systemd for `StateDirectory=`, an
/// absolute path), else `$XDG_STATE_HOME/dictate-palette`, else `~/.local/state/dictate-palette`.
pub fn state_dir() -> Option<PathBuf> {
    state_dir_from(std::env::var_os("STATE_DIRECTORY"), dirs::state_dir())
}

/// [`state_dir`] from the value of `STATE_DIRECTORY` and the state folder of the user.
pub fn state_dir_from(unit: Option<OsString>, user_state: Option<PathBuf>) -> Option<PathBuf> {
    let first = unit.and_then(|v| std::env::split_paths(&v).next()).filter(|p| p.is_absolute());
    first.or_else(|| user_state.map(|s| s.join(STATE_DIR_NAME)))
}

/// Socket of the program: `DICTATE_PALETTE_SOCKET` if set, else `$XDG_RUNTIME_DIR/dictate-palette.sock` (the socket unit
/// `dictate-palette.socket` listens there). Without either there is no private place for the socket: an error, never a
/// shared directory such as `/tmp`.
pub fn socket_path() -> Result<PathBuf, String> {
    socket_path_from(std::env::var_os("DICTATE_PALETTE_SOCKET"), std::env::var_os("XDG_RUNTIME_DIR"))
}

/// [`socket_path`] from the values of `DICTATE_PALETTE_SOCKET` and `XDG_RUNTIME_DIR`.
pub fn socket_path_from(own: Option<OsString>, runtime_dir: Option<OsString>) -> Result<PathBuf, String> {
    if let Some(p) = own.filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    match runtime_dir.map(PathBuf::from).filter(|d| d.is_absolute()) {
        Some(dir) => Ok(dir.join("dictate-palette.sock")),
        None => Err("XDG_RUNTIME_DIR is not set; start dictate-palette in the user session, or pass --socket PATH".into()),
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
        assert_eq!(socket_path_from(Some(OsString::new()), run).unwrap(), PathBuf::from("/run/user/1000/dictate-palette.sock"));
        assert!(socket_path_from(None, None).unwrap_err().contains("XDG_RUNTIME_DIR is not set"));
        assert!(socket_path_from(None, Some(OsString::from("relative/dir"))).is_err());
    }
}
