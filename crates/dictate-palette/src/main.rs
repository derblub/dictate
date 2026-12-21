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
//! Block 10b-1 ships the skeleton only: the arguments, the socket path and the read-only configuration reader. `serve`
//! checks both and then says that the server is not part of this build yet (block 10b-2 moves the palette backend and
//! its server in). `--config` is the configuration file of dictation (default `~/.config/dictate/config.toml`).

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: dictate-palette [serve] [--socket PATH] [--config PATH]\n\
Command palette for dictate. Started by dictate-palette.socket; the overlay and dictation talk to it over its socket.";

fn main() -> ExitCode {
    dictate_guard::panic_report::install();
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

    if let Err(e) = socket.map(Ok).unwrap_or_else(dictate_palette::socket_path) {
        eprintln!("dictate-palette: {e}");
        return ExitCode::FAILURE;
    }
    if let Err(e) = dictate_palette::config::Config::load(&config) {
        eprintln!("dictate-palette: {e}");
        return ExitCode::FAILURE;
    }
    eprintln!("dictate-palette: the server is not part of this build yet (block 10b-2 of the plan moves the palette backend here)");
    ExitCode::FAILURE
}
