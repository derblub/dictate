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

//! `dictate config migrate` as a user runs it (phase 1, block 12d), on configurations of a temporary folder with invented
//! values: every program reads the same settings before and after, and what the command prints holds no key. The rules of the
//! content are tested in `dictate-config`, the steps of writing in `dictate-config-files`.

mod daemon_common;

use daemon_common::{temp_dir, Harness};
use dictate::config::Config;
use dictate_config_files::{ConfigSet, File};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const OLD: &str = include_str!("fixtures/config/v0.4.0.toml");
const KEY: &str = "sk-ant-PRIVATE-0123456789abcdefABCDEF";

/// Runs the command on `dir/config.toml`: whether it succeeded, and all that it prints. The standard folders lie in `dir` as
/// well, so that no mistake here could reach the real configuration.
fn migrate(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dictate"))
        .args(["config", "migrate"])
        .args(args)
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join("xdg"))
        .env("DICTATE_DEBUG", "1")
        .output()
        .unwrap();
    (out.status.success(), String::from_utf8(out.stdout).unwrap() + &String::from_utf8(out.stderr).unwrap())
}

fn on(dir: &Path, arg: &str) -> (bool, String) {
    migrate(dir, &["--config", dir.join("config.toml").to_str().unwrap(), arg])
}

fn listing(dir: &Path) -> BTreeMap<String, String> {
    let all = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()).filter(|e| !e.file_name().to_str().unwrap().ends_with(".lock"));
    all.map(|e| (e.file_name().into_string().unwrap(), std::fs::read_to_string(e.path()).unwrap())).collect()
}

/// What every program reads.
fn programs(base: &Path) -> (dictate_ai::AiCfg, dictate_actions::config::Config, dictate_palette::config::Config, dictate_diagnose::config::Config) {
    (
        dictate_text::config::load(base).unwrap(),
        dictate_actions::config::Config::load(base).unwrap(),
        dictate_palette::config::Config::load(base).unwrap(),
        dictate_diagnose::config::Config::load(base).unwrap(),
    )
}

#[test]
fn every_program_reads_the_same_before_and_after() {
    let dir = temp_dir();
    let base = dir.join("config.toml");
    std::fs::write(&base, OLD).unwrap();
    let (mut before, start) = (programs(&base), listing(&dir));
    let dictation = Config::load(Some(&base)).unwrap();

    // the preview is the default and writes nothing, not even a lock file
    let (ok, preview) = migrate(&dir, &["--config", base.to_str().unwrap()]);
    assert!(ok && preview.contains("----- ai.toml -----") && preview.contains("This is a preview, nothing is written"), "{preview}");
    assert_eq!((ok, &preview), (on(&dir, "--preview").0, &on(&dir, "--preview").1));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    assert!(preview.contains("api_key_file = \"(as in config.toml, not shown here)\"") && !preview.contains("example/api-key"), "{preview}");

    let (ok, said) = on(&dir, "--apply");
    assert!(ok && said.contains("ai.toml, actions.toml, palette.toml, diagnose.toml, dictate.toml") && said.contains("--rollback"), "{said}");
    let after = listing(&dir);
    for (name, text) in after.iter().filter(|(name, _)| name.ends_with(".toml") && *name != "config.toml") {
        let text = text.replace("~/.config/example/api-key", "(as in config.toml, not shown here)");
        assert!(preview.contains(&format!("----- {name} -----\n{text}")), "{name} is what the preview showed");
        assert_eq!(std::fs::metadata(dir.join(name)).unwrap().permissions().mode() & 0o777, 0o600, "{name}");
    }
    assert_eq!(after["config.toml"], OLD);
    // decision D7: with a file of the palette, its two sources use the model of the text actions, and the command says so
    before.1.palette.model = before.1.actions.model.clone();
    assert!(said.contains("answered by the model of the text actions"), "{said}");
    assert!(programs(&base) == before);
    let now = Config::load(Some(&base)).unwrap();
    assert_eq!((&now.ai, &now.typing, &now.profiles, &now.history), (&dictation.ai, &dictation.typing, &dictation.profiles, &dictation.history));

    let (ok, said) = on(&dir, "--apply");
    assert!(ok && said.contains("Every program has its own file already") && said.contains("Nothing to write"), "{said}");
    assert_eq!(listing(&dir), after);

    let (ok, said) = on(&dir, "--rollback");
    assert!(ok && said.contains("config.toml holds again. Restart dictation"), "{said}");
    assert_eq!(listing(&dir), start);
    assert_eq!(Config::load(Some(&base)).unwrap(), dictation);
    assert!(on(&dir, "--rollback").1.contains("There is no split to take back"));
}

/// A running dictation: it saves into its own file after the split, and it does not go on with a file that the way back removed.
#[test]
fn a_running_daemon_follows_the_split() {
    let dir = temp_dir();
    let base = dir.join("config.toml");
    std::fs::write(&base, "threads = 3\n[palette]\nproject_depth = 1\n").unwrap();
    let old = std::fs::read_to_string(&base).unwrap();
    let h = Harness::start_at(&base);
    assert!(on(&dir, "--apply").0);
    // what the button of the settings window asks for next
    assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
    assert_eq!(h.req(r#"{"cmd":"get_config"}"#)["config"]["threads"], 3);
    assert_eq!(h.req(r#"{"cmd":"set_config","config":{"threads":4}}"#)["ok"], true);
    let own = ConfigSet::of(&base).path(File::Dictate).unwrap();
    assert!(std::fs::read_to_string(&own).unwrap().contains("threads = 4") && std::fs::read_to_string(&base).unwrap() == old);
    // changed since: the way back would lose the 4
    let (ok, said) = on(&dir, "--rollback");
    assert!(!ok && said.contains("Changed since the split: dictate.toml. Nothing is removed"), "{said}");
    assert_eq!(h.req(r#"{"cmd":"set_config","config":{"threads":3}}"#)["ok"], true);
    assert!(on(&dir, "--rollback").0, "{:?}", on(&dir, "--rollback"));
    let r = h.req(r#"{"cmd":"set_config","config":{"threads":5}}"#);
    assert!(r["error"].as_str().unwrap().contains("dictate.toml is gone") && r["error"].as_str().unwrap().contains("restart dictation"), "{r}");
    assert_eq!(Config::load(Some(&base)).unwrap().threads, 3);
}

/// Nothing that looks like a key is printed or written, whether the split goes on without it or not.
#[test]
fn no_key_is_printed_or_written() {
    for (text, goes_on) in [
        (OLD.replace("claude-haiku-5-5", KEY), true),
        (OLD.replace("[palette]\n", &format!("[palette]\napi_key = \"{KEY}\"\n{KEY} = 1\n")), false),
        (OLD.replace("[actions]\n", &format!("[actions] # {KEY}\n")), true),
        (OLD.replace("~/.config/example/api-key", KEY), false),
        (OLD.replace("provider = \"anthropic\"\n", &format!("provider = \"anthropic\"\nendpoint = \"https://ai.example/v1?key={KEY}\"\n")), false),
        (OLD.replace("Wien, Donau", KEY), false),
    ] {
        assert!(text.contains(KEY));
        let dir = temp_dir();
        std::fs::write(dir.join("config.toml"), &text).unwrap();
        for arg in ["--preview", "--apply"] {
            let (ok, said) = on(&dir, arg);
            assert!(ok == goes_on && !said.contains("PRIVATE"), "{arg}: {said}");
            assert!(goes_on || said.contains("cannot be split yet, nothing is written"), "{said}");
        }
        let files = listing(&dir);
        assert_eq!(files.len(), if goes_on { 8 } else { 1 });
        for (name, content) in files {
            assert_eq!(content.contains("PRIVATE"), name == "config.toml" || name.starts_with("config.toml.bak-"), "{name}");
        }
        assert_eq!(std::fs::read_to_string(dir.join("config.toml")).unwrap(), text);
    }
}

/// The command explains what keeps the programs from starting, and works on the standard file without `--config`.
#[test]
fn the_command_needs_no_readable_configuration() {
    let dir = temp_dir();
    std::fs::write(dir.join("config.toml"), OLD).unwrap();
    assert!(on(&dir, "--apply").0);
    std::fs::remove_file(dir.join("dictate.toml")).unwrap();
    let (ok, said) = on(&dir, "--apply");
    assert!(!ok && said.contains("dictate.toml is missing. Put it back, or delete"), "{said}");
    // the way back would lose what was in the lost file
    let (ok, said) = on(&dir, "--rollback");
    assert!(!ok && said.contains("Changed since the split: dictate.toml"), "{said}");

    let (ok, said) = migrate(&dir, &["--apply", "--rollback"]);
    assert!(!ok && said.contains("cannot be used with"), "{said}");
    let (ok, said) = migrate(&dir, &[]);
    assert!(ok && said.contains("There is no") && said.contains("so there is nothing to split"), "{said}");
    let own = dir.join("xdg/dictate");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("config.toml"), "threads = 3\n").unwrap();
    assert!(migrate(&dir, &["--apply"]).0);
    assert_eq!(std::fs::read_to_string(own.join("dictate.toml")).unwrap(), "schema_version = 2\nthreads = 3\n");
}

#[test]
fn the_window_protocol_refuses_ordinary_standard_streams() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_dictate")).args(["config", "window"]).output().unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("expected a private socket"));
}
