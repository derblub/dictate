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

//! The hang-up watch of the tools and of the daemon (moved from `dictate-text` in phase 1, block 9, so `dictate-actions`
//! shares it; since block 9c the daemon uses it too for `pal_ask`, the diagnosis and its forwards, review N4 of PR #92):
//! while a request works, a thread notices that the client closed the connection, or that the deadline of the work
//! passed, and sets the cancel flag of the work.

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Sets the cancel flag while a call runs when the client closes the connection or when the deadline of the call passes
/// (then [`Watch::timed_out`] is true). Ends when dropped.
pub struct Watch {
    done: Arc<AtomicBool>,
    timed_out: Arc<AtomicBool>,
}

impl Watch {
    /// Watches `stream` (a copy of the connection; `None`: only the deadline) and `deadline` (`None`: only the
    /// connection). `None` when no thread could start.
    pub fn start(stream: Option<UnixStream>, cancel: Arc<AtomicBool>, deadline: Option<Instant>) -> Option<Watch> {
        let (done, timed_out) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (d, t) = (done.clone(), timed_out.clone());
        std::thread::Builder::new().name("dictate-hangup".into()).spawn(move || watch(stream, &cancel, &d, deadline, &t)).ok()?;
        Some(Watch { done, timed_out })
    }

    /// The deadline passed and set the cancel flag.
    pub fn timed_out(&self) -> bool {
        self.timed_out.load(Ordering::Relaxed)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
    }
}

fn watch(mut stream: Option<UnixStream>, cancel: &AtomicBool, done: &AtomicBool, deadline: Option<Instant>, timed_out: &AtomicBool) {
    while !done.load(Ordering::Relaxed) && !cancel.load(Ordering::Relaxed) {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            timed_out.store(true, Ordering::Relaxed);
            cancel.store(true, Ordering::Relaxed);
            return;
        }
        let Some(s) = stream.as_ref() else {
            if deadline.is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        // Without `events`, poll reports only POLLHUP, POLLERR and POLLNVAL: data the client sends early does not wake it,
        // and a closed AF_UNIX connection sets POLLHUP even with unread data.
        let mut p = libc::pollfd { fd: s.as_raw_fd(), events: 0, revents: 0 };
        // SAFETY: a valid pollfd; the connection lives as long as this thread
        let n = unsafe { libc::poll(&mut p, 1, 50) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                stream = None;
            }
            continue;
        }
        if n == 0 {
            continue;
        }
        if p.revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            cancel.store(true, Ordering::Relaxed);
            return;
        }
        // anything else (POLLNVAL): no hang-up to watch any more, the deadline still holds
        stream = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hang_up_or_the_deadline_cancels_and_nothing_else_does() {
        let wait = |cancel: &AtomicBool| {
            let t = Instant::now();
            while !cancel.load(Ordering::Relaxed) && t.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(10));
            }
            cancel.load(Ordering::Relaxed)
        };
        // the client hangs up
        let (client, server) = UnixStream::pair().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let w = Watch::start(Some(server), cancel.clone(), None).unwrap();
        drop(client);
        assert!(wait(&cancel) && !w.timed_out());
        // the deadline passes
        let (_client, server) = UnixStream::pair().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let w = Watch::start(Some(server), cancel.clone(), Some(Instant::now() + Duration::from_millis(100))).unwrap();
        assert!(wait(&cancel) && w.timed_out());
        // a client that stays and writes: no cancel; after the drop the watch ends
        let (client, server) = UnixStream::pair().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let w = Watch::start(Some(server), cancel.clone(), None).unwrap();
        std::io::Write::write_all(&mut &client, b"next request\n").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(!cancel.load(Ordering::Relaxed));
        drop(w);
        std::thread::sleep(Duration::from_millis(100));
        drop(client);
        std::thread::sleep(Duration::from_millis(150));
        assert!(!cancel.load(Ordering::Relaxed), "a dropped watch cancels nothing");
    }
}
