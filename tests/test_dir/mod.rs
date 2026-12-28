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

//! A directory or file of a unit test under the temporary directory, removed by the test itself (phase 1, block 9c):
//! the guard [`TestDir`] removes it when it drops, at the end of the test and also when the test fails or panics,
//! because unwinding drops it. A test program killed by a signal or an abort leaves it behind. [`TestPath`] stands for a
//! path in such a directory, such as the socket of a fake.
//!
//! Only for tests, and std only: each crate includes this file with `#[cfg(test)] #[path = …] mod test_dir;` (as
//! `tests/test_root` in `src/diagnose/live_eval.rs`), so no crate gains a dependency for it. The integration tests of the
//! root package have their own guard with mode 0700 (`tests/daemon_common::TempDir`).

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Mutex;

static AT_EXIT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

extern "C" {
    /// The C library of every Rust program; declared here so that no crate needs `libc` for the guard
    fn atexit(callback: extern "C" fn()) -> i32;
}

/// Removes `dir` when the test program ends. For a directory that a `static` shares between the tests, which no guard can
/// hold (a `static` is never dropped): `atexit` takes the place of the guard, and the test harness ends through `exit` also
/// when tests failed.
pub fn remove_at_exit(dir: PathBuf) {
    let mut dirs = AT_EXIT.lock().unwrap_or_else(|e| e.into_inner());
    if dirs.is_empty() {
        // SAFETY: registers a function without arguments that only removes directories; it never unwinds (`remove_all`
        // ignores every error and does not block on the lock)
        unsafe { atexit(remove_all) };
    }
    dirs.push(dir);
}

extern "C" fn remove_all() {
    if let Ok(dirs) = AT_EXIT.try_lock() {
        for d in dirs.iter() {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

/// Keep the guard in a variable for as long as the directory is used: a temporary guard, as in `TestDir::new(..).join(..)`,
/// removes it at the end of its statement.
#[must_use = "the directory is removed when the guard drops"]
pub struct TestDir(PathBuf);

impl TestDir {
    /// `dictate-<name>-<pid>` under the temporary directory, created empty (a leftover of the same name goes first).
    pub fn new(name: &str) -> TestDir {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-{name}-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).unwrap();
        dir
    }

    /// A guard for `path`, which the test creates itself (as a directory with a mode of its own, or as a file); a
    /// leftover there goes first.
    pub fn at(path: PathBuf) -> TestDir {
        remove(&path);
        TestDir(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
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
        remove(&self.0);
    }
}

/// A path in a directory of one test: it stands for the path (`Deref`) and removes the directory when it drops.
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

fn remove(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => {
            let _ = std::fs::remove_dir_all(path);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(path);
        }
        Err(_) => {}
    }
}
