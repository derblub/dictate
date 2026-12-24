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

//! `dictate-ai`: the AI provider client of dictate (phase 1, block 8 of `PLAN-phase-1-core-split.md`): ask, the structured
//! answer, the model list, streamed deltas, the cancel flag and the capability caches, over the one HTTP client of
//! `dictate-net`. Moved unchanged from `src/pipeline/ai.rs` of the root crate, which links it only in its tests since
//! block 11b.
//!
//! The network-free part (the `[ai]` section `AiCfg`, the presets and the fixed prompts with `INPUT_GUARD` and
//! `ASK_FRAME`) is the crate `dictate-ai-config`; this crate re-exports all of it, so every program that calls a provider
//! links one crate and `INPUT_GUARD` has one definition. The configuration and the front ends link only
//! `dictate-ai-config` and so no network crate (`scripts/deps-policy.txt`).

pub mod client;
pub mod file;
#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;

pub use client::*;
pub use dictate_ai_config::*;
