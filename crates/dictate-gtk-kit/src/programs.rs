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

//! The one seam for programs that the overlay and the panels start (block 10a of `PLAN-phase-1-core-split.md`, moved
//! from `dictate-ui::pal_exec` so that `dictate-ui` and the later `dictate-palette-panel` share one audited
//! implementation): a search path resolves every program name to an absolute path ([`Exe`], only [`Programs`] makes
//! one), and a long-lived program goes to niri as a [`Launch`] whose `argv[0]` is such a path. Pure `std`; the module
//! starts nothing itself (no `Command::new`, no niri `Spawn`: the binary of the overlay hands a [`Launch`] to niri), a
//! test of this file and `no_shell_anywhere` of `dictate-ui` check that. It reads the file system only to ask whether a
//! path is an executable file or a readable folder.

use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Der einzige fest verdrahtete absolute Pfad: Start in einem Arbeitsordner (niri `Spawn` kennt keinen)
pub const ENV: &str = "/usr/bin/env";

/// Ein ausführbares Programm mit absolutem Pfad; entsteht nur in [`Programs`] (das Feld ist privat)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exe(PathBuf);

impl Exe {
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Der Pfad als argv-Eintrag
    pub fn arg(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

/// Die eine Naht für Programme: Suchpfad, über den der Ausführer jedes Programm zu einem absoluten Pfad auflöst.
/// Wird einmal oben erzeugt ([`Programs::session`] oder ein Testordner) und durchgereicht
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Programs {
    dirs: Vec<PathBuf>,
    /// Shell des Users (`SHELL`) für „Projekt öffnen“ ohne `palette.project_command`; `None` = `sh` im Suchpfad
    shell: Option<PathBuf>,
    /// Nur Programme in den Ordnern (Testlauf mit `--fake-programs`): auch ein absoluter Pfad muss in einem von ihnen liegen
    confined: bool,
}

fn is_executable(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

impl Programs {
    /// `PATH` und `SHELL` dieser Sitzung (nur absolute Ordner bzw. ein absoluter Pfad; systemd setzt `SHELL` auch für
    /// Dienste des Users). Nur im Testbau dieses Crates leer (kein echtes Programm); die Tests anderer Crates sehen den
    /// echten Suchpfad, darum ruft sie keiner auf: sie legen mit [`Programs::with_dirs`] einen Ordner mit Fake-Programmen
    pub fn session() -> Programs {
        #[cfg(not(test))]
        let (path, shell) = (std::env::var_os("PATH").unwrap_or_default(), std::env::var_os("SHELL").map(PathBuf::from));
        #[cfg(test)]
        let (path, shell) = (std::ffi::OsString::new(), None);
        Programs { shell, ..Programs::with_dirs(std::env::split_paths(&path)) }
    }

    /// Eigene Shell des Users (Tests): ein absoluter Pfad oder ein Name im Suchpfad; nicht ausführbar = `sh`
    pub fn with_shell(self, shell: impl Into<PathBuf>) -> Programs {
        Programs { shell: Some(shell.into()), ..self }
    }

    /// Eigener Suchpfad (Tests, Ordner mit Fake-Programmen); relative Ordner zählen nicht, ebenso Ordner, deren Pfad
    /// kein UTF-8 ist (argv an niri ist Text: ein verlustbehaftet umgewandelter Pfad träfe kein Programm, und niri
    /// meldete trotzdem `Handled`)
    pub fn with_dirs(dirs: impl IntoIterator<Item = PathBuf>) -> Programs {
        let mut out: Vec<PathBuf> = Vec::new();
        for d in dirs {
            if d.is_absolute() && d.to_str().is_some() && !out.contains(&d) {
                out.push(d);
            }
        }
        Programs { dirs: out, shell: None, confined: false }
    }

    /// Nur Programme aus den Ordnern: ein absoluter Pfad außerhalb von ihnen gilt nicht (Testläufe mit Fake-Programmen
    /// starten so nie ein echtes Programm, das ein Test oder eine Eingabe mit seinem Pfad nennt)
    pub fn confined(self) -> Programs {
        Programs { confined: true, ..self }
    }

    /// Absoluter Pfad eines ausführbaren Programms: ein Name im Suchpfad oder ein absoluter Pfad; ein relativer Pfad
    /// mit `/` gilt nie
    pub fn find(&self, name: &str) -> Option<Exe> {
        if name.is_empty() || name.contains('\0') {
            return None;
        }
        if name.contains('/') {
            let p = Path::new(name);
            let inside = !self.confined || self.dirs.iter().any(|d| p.starts_with(d));
            // `starts_with` compares whole components, but `..` would climb out of the folder again
            // only a confined search path refuses `..`: the session accepts every absolute path as it always did
            let plain = !self.confined || !p.components().any(|c| matches!(c, std::path::Component::ParentDir));
            return (p.is_absolute() && inside && plain && is_executable(p)).then(|| Exe(p.to_path_buf()));
        }
        self.dirs.iter().map(|d| d.join(name)).find(|p| is_executable(p)).map(Exe)
    }

    /// Die Shell des Users für ein Terminal ohne eigenen Befehl: `SHELL`, falls absolut und ausführbar, sonst `sh` im
    /// Suchpfad. Sie bekommt nie einen Befehlstext (`-c`), sie ist nur das Programm im Terminal
    pub fn shell(&self) -> Option<Exe> {
        match &self.shell {
            Some(s) if s.to_str().is_some() => self.find(&s.to_string_lossy()).or_else(|| self.find("sh")),
            _ => self.find("sh"),
        }
    }

    /// `/usr/bin/env`, falls ausführbar
    pub fn env(&self) -> Option<Exe> {
        let p = Path::new(ENV);
        is_executable(p).then(|| Exe(p.to_path_buf()))
    }
}

/// Absoluter, lesbarer Ordner
pub fn is_abs_dir(p: &Path) -> bool {
    p.is_absolute() && p.to_str().is_some() && !p.as_os_str().as_bytes().contains(&0) && std::fs::read_dir(p).is_ok()
}

/// Ein Start über niri `Spawn`: `argv[0]` ist immer ein absoluter Pfad aus [`Programs`] (`new` nimmt nur ein [`Exe`], und
/// das gibt es nur dort). Dieses Modul startet selbst nichts: den Start macht niri im Binary des Overlays
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch(Vec<String>);

impl Launch {
    pub fn new(exe: &Exe, args: impl IntoIterator<Item = String>) -> Launch {
        Launch(std::iter::once(exe.arg()).chain(args).collect())
    }

    pub fn argv(&self) -> &[String] {
        &self.0
    }

    pub fn into_argv(self) -> Vec<String> {
        self.0
    }
}

/// Start des Einstellungsfensters, auf Wunsch auf einer Seite aus [`SETTINGS_PAGES`]; `None`: `dictate-settings` ist
/// nicht im Suchpfad. Für die Palette und für „Settings“ in den Panels: das Fenster startet immer über niri, nie als
/// Kindprozess von `dictate-ui` (es erbte sonst die Härtung von `dictate-ui.service` und könnte weder Modelle laden
/// noch einen Browser öffnen, docs/systemd-hardening.md)
pub fn settings_launch(programs: &Programs, page: Option<&'static str>) -> Option<Launch> {
    let exe = programs.find("dictate-settings")?;
    Some(Launch::new(&exe, page.map(|p| vec!["--page".to_string(), p.to_string()]).unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    /// A folder with a fake executable `tool`, a plain file `plain` and a sub folder `dir`
    fn fakes(tag: &str) -> TestDir {
        let t = TestDir::new(tag);
        std::fs::create_dir_all(t.join("dir")).unwrap();
        for (name, mode) in [("tool", 0o755), ("plain", 0o644)] {
            std::fs::write(t.join(name), "").unwrap();
            std::fs::set_permissions(t.join(name), std::fs::Permissions::from_mode(mode)).unwrap();
        }
        t
    }

    #[test]
    fn programs_come_only_from_the_given_search_path() {
        // in tests the session sees no folder (never the real programs)
        assert_eq!(Programs::session(), Programs::with_dirs([]));
        assert!(Programs::session().find("sh").is_none());
        let t = fakes("kit-programs-find");
        let not_utf8 = PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/dictate-\xff"));
        let p = Programs::with_dirs([PathBuf::from("relative"), not_utf8.clone(), t.to_path_buf(), t.to_path_buf()]);
        assert_eq!(p, Programs::with_dirs([t.to_path_buf()]), "relative, non-UTF-8 and doubled folders drop out");
        assert!(!is_abs_dir(&not_utf8));
        assert_eq!(p.find("tool").unwrap().path(), t.join("tool"));
        assert_eq!(p.find(&t.join("tool").to_string_lossy()).unwrap().path(), t.join("tool"), "an absolute path counts");
        assert!(p.find("plain").is_none(), "not executable");
        assert!(p.find("dir").is_none(), "a folder is no program");
        assert!(p.find("").is_none());
        assert!(p.find("to\0ol").is_none());
        assert!(p.find("../tool").is_none());
        assert!(p.find("dir/../tool").is_none(), "a relative path with a slash never counts");
    }

    /// Review of PR 110: with `--fake-programs` an absolute path counts only inside the given folders, and `..` does not
    /// climb out of them
    #[test]
    fn a_confined_search_path_accepts_absolute_paths_only_inside_its_folders() {
        let t = fakes("kit-programs-confined");
        let other = fakes("kit-programs-confined-other");
        let open = Programs::with_dirs([t.to_path_buf()]);
        let shut = Programs::with_dirs([t.to_path_buf()]).confined();
        let outside = other.join("tool").to_string_lossy().into_owned();
        assert!(open.find(&outside).is_some(), "the session accepts an absolute path anywhere");
        assert!(shut.find(&outside).is_none(), "a confined one does not");
        assert_eq!(shut.find(&t.join("tool").to_string_lossy()).unwrap().path(), t.join("tool"));
        assert_eq!(shut.find("tool").unwrap().path(), t.join("tool"));
        let climbing = format!("{}/dir/../../{}/tool", t.to_string_lossy(), other.to_string_lossy().rsplit('/').next().unwrap());
        assert!(shut.find(&climbing).is_none(), "{climbing}");
        assert!(open.find(&climbing).is_some(), "the session search path keeps accepting an absolute path with `..`: {climbing}");
        assert_ne!(open, shut);
    }

    #[test]
    fn folders_are_absolute_and_readable() {
        let t = fakes("kit-programs-dirs");
        assert!(is_abs_dir(&t.join("dir")));
        assert!(!is_abs_dir(&t.join("tool")), "a file is no folder");
        assert!(!is_abs_dir(&t.join("missing")));
        assert!(!is_abs_dir(Path::new("relative")));
        assert!(!is_abs_dir(Path::new("/tmp/with\0nul")));
    }

    #[test]
    fn shell_falls_back_to_sh_and_env_is_the_fixed_path() {
        let t = fakes("kit-programs-shell");
        std::fs::write(t.join("sh"), "").unwrap();
        std::fs::set_permissions(t.join("sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let p = Programs::with_dirs([t.to_path_buf()]);
        assert_eq!(p.shell().unwrap().path(), t.join("sh"));
        assert_eq!(p.clone().with_shell(t.join("tool")).shell().unwrap().path(), t.join("tool"));
        assert_eq!(p.clone().with_shell(t.join("plain")).shell().unwrap().path(), t.join("sh"), "not executable: sh");
        assert!(Programs::with_dirs([]).shell().is_none());
        assert_eq!(p.env().map(|e| e.arg()), is_executable(Path::new(ENV)).then(|| ENV.to_string()));
    }

    #[test]
    fn settings_start_through_niri_with_an_absolute_path_and_an_optional_page() {
        let t = fakes("kit-programs-settings");
        std::fs::write(t.join("dictate-settings"), "").unwrap();
        std::fs::set_permissions(t.join("dictate-settings"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let p = Programs::with_dirs([t.to_path_buf()]);
        let exe = t.join("dictate-settings").to_string_lossy().into_owned();
        assert_eq!(settings_launch(&p, Some("actions")).unwrap().into_argv(), [exe.clone(), "--page".into(), "actions".into()]);
        assert_eq!(settings_launch(&p, None).unwrap().argv(), [exe]);
        assert_eq!(settings_launch(&Programs::with_dirs([]), Some("actions")), None, "not installed");
    }

    /// The module hands a launch over; it never starts anything (the overlay's `no_shell_anywhere` scans this file too)
    #[test]
    fn this_module_starts_no_process() {
        let src = include_str!("programs.rs");
        // the code above the tests, without the comments
        let code: String = src
            .rsplit_once("\n#[cfg(test)]\nmod tests")
            .expect("test module")
            .0
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        // the scan reaches the last function of the module, not only the first lines
        assert!(code.contains("pub fn settings_launch"));
        for bad in ["Command", "Spawn", "spawn", "exec(", "libc::", "std::process"] {
            assert!(!code.contains(bad), "programs.rs contains {bad}");
        }
    }
}
