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

//! `dictate-guard`: the protective parts that every program of dictate shares and that need no network, no UI and no
//! other crate of the workspace (phase 1, block 3 of `PLAN-phase-1-core-split.md`).
//!
//! - [`secrets`]: the secret filter (`scan`, `residue`, `describe`, `KINDS`) that runs before any text is sent.
//! - [`markdown`]: ranges and contents of fenced code blocks (`code_blocks`, `fenced_ranges`).
//! - [`SecretText`], [`wipe`], [`wipe_bytes`]: text that never reaches a log and is overwritten when it is freed.
//!
//! The files moved here unchanged from `src/actions/`; since phase 1, block 9 the root crate `dictate` and
//! `dictate-actions` use them under these paths (the old paths `actions::secrets`, `actions::markdown` and
//! `actions::store` are gone with the module).

pub mod markdown;
pub mod panic_report;
mod secret_text;
pub mod secrets;
mod wordlist;

pub use secret_text::{wipe, wipe_bytes, SecretText};
