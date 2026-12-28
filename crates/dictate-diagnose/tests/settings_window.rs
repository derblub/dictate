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

//! `dictate-diagnose settings` without its window program. The copy of the program stands alone in its folder, so nothing can open.

#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;

use std::process::Command;
use test_dir::TestDir;

#[test]
fn a_missing_window_program_is_named() {
    let dir = TestDir::new("diagnose-settings-missing");
    let program = dir.join("dictate-diagnose");
    std::fs::copy(env!("CARGO_BIN_EXE_dictate-diagnose"), &program).unwrap();
    let out = Command::new(&program).args(["settings", "--config"]).arg(dir.join("config.toml")).output().unwrap();
    let error = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{error}");
    assert!(
        error.contains("dictate-diagnose-settings: No such file") && error.contains("install dictate-diagnose-settings next to dictate-diagnose"),
        "{error}"
    );
    assert!(out.stdout.is_empty() && !dir.join("diagnose.toml").exists());
}
