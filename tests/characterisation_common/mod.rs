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

//! Helpers of the characterisation tests (phase 1, block 1): reduce a JSON value to its key-and-type skeleton and
//! compare values against golden files under `tests/fixtures/characterisation/`.
//!
//! Golden files are written by hand or with `CHARACTERISATION_UPDATE=1 cargo test --release --test <name>`; the
//! update mode only exists to keep the files tidy, a diff of a golden file is always a behaviour change that needs a
//! reason. All text in the files is invented.
#![allow(dead_code)]

use serde_json::{json, Map, Value};
use std::path::PathBuf;

/// Folder of the golden files.
pub fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/characterisation")
}

/// Key-and-type skeleton: objects keep their keys, leaves become `"string"`, `"number"`, `"bool"` or `"null"`,
/// an array becomes the skeleton of its first element in a one-element array (an empty one stays empty). Whether an
/// array is empty or not is machine dependent for some replies, so callers remove those keys first with [`without`].
pub fn shape(v: &Value) -> Value {
    match v {
        Value::Null => json!("null"),
        Value::Bool(_) => json!("bool"),
        Value::Number(_) => json!("number"),
        Value::String(_) => json!("string"),
        Value::Array(a) => Value::Array(a.first().map(|x| vec![shape(x)]).unwrap_or_default()),
        Value::Object(m) => Value::Object(m.iter().map(|(k, x)| (k.clone(), shape(x))).collect::<Map<_, _>>()),
    }
}

/// Copy of an object without the given top-level keys (values that differ from machine to machine).
pub fn without(v: &Value, keys: &[&str]) -> Value {
    let mut out = v.clone();
    if let Value::Object(m) = &mut out {
        for k in keys {
            m.remove(*k);
        }
    }
    out
}

/// Replaces the given top-level keys of an object by `"<masked>"` when they are present (values that vary from run
/// to run, such as timings), so that the presence of the key stays pinned.
pub fn masked(v: &Value, keys: &[&str]) -> Value {
    let mut out = v.clone();
    if let Value::Object(m) = &mut out {
        for k in keys {
            if let Some(x) = m.get_mut(*k) {
                *x = json!("<masked>");
            }
        }
    }
    out
}

/// Compares `actual` with the golden file `<name>.json`. With `CHARACTERISATION_UPDATE=1` the file is rewritten.
pub fn golden(name: &str, actual: &Value) {
    let path = fixture_dir().join(format!("{name}.json"));
    let text = serde_json::to_string_pretty(actual).expect("serialisable") + "\n";
    if std::env::var_os("CHARACTERISATION_UPDATE").is_some_and(|v| v == "1") {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        return;
    }
    let want =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("golden file {} missing ({e}); create it with CHARACTERISATION_UPDATE=1", path.display()));
    let want: Value = serde_json::from_str(&want).unwrap_or_else(|e| panic!("golden file {} is not JSON: {e}", path.display()));
    assert_eq!(&want, actual, "differs from {}", path.display());
}
