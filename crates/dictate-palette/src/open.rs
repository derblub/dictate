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

//! `dictate-palette open`: the shortcut, and the program the overlay launches for the palette's window.
//!
//! - `dictate-palette open` (the key `Mod+Alt+Space`) only relays the shortcut to the overlay (`dictate-ui palette`), which
//!   toggles or refuses before a window appears.
//! - `dictate-palette open --from-overlay [--fake-programs DIR]` is how the overlay launches the panel, with the launch
//!   ticket on a private stdin pipe: this program replaces itself (`exec`, the process id stays) with the panel program
//!   `dictate-palette-panel` next to it, which gets only `--fake-programs DIR` (test runs of the overlay).
//!
//! The decision is a pure function of the arguments, so a test can pin every accepted form and refuse the rest: no other
//! argument ever reaches the panel, and the panel never gets a program name from the arguments.

use std::ffi::OsString;
use std::path::Path;

/// The program that takes the place of `dictate-palette open …`, and its arguments
#[derive(Debug, PartialEq, Eq)]
pub struct Exec {
    pub program: OsString,
    pub args: Vec<OsString>,
}

/// What `open …` runs, next to the executable `exe`; `None` for any other form (the arguments of the server, or a typo)
pub fn exec_for(argv: &[OsString], exe: &Path) -> Option<Exec> {
    let a: Vec<&str> = argv.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let sibling = |name: &str| exe.with_file_name(name).into_os_string();
    match a.as_slice() {
        ["open"] => Some(Exec { program: sibling("dictate-ui"), args: vec!["palette".into()] }),
        ["open", "--from-overlay"] => Some(Exec { program: sibling("dictate-palette-panel"), args: vec![] }),
        ["open", "--from-overlay", "--fake-programs", dir] if !dir.is_empty() => {
            Some(Exec { program: sibling("dictate-palette-panel"), args: vec!["--fake-programs".into(), (*dir).into()] })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(a: &[&str]) -> Vec<OsString> {
        a.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_shortcut_goes_to_the_overlay_and_the_launch_to_the_panel() {
        let exe = Path::new("/usr/bin/dictate-palette");
        assert_eq!(
            exec_for(&argv(&["open"]), exe),
            Some(Exec { program: "/usr/bin/dictate-ui".into(), args: argv(&["palette"]) })
        );
        assert_eq!(
            exec_for(&argv(&["open", "--from-overlay"]), exe),
            Some(Exec { program: "/usr/bin/dictate-palette-panel".into(), args: vec![] })
        );
        assert_eq!(
            exec_for(&argv(&["open", "--from-overlay", "--fake-programs", "/tmp/fakes"]), exe),
            Some(Exec { program: "/usr/bin/dictate-palette-panel".into(), args: argv(&["--fake-programs", "/tmp/fakes"]) })
        );
    }

    #[test]
    fn nothing_else_is_launched() {
        let exe = Path::new("/usr/bin/dictate-palette");
        for bad in [
            vec![],
            vec!["serve"],
            vec!["open", "x"],
            vec!["open", "--fake-programs", "/tmp"],
            vec!["open", "--from-overlay", "--fake-programs"],
            vec!["open", "--from-overlay", "--fake-programs", ""],
            vec!["open", "--from-overlay", "--fake-programs", "/a", "/b"],
            vec!["open", "--from-overlay", "-c", "sh"],
            vec!["open", "--from-overlay", "x"],
            vec!["--from-overlay"],
            vec!["Open"],
        ] {
            assert_eq!(exec_for(&argv(&bad), exe), None, "{bad:?}");
        }
        // an argument that is not UTF-8 is no form of these
        use std::os::unix::ffi::OsStringExt;
        assert_eq!(exec_for(&[OsString::from("open"), OsString::from_vec(vec![0xff])], exe), None);
    }
}
