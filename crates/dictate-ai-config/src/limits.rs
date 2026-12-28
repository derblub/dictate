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

//! The lowest and the highest value of every number in the sections `[ai]`, `[actions]`, `[palette]` and `[diagnose]`: the
//! one place for the checks of dictation and of the tools and for the fields of all settings windows. The numbers of
//! dictation itself are in `dictate_config::limits`.

pub const AI_TIMEOUT_MS: (u64, u64) = (100, 120_000);
/// The CLI waits at most the upper bound plus a reserve
pub const ACTIONS_TIMEOUT_MS: (u64, u64) = (1000, 120_000);
/// The selection is read at most up to the number of bytes that matches the upper bound
pub const ACTIONS_CHARS: (usize, usize) = (100, 30_000);
/// 1 = repositories directly below the root, at most 4 levels
pub const PALETTE_DEPTH: (usize, usize) = (1, 4);
/// The CLI waits at most the upper bound plus a reserve
pub const PALETTE_TIMEOUT_MS: (u64, u64) = (1000, 60_000);
pub const DIAGNOSE_TIMEOUT_MS: (u64, u64) = (5_000, 300_000);
pub const DIAGNOSE_REPORT_KIB: (usize, usize) = (8, 192);
/// Rounds with the model per session: the first one and one after each confirmed set of checks
pub const DIAGNOSE_ROUNDS: (u32, u32) = (1, 5);
