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

//! Theme, fonts and widgets of the settings windows of dictate (phase 1, block 7 of `PLAN-phase-1-core-split.md`):
//!
//! - [`theme`]: colours, corners and type scale from the Noctalia palette.
//! - [`fonts`]: the fonts of the system, checked before egui loads them.
//! - [`widgets`]: the controls every settings page draws.
//! - [`reveal`]: a page that scrolls to the keyboard focus and to a refused field.
//! - [`watch`]: the file watcher that re-colours a running window; [`layout_log`]: the layout trace of the tests.

pub mod fonts;
pub mod layout_log;
pub mod reveal;
pub mod theme;
pub mod watch;
pub mod widgets;
// the guard of the test directories, shared by the tests of every crate (only for tests, std only)
#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;
