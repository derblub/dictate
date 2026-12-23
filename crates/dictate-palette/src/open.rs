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

/// The program that takes the place of `dictate-palette open …`, and its arguments. Only [`exec_for`] makes one: the
/// fields are private, so no caller of the library composes a program of its own and the rule against free program starts
/// holds for the library as well as for the binary (review of PR 110)
#[derive(Debug, PartialEq, Eq)]
pub struct Exec {
    program: OsString,
    args: Vec<OsString>,
}

impl Exec {
    /// The program that takes the place of this one
    pub fn program(&self) -> &std::ffi::OsStr {
        &self.program
    }

    /// Its arguments
    pub fn args(&self) -> &[OsString] {
        &self.args
    }
}

/// Replaces this process with `run` (`execv`: the process id stays, nothing is started next to it, and the environment and
/// the open descriptors, among them the ticket pipe on stdin, go to the new program). Returns only the error of a failed
/// exec. `execv` and not `Command`: the service links no way to start a child program, and the policy of the crate says so
/// (`deny-src Command::new`, review of block 10b-1, F7)
pub fn replace_process(run: &Exec) -> std::io::Error {
    use std::os::unix::ffi::OsStrExt;
    let cstr = |s: &std::ffi::OsStr| std::ffi::CString::new(s.as_bytes());
    let Ok(program) = cstr(&run.program) else { return std::io::Error::from(std::io::ErrorKind::InvalidInput) };
    let mut owned = vec![program.clone()];
    for a in &run.args {
        match cstr(a) {
            Ok(c) => owned.push(c),
            Err(_) => return std::io::Error::from(std::io::ErrorKind::InvalidInput),
        }
    }
    let mut argv: Vec<*const libc::c_char> = owned.iter().map(|c| c.as_ptr()).collect();
    argv.push(std::ptr::null());
    // SAFETY: `program` and every entry of `argv` are NUL-terminated strings that live until the call returns (`owned`), and
    // `argv` ends with a null pointer; `execv` only returns on an error
    unsafe { libc::execv(program.as_ptr(), argv.as_ptr()) };
    std::io::Error::last_os_error()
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
        assert_eq!(exec_for(&argv(&["open"]), exe), Some(Exec { program: "/usr/bin/dictate-ui".into(), args: argv(&["palette"]) }));
        assert_eq!(exec_for(&argv(&["open", "--from-overlay"]), exe), Some(Exec { program: "/usr/bin/dictate-palette-panel".into(), args: vec![] }));
        assert_eq!(
            exec_for(&argv(&["open", "--from-overlay", "--fake-programs", "/tmp/fakes"]), exe),
            Some(Exec { program: "/usr/bin/dictate-palette-panel".into(), args: argv(&["--fake-programs", "/tmp/fakes"]) })
        );
    }

    /// Review of PR 110: no code outside this module can make an `Exec`; the only constructor is `exec_for`, which knows
    /// the two sibling programs
    #[test]
    fn an_exec_is_made_by_exec_for_only() {
        let src = include_str!("open.rs");
        let code = &src[..src.find("#[cfg(test)]\nmod tests {").unwrap()];
        assert!(!code.contains("pub program") && !code.contains("pub args"), "the fields of Exec are private");
        assert_eq!(
            code.matches("Exec {").count() - code.matches("impl Exec {").count() - code.matches("struct Exec {").count(),
            3,
            "literals only in exec_for"
        );
        assert!(!code.contains("pub fn new") && !code.contains("impl From"));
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

    /// A failed exec comes back as an error and replaces nothing (the program says what is missing); an argument with a
    /// NUL byte is refused before anything runs
    #[test]
    fn a_missing_program_or_a_bad_argument_comes_back_as_an_error() {
        let missing = Exec { program: "/nonexistent/dictate-palette-panel".into(), args: vec![] };
        assert_eq!(replace_process(&missing).kind(), std::io::ErrorKind::NotFound);
        let bad = Exec { program: "/bin/true".into(), args: vec![OsString::from("a\0b")] };
        assert_eq!(replace_process(&bad).kind(), std::io::ErrorKind::InvalidInput);
    }
}
