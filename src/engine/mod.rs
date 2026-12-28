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

//! The speech engines live in the crate `dictate-engines` (phase 1, block 5 of `PLAN-phase-1-core-split.md`); this path
//! stays for existing callers. The list is explicit on purpose: a glob would also publish `dictate_engines::models` as
//! `dictate::engine::models`, a second path next to `dictate::models`. A new public item of the crate root is added here.

pub use dictate_engines::{
    capabilities_for_engine, capabilities_for_path, check_profile_cuda, cuda_device_present, cuda_failure, decode_batch, fallback_disabled_by,
    is_model_file_error, load, load_with_fallback, plan_global, warm_up, Capabilities, CudaFailure, CudaFallbackEnv, CudaLoadError, DecodeOptions, DecodeOpts,
    Engine, EngineOptions, EngineStatus, GlobalPlan, LoadedEngine, ModelFileError, Segment, PARAKEET_CAPABILITIES, WHISPER_CAPABILITIES,
};
#[cfg(feature = "onnx")]
pub use dictate_engines::{encoder_status, initial_encoder, update_device, using_cuda};
