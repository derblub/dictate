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

//! The panic hook of the services must survive a stderr that cannot be written (a closed pipe, a journal that went
//! away): a panic inside the hook aborts the whole process despite `catch_unwind`, and the daemon catches the panics of
//! its engine thread. One test binary of its own, because the hook is process-wide.
//!
//! The test starts itself as a child with the read end of the stderr pipe already closed.

use std::io::{Read, Write};
use std::process::{Command, Stdio};

const CHILD: &str = "DICTATE_PANIC_HOOK_CHILD";

#[test]
fn a_broken_stderr_pipe_does_not_abort_the_process() {
    if std::env::var_os(CHILD).is_some() {
        // child: wait until the parent has closed the pipe, then panic inside `catch_unwind` like the engine thread
        let mut go = String::new();
        std::io::stdin().read_line(&mut go).unwrap();
        dictate::panic_report::install();
        let r = std::panic::catch_unwind(|| panic!("typed {}", "text"));
        assert!(r.is_err());
        // an aborted process never gets here
        println!("survived");
        return;
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_broken_stderr_pipe_does_not_abort_the_process", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // close the read end: every write of the child to stderr now fails with EPIPE
    drop(child.stderr.take());
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"go\n").unwrap();
    drop(stdin);
    let mut out = String::new();
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    let status = child.wait().unwrap();
    assert!(status.success() && out.contains("survived"), "the child died on a broken stderr pipe ({status}): {out}");
}
