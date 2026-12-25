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

//! `dictate-palette`: the program of the units `dictate-palette.socket` and `dictate-palette.service`.
//!
//!     dictate-palette [serve] [--socket PATH] [--config PATH]
//!
//! With socket activation it serves the socket systemd passes; otherwise it binds `--socket` (default
//! `$XDG_RUNTIME_DIR/dictate-palette.sock`, or `DICTATE_PALETTE_SOCKET`; without either it exits with an error).
//! `--config` is the configuration file of dictation (default `~/.config/dictate/config.toml`), read-only. The state
//! folder is `$STATE_DIRECTORY` under the unit (`StateDirectory=dictate-palette`), else `$XDG_STATE_HOME/dictate-palette`;
//! the counts of the frecency live there and nowhere else. A daemon started with `dictate daemon --config FILE` runs the
//! palette only through an instance of its own: `dictate-palette serve --config FILE --socket PATH`, and
//! `DICTATE_PALETTE_SOCKET=PATH` for the daemon (`docs/interfaces/palette.md`).

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

const USAGE: &str = "usage: dictate-palette open | [serve] [--socket PATH] [--config PATH]\n\
       dictate-palette settings [--config PATH]   opens the settings of the palette\n\
Command palette for dictate. Started by dictate-palette.socket; the overlay and dictation talk to it over its socket.\n\
`open` is the shortcut: it asks the overlay to show the palette.";

fn main() -> ExitCode {
    dictate_socket::no_core_dump();
    dictate_guard::panic_report::install();
    if let Some(code) = dictate_socket::settings_window::take_over("dictate-palette", USAGE) {
        return code;
    }
    // The shortcut goes through the overlay so it can toggle or refuse before a window appears. The overlay launches the
    // panel as `open --from-overlay` with a private stdin pipe: the exec keeps the process id (`dictate_palette::open`).
    let argv: Vec<_> = std::env::args_os().skip(1).collect();
    if argv.first().is_some_and(|a| a == "open") {
        let Ok(exe) = std::env::current_exe() else { return ExitCode::FAILURE };
        let Some(run) = dictate_palette::open::exec_for(&argv, &exe) else {
            eprintln!("dictate-palette: unknown argument for open\n{USAGE}");
            return ExitCode::from(2);
        };
        let e = dictate_palette::open::replace_process(&run);
        eprintln!(
            "dictate-palette: cannot start {}: {e}; install dictate-ui and dictate-palette-panel next to dictate-palette",
            run.program().to_string_lossy()
        );
        return ExitCode::FAILURE;
    }
    let mut socket: Option<PathBuf> = None;
    let mut config = dictate_palette::default_config_path();
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("serve") => {}
            Some("--socket") | Some("--config") => {
                let Some(v) = args.next().filter(|v| !v.is_empty()) else {
                    eprintln!("dictate-palette: {} needs a path\n{USAGE}", a.to_string_lossy());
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
                println!("dictate-palette {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("dictate-palette: unknown argument {}\n{USAGE}", a.to_string_lossy());
                return ExitCode::from(2);
            }
        }
    }
    let filter = tracing_subscriber::EnvFilter::try_from_env("DICTATE_LOG").unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();

    let Some(state_dir) = dictate_palette::state_dir() else {
        eprintln!("dictate-palette: no state folder (neither STATE_DIRECTORY, XDG_STATE_HOME nor a home folder is set)");
        return ExitCode::FAILURE;
    };
    let opts = dictate_palette::server::Options::new(config, state_dir);
    let stop = Arc::new(AtomicBool::new(false));
    // the lock file of a bound socket is held as long as the program serves
    let (listener, _lock) = match dictate_palette::server::activated() {
        Ok(Some(listener)) => {
            tracing::info!("serving the socket of dictate-palette.socket");
            (listener, None)
        }
        Ok(None) => {
            let socket = match socket.map(Ok).unwrap_or_else(dictate_palette::socket_path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("dictate-palette: {e}");
                    return ExitCode::FAILURE;
                }
            };
            match dictate_palette::server::bind(&socket) {
                Ok((listener, lock)) => {
                    tracing::info!("serving {}", socket.display());
                    (listener, Some(lock))
                }
                Err(e) => {
                    eprintln!("dictate-palette: {}: {e}", socket.display());
                    return ExitCode::FAILURE;
                }
            }
        }
        Err(e) => {
            eprintln!("dictate-palette: {e}");
            return ExitCode::FAILURE;
        }
    };
    dictate_palette::server::serve(listener, opts, stop);
    ExitCode::SUCCESS
}
