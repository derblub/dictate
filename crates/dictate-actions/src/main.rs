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

//! `dictate-actions`: the program of the units `dictate-actions.socket` and `dictate-actions.service`.
//!
//!     dictate-actions [serve] [--socket PATH] [--config PATH]
//!     dictate-actions settings [--config PATH]
//!
//! With socket activation it serves the socket systemd passes; otherwise it binds `--socket` (default
//! `$XDG_RUNTIME_DIR/dictate-actions.sock`, or `DICTATE_ACTIONS_SOCKET`; without either it exits with an error).
//! `--config` is the configuration file of dictation (default `~/.config/dictate/config.toml`), read-only. A daemon
//! started with `dictate daemon --config FILE` runs the text actions only through an instance of its own:
//! `dictate-actions serve --config FILE --socket PATH`, and `DICTATE_ACTIONS_SOCKET=PATH` for the daemon
//! (`docs/interfaces/actions.md`).

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

const USAGE: &str = "usage: dictate-actions open | [serve] [--socket PATH] [--config PATH]\n\
       dictate-actions settings [--config PATH]   opens the settings of the text actions\n\
Text actions on the selection for dictate. Started by dictate-actions.socket; dictation and the overlay talk to it over its socket.";

fn main() -> ExitCode {
    dictate_socket::no_core_dump();
    dictate_guard::panic_report::install();
    if let Some(code) = dictate_socket::settings_window::take_over("dictate-actions", USAGE) {
        return code;
    }
    // The shortcut goes through the overlay so it can toggle or refuse before a window appears.
    // The overlay launches us with a private stdin pipe. Keep the PID across exec.
    let argv: Vec<_> = std::env::args_os().skip(1).collect();
    if argv == ["open"] || argv == ["open", "--from-overlay"] {
        use std::os::unix::process::CommandExt;
        let Ok(exe) = std::env::current_exe() else { return ExitCode::FAILURE };
        let mut cmd = if argv.len() == 1 {
            let mut cmd = std::process::Command::new(exe.with_file_name("dictate-ui"));
            cmd.arg("actions");
            cmd
        } else {
            std::process::Command::new(exe.with_file_name("dictate-actions-panel"))
        };
        let _ = cmd.exec();
        eprintln!("dictate-actions: install dictate-ui and dictate-actions-panel next to dictate-actions");
        return ExitCode::FAILURE;
    }
    let mut socket: Option<PathBuf> = None;
    let mut config = dictate_actions::default_config_path();
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("serve") => {}
            Some("--socket") | Some("--config") => {
                let Some(v) = args.next().filter(|v| !v.is_empty()) else {
                    eprintln!("dictate-actions: {} needs a path\n{USAGE}", a.to_string_lossy());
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
                println!("dictate-actions {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("dictate-actions: unknown argument {}\n{USAGE}", a.to_string_lossy());
                return ExitCode::from(2);
            }
        }
    }
    let filter = tracing_subscriber::EnvFilter::try_from_env("DICTATE_LOG").unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();

    let opts = dictate_actions::server::Options::new(config);
    let stop = Arc::new(AtomicBool::new(false));
    // the lock file of a bound socket is held as long as the program serves
    let (listener, _lock) = match dictate_actions::server::activated() {
        Ok(Some(listener)) => {
            tracing::info!("serving the socket of dictate-actions.socket");
            (listener, None)
        }
        Ok(None) => {
            let socket = match socket.map(Ok).unwrap_or_else(dictate_actions::socket_path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("dictate-actions: {e}");
                    return ExitCode::FAILURE;
                }
            };
            match dictate_actions::server::bind(&socket) {
                Ok((listener, lock)) => {
                    tracing::info!("serving {}", socket.display());
                    (listener, Some(lock))
                }
                Err(e) => {
                    eprintln!("dictate-actions: {}: {e}", socket.display());
                    return ExitCode::FAILURE;
                }
            }
        }
        Err(e) => {
            eprintln!("dictate-actions: {e}");
            return ExitCode::FAILURE;
        }
    };
    match dictate_actions::server::serve(listener, opts, stop) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("dictate-actions: {e}");
            ExitCode::FAILURE
        }
    }
}
