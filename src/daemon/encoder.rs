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

//! What the daemon knows about the fp32 encoder of an installed Parakeet model.
//!
//! The daemon downloads nothing and links no network code. `dictate-model-download` fetches the pair, a program with a unit of
//! its own that starts next to `dictate.service`; this module reads its status (`dictate_models::upgrade_status`) and turns it
//! into the line of the settings window. Dictation never waits for it: it loads int8, and a pair that arrives counts from the
//! next start. The texts are all written here; the status file contributes a state and a number.

use crate::{engine, models};
use models::upgrade_status::{self, State};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// How long a helper may take to show up before the daemon says that there is none.
const GRACE: Duration = Duration::from_secs(10);
const NO_HELPER: &str =
    "Keeping the Parakeet int8 encoder: no fp32 download is running. To get fp32 (2.3 GiB), click Download fp32 in Settings › Model, then restart dictate.";

pub(super) struct Upgrade {
    dir: PathBuf,
    since: SystemTime,
    started: Instant,
    grace: Duration,
    note: Option<(Sender<()>, JoinHandle<()>)>,
}

impl Upgrade {
    /// `None` when there is nothing to report: fp32 is not wanted here, the model is not installed, or the pair is verified.
    pub fn start() -> Option<Self> {
        let root = models::models_dir();
        let model = models::find(models::PARAKEET_INT8_ID)?;
        if !model.includes_fp32() || !models::is_entry_installed_in(model, &root) {
            return None;
        }
        // `warn`: the daemon logs nothing below it unless DICTATE_LOG or DICTATE_DEBUG says so.
        Self::watch(&root.join(model.id), GRACE, |note| tracing::warn!("{note}"))
    }

    fn watch(dir: &Path, grace: Duration, log: impl FnOnce(&str) + Send + 'static) -> Option<Self> {
        // Decides for the life of this process, before the helper can publish a pair in the middle of a load.
        if engine::initial_encoder(dir) {
            return None;
        }
        let (since, folder) = (SystemTime::now(), dir.to_owned());
        let (stop, stopped) = channel();
        // One line in the log for a daemon that was started by hand or without the unit.
        let note = std::thread::Builder::new()
            .name("parakeet-note".into())
            .spawn(move || {
                if stopped.recv_timeout(grace) == Err(RecvTimeoutError::Timeout) && upgrade_status::read(&folder, since).is_none() {
                    log(NO_HELPER);
                }
            })
            .ok()
            .map(|thread| (stop, thread));
        Some(Self { dir: dir.to_owned(), since, started: Instant::now(), grace, note })
    }

    /// `null` while the helper may still be starting.
    pub fn status(&self) -> Value {
        let state = upgrade_status::read(&self.dir, self.since);
        let label = match state {
            None if self.started.elapsed() < self.grace => return Value::Null,
            None => NO_HELPER.into(),
            Some(State::Waiting) => "Waiting for another Parakeet download…".into(),
            Some(State::Deferred) => "Keeping int8. The last try for fp32 failed less than 15 minutes ago. The next one follows by itself within 16 minutes, or with a later start of dictate.".into(),
            Some(State::Checking) => "Checking Parakeet fp32 encoder…".into(),
            Some(State::Downloading(bytes)) => format!("Downloading Parakeet fp32 encoder: {}% (2.3 GiB)", bytes * 100 / models::FP32_BYTES),
            Some(State::Ready) => "Parakeet fp32 encoder verified. Restart dictate to use it.".into(),
            Some(State::Failed) => "Parakeet fp32 download failed. Keeping int8. Restart after 15 minutes to retry. The reason is in the log: journalctl --user -u dictate-model-download".into(),
            Some(State::Retrying) => "The Parakeet fp32 download could not start. Keeping int8. The next try follows by itself in 16 minutes. The reason is in the log: journalctl --user -u dictate-model-download".into(),
            Some(State::Stopped) => "The Parakeet fp32 download was interrupted. Keeping int8. The next start of dictate goes on with it.".to_string(),
        };
        json!({"label": label, "running": state.is_some_and(State::running), "deferred": state == Some(State::Deferred)})
    }
}

impl Drop for Upgrade {
    fn drop(&mut self) {
        if let Some((stop, thread)) = self.note.take() {
            drop(stop);
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use models::upgrade_status::Reporter;

    fn wait(what: &str, done: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < until, "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_missing_helper_is_named_once_and_never_blocks() {
        let dir = TestDir::new("upgrade-none");
        // Returns although the grace period has just begun, so starting waits for nothing.
        let early = Upgrade::watch(&dir, Duration::from_secs(600), |_| panic!("too early for a note")).unwrap();
        assert_eq!(early.status(), Value::Null, "the helper may still come");
        drop(early);
        let (log, lines) = channel();
        let upgrade = Upgrade::watch(&dir, Duration::from_millis(50), move |note| log.send(note.to_string()).unwrap()).unwrap();
        assert_eq!(lines.recv_timeout(Duration::from_secs(5)).unwrap(), NO_HELPER);
        assert!(lines.recv().is_err(), "one line");
        wait("the note in the settings window", || upgrade.status()["label"] == NO_HELPER);
        assert_eq!(upgrade.status()["running"], false);
        assert!(NO_HELPER.contains("int8") && NO_HELPER.contains("Download fp32"));
    }

    #[test]
    fn a_helper_is_followed_and_the_encoder_of_this_process_stays() {
        let dir = TestDir::new("upgrade-follow");
        let mut helper = Reporter::open(&dir).unwrap().unwrap();
        let (log, lines) = channel::<String>();
        let upgrade = Upgrade::watch(&dir, Duration::from_millis(50), move |note| log.send(note.to_string()).unwrap()).unwrap();
        assert_eq!(upgrade.status()["running"], true);
        helper.set(State::Downloading(models::FP32_BYTES / 2));
        let label = upgrade.status()["label"].as_str().unwrap().to_string();
        assert!(label.contains("49%") || label.contains("50%"), "{label}");
        assert!(lines.recv().is_err(), "a helper at work needs no note");
        helper.set(State::Ready);
        drop(helper);
        let status = upgrade.status();
        assert!(status["label"].as_str().unwrap().contains("Restart dictate"), "{status}");
        assert_eq!(status["running"], false);
        assert!(!engine::initial_encoder(&dir), "int8 until the restart");
    }

    #[test]
    fn a_killed_helper_is_not_shown_as_running() {
        let dir = TestDir::new("upgrade-killed");
        let upgrade = Upgrade::watch(&dir, GRACE, |_| ()).unwrap();
        let mut helper = Reporter::open(&dir).unwrap().unwrap();
        helper.set(State::Downloading(1));
        drop(helper);
        let status = upgrade.status();
        assert_eq!(status["running"], false);
        assert!(status["label"].as_str().unwrap().contains("interrupted"), "{status}");
    }

    #[test]
    fn quitting_does_not_wait_for_the_note() {
        let dir = TestDir::new("upgrade-quit");
        let upgrade = Upgrade::watch(&dir, Duration::from_secs(600), |_| panic!("no note after the end")).unwrap();
        let begin = Instant::now();
        drop(upgrade);
        assert!(begin.elapsed() < Duration::from_secs(60));
    }
}
