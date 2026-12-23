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

//! dictate – lokales Live-Diktat (whisper.cpp, CUDA).

/// Dictation's side of `dictate-actions`, the program of the text actions (phase 1, block 9): the forward of `act_*`.
pub mod actions_tool;
pub mod audio;
pub mod bench;
/// The configuration lives in the leaf crate `dictate-config` (phase 1, block 7); the old path stays.
pub use dictate_config as config;
pub mod core_options;
pub mod daemon;
pub mod decode;
/// The diagnosis lives in the crate `dictate-diagnose` (phase 1, block 11); the old path stays until the daemon forwards to it.
pub use dictate_diagnose as diagnose;
pub mod engine;
pub mod filter;
pub mod frecency_migration;
pub mod gain;
/// The HTTP client lives in the leaf crate `dictate-net` (phase 1, block 3); the old path stays.
pub use dictate_net as http;
pub mod models;
pub mod palette_tool;
/// The panic report without content lives in `dictate-guard` (phase 1, block 7), shared with the front ends; the old path stays.
pub use dictate_guard::panic_report;
pub mod pipeline;
pub mod preroll;
pub mod private_file;
/// Kept at the crate root for existing callers; the module lives under `audio` (it implements `audio::AudioSource`).
pub use audio::pulse_capture;
/// The wire types of the dictation socket live in the leaf crate `dictate-protocol` (phase 1, block 7); the old path stays.
pub use dictate_protocol as protocol;
pub mod segment;
pub mod simulate;
pub mod stream;
pub mod text_tool;
/// The client of the separate programs (`dictate-text`, `dictate-actions`): socket, uid check, target, failures.
pub mod tool;
pub mod wav;
// the guard of the test directories, shared by the tests of every crate (only for tests, std only)
#[cfg(test)]
#[path = "../tests/test_dir/mod.rs"]
mod test_dir;
