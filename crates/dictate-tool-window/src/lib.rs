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

//! `dictate-tool-window`: what the settings windows of the tools share (phase 1, block 12b-2 of
//! `PLAN-phase-1-core-split.md`, decision D6). This part reads and saves the AI settings; the window follows.
//!
//! - `form`: the values, the merge with a file that changes meanwhile, the checks before saving.
//! - `file`: reading, and saving through the locked writer of `dictate-config-files`.
//!
//! `dictate-settings` must not link this crate: it knows the AI types, and from block 12e on the window of dictation links
//! none of them (`scripts/deps-policy.txt`). Nothing here reads an API key, only the path of its file.

pub mod file;
pub mod form;
#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;
