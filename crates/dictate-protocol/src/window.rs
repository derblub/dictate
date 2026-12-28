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

//! Private requests between the settings window and its sibling executable. These never go to the daemon socket.
//! Configurations and previews can contain private text. Keep them out of Debug and errors.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize)]
pub enum Request {
    Defaults,
    Label(String),
    Display(Value),
    Load { path: Vec<u8> },
    Save { path: Vec<u8>, from: Option<Vec<u8>>, before: Value, wanted: Value },
    Preview { path: Vec<u8> },
    Apply,
    CheckSplit { path: Vec<u8>, names: Vec<String>, digest: [u8; 32] },
    Validate(Value),
    Merge { before: Value, wanted: Value, now: Value },
}

#[derive(Serialize, Deserialize, Default)]
pub struct Defaults {
    pub config: Value,
    pub region: String,
    pub server: Display,
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Display {
    pub host: String,
    pub cloud: bool,
    pub model: String,
}

#[derive(Serialize, Deserialize)]
pub struct Loaded {
    pub config: Value,
    pub server: Display,
    pub off: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Preview {
    pub digest: [u8; 32],
    pub files: Vec<(String, String)>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldError {
    pub field: Option<String>,
    pub msg: String,
}

impl From<String> for FieldError {
    fn from(msg: String) -> Self {
        Self { field: None, msg }
    }
}

pub type Reply = Result<Value, FieldError>;
