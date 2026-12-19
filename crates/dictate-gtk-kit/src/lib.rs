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

//! Pieces of the Linux front ends that more than one program shares (phase 1, block 7 of `PLAN-phase-1-core-split.md`).
//! They need neither GTK nor Wayland, so the settings window can link them without a GTK library:
//!
//! - [`palette`]: the colours of the Noctalia palette file (path, parser, fallback, sizes).
//! - [`wave`]: the pixel wave of the overlay, the same in the settings page of the overlay.
//! - [`fsutil`]: reading regular files with a size limit.
//!
//! GTK code (layer-shell panel, markdown view) joins this crate when a second GTK program needs it, in the blocks of the
//! tools.

pub mod fsutil;
pub mod palette;
pub mod wave;
// the guard of the test directories, shared by the tests of every crate (only for tests, std only)
#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;
