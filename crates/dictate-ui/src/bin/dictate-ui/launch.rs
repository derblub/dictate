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

//! Only the overlay can issue a launch. The child inherits the overlay's sandbox
//! (no network, read-only home) and receives only a random ticket on stdin.
//! No selection, question or other user data crosses the process boundary here.
use crate::link::Msg;
use dictate_guard::{wipe_bytes, SecretText};
use dictate_protocol::Source;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Start {
    pub source: Source,
    pub question: SecretText,
    pub meta: serde_json::Value,
}
impl Default for Start {
    fn default() -> Self {
        Self { source: Source::Selection, question: SecretText::default(), meta: serde_json::json!({}) }
    }
}

pub struct Ticket {
    pub pid: u32,
    secret: SecretText,
    until: Instant,
    pub start: Start,
}

#[cfg(test)]
impl Ticket {
    pub fn for_test(pid: u32, secret: SecretText, until: Instant, start: Start) -> Self {
        Self { pid, secret, until, start }
    }
}

pub fn redeem(slot: &mut Option<Ticket>, pid: u32, secret: &SecretText) -> Option<Start> {
    let t = slot.as_ref()?;
    if pid != t.pid || Instant::now() >= t.until || t.secret.as_str() != secret.as_str() {
        return None;
    }
    slot.take().map(|t| t.start)
}

pub const WAIT: Duration = Duration::from_secs(10);

pub fn launch(start: Start, tx: async_channel::Sender<Msg>) -> std::io::Result<Ticket> {
    let mut random = vec![0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    let mut code = String::with_capacity(64);
    for byte in &random {
        use std::fmt::Write;
        write!(code, "{byte:02x}").unwrap();
    }
    wipe_bytes(&mut random);
    let secret = SecretText::new(code);
    let exe = std::env::current_exe()?.with_file_name("dictate-actions");
    let mut child = Command::new(exe).args(["open", "--from-overlay"]).stdin(Stdio::piped()).spawn()?;
    let pid = child.id();
    let mut input = child.stdin.take().unwrap();
    std::thread::spawn(move || {
        let _ = child.wait();
        let _ = tx.send_blocking(Msg::ChildExited(pid));
    });
    input.write_all(secret.as_str().as_bytes())?;
    Ok(Ticket { pid, secret, until: Instant::now() + WAIT, start })
}

#[test]
fn ticket_is_private_expires_and_cannot_be_replayed() {
    let key = SecretText::new("example".into());
    let mut slot = Some(Ticket { pid: 42, secret: SecretText::new(key.as_str().into()), until: Instant::now() + WAIT, start: Start::default() });
    assert!(redeem(&mut slot, 41, &key).is_none());
    assert!(redeem(&mut slot, 42, &SecretText::default()).is_none());
    assert!(redeem(&mut slot, 42, &key).is_some());
    assert!(redeem(&mut slot, 42, &key).is_none());
    let mut expired = Some(Ticket { pid: 42, secret: SecretText::new(key.as_str().into()), until: Instant::now(), start: Start::default() });
    assert!(redeem(&mut expired, 42, &key).is_none());
}
