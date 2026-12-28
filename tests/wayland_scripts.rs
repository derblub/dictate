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

//! The scripts that open the palette in a nested niri (review of PR 110, finding 5): the window of the palette inherits
//! `DICTATE_PALETTE_SOCKET` from the overlay and asks that service directly. A value of the caller would send it past the
//! mock of the script to another instance, so every such script clears the variable before it starts the overlay, and
//! the scripts that need the two programs of the palette say so when they are not built.

const SCRIPTS: [(&str, &str); 3] = [
    ("run.sh", include_str!("wayland/run.sh")),
    ("readme-shots.sh", include_str!("wayland/readme-shots.sh")),
    ("diag-shots.sh", include_str!("wayland/diag-shots.sh")),
];

#[test]
fn the_scripts_that_open_the_palette_clear_the_socket_of_the_caller_and_need_both_programs() {
    for (name, text) in SCRIPTS {
        let unset: Vec<&str> = text.lines().filter(|l| l.trim_start().starts_with("unset ")).collect();
        assert!(unset.iter().any(|l| l.split_whitespace().any(|w| w == "DICTATE_PALETTE_SOCKET")), "{name} keeps a DICTATE_PALETTE_SOCKET of the caller");
        assert!(text.contains("dictate-palette-panel"), "{name} does not require dictate-palette-panel");
        assert!(text.contains("dictate-palette ") || text.contains("dictate-palette &&"), "{name} does not require dictate-palette");
        assert!(text.contains("dictate-palette.sock"), "{name} does not wait for the socket of the mock palette");
    }
}

/// Block 11b: the same for the diagnosis. Its panel and the overlay ask `dictate-diagnose.sock` directly, and the overlay deletes
/// a report as soon as it starts: with a `DICTATE_DIAGNOSE_SOCKET` of the caller it would do so in the program of the session
#[test]
fn the_scripts_that_open_the_diagnosis_clear_the_socket_of_the_caller_and_need_both_programs() {
    for (name, text) in SCRIPTS {
        assert!(text.lines().any(|l| l.trim_start().starts_with("unset ") && l.split_whitespace().any(|w| w == "DICTATE_DIAGNOSE_SOCKET")), "{name}");
        assert!(text.contains("dictate-diagnose-panel"), "{name} does not require dictate-diagnose-panel");
        assert!(text.contains("dictate-diagnose ") || text.contains("dictate-diagnose &&"), "{name} does not require dictate-diagnose");
        assert!(text.contains("dictate-diagnose.sock"), "{name} does not wait for the socket of the mock diagnosis");
    }
}

/// A failure on a busy machine looks like a broken command. The script looks for the lines of a silent niri in its logs and says so, with the
/// words that the palette logs.
#[test]
fn a_failed_run_points_at_a_busy_machine() {
    let text = include_str!("wayland/run.sh");
    let from = text.find("if ((fail)) && late=").expect("the hint is there");
    let hint = &text[from..from + text[from..].find("\nfi\n").unwrap() + 4];
    let dir = std::env::temp_dir().join(format!("dictate-busy-hint-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let run = |fail: &str, log: &str| {
        std::fs::write(dir.join("ui.log"), log).unwrap();
        let out = std::process::Command::new("bash").args(["-c", &format!("fail=$1 D=$2\n{hint}"), "hint", fail]).arg(&dir).output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let silent = "palette: screenshot got no answer from niri in time\nboot hint: no answer in time\n";
    let said = run("2", silent);
    let quiet = [run("0", silent), run("2", "palette: screenshot failed\n")];
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(said.contains("hint: 2 times") && said.contains("too busy"), "{said}");
    assert_eq!(quiet, ["", ""]);
}

/// The panel of the diagnosis is a program of its own, and the log line of the overlay about the drawn notice may come before the
/// surface is up. A bare look at it right after that line fails now and then, so the script waits.
#[test]
fn the_palette_script_waits_for_the_panel_of_the_diagnosis() {
    let text = include_str!("wayland/palette.sh");
    let line = text.lines().find(|l| l.starts_with("check \"palette (diagnose off): the panel is up\"")).expect("the check is there");
    assert!(line.ends_with(" nested_wait 3 panel_up"), "{line}");
}
