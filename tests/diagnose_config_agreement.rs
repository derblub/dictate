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

//! The configuration reader of the diagnosis (the program's own types) against the configuration of dictation
//! (`dictate-config`) on sample files: the same values for every key of `[diagnose]` and `[ai]`, defaults and bounds
//! included, and an error on the same field where dictation refuses a file. A key added to `[diagnose]` in
//! `dictate-config` without the program fails `the_full_file_reads_the_same` (both deny unknown keys). The table of the
//! profiles and the client's time limit are compared here too: neither side links the other.

use dictate::config::{Config as Dictation, DiagnoseCfg as DictationCfg, PingTargetEntry as DictationTarget};
use dictate_diagnose::config::{self as program, Config as Diagnosis, DiagnoseCfg, PingTargetEntry};
use std::time::Duration;

/// Both read `toml` alike: the same values, or both refuse it naming the same field.
fn same(toml: &str) {
    match (Dictation::from_toml(toml), Diagnosis::from_toml(toml)) {
        (Ok(d), Ok(p)) => {
            equal(&p.diagnose, &d.diagnose, toml);
            assert_eq!(p.ai, d.ai, "{toml}");
            assert_eq!(p.diagnose.model_for(&p.ai), d.diagnose.model_for(&d.ai), "{toml}");
        }
        (Err(d), Err(p)) => {
            // the program names the field of a failed check exactly as dictation does ("palette.project_roots[1]: ...")
            let e = d.downcast_ref::<dictate::config::ConfigError>().unwrap_or_else(|| panic!("{toml}: dictation refused it with {d:#}"));
            let section = e.field.split(['.', '[']).next().unwrap_or_default();
            if e.msg.starts_with("invalid type") {
                // a value of the wrong type: dictation's message quotes the value, the program's names only the section
                assert!(p.starts_with(&format!("{section}: ")) && !p.contains("invalid type"), "{toml}: dictation {d:#}, program {p}");
            } else if e.msg.starts_with("unknown field") {
                // dictation has the key in the path (`palette.what`), the program names the section and the key
                let key = e.field.rsplit('.').next().unwrap_or_default();
                assert_eq!(p, format!("{section}: unknown field `{key}`"), "{toml}: dictation {d:#}");
            } else {
                assert!(p.starts_with(&format!("{}: ", e.field)), "{toml}: dictation {d:#}, program {p}");
            }
        }
        (d, p) => panic!("{toml}: dictation {:?}, program {:?}", d.map(|_| ()), p.map(|_| ())),
    }
}

/// Every field; the patterns are complete, so a new field on either side does not compile.
fn equal(p: &DiagnoseCfg, d: &DictationCfg, toml: &str) {
    let DiagnoseCfg { enabled, model, timeout_ms, report_kib, rounds, temp_log_dir, ping_targets, pseudonymize, boot_hint } = p;
    let DictationCfg {
        enabled: d_enabled,
        model: d_model,
        timeout_ms: d_timeout,
        report_kib: d_kib,
        rounds: d_rounds,
        temp_log_dir: d_dir,
        ping_targets: d_targets,
        pseudonymize: d_pseudo,
        boot_hint: d_hint,
    } = d;
    assert_eq!((enabled, pseudonymize, boot_hint), (d_enabled, d_pseudo, d_hint), "{toml}");
    assert_eq!((model, temp_log_dir), (d_model, d_dir), "{toml}");
    assert_eq!((timeout_ms, report_kib, rounds), (d_timeout, d_kib, d_rounds), "{toml}");
    assert_eq!(p.temp_log_path(), d.temp_log_path(), "{toml}");
    let pairs = |t: &[PingTargetEntry]| t.iter().map(|t| (t.name.clone(), t.address.clone())).collect::<Vec<_>>();
    let d_pairs = d_targets.iter().map(|t| (t.name.clone(), t.address.clone())).collect::<Vec<_>>();
    assert_eq!(pairs(ping_targets), d_pairs, "{toml}");
}

#[test]
fn defaults_and_files_without_the_sections_read_the_same() {
    for t in ["", "threads = 8\n[overlay]\nmax_width = 800\n", "[diagnose]\n", "[ai]\n"] {
        same(t);
    }
    equal(&Diagnosis::default().diagnose, &Dictation::default().diagnose, "defaults");
}

#[test]
fn the_full_file_reads_the_same() {
    same(&toml::to_string(&Dictation::default().to_json()).unwrap());
    let diagnose = DictationCfg {
        enabled: true,
        model: "m-diag".into(),
        timeout_ms: 120_000,
        report_kib: 96,
        rounds: 2,
        temp_log_dir: "~/temps".into(),
        ping_targets: vec![DictationTarget { name: "gateway".into(), address: "192.0.2.1".into() }],
        pseudonymize: false,
        boot_hint: false,
    };
    let mut c = Dictation { diagnose, ..Dictation::default() };
    c.ai.model = "m-ai".into();
    same(&toml::to_string(&c.to_json()).unwrap());
    // and as the settings window saves it (only what differs from the defaults)
    same(&c.render_toml("").unwrap());
}

#[test]
fn bounds_and_checks_read_the_same() {
    for t in [
        "timeout_ms = 5000",
        "timeout_ms = 4999",
        "timeout_ms = 300000",
        "timeout_ms = 300001",
        "timeout_ms = \"slow\"",
        "report_kib = 8",
        "report_kib = 7",
        "report_kib = 192",
        "report_kib = 193",
        "rounds = 1",
        "rounds = 0",
        "rounds = 5",
        "rounds = 6",
        "enabled = \"yes\"",
        "what = 1",
        "model = \" m \"",
        "model = \"m\\u0007\"",
        "temp_log_dir = \" \"",
        "temp_log_dir = \"~\"",
        "temp_log_dir = \"/srv/temps\"",
        "temp_log_dir = \"relative\"",
        "temp_log_dir = \"/a/../b\"",
        "temp_log_dir = \"/a\\nb\"",
    ] {
        same(&format!("[diagnose]\n{t}\n"));
    }
    for ai in ["model = \"m-ai\"", "timeout_ms = 5", "provider = \"anthropic\"", "provider = \"ollama\""] {
        same(&format!("[ai]\n{ai}\n"));
    }
}

#[test]
fn ping_targets_are_checked_alike() {
    let list = |entries: &[(String, String)]| {
        let e: Vec<String> =
            entries.iter().map(|(n, a)| format!("{{name = {}, address = {}}}", toml::Value::String(n.clone()), toml::Value::String(a.clone()))).collect();
        format!("[diagnose]\nping_targets = [{}]\n", e.join(", "))
    };
    let (long, too_long) = ("a".repeat(64), "a".repeat(65));
    for name in ["gateway", "1.1.1.1", "v6:host", "a_b-c.d", &long, &too_long, "", "-x", ".x", "a b", "a/b", "ä", "a@b"] {
        same(&list(&[(name.into(), "192.0.2.1".into())]));
    }
    for address in
        ["192.0.2.1", "2001:db8::1", "nas.example.org", "nas.example.org.", "", ".", "-c1", "a b", "a..b", "a_b", "$(id)", &"a".repeat(64), &"a.".repeat(130)]
    {
        same(&list(&[("nas".into(), address.into())]));
    }
    same(&list(&[("nas".into(), "192.0.2.1".into()), ("NAS".into(), "192.0.2.2".into())]));
    for n in [16, 17] {
        same(&list(&(0..n).map(|i| (format!("t{i}"), "192.0.2.1".to_string())).collect::<Vec<_>>()));
    }
}

#[test]
fn the_profiles_of_the_settings_window_are_those_of_the_program() {
    let theirs: Vec<_> = dictate::config::DIAGNOSE_PROFILES.iter().map(|p| (p.name, p.label, p.description)).collect();
    let own: Vec<_> = program::PROFILES.iter().map(|p| (p.name, p.label, p.description)).collect();
    assert_eq!(own, theirs);
}

#[test]
fn the_time_limit_of_the_client_covers_a_collection() {
    use dictate_diagnose::{service::REPLACE_WAIT, COLLECT_BUDGET};
    assert!(dictate::protocol::DIAG_COLLECT_REPLY_TIMEOUT >= COLLECT_BUDGET + REPLACE_WAIT + Duration::from_secs(5));
}
