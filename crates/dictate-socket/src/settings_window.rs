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

//! `<tool> settings [--config PATH]`: opens the settings window of a tool. A tool takes no window library into its service, so it
//! replaces itself with `<tool>-settings`, which stands next to it. No shell, and no program name from the arguments.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// `<program> settings`: the window takes the place of this process. Returns only when that is not what was asked for, or when
/// it failed.
pub fn take_over(program: &str, usage: &str) -> Option<ExitCode> {
    let argv: Vec<_> = std::env::args_os().skip(1).collect();
    let exe = std::env::current_exe().unwrap_or_default();
    match window_for(program, &argv, &exe)? {
        Ok((window, args)) => {
            let e = std::process::Command::new(&window).args(args).exec();
            eprintln!("{program}: cannot start {}: {e}; install {program}-settings next to {program}", window.display());
            Some(ExitCode::FAILURE)
        }
        Err(e) => {
            eprintln!("{program}: {e}\n{usage}");
            Some(ExitCode::from(2))
        }
    }
}

/// The window of `program` and its arguments, for `argv` without the program name. `None`: `argv` is not about the window;
/// `Some(Err)`: it is, with arguments that it does not take.
fn window_for(program: &str, argv: &[OsString], exe: &Path) -> Option<Result<(PathBuf, Vec<OsString>), &'static str>> {
    let (first, rest) = argv.split_first()?;
    if first != "settings" {
        return None;
    }
    if !exe.is_absolute() {
        // a bare name would be looked up in PATH
        return Some(Err("cannot find out where this program is (/proc), and so not the window next to it"));
    }
    let window = exe.with_file_name(format!("{program}-settings"));
    Some(match rest {
        [] => Ok((window, Vec::new())),
        [flag, _] if flag == "--config" => Ok((window, rest.to_vec())),
        _ => Err("settings takes only --config PATH"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(a: &[&str]) -> Option<Result<(PathBuf, Vec<OsString>), &'static str>> {
        window_for("dictate-text", &a.iter().map(OsString::from).collect::<Vec<_>>(), Path::new("/usr/bin/dictate-text"))
    }

    #[test]
    fn settings_opens_the_window_next_to_this_program_and_nothing_else() {
        let window = PathBuf::from("/usr/bin/dictate-text-settings");
        assert_eq!(run(&["settings"]), Some(Ok((window.clone(), vec![]))));
        assert_eq!(run(&["settings", "--config", "/x/config.toml"]), Some(Ok((window, vec!["--config".into(), "/x/config.toml".into()]))));
        for other in [&[][..], &["serve"], &["--config", "settings"], &["--socket", "/x"], &["Settings"]] {
            assert_eq!(run(other), None, "{other:?}");
        }
        // without its own place it would look for the window in PATH
        assert!(matches!(window_for("dictate-text", &["settings".into()], Path::new("")), Some(Err(_))));
        for bad in [&["settings", "--config"][..], &["settings", "x"], &["settings", "--socket", "/x"], &["settings", "--config", "/x", "y"]] {
            assert!(matches!(run(bad), Some(Err(_))), "{bad:?}");
        }
    }
}
