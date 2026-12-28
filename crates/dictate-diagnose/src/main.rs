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

//! `dictate-diagnose`: the Linux diagnosis as a program of its own (phase 1, block 11). See the library's documentation.
//!
//!     dictate-diagnose open
//!     dictate-diagnose [serve] [--socket PATH] [--config PATH]
//!     dictate-diagnose settings [--config PATH]
//!
//! `open` is the shortcut: it asks the overlay to show the panel ([`dictate_diagnose::open`]).
//!
//! With socket activation it serves the socket systemd passes; otherwise it binds `--socket` (default
//! `$XDG_RUNTIME_DIR/dictate-diagnose.sock`, or `DICTATE_DIAGNOSE_SOCKET`; without either it exits with an error).
//! `--config` is the configuration file of dictation (default `~/.config/dictate/config.toml`), read-only. The state folder
//! is `$STATE_DIRECTORY` under the unit (`StateDirectory=dictate-diagnose`), else `$XDG_STATE_HOME/dictate-diagnose`; the
//! boot of the last hint lives there (`diagnose.json`). A daemon started with `dictate daemon --config FILE`
//! runs the diagnosis only through an instance of its own: `dictate-diagnose serve --config FILE --socket PATH`, and
//! `DICTATE_DIAGNOSE_SOCKET=PATH` for the daemon (`docs/interfaces/diagnose.md`).

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

const USAGE: &str = "usage: dictate-diagnose open | [serve] [--socket PATH] [--config PATH]\n\
       dictate-diagnose settings [--config PATH]   opens the settings of the diagnosis\n\
Linux diagnosis for dictate: read-only probes from a fixed catalogue. Started by dictate-diagnose.socket; the overlay and dictation talk to it over its socket.\n\
`open` is the shortcut: it asks the overlay to show the diagnosis.";

fn main() -> ExitCode {
    dictate_socket::no_core_dump();
    dictate_guard::panic_report::install();
    if let Some(code) = dictate_socket::settings_window::take_over("dictate-diagnose", USAGE) {
        return code;
    }
    // As `dictate-palette open`: the shortcut goes through the overlay, and the overlay launches the panel as
    // `open --from-overlay` with a private stdin pipe; the exec keeps the process id
    let argv: Vec<_> = std::env::args_os().skip(1).collect();
    if argv.first().is_some_and(|a| a == "open") {
        let Ok(exe) = std::env::current_exe() else { return ExitCode::FAILURE };
        let Some(run) = dictate_diagnose::open::exec_for(&argv, &exe) else {
            eprintln!("dictate-diagnose: unknown argument for open\n{USAGE}");
            return ExitCode::from(2);
        };
        let e = dictate_diagnose::open::replace_process(&run);
        eprintln!(
            "dictate-diagnose: cannot start {}: {e}; install dictate-ui and dictate-diagnose-panel next to dictate-diagnose",
            run.program().to_string_lossy()
        );
        return ExitCode::FAILURE;
    }
    let mut socket: Option<PathBuf> = None;
    let mut config = dictate_diagnose::default_config_path();
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("serve") => {}
            Some("--socket") | Some("--config") => {
                let Some(v) = args.next().filter(|v| !v.is_empty()) else {
                    eprintln!("dictate-diagnose: {} needs a path\n{USAGE}", a.to_string_lossy());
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
                println!("dictate-diagnose {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("dictate-diagnose: unknown argument {}\n{USAGE}", a.to_string_lossy());
                return ExitCode::from(2);
            }
        }
    }
    let filter = tracing_subscriber::EnvFilter::try_from_env("DICTATE_LOG").unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();

    let Some(state_dir) = dictate_diagnose::state_dir() else {
        eprintln!("dictate-diagnose: no state folder (neither STATE_DIRECTORY, XDG_STATE_HOME nor a home folder is set)");
        return ExitCode::FAILURE;
    };
    let mut deps = dictate_diagnose::service::DiagDeps::system();
    deps.state = Some(state_dir.join(dictate_diagnose::STATE_FILE));
    let opts = dictate_diagnose::server::Options::new(config, deps);
    let stop = Arc::new(AtomicBool::new(false));
    // the lock file of a bound socket is held as long as the program serves
    let (listener, _lock) = match dictate_diagnose::server::activated() {
        Ok(Some(listener)) => {
            tracing::info!("serving the socket of dictate-diagnose.socket");
            (listener, None)
        }
        Ok(None) => {
            let socket = match socket.map(Ok).unwrap_or_else(dictate_diagnose::socket_path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("dictate-diagnose: {e}");
                    return ExitCode::FAILURE;
                }
            };
            match dictate_diagnose::server::bind(&socket) {
                Ok((listener, lock)) => {
                    tracing::info!("serving {}", socket.display());
                    (listener, Some(lock))
                }
                Err(e) => {
                    eprintln!("dictate-diagnose: {}: {e}", socket.display());
                    return ExitCode::FAILURE;
                }
            }
        }
        Err(e) => {
            eprintln!("dictate-diagnose: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = dictate_diagnose::server::serve(listener, opts, stop) {
        eprintln!("dictate-diagnose: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
