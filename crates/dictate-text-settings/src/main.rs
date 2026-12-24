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

//! `dictate-text-settings [--config PATH]`: the settings window of `dictate-text`. `dictate-text settings` opens it; it is a
//! program of its own because the service links no window library (`scripts/deps-policy.txt`).

use dictate_tool_window::{run, Tool};
use std::process::ExitCode;

const TOOL: Tool = Tool {
    program: "dictate-text",
    program_window: "dictate-text-settings",
    title: "Dictate AI Settings",
    file: dictate_config_files::File::Text,
    own_model_hint: "For rewriting after a dictation, in place of the model above. Saved in text.toml; the other tools do not see it.",
    own: None,
};

fn main() -> ExitCode {
    // a prompt, a test text or a key typed in the wrong field
    dictate_socket::no_core_dump();
    dictate_guard::panic_report::install();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match run(TOOL, &args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(m) => {
            eprintln!("dictate-text-settings: {m}");
            ExitCode::FAILURE
        }
    }
}
