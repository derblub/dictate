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
use models::verification::{encoder_records, write_receipt, ENCODER_ID};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread::JoinHandle;

enum State {
    Checking,
    Downloading(u64),
    Ready,
    Failed,
    Installed,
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
        let dir = root.join(model.id);
        let state = Arc::new(Mutex::new(State::Checking));
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = state.clone();
        let stop = cancel.clone();
        let thread = std::thread::Builder::new()
            .name("parakeet-upgrade".into())
            .spawn(move || {
                // Pin the original choice even when the daemon has not loaded Parakeet yet.
                let result = if let Some(records) = engine::initial_encoder(&dir) {
                    if encoder_records(&dir).is_none() {
                        let _ = write_receipt(&dir, ENCODER_ID, records);
                    }
                    State::Installed
                } else {
                    *progress.lock().unwrap() = State::Downloading(0);
                    match dictate_model_download::upgrade(&root, &stop, |bytes| *progress.lock().unwrap() = State::Downloading(bytes)) {
                        Ok(()) => State::Ready,
                        Err(_) => State::Failed,
                    }
                };
                *progress.lock().unwrap() = result;
            })
            .map_err(|_| tracing::warn!("Could not start Parakeet upgrade, keeping int8"))
            .ok()?;
        Some(Self { state, cancel, thread: Some(thread) })
    }

    pub fn status(&self) -> Value {
        let state = self.state.lock().unwrap();
        let (label, running) = match *state {
            State::Installed => return Value::Null,
            State::Checking => ("Checking Parakeet fp32 encoder…".into(), true),
            State::Downloading(bytes) => (format!("Downloading Parakeet fp32 encoder: {}% (2.3 GiB)", bytes * 100 / models::FP32_BYTES), true),
            State::Ready => ("Parakeet fp32 encoder verified. Restart dictate to use it.".into(), false),
            State::Failed => ("Parakeet fp32 download failed. Keeping int8 and retrying on next start.".into(), false),
        };
        json!({"label": label,"running":running})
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
