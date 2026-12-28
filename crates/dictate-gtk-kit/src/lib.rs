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
//! - [`gate`], [`markdown`] and [`panel`] (block 9c): the input gate of the panels, the markdown subset of the answers
//!   and the items, keys and placement math that the panels of text actions, diagnosis and command palette share.
//! - [`programs`] (block 10a): the search path that resolves program names to absolute paths and the niri launch of
//!   them, shared by the overlay and the palette panel; pure `std`, starts nothing itself.
//!
//! The GTK window of the panels is the crate `dictate-gtk-panel`, not a feature of this one: with resolver 2 a feature
//! that `dictate-ui` turns on holds for the whole workspace build, and `dictate-settings` and `dictate-egui-kit`, which
//! link this crate, deny `gtk4*` in that build too (decision of 19.12.2026 in the plan, block 9).

pub mod fsutil;
pub mod gate;
pub mod markdown;
pub mod palette;
pub mod panel;
pub mod programs;
pub mod wave;
// the guard of the test directories, shared by the tests of every crate (only for tests, std only)
#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;
