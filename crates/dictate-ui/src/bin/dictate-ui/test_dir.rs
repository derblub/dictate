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
//! (phase 1, block 9c): [`TestDir`] for a directory of one test (and [`TestPath`] for a path in it), removed when its
//! guard drops, also when the test fails or panics; [`remove_at_exit`] for a directory that a `static` shares between
//! the tests of the program, which no guard can hold. Neither runs when the test program is killed by a signal or
//! aborts.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A directory of one test, `dictate-<name>-<pid>` under the temporary directory (a leftover of the same name goes
/// first). Removed with everything in it when the guard drops. Keep the guard in a variable for as long as the
/// directory is used: a temporary guard removes it at the end of its statement.
#[must_use = "the directory is removed when the guard drops"]
pub struct TestDir(PathBuf);

impl TestDir {
    pub fn new(name: &str) -> TestDir {
        let dir = std::env::temp_dir().join(format!("dictate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TestDir(dir)
    }
}

impl std::ops::Deref for TestDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A path in a directory of one test, such as the socket of a fake: it stands for the path (`Deref`) and removes the
/// directory when it drops.
pub struct TestPath {
    pub path: PathBuf,
    pub _dir: TestDir,
}

impl std::ops::Deref for TestPath {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for TestPath {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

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
