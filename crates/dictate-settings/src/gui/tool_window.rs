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

//! Starts the settings window of a tool, such as `dictate-text settings`, in which the AI settings are changed. A tool is a program
//! of another package that may not be installed, and `dictate-settings` links nothing of it (`scripts/deps-policy.txt`).

use dictate_gtk_kit::programs::Programs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A tool with a settings window of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Text,
    Actions,
    Palette,
    Diagnose,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Text, Tool::Actions, Tool::Palette, Tool::Diagnose];

    /// The program; it opens the window with `<program>-settings`, which stands next to it.
    pub fn program(self) -> &'static str {
        match self {
            Tool::Text => "dictate-text",
            Tool::Actions => "dictate-actions",
            Tool::Palette => "dictate-palette",
            Tool::Diagnose => "dictate-diagnose",
        }
    }

    /// What the window changes
    pub fn settings(self) -> &'static str {
        match self {
            Tool::Text => "the AI settings",
            Tool::Actions => "the settings of the text actions",
            Tool::Palette => "the settings of the palette",
            Tool::Diagnose => "the settings of the diagnosis",
        }
    }

    /// What the program is for, when it is not installed
    fn purpose(self) -> &'static str {
        match self {
            Tool::Text => "It is the program that calls the language model and has the window for these settings. Dictation works without it, but without AI.",
            Tool::Actions => "It is the program that explains, translates and rephrases selected text. Dictation works without it.",
            Tool::Palette => "It is the program behind the command palette. Dictation works without it.",
            Tool::Diagnose => "It is the program that looks for the cause when something on this computer broke. Dictation works without it.",
        }
    }
}

/// The programs next to this one, which are of the same installation, then those in `PATH`.
pub fn session() -> Programs {
    let own = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let path = std::env::var_os("PATH").unwrap_or_default();
    Programs::with_dirs(own.into_iter().chain(std::env::split_paths(&path)))
}

/// The program of `tool`, or what the user has to install before its settings can be opened.
fn find(programs: &Programs, tool: Tool) -> Result<PathBuf, String> {
    let program = tool.program();
    let Some(found) = programs.find(program) else {
        return Err(format!("{program} is not installed. {}", tool.purpose()));
    };
    // where the program really is, as it finds the window itself
    let real = std::fs::canonicalize(found.path()).unwrap_or_else(|_| found.path().to_path_buf());
    let window = real.with_file_name(format!("{program}-settings"));
    if programs.find(&window.to_string_lossy()).is_none() {
        let folder = window.parent().unwrap_or(Path::new("/")).display();
        return Err(format!("{program}-settings is missing in {folder}. It is the window of {program}, install it from the same version."));
    }
    Ok(real)
}

pub struct ToolWindow {
    tool: Tool,
    programs: Programs,
    /// What is missing, as last looked ([`ToolWindow::look`])
    missing: Option<String>,
    /// Why the last start brought no window
    failed: Option<String>,
    open: bool,
}

impl ToolWindow {
    pub fn new(tool: Tool, programs: Programs) -> ToolWindow {
        let mut w = ToolWindow { tool, programs, missing: None, failed: None, open: false };
        w.look();
        w
    }

    /// Looks for the programs again: they may have been installed while this window is open.
    pub fn look(&mut self) {
        self.missing = find(&self.programs, self.tool).err();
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
        let Ok(program) = find(&self.programs, self.tool) else { return };
        if !config.is_absolute() {
            // relative to the folder of the daemon, which this program does not know
            let m = "Dictation does not name the full path of its configuration file. Open the settings with";
            self.failed = Some(format!("{m} {} settings --config PATH.", self.tool.program()));
            return;
        }
        let sock = std::path::absolute(sock).unwrap_or_else(|_| sock.to_path_buf());
        let child =
            Command::new(&program).args(["settings", "--config"]).arg(config).env("DICTATE_SOCKET", sock).stdin(Stdio::null()).stdout(Stdio::null()).spawn();
        match child {
            Err(e) => self.failed = Some(format!("Cannot start {}: {e}", program.display())),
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
            self.failed = Some(format!("The window ended with an error. If {} are open already, use that window.", self.tool.settings()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::io::Write;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    const WINDOW: &str = "dictate-text-settings";

    /// Writes a program through a process of its own: this one never has the file open for writing, so none of its children can.
    fn program(path: &Path, text: &str) {
        let mut install = Command::new("install").args(["-m", "755", "/dev/stdin"]).arg(path).stdin(Stdio::piped()).spawn().unwrap();
        install.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        assert!(install.wait().unwrap().success());
    }

    /// The programs of these tests are written and started at once, while tests next to them start others (`fc-match` for the fonts of the
    /// window): a child that forks while such a file is open for writing holds it open until it starts its own program, and nobody
    /// can start the file until then ("Text file busy").
    #[test]
    fn a_program_of_a_test_starts_while_others_fork() {
        let dir = TestDir::new("dictate-ai-window-busy");
        let end = std::sync::atomic::AtomicBool::new(false);
        let failed = std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    while !end.load(std::sync::atomic::Ordering::Relaxed) {
                        let _ = Command::new("true").status();
                    }
                });
            }
            let start = |n: usize| {
                let path = dir.join(format!("p{n}"));
                program(&path, "#!/bin/sh\n");
                Command::new(&path).status().err().map(|e| e.to_string())
            };
            let failed: Vec<String> = (0..300).filter_map(start).collect();
            end.store(true, std::sync::atomic::Ordering::Relaxed);
            failed
        });
        assert!(failed.is_empty(), "{} of 300: {}", failed.len(), failed[0]);
    }

    /// Each thing that can be missing is named, and a program that is installed later is found.
    #[test]
    fn the_window_says_which_program_is_missing() {
        let dir = TestDir::new("dictate-ai-window");
        let (bin, real) = (dir.join("bin"), dir.join("real"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&real).unwrap();
        let mut w = ToolWindow::new(Tool::Text, Programs::with_dirs([bin.clone()]));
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
        // the other tools are looked for by their own names
        let other = ToolWindow::new(Tool::Actions, Programs::with_dirs([bin.clone()]));
        assert!(other.problem().unwrap().starts_with("dictate-actions is not installed"));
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
        let mut w = ToolWindow::new(Tool::Text, Programs::with_dirs([dir.to_path_buf()]));
        let sock = Path::new("/run y/control.sock");
        w.open(Path::new("config.toml"), sock, |_| panic!("nothing was started"));
        assert!(w.problem().unwrap().contains("--config PATH"));
        let (tx, rx) = channel();
        w.open(Path::new("/x y/config.toml"), sock, move |ok| tx.send(ok).unwrap());
        assert!(w.is_open() && w.problem().is_none(), "{:?}", w.problem());
        w.open(Path::new("/x y/config.toml"), sock, |_| panic!("a second window was started"));
        std::fs::write(dir.join("dictate-text.end"), "").unwrap();
        let ok = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("dictate-text.args")).unwrap(), "settings\n--config\n/x y/config.toml\n/run y/control.sock\n");
        w.closed(ok);
        assert!(!w.is_open() && w.problem().unwrap().contains("ended with an error"));
    }
}
