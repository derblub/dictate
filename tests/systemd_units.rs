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

//! The three units of the programs without children (`dictate-text`, `dictate-actions`, `dictate-palette`) carry one
//! hardening, and all three hide the state folder of the daemon (`InaccessiblePaths=-%S/dictate`, F3), and the palette adds exactly its
//! own state folder (review of block 10b-1, F1, F2, F4). `tests/systemd/probe.py` measures what the options do in a user manager; this test pins the unit files against
//! each other, so a line that goes missing from one of them (or is added to one) is found without the user manager.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// The `[Service]` lines of `systemd/<name>.service` as `(key, value)`, comments and blank lines left out.
fn service(name: &str) -> Vec<(String, String)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("systemd").join(format!("{name}.service"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut in_service = false;
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if line.starts_with('[') {
            in_service = line == "[Service]";
        } else if in_service {
            let (k, v) = line.split_once('=').unwrap_or_else(|| panic!("{name}: not a key=value line: {line}"));
            out.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    out
}

/// The hardening: every `[Service]` line except how the program starts (`Type`, `ExecStart`, `Restart`, `RestartSec`).
fn hardening(name: &str) -> Vec<String> {
    let mut lines: Vec<String> = service(name)
        .into_iter()
        .filter(|(k, _)| !["Type", "ExecStart", "Restart", "RestartSec"].contains(&k.as_str()))
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    lines.sort();
    lines
}

#[test]
fn text_and_actions_have_the_same_hardening() {
    assert_eq!(hardening("dictate-text"), hardening("dictate-actions"));
}

#[test]
fn the_programs_hide_the_state_folder_of_the_daemon() {
    for unit in ["dictate-text", "dictate-actions", "dictate-palette"] {
        assert!(hardening(unit).contains(&"InaccessiblePaths=-%S/dictate".to_string()), "{unit}");
    }
}

#[test]
fn the_palette_is_the_actions_hardening_plus_its_own_state_folder() {
    let mut expected = hardening("dictate-actions");
    expected.push("StateDirectory=dictate-palette".into());
    expected.push("StateDirectoryMode=0700".into());
    expected.sort();
    assert_eq!(hardening("dictate-palette"), expected);
}

/// A folder that two units own gets the mode of the unit that starts last, and the palette (a network process) must not
/// write where the daemon, which follows what it finds there, writes without a sandbox.
#[test]
fn no_state_folder_is_shared_and_the_palette_never_owns_the_daemons() {
    let mut owners: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for unit in ["dictate", "dictate-ui", "dictate-text", "dictate-actions", "dictate-palette"] {
        for (k, v) in service(unit) {
            if k == "StateDirectory" {
                for folder in v.split_whitespace() {
                    owners.entry(folder.to_string()).or_default().push(unit);
                }
            }
        }
    }
    // `dictate-ui.service` owns `dictate` (it and the daemon write history, hint and colours there); nobody else may
    assert_eq!(owners.get("dictate"), Some(&vec!["dictate-ui"]), "{owners:?}");
    assert_eq!(owners.get("dictate-palette"), Some(&vec!["dictate-palette"]), "{owners:?}");
    assert!(owners.values().all(|u| u.len() == 1), "{owners:?}");
}
