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

//! `dictate-text`: the program of the units `dictate-text.socket` and `dictate-text.service`.
//!
//!     dictate-text [serve] [--socket PATH] [--config PATH]
//!     dictate-text settings [--config PATH]
//!
//! With socket activation it serves the socket systemd passes; otherwise it binds `--socket` (default
//! `$XDG_RUNTIME_DIR/dictate-text.sock`, or `DICTATE_TEXT_SOCKET`; without either it exits with an error). `--config` is
//! the configuration file of dictation (default `~/.config/dictate/config.toml`), read-only. A daemon started with
//! `dictate daemon --config FILE` rewrites only through an instance of its own: `dictate-text serve --config FILE
//! --socket PATH`, and `DICTATE_TEXT_SOCKET=PATH` for the daemon (`docs/interfaces/text.md`).

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

const USAGE: &str = "usage: dictate-text [serve] [--socket PATH] [--config PATH]\n\
       dictate-text settings [--config PATH]   opens the AI settings\n\
AI rewriting of dictated text for dictate. Started by dictate-text.socket; dictation talks to it over its socket.";

/// `dictate-text settings`: the window takes the place of this process. Returns only when that is not what was asked for, or
/// when it failed.
fn settings_window() -> Option<ExitCode> {
    let argv: Vec<_> = std::env::args_os().skip(1).collect();
    let exe = std::env::current_exe().unwrap_or_default();
    match dictate_text::settings::window_for(&argv, &exe)? {
        Ok((program, args)) => {
            let e = std::process::Command::new(&program).args(args).exec();
            eprintln!("dictate-text: cannot start {}: {e}; install dictate-text-settings next to dictate-text", program.display());
            Some(ExitCode::FAILURE)
        }
        Err(e) => {
            eprintln!("dictate-text: {e}\n{USAGE}");
            Some(ExitCode::from(2))
        }
    }
}

fn main() -> ExitCode {
    dictate_guard::panic_report::install();
    if let Some(code) = settings_window() {
        return code;
    }
    let mut socket: Option<PathBuf> = None;
    let mut config = dictate_text::default_config_path();
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("serve") => {}
            Some("--socket") | Some("--config") => {
                let Some(v) = args.next() else {
                    eprintln!("dictate-text: {} needs a path\n{USAGE}", a.to_string_lossy());
                    return ExitCode::from(2);
                };
                if a == "--socket" {
                    socket = Some(PathBuf::from(v));
                } else {
                    config = PathBuf::from(v);
                }
            }
            Some("-h") | Some("--help") => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            Some("-V") | Some("--version") => {
                println!("dictate-text {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("dictate-text: unknown argument {}\n{USAGE}", a.to_string_lossy());
                return ExitCode::from(2);
            }
        }
    }
    let filter = tracing_subscriber::EnvFilter::try_from_env("DICTATE_LOG").unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();

    let opts = dictate_text::server::Options::new(config);
    let stop = Arc::new(AtomicBool::new(false));
    match dictate_text::server::activated() {
        Ok(Some(listener)) => {
            tracing::info!("serving the socket of dictate-text.socket");
            dictate_text::server::serve(listener, opts, stop);
            return ExitCode::SUCCESS;
        }
        Ok(None) => {}
        Err(e) => {
            eprintln!("dictate-text: {e}");
            return ExitCode::FAILURE;
        }
    }
    let socket = match socket.map(Ok).unwrap_or_else(dictate_text::socket_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("dictate-text: {e}");
            return ExitCode::FAILURE;
        }
    };
    match dictate_text::server::bind(&socket) {
        Ok((listener, _lock)) => {
            tracing::info!("serving {}", socket.display());
            dictate_text::server::serve(listener, opts, stop);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("dictate-text: {}: {e}", socket.display());
            ExitCode::FAILURE
        }
    }
}
