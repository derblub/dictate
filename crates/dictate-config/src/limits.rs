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

//! The lowest and the highest value of every number that dictation reads: the one place for [`crate::Config::validate`] and
//! for the fields of the settings window. A field that offers less would change a valid setting as soon as it is drawn.

/// The sections that the tools read too
pub use dictate_ai_config::limits::*;

pub const THREADS: (usize, usize) = (1, 64);
pub const MAX_GAIN_DB: (u32, u32) = (0, 40);
pub const STEP_MS: (u64, u64) = (20, 5000);
pub const COMMIT_SILENCE_MS: (u64, u64) = (100, 10_000);
pub const MAX_PHRASE_MS: (u64, u64) = (2000, 60_000);
/// Up to a week, 0 = never
pub const IDLE_UNLOAD_S: (u64, u64) = (0, 604_800);
pub const FINAL_BEAM_SIZE: (usize, usize) = (1, 8);
/// Up to a day, 0 = no limit
pub const MAX_LISTEN_S: (u64, u64) = (0, 86_400);
pub const OVERLAY_MAX_WIDTH: (u32, u32) = (120, 7680);
pub const OVERLAY_OPACITY: (f64, f64) = (0.0, 1.0);
pub const OVERLAY_BOTTOM_MARGIN: (u32, u32) = (0, 4000);
pub const TYPING_DELAY_MS: (u64, u64) = (0, 1000);
pub const HISTORY_MAX_ENTRIES: (usize, usize) = (1, 100_000);
/// 0 = no limit by age
pub const HISTORY_RETENTION_DAYS: (u32, u32) = (0, 3650);
