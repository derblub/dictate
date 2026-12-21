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
//! decision D1 and the split of block 9c-2b). This is the skeleton of block 10b-1: the crate, the socket path, the
//! read-only reader of the configuration ([`config`]) and the units `systemd/dictate-palette.{socket,service}` with their
//! sandbox probes. The backend (the five `pal_*` requests, the sources, the frecency file) and the server move in from the
//! root package in block 10b-2, so the sandbox of the unit is measured before any code moves under it.
//!
//! The program is socket-activated (`dictate-palette.socket`), runs with network access (the AI path of the palette), reads
//! the configuration file of dictation and the API key file it names, and, unlike `dictate-actions`, writes one place: its
//! state directory (`StateDirectory=dictate-palette`, `frecency.json`, counts only, never input text). It starts no other program.
//!
//! No text reaches a log, also not with `DICTATE_DEBUG` or `DICTATE_LOG=debug`: only sizes, kinds and fixed messages.

pub mod config;

use std::ffi::OsString;
use std::path::PathBuf;

/// Name of the program in messages and in the units (`dictate-palette.socket`).
pub const NAME: &str = "dictate-palette";

/// Fixed answer of the palette when `palette.enabled` is off. The same text as `DISABLED` of the palette in the root
/// package until block 10b-2 moves it here (`tests/palette_config_agreement.rs` pins both).
pub const DISABLED: &str = "The command palette is off (Settings › Palette)";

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
