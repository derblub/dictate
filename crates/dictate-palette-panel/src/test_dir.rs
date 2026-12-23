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

//! Directories of the tests of the overlay program under the temporary directory, removed by the tests themselves
//! (phase 1, block 9c): the guards [`TestDir`] and [`TestPath`] of `tests/test_dir` for a directory of one test, and
//! [`remove_at_exit`] for a directory that a `static` shares between the tests of the program, which no guard can hold.
//! Neither runs when the test program is killed by a signal or aborts.

use std::path::PathBuf;
use std::sync::Mutex;

#[path = "../../../tests/test_dir/mod.rs"]
mod shared;
// the library uses only `TestDir`, the binary `TestPath` as well
#[allow(unused_imports)]
pub use shared::{TestDir, TestPath};

static AT_EXIT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Removes `dir` when the test program ends. A `static` is never dropped, so `atexit` takes the place of a guard: the
/// test harness ends through `exit` also when tests failed.
pub fn remove_at_exit(dir: PathBuf) {
    let mut dirs = AT_EXIT.lock().unwrap_or_else(|e| e.into_inner());
    if dirs.is_empty() {
        // SAFETY: registers a function without arguments that only removes directories; it never unwinds (`remove`
        // ignores every error and does not block on the lock)
        unsafe { libc::atexit(remove) };
    }
    dirs.push(dir);
}

extern "C" fn remove() {
    if let Ok(dirs) = AT_EXIT.try_lock() {
        for d in dirs.iter() {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
