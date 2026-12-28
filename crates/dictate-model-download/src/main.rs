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

//! `dictate-model-download`: fetches the fp32 encoder of an installed Parakeet model, checks it and ends. Started by
//! `dictate-model-download.service` next to `dictate.service`, or by hand. It takes no path, no address and no request.

use dictate_model_download::helper::{self, End};
use dictate_models::{models_dir, upgrade_status::State, FP32_BYTES};
use std::process::ExitCode;
use std::sync::{atomic::AtomicBool, Arc};

const USAGE: &str = "dictate-model-download: completes the installed Parakeet model with the fp32 encoder (2.3 GiB)

Usage: dictate-model-download [--help | --version]

Enable automatic downloads in Settings › Model first. It runs once and ends. Files, addresses and checksums are built in; the folder is ~/.local/share/dictate/models.";

/// After an exit status of 75 (`End::exit_code`)
const AGAIN: &str = "Its unit tries again in 16 minutes; started by hand, try again in 15 minutes";

/// One line per state and per ten percent.
fn say(state: State, told: &mut Option<u64>) {
    match state {
        State::Waiting => eprintln!("dictate-model-download: waiting for another download of this model"),
        State::Checking => eprintln!("dictate-model-download: checking the fp32 encoder"),
        State::Downloading(bytes) => {
            let tenth = bytes * 10 / FP32_BYTES;
            if *told != Some(tenth) {
                *told = Some(tenth);
                eprintln!("dictate-model-download: downloading, {} % of 2.3 GiB", tenth * 10);
            }
        }
        State::Ready | State::Deferred | State::Failed | State::Stopped | State::Retrying => {}
    }
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    if let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") if args.next().is_none() => println!("{USAGE}"),
            Some("-V" | "--version") if args.next().is_none() => println!("dictate-model-download {}", env!("CARGO_PKG_VERSION")),
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
        return ExitCode::SUCCESS;
    }
    if let Err(reason) = helper::wanted() {
        eprintln!("dictate-model-download: nothing to do, {reason}");
        return ExitCode::SUCCESS;
    }
    // A stop ends the transfer at the next piece and removes the unfinished file.
    let cancel = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        if let Err(error) = signal_hook::flag::register(signal, cancel.clone()) {
            eprintln!("dictate-model-download: cannot handle signals: {error}");
            return ExitCode::FAILURE;
        }
    }
    let mut told = None;
    let dir = models_dir();
    let end = helper::run(&dir, &cancel, |state| say(state, &mut told));
    match &end {
        End::Ready => eprintln!("dictate-model-download: the fp32 encoder is installed and verified. Dictation uses it from its next start"),
        End::NotNeeded(reason) => eprintln!("dictate-model-download: nothing to do, {reason} (models in {})", dir.display()),
        End::Busy => eprintln!("dictate-model-download: another dictate-model-download is at work"),
        End::Deferred => eprintln!("dictate-model-download: the last try failed less than 15 minutes ago, dictation keeps int8. {AGAIN}"),
        End::Stopped => eprintln!("dictate-model-download: stopped, dictation keeps int8. The next start goes on"),
        End::NotStarted(message) => eprintln!("dictate-model-download: nothing downloaded: {message}. Dictation keeps int8. {AGAIN}"),
        End::Failed(message) => {
            eprintln!("dictate-model-download: failed: {message}. Dictation keeps int8. Start it again in 15 minutes, or restart dictate then")
        }
    }
    ExitCode::from(end.exit_code())
}
