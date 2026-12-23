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

//! The parts of the command palette's panel that need neither GTK nor niri (block 10c-2): the automaton of the window
//! ([`cmdpal`]), the executor of a chosen candidate ([`pal_exec`], with a host over niri and the short-runners that the
//! binary supplies), the context of the open windows ([`pal_context`]) and the checks of an address ([`pal_url`]). They
//! moved here from `dictate-ui`, so that the overlay no longer carries a command executor. The binary
//! `dictate-palette-panel` (`main.rs`) is the window, the niri host and the client of `dictate-palette.sock` and of the
//! overlay's panel session on `ui.sock` (`kind = "palette"`).
//!
//! The crate links no network, no configuration of dictation and no AI crate (`scripts/deps-policy.txt`): the fixed sets
//! that a handoff may name (text actions and diagnosis profiles) come from [`dictate_socket::panel`], pinned against the
//! catalogues by `tests/palette_ui_mirror.rs`.

pub use dictate_gtk_kit::{gate, markdown, panel};

pub mod cmdpal;
pub mod pal_context;
pub mod pal_exec;
pub mod pal_url;
#[cfg(test)]
mod test_dir;
