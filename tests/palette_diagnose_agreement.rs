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

//! The palette and the diagnosis do not link each other (block 2 of the phase 1 plan). Where the palette checks what
//! the diagnosis accepts, it keeps a plain copy (profile names, term rules, the message when the diagnosis is off). This
//! test is the only place that sees both sides and keeps the copies equal to what the diagnosis exports.

use dictate::diagnose::catalog::Term;
use dictate::diagnose::profile::Profile;
use dictate::palette::intent::{DiagProfile, Intent, DIAG_CONTAINER_TERM, DIAG_UNIT_TERM};

/// The profiles of the palette are exactly those of the diagnosis, in the same order.
#[test]
fn profile_names_agree() {
    let diagnosis: Vec<&str> = Profile::ALL.iter().map(|p| p.name()).collect();
    assert_eq!(diagnosis, DiagProfile::NAMES);
}

/// Same longest term, and a name the probe accepts is accepted by the intent (and the other way round), with the same
/// message. The names cover every printable ASCII character in the first and last position of a name (so a character
/// that only one side allows fails the test), a few non-ASCII characters and the lengths around the limit.
#[test]
fn term_rules_agree() {
    assert_eq!(DIAG_UNIT_TERM.max_len, Term::Unit.max_len());
    assert_eq!(DIAG_CONTAINER_TERM.max_len, Term::Container.max_len());
    let long = "x".repeat(128);
    let too_long = "x".repeat(129);
    let just_below = "x".repeat(127);
    let mut names: Vec<String> = [
        "cups",
        "docker.service",
        "user@1000.service",
        "a_b-c.d",
        "app\\x2dfoo.service",
        "1password",
        "web-1",
        &long,
        &too_long,
        &just_below,
        "",
        "-x",
        "a b",
        "a:b",
        "a@b",
        "ü",
        "a/b",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for c in (' '..='~').chain(['ü', 'ß', '€', '\t', '\n', '\0']) {
        names.push(format!("a{c}"));
        names.push(format!("{c}a"));
        names.push(format!("a{c}b"));
        names.push(c.to_string());
    }
    for name in names.iter().map(String::as_str) {
        assert_eq!(DIAG_UNIT_TERM.check(name), Term::Unit.check(name), "unit {name:?}");
        assert_eq!(DIAG_CONTAINER_TERM.check(name), Term::Container.check(name), "container {name:?}");
        let unit = Intent::Diagnose { profile: None, unit: Some(name.into()), container: None };
        assert_eq!(unit.validate().is_ok(), Term::Unit.check(name).is_ok(), "{name:?}");
        let container = Intent::Diagnose { profile: None, unit: None, container: Some(name.into()) };
        assert_eq!(container.validate().is_ok(), Term::Container.check(name).is_ok(), "{name:?}");
    }
}

/// The palette names the switched-off diagnosis with the text the diagnosis replies.
#[test]
fn diagnosis_off_message_agrees() {
    assert_eq!(dictate::palette::resolve::DIAGNOSIS_OFF, dictate::diagnose::service::DISABLED);
}
