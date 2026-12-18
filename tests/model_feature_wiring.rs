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

//! The features `cuda` and `onnx` of the root package are forwarded to `dictate-models` (and the engines). The model
//! catalogue shapes the default model and says whether ONNX is available, so a feature that is not forwarded gives a
//! daemon and a settings window that disagree. This test reads the features of the root package itself (`cfg!`), not
//! those of `dictate-models` or `dictate-config`, so it fails if the forwarding in `Cargo.toml` breaks. (The unit test of
//! `dictate-config` cannot do that: it compares the function with its own source.)

use dictate::{config, models};

#[test]
fn the_default_model_follows_the_features_of_the_root_package() {
    let parakeet_default = cfg!(all(feature = "onnx", not(feature = "cuda")));
    let model = config::default_model();
    if parakeet_default {
        assert_eq!(model, models::parakeet_int8_path().display().to_string());
        assert_eq!(models::default_model_id(), models::PARAKEET_INT8_ID);
    } else {
        assert!(model.ends_with("ggml-large-v3-turbo-q5_0.bin"), "whisper default expected, got a path ending {:?}", model.rsplit('/').next());
        assert_eq!(models::default_model_id(), models::WHISPER_DEFAULT_ID);
    }
}

#[test]
fn the_catalogue_sees_the_onnx_feature_of_the_root_package() {
    assert_eq!(models::onnx_available(), cfg!(feature = "onnx"));
}
