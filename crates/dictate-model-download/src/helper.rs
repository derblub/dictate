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

//! The work of the program `dictate-model-download`: complete the installed Parakeet model with the fp32 encoder.
//!
//! It takes no request. What it fetches, from where and with which checksums is the catalogue compiled into it, and the only
//! folder it writes to is the one of the installed model.

use crate::{upgrade, DlError, Outcome, UpgradeProgress};
use dictate_models::{
    self as models,
    upgrade_status::{Reporter, State},
};
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// How the program ended, for its log and its exit code.
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    /// Both files are there and verified.
    Ready,
    /// Nothing to do on this system, with the reason.
    NotNeeded(&'static str),
    /// Another helper is at work.
    Busy,
    /// The last failure is less than 15 minutes ago.
    Deferred,
    /// Stopped from outside. The next start goes on.
    Stopped,
    Failed(String),
    /// Failed before anything was transferred: no network, no free space, a server that refuses. A retry costs nothing.
    NotStarted(String),
}

impl End {
    /// Exit status 75 (`EX_TEMPFAIL`): the unit tries again by itself (`RestartForceExitStatus=` in
    /// `systemd/dictate-model-download.service`), 16 minutes later, so after the 15 minutes of the retry rule. Not after a
    /// transfer that broke off or a wrong checksum: that would fetch 2.3 GiB again and again.
    pub fn exit_code(&self) -> u8 {
        match self {
            End::Ready | End::NotNeeded(_) | End::Busy | End::Stopped => 0,
            End::Deferred | End::NotStarted(_) => 75,
            End::Failed(_) => 1,
        }
    }
}

/// The conditions under which dictation wants the pair, without the installed model.
pub fn wanted() -> Result<(), &'static str> {
    if !models::onnx_available() {
        return Err("this build has no ONNX engine");
    }
    if !models::find(models::PARAKEET_INT8_ID).is_some_and(|model| model.includes_fp32()) {
        return Err("int8 is the right encoder below 16 GiB of memory");
    }
    Ok(())
}

/// Checks the pair below `root` and downloads what is missing. `progress` gets every state that the status file gets.
pub fn run(root: &Path, cancel: &AtomicBool, progress: impl FnMut(State)) -> End {
    let Some(model) = models::find(models::PARAKEET_INT8_ID) else { return End::NotNeeded("no Parakeet model in the catalogue") };
    if !models::is_entry_installed_in(model, root) {
        return End::NotNeeded("the Parakeet model is not installed");
    }
    report(&root.join(model.id), progress, |event| upgrade(root, cancel, event))
}

fn report(dir: &Path, mut progress: impl FnMut(State), work: impl FnOnce(&mut dyn FnMut(UpgradeProgress)) -> Result<Outcome, DlError>) -> End {
    let mut reporter = match Reporter::open(dir) {
        Ok(Some(reporter)) => reporter,
        Ok(None) => return End::Busy,
        Err(error) => return End::Failed(format!("cannot write to the model folder: {error}")),
    };
    let mut tell = |state| {
        reporter.set(state);
        progress(state);
    };
    let mut transferred = false;
    let result = work(&mut |event| {
        transferred |= matches!(event, UpgradeProgress::Downloading(_));
        tell(match event {
            UpgradeProgress::Waiting => State::Waiting,
            UpgradeProgress::Checking => State::Checking,
            UpgradeProgress::Downloading(bytes) => State::Downloading(bytes),
        })
    });
    let (state, end) = match result {
        Ok(Outcome::Ready) => (State::Ready, End::Ready),
        Ok(Outcome::Deferred) => (State::Deferred, End::Deferred),
        Err(DlError::Cancelled) => (State::Stopped, End::Stopped),
        Err(DlError::Failed(message)) if transferred => (State::Failed, End::Failed(message)),
        Err(DlError::Failed(message)) => (State::Retrying, End::NotStarted(message)),
    };
    tell(state);
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use dictate_models::upgrade_status::read;
    use dictate_models::verification::{write_receipt, VerifiedFile, ENCODER_ID};
    use std::fs;
    use std::time::SystemTime;

    /// The int8 model as far as the check of the sizes goes; sparse files, nothing on the disk.
    fn installed(name: &str) -> (TestDir, std::path::PathBuf) {
        let root = TestDir::new(name);
        let model = models::find(models::PARAKEET_INT8_ID).unwrap();
        let dir = root.join(model.id);
        fs::create_dir(&dir).unwrap();
        for file in model.files {
            fs::File::create(dir.join(file.name)).unwrap().set_len(file.size).unwrap();
        }
        (root, dir)
    }

    #[test]
    fn without_the_model_nothing_is_written() {
        let root = TestDir::new("helper-no-model");
        let end = run(&root, &AtomicBool::new(false), |_| panic!("no work"));
        assert!(matches!(end, End::NotNeeded(_)), "{end:?}");
        assert_eq!(fs::read_dir(&*root).unwrap().count(), 0);
        let end = run(&root.join("missing"), &AtomicBool::new(false), |_| panic!("no work"));
        assert!(matches!(end, End::NotNeeded(_)), "{end:?}");
    }

    /// Offline: a verified pair ends the program before any connection.
    #[test]
    fn a_verified_pair_is_ready_without_the_network() {
        let (root, dir) = installed("helper-ready");
        let records = models::FP32_ENCODER
            .iter()
            .map(|file| {
                let path = dir.join(file.name);
                let f = fs::File::create(&path).unwrap();
                f.set_len(file.size).unwrap();
                VerifiedFile::new(&path, file.sha256, &f.metadata().unwrap())
            })
            .collect();
        write_receipt(&dir, ENCODER_ID, records).unwrap();
        let mut seen = Vec::new();
        assert_eq!(run(&root, &AtomicBool::new(false), |state| seen.push(state)), End::Ready);
        assert_eq!(seen, [State::Checking, State::Ready]);
        assert_eq!(read(&dir, SystemTime::now()), Some(State::Ready));
    }

    #[test]
    fn a_recent_failure_defers_without_the_network() {
        let (root, dir) = installed("helper-deferred");
        fs::write(dir.join(".dictate-fp32-retry"), b"").unwrap();
        assert_eq!(run(&root, &AtomicBool::new(false), |_| ()), End::Deferred);
        assert_eq!(read(&dir, SystemTime::now()), Some(State::Deferred));
    }

    /// Only what costs no traffic is tried again without a start of dictation.
    #[test]
    fn a_try_that_transferred_nothing_is_repeated() {
        let (_root, dir) = installed("helper-offline");
        let end = report(
            &dir,
            |_| (),
            |event| {
                event(UpgradeProgress::Checking);
                Err(DlError::Failed("no address".into()))
            },
        );
        assert_eq!(end, End::NotStarted("no address".into()));
        assert_eq!(read(&dir, SystemTime::now()), Some(State::Retrying));
        assert_eq!([end.exit_code(), End::Deferred.exit_code()], [75, 75]);
        for end in [End::Ready, End::NotNeeded(""), End::Busy, End::Stopped] {
            assert_eq!(end.exit_code(), 0, "{end:?}");
        }
        assert_eq!(End::Failed("SHA-256 mismatch".into()).exit_code(), 1);
    }

    #[test]
    fn a_stop_leaves_int8_and_no_retry_delay() {
        let (root, dir) = installed("helper-stop");
        let cancel = AtomicBool::new(false);
        let end = run(&root, &cancel, |state| {
            // Before the first connection: the pair is only looked for once this has returned.
            assert_eq!(state.running(), state == State::Checking);
            cancel.store(true, std::sync::atomic::Ordering::Relaxed)
        });
        assert_eq!(end, End::Stopped);
        assert_eq!(read(&dir, SystemTime::now()), Some(State::Stopped));
        assert!(!dir.join(".dictate-fp32-retry").exists());
        assert!(!dir.join(".dictate-fp32-verified.json").exists());
    }

    #[test]
    fn the_status_follows_the_work_and_a_second_helper_steps_back() {
        let (_root, dir) = installed("helper-status");
        let now = SystemTime::now();
        let end = report(
            &dir,
            |_| (),
            |event| {
                event(UpgradeProgress::Waiting);
                assert_eq!(read(&dir, now), Some(State::Waiting));
                event(UpgradeProgress::Downloading(5));
                assert_eq!(read(&dir, now), Some(State::Downloading(5)));
                assert_eq!(report(&dir, |_| panic!("no work"), |_| panic!("no work")), End::Busy);
                Err(DlError::Failed("HTTP 503 from example.org".into()))
            },
        );
        assert_eq!(end, End::Failed("HTTP 503 from example.org".into()));
        assert_eq!(read(&dir, now), Some(State::Failed));
    }
}
