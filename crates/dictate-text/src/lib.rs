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

//! `dictate-text`: AI rewriting of the final text of a dictation session as a program of its own (phase 1, block 8 of
//! `PLAN-phase-1-core-split.md`, decisions D1 and D2). Dictation sends the local final text of a session with an AI mode
//! over the socket `$XDG_RUNTIME_DIR/dictate-text.sock` and types the answer; this program calls the provider and answers.
//! The interface (JSON lines) is `docs/interfaces/text.md` with the example lines `docs/interfaces/text.jsonl`, which both
//! sides test against; neither side links the other's types.
//!
//! - [`server`]: the socket (mode 0600, only connections of the owner's uid), the requests `rewrite`, `ai_models` and
//!   `ai_test`, cancel when the client hangs up.
//! - [`config`]: the section `[ai]` of the configuration file of dictation, read-only and again for every request, so
//!   a change made in the settings window applies at once (plan section 2.4, until block 12).
//!
//! No text reaches a log, also not with `DICTATE_DEBUG` or `DICTATE_LOG=debug`: only sizes, kinds and fixed messages. The
//! text of a request is wiped after use. The provider key is read by the client of `dictate-ai` from `ai.api_key_file`
//! for each call and goes nowhere but to the provider.

pub mod config;
pub mod server;

use std::path::PathBuf;

/// Socket of the program: `DICTATE_TEXT_SOCKET` if set, else `$XDG_RUNTIME_DIR/dictate-text.sock` (the socket unit
/// `dictate-text.socket` listens there).
pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("DICTATE_TEXT_SOCKET").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("dictate-text.sock")
}

/// The configuration file of dictation, `~/.config/dictate/config.toml` (as `Config::default_path` of `dictate-config`).
pub fn default_config_path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("dictate/config.toml")
}
