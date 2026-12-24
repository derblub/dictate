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

//! Starts `dictate-text settings`, the window in which the AI settings are changed. It is a program of another package that may
//! not be installed, and `dictate-settings` links nothing of it (`scripts/deps-policy.txt`).

use dictate_gtk_kit::programs::Programs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `dictate-text` opens the window with this program, which stands next to it
const WINDOW: &str = "dictate-text-settings";

/// The programs next to this one, which are of the same installation, then those in `PATH`.
pub fn session() -> Programs {
    let own = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let path = std::env::var_os("PATH").unwrap_or_default();
    Programs::with_dirs(own.into_iter().chain(std::env::split_paths(&path)))
}

/// `dictate-text`, or what the user has to install before the settings can be opened.
fn find(programs: &Programs) -> Result<PathBuf, String> {
    let Some(tool) = programs.find("dictate-text") else {
        return Err("dictate-text is not installed. It is the program that calls the language model and has the window for these settings. \
                    Dictation works without it, but without AI."
            .into());
    };
    // where the program really is, as it finds the window itself
    let real = std::fs::canonicalize(tool.path()).unwrap_or_else(|_| tool.path().to_path_buf());
    let window = real.with_file_name(WINDOW);
    if programs.find(&window.to_string_lossy()).is_none() {
        let folder = window.parent().unwrap_or(Path::new("/")).display();
        return Err(format!("{WINDOW} is missing in {folder}. It is the window of dictate-text, install it from the same version."));
    }
    Ok(real)
}

pub struct AiWindow {
    programs: Programs,
    /// What is missing, as last looked ([`AiWindow::look`])
    missing: Option<String>,
    /// Why the last start brought no window
    failed: Option<String>,
    open: bool,
}

impl AiWindow {
    pub fn new(programs: Programs) -> AiWindow {
        let mut w = AiWindow { programs, missing: None, failed: None, open: false };
        w.look();
        w
    }

    /// Looks for the programs again: they may have been installed while this window is open.
    pub fn look(&mut self) {
        self.missing = find(&self.programs).err();
    }

    pub fn problem(&self) -> Option<&str> {
        self.missing.as_deref().or(self.failed.as_deref())
    }

    /// Whether a window that was started here is still open.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the window for the files next to `config`. It tells the dictation at `sock`, the one of this window, to read what it
    /// saves; without the name it would tell none if the files are not those of the session. `closed` is called from another thread when it is closed, with whether
    /// it ended without an error.
    pub fn open(&mut self, config: &Path, sock: &Path, closed: impl FnOnce(bool) + Send + 'static) {
        self.look();
        self.failed = None;
        if self.open || self.missing.is_some() {
            return;
        }
        let Ok(tool) = find(&self.programs) else { return };
        if !config.is_absolute() {
            // relative to the folder of the daemon, which this program does not know
            let m = "Dictation does not name the full path of its configuration file. Open the settings with dictate-text settings --config PATH.";
            self.failed = Some(m.into());
            return;
        }
        let sock = std::path::absolute(sock).unwrap_or_else(|_| sock.to_path_buf());
        let child =
            Command::new(&tool).args(["settings", "--config"]).arg(config).env("DICTATE_SOCKET", sock).stdin(Stdio::null()).stdout(Stdio::null()).spawn();
        match child {
            Err(e) => self.failed = Some(format!("Cannot start {}: {e}", tool.display())),
            Ok(mut child) => {
                self.open = true;
                std::thread::spawn(move || closed(child.wait().is_ok_and(|s| s.success())));
            }
        }
    }

    /// The window is closed.
    pub fn closed(&mut self, ok: bool) {
        self.open = false;
        if !ok {
            self.failed = Some("The window ended with an error. If the AI settings are open already, use that window.".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    fn program(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Each thing that can be missing is named, and a program that is installed later is found.
    #[test]
    fn the_window_says_which_program_is_missing() {
        let dir = TestDir::new("dictate-ai-window");
        let (bin, real) = (dir.join("bin"), dir.join("real"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&real).unwrap();
        let mut w = AiWindow::new(Programs::with_dirs([bin.clone()]));
        assert!(w.problem().unwrap().starts_with("dictate-text is not installed"));
        // a link in PATH: the window stands next to the program itself
        program(&real.join("dictate-text"), "");
        std::os::unix::fs::symlink(real.join("dictate-text"), bin.join("dictate-text")).unwrap();
        program(&bin.join(WINDOW), "");
        w.look();
        let real = std::fs::canonicalize(&real).unwrap();
        assert!(w.problem().unwrap().starts_with(&format!("dictate-text-settings is missing in {}.", real.display())), "{:?}", w.problem());
        w.open(Path::new("/x/config.toml"), Path::new("/run/control.sock"), |_| panic!("nothing was started"));
        assert!(!w.is_open());
        program(&real.join(WINDOW), "");
        w.look();
        assert_eq!(w.problem(), None);
    }

    /// The program gets the configuration of this window and the socket of its dictation, to which it sends `reload`; one runs at
    /// a time, and one that fails is reported.
    #[test]
    fn the_window_opens_once_for_the_same_configuration() {
        let dir = TestDir::new("dictate-ai-window-open");
        program(&dir.join(WINDOW), "");
        program(
            &dir.join("dictate-text"),
            "#!/bin/sh\nprintf '%s\\n' \"$@\" \"$DICTATE_SOCKET\" >>\"$0.args\"\nwhile [ ! -e \"$0.end\" ]; do sleep 0.02; done\nexit 1\n",
        );
        let mut w = AiWindow::new(Programs::with_dirs([dir.to_path_buf()]));
        let sock = Path::new("/run y/control.sock");
        w.open(Path::new("config.toml"), sock, |_| panic!("nothing was started"));
        assert!(w.problem().unwrap().contains("--config PATH"));
        let (tx, rx) = channel();
        w.open(Path::new("/x y/config.toml"), sock, move |ok| tx.send(ok).unwrap());
        assert!(w.is_open() && w.problem().is_none());
        w.open(Path::new("/x y/config.toml"), sock, |_| panic!("a second window was started"));
        std::fs::write(dir.join("dictate-text.end"), "").unwrap();
        let ok = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("dictate-text.args")).unwrap(), "settings\n--config\n/x y/config.toml\n/run y/control.sock\n");
        w.closed(ok);
        assert!(!w.is_open() && w.problem().unwrap().contains("ended with an error"));
    }
}
