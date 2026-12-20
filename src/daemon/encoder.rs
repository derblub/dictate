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

//! Optional encoder upgrade for existing managed Parakeet installations.

use crate::{engine, models};
use dictate_model_download::{Outcome, UpgradeProgress};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread::JoinHandle;

enum State {
    Waiting,
    Deferred,
    Checking,
    Downloading(u64),
    Ready,
    Failed,
}

pub(super) struct Upgrade {
    state: Arc<Mutex<State>>,
    cancel: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Upgrade {
    pub fn start() -> Option<Self> {
        let root = models::models_dir();
        let model = models::find(models::PARAKEET_INT8_ID)?;
        if !model.includes_fp32() || !models::is_entry_installed_in(model, &root) {
            return None;
        }
        Self::spawn(&root.join(model.id), move |stop, progress| {
            match dictate_model_download::upgrade(&root, stop, |event| {
                *progress.lock().unwrap() = match event {
                    UpgradeProgress::Waiting => State::Waiting,
                    UpgradeProgress::Checking => State::Checking,
                    UpgradeProgress::Downloading(bytes) => State::Downloading(bytes),
                }
            }) {
                Ok(Outcome::Ready) => State::Ready,
                Ok(Outcome::Deferred) => State::Deferred,
                Err(_) => State::Failed,
            }
        })
    }

    fn spawn(dir: &std::path::Path, verify: impl FnOnce(&AtomicBool, &Mutex<State>) -> State + Send + 'static) -> Option<Self> {
        // Pin int8 on receipt miss before the worker can publish a replacement.
        if engine::initial_encoder(dir) {
            return None;
        }
        let state = Arc::new(Mutex::new(State::Checking));
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = state.clone();
        let stop = cancel.clone();
        let thread = std::thread::Builder::new()
            .name("parakeet-upgrade".into())
            .spawn(move || {
                let result = verify(&stop, &progress);
                *progress.lock().unwrap() = result;
            })
            .map_err(|_| tracing::warn!("Could not start Parakeet upgrade, keeping int8"))
            .ok()?;
        Some(Self { state, cancel, thread: Some(thread) })
    }

    pub fn status(&self) -> Value {
        let state = self.state.lock().unwrap();
        let (label, running) = match *state {
            State::Waiting => ("Waiting for another Parakeet download…".into(), true),
            State::Deferred => ("Keeping int8. The next start at least 15 minutes after the last failure can retry fp32.".into(), false),
            State::Checking => ("Checking Parakeet fp32 encoder…".into(), true),
            State::Downloading(bytes) => (format!("Downloading Parakeet fp32 encoder: {}% (2.3 GiB)", bytes * 100 / models::FP32_BYTES), true),
            State::Ready => ("Parakeet fp32 encoder verified. Restart dictate to use it.".into(), false),
            State::Failed => ("Parakeet fp32 download failed. Keeping int8. Restart after 15 minutes to retry.".into(), false),
        };
        json!({"label":label,"running":running,"deferred":matches!(*state,State::Deferred)})
    }
}

impl Drop for Upgrade {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[test]
fn paused_verification_never_blocks_int8_and_quit_cancels_the_reader() {
    use models::verification::{hash_reader, HashError};
    use std::{sync::mpsc, time::Duration};
    struct PausedReader<'a> {
        entered: mpsc::Sender<()>,
        cancel: &'a AtomicBool,
    }
    impl std::io::Read for PausedReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            assert!(!self.cancel.load(Ordering::Relaxed), "read after cancellation");
            self.entered.send(()).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !self.cancel.load(Ordering::Relaxed) {
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
            buf[0] = 1;
            Ok(1)
        }
    }

    let dir = crate::test_dir::TestDir::new("paused-verification");
    for file in models::FP32_ENCODER {
        std::fs::File::create(dir.join(file.name)).unwrap().set_len(file.size).unwrap();
    }
    std::fs::write(dir.join(".dictate-fp32-verified.json"), b"broken").unwrap();
    let (entered, paused) = mpsc::channel();
    let (quit, done) = mpsc::channel();
    let (observed, result) = mpsc::channel();
    let upgrade = Upgrade::spawn(&dir, move |cancel, _| {
        let result = hash_reader(PausedReader { entered, cancel }, cancel);
        observed.send(matches!(result, Err(HashError::Cancelled))).unwrap();
        State::Failed
    })
    .unwrap();
    paused.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(!engine::initial_encoder(&dir));
    assert_eq!(upgrade.status()["running"], true);
    let thread = std::thread::spawn(move || {
        drop(upgrade);
        quit.send(()).unwrap()
    });
    done.recv_timeout(Duration::from_secs(2)).unwrap();
    thread.join().unwrap();
    assert!(result.recv().unwrap());
}
