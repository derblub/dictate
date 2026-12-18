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

//! Panic reports without content. A formatted panic message can quote the value that caused it: slicing a string at a
//! wrong byte, `unwrap` on an `Err` that holds text, an `assert_eq!` on two transcripts. The default hook prints that
//! message to stderr (the journal), and the daemon forwards the payload of a panicking engine thread to the log and
//! to its clients. Dictated text must reach neither, with or without `DICTATE_DEBUG`.
//!
//! Policy: a payload that is a `&'static str` was written by a developer (`panic!("literal")`, a failed
//! `Option::unwrap`, `assert!(cond, "literal")`) and is shown; every formatted payload is withheld. The location
//! (file, line, column) and the thread name always stay, so a crash is still traceable in the source. A backtrace is
//! added when `RUST_BACKTRACE` asks for one (function names and paths, no data).

use std::any::Any;
use std::backtrace::{Backtrace, BacktraceStatus};
use std::io::Write;
use std::panic::PanicHookInfo;

/// Stands in for a payload that is not a literal; also what a client sees when an engine thread panicked
pub const WITHHELD: &str = "details withheld, they may quote dictated text; the panic line in the log names the source location";

/// The message of a panic payload, or [`WITHHELD`] when it was formatted at run time
pub fn payload_text(payload: &(dyn Any + Send)) -> &'static str {
    payload.downcast_ref::<&'static str>().copied().unwrap_or(WITHHELD)
}

/// One line for the log: thread, location and the message as far as [`payload_text`] allows
pub fn report(info: &PanicHookInfo<'_>) -> String {
    let thread = std::thread::current();
    let name = thread.name().unwrap_or("<unnamed>");
    let message = payload_text(info.payload());
    match info.location() {
        Some(l) => format!("thread '{name}' panicked at {}:{}:{}: {message}", l.file(), l.line(), l.column()),
        None => format!("thread '{name}' panicked: {message}"),
    }
}

/// Replaces the panic hook; `sink` receives the report (and the backtrace, if enabled) instead of stderr
pub fn install_with(sink: impl Fn(&str) + Send + Sync + 'static) {
    std::panic::set_hook(Box::new(move |info| {
        let mut line = report(info);
        let trace = Backtrace::capture();
        if trace.status() == BacktraceStatus::Captured {
            line.push_str(&format!("\n{trace}"));
        }
        sink(&line);
    }));
}

/// Replaces the default panic hook of the daemon, the overlay and the settings window: reports go to stderr like
/// before, without a message that could hold dictated text. A write error is ignored: `eprintln!` would panic again on
/// a broken pipe, and a panic inside the hook aborts the whole process despite `catch_unwind`.
pub fn install() {
    install_with(|line| {
        let _ = writeln!(std::io::stderr(), "{line}");
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{catch_unwind, panic_any, AssertUnwindSafe};

    // The hook itself is process-wide state: it is exercised in `tests/privacy_log.rs`, a binary of its own

    #[test]
    fn payload_text_follows_the_policy() {
        let p = catch_unwind(AssertUnwindSafe(|| panic_any(String::from("DICTATE-PRIVACY-MARKER-7f3a")))).unwrap_err();
        assert_eq!(payload_text(p.as_ref()), WITHHELD);
        let p = catch_unwind(AssertUnwindSafe(|| panic_any("literal"))).unwrap_err();
        assert_eq!(payload_text(p.as_ref()), "literal");
        let p = catch_unwind(AssertUnwindSafe(|| panic_any(7_u8))).unwrap_err();
        assert_eq!(payload_text(p.as_ref()), WITHHELD);
    }
}
