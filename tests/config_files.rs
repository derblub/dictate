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

//! The new configuration files (phase 1, block 12) across the programs: dictation and the four tools read the same
//! settings from the old `config.toml` and from the new files made of it, dictation writes only its own file, and what
//! stands in the file of a tool is never lost or changed by it.

mod daemon_common;

use daemon_common::Harness;
use dictate::config::Config;
use dictate_config_files::{ConfigSet, File};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Settings that differ from the defaults in every section (synthetic).
fn rich() -> Config {
    let mut c = Config { language: "en".into(), threads: 3, ..Config::default() };
    (c.features.ai, c.features.actions, c.features.history) = (true, true, true);
    c.typing.delay_ms = 7;
    c.vocabulary.replacements.insert("post gress".into(), "PostgreSQL".into());
    c.profiles.push(dictate::config::ProfileCfg { name: "mail".into(), ai_mode: "mine".into(), ..Default::default() });
    (c.ai.preset, c.ai.provider, c.ai.api_key_file) = ("anthropic".into(), "anthropic".into(), "~/keys/ai".into());
    (c.ai.model, c.ai.default_mode, c.ai.timeout_ms) = ("claude-haiku-5-5".into(), "mine".into(), 9000);
    c.ai.modes.remove("email");
    c.ai.modes.insert("mine".into(), "Do it.".into());
    c.ai.mode_models.insert("to_de".into(), "claude-sonnet-5-5".into());
    (c.actions.model, c.actions.max_chars, c.actions.terminal_classes) = ("claude-opus-5-5".into(), 500, vec!["foot".into(), "mine".into()]);
    c.actions.prompts.insert("explain".into(), "Short.".into());
    (c.palette.enabled, c.palette.model, c.palette.project_depth) = (false, "claude-sonnet-5-5".into(), 3);
    (c.diagnose.enabled, c.diagnose.model, c.diagnose.rounds) = (true, "claude-haiku-5-5".into(), 2);
    c.diagnose.ping_targets.push(dictate::config::PingTargetEntry { name: "nas".into(), address: "192.0.2.1".into() });
    c
}

/// Fills `file` with its keys of the old file.
fn split(set: &ConfigSet, file: File) {
    std::fs::write(set.path(file).unwrap(), toml::to_string_pretty(&set.seed(file).unwrap()).unwrap()).unwrap();
}

fn files(dir: &Path) -> BTreeMap<String, String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.file_name().to_str().unwrap().ends_with(".toml"))
        .map(|e| (e.file_name().into_string().unwrap(), std::fs::read_to_string(e.path()).unwrap()))
        .collect()
}

#[test]
fn every_program_reads_the_same_from_the_new_files() {
    let dir = daemon_common::temp_dir();
    let base = dir.path().join("config.toml");
    rich().save(&base).unwrap();
    let set = ConfigSet::of(&base);
    let text = dictate_text::config::load(&base).unwrap();
    let mut actions = dictate_actions::config::Config::load(&base).unwrap();
    let palette = dictate_palette::config::Config::load(&base).unwrap();
    let diagnose = dictate_diagnose::config::Config::load(&base).unwrap();
    File::ALL.into_iter().for_each(|f| split(&set, f));
    // the old file is not read any more
    std::fs::remove_file(&base).unwrap();

    assert_eq!(dictate_text::config::load(&base).unwrap(), text);
    assert_eq!(dictate_palette::config::Config::load(&base).unwrap(), palette);
    assert_eq!(dictate_diagnose::config::Config::load(&base).unwrap(), diagnose);
    // decision D7: with a file of the palette, its two sources use the model of the text actions
    actions.palette.model = actions.actions.model.clone();
    assert_eq!(dictate_actions::config::Config::load(&base).unwrap(), actions);

    // dictation: everything but the sections of the tools, which it does not read
    let (got, d) = (Config::load(Some(&base)).unwrap(), Config::default());
    let mut want = rich();
    (want.palette, want.diagnose, want.features.actions) = (d.palette, d.diagnose, false);
    want.actions = dictate::config::ActionsCfg { terminal_classes: want.actions.terminal_classes, ..d.actions };
    assert_eq!(got, want);

    // no key path and no server in the file of a tool
    for f in [File::Text, File::Actions, File::Palette, File::Diagnose, File::Dictate] {
        let t = std::fs::read_to_string(set.path(f).unwrap()).unwrap();
        assert!(!t.contains("api_key_file") && !t.contains("keys/ai") && !t.contains("provider"), "{}", f.name());
    }
}

#[test]
fn a_tool_overrides_only_the_model() {
    let dir = daemon_common::temp_dir();
    let base = dir.path().join("config.toml");
    rich().save(&base).unwrap();
    let set = ConfigSet::of(&base);
    std::fs::write(set.path(File::Text).unwrap(), "schema_version = 2\n[ai]\nmodel = \"claude-opus-5-5\"\n").unwrap();
    let c = dictate_text::config::load(&base).unwrap();
    // the model of a mode is more specific than the override
    assert_eq!((c.model_for("clean"), c.model_for("to_de")), ("claude-opus-5-5", "claude-sonnet-5-5"));
    assert_eq!((c.provider.as_str(), c.api_key_file.as_str()), ("anthropic", "~/keys/ai"));
    assert_eq!(dictate_palette::config::Config::load(&base).unwrap().ai.model, "claude-haiku-5-5");
}

#[test]
fn dictation_writes_only_its_own_file() {
    let dir = daemon_common::temp_dir();
    let base = dir.path().join("config.toml");
    rich().save(&base).unwrap();
    let set = ConfigSet::of(&base);
    File::ALL.into_iter().for_each(|f| split(&set, f));
    let own = set.path(File::Dictate).unwrap();
    std::fs::write(&own, format!("# mine\n{}", std::fs::read_to_string(&own).unwrap())).unwrap();
    let before = files(dir.path());
    let mut c = Config::load(Some(&base)).unwrap();
    c.save(&base).unwrap();
    assert_eq!(files(dir.path()), before, "the same settings change no byte");
    c.threads = 5;
    c.actions.terminal_classes = vec!["kitty".into()];
    c.save(&base).unwrap();
    let mut after = files(dir.path());
    let text = after.insert("dictate.toml".into(), before["dictate.toml"].clone()).unwrap();
    assert_eq!(after, before, "another file changed");
    assert!(text.starts_with("# mine\n") && text.contains("threads = 5") && text.contains("schema_version = 2"), "{text}");
    assert_eq!(Config::load(Some(&base)).unwrap(), c);
    assert_eq!(dictate_actions::config::Config::load(&base).unwrap().actions.terminal_classes, ["kitty"]);
}

/// Only some new files exist (a user saved the window of one tool): the old file is still the file of dictation, and its
/// stale section stays as it is.
#[test]
fn the_old_file_keeps_the_sections_that_moved() {
    let dir = daemon_common::temp_dir();
    let base = dir.path().join("config.toml");
    let old = "threads = 3\n[features]\nactions = true # on\n[ai]\nprovider = \"anthropic\" # stale\n[actions]\nmax_chars = 500 # stale\nterminal_classes = [\"foot\"]\n";
    std::fs::write(&base, old).unwrap();
    let set = ConfigSet::of(&base);
    std::fs::write(set.path(File::Ai).unwrap(), "schema_version = 2\nprovider = \"openai\"\n[modes]\nmine = \"Do it.\"\n").unwrap();
    std::fs::write(set.path(File::Actions).unwrap(), "schema_version = 2\nmax_chars = 900\n").unwrap();
    let mut c = Config::load(Some(&base)).unwrap();
    assert_eq!((c.ai.provider.as_str(), c.actions.terminal_classes.as_slice()), ("openai", ["foot".to_string()].as_slice()));
    c.threads = 4;
    c.actions.terminal_classes.push("kitty".into());
    // a mode that only ai.toml knows
    c.profiles.push(dictate::config::ProfileCfg { name: "mail".into(), ai_mode: "mine".into(), ..Default::default() });
    c.save(&base).unwrap();
    let text = std::fs::read_to_string(&base).unwrap();
    for kept in
        ["threads = 4", "actions = true # on", "provider = \"anthropic\" # stale", "max_chars = 500 # stale", "terminal_classes = [\"foot\", \"kitty\"]"]
    {
        assert!(text.contains(kept), "{kept}: {text}");
    }
    assert!(!text.contains("openai") && !text.contains("Do it."), "{text}");
    assert_eq!(Config::load(Some(&base)).unwrap(), c);
}

/// The new files appear while the daemon runs: `reload` and `set_config` use them from then on, and a setting of a tool is
/// refused with the name of its file.
#[test]
fn a_running_daemon_follows_the_files_and_refuses_the_settings_of_a_tool() {
    let h = Harness::start_with_file(rich());
    let base = h.req(r#"{"cmd":"get_config"}"#)["path"].as_str().unwrap().to_string();
    let base = Path::new(&base);
    rich().save(base).unwrap();
    let set = ConfigSet::of(base);
    File::ALL.into_iter().for_each(|f| split(&set, f));
    assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
    let before = files(base.parent().unwrap());
    assert_eq!(h.req(r#"{"cmd":"set_config","config":{"threads":6}}"#)["ok"], true);
    let mut after = files(base.parent().unwrap());
    let own = after.insert("dictate.toml".into(), before["dictate.toml"].clone()).unwrap();
    assert!(own.contains("threads = 6"), "{own}");
    assert_eq!(after, before);

    let before = files(base.parent().unwrap());
    for (patch, field, file) in [
        (r#"{"ai":{"provider":"ollama"}}"#, "ai", "ai.toml"),
        (r#"{"actions":{"max_chars":700}}"#, "actions", "actions.toml"),
        (r#"{"features":{"actions":true}}"#, "actions", "actions.toml"),
        (r#"{"palette":{"project_depth":1}}"#, "palette", "palette.toml"),
        (r#"{"diagnose":{"rounds":5}}"#, "diagnose", "diagnose.toml"),
    ] {
        // the profile of the sample names a mode of ai.toml, which the first patch would drop
        let r = h.req(&format!(r#"{{"cmd":"set_config","config":{patch}}}"#).replace(r#""provider":"ollama""#, r#""provider":"ollama","modes":{"mine":"x"}"#));
        assert_eq!((r["ok"].as_bool(), r["field"].as_str()), (Some(false), Some(field)), "{patch}: {r}");
        assert!(r["error"].as_str().unwrap().contains(file), "{r}");
    }
    assert_eq!(files(base.parent().unwrap()), before);
}

/// The window of a tool changed `ai.toml` on its own: a mode that a profile still names is gone, and the text actions keep a
/// model that the new server does not offer. Dictation goes on, and other settings can still be saved.
#[test]
fn a_change_of_the_ai_file_never_blocks_dictation() {
    let mut c = Config::default();
    c.profiles.push(dictate::config::ProfileCfg { name: "mail".into(), ai_mode: "gone".into(), ..Default::default() });
    c.features.ai = true;
    c.features.actions = true;
    c.ai.modes.insert("gone".into(), "Do it.".into());
    c.actions.model = "qwen2.5:7b-instruct".into();
    let h = Harness::start_with_file(c.clone());
    let base = PathBuf::from(h.req(r#"{"cmd":"get_config"}"#)["path"].as_str().unwrap());
    c.save(&base).unwrap();
    std::fs::write(ConfigSet::of(&base).path(File::Ai).unwrap(), "schema_version = 2\npreset = \"anthropic\"\nprovider = \"anthropic\"\n").unwrap();

    let r = h.req(r#"{"cmd":"reload"}"#);
    assert_eq!(r["ok"], true, "{r}");
    let r = h.req(r#"{"cmd":"set_config","config":{"threads":7}}"#);
    assert_eq!(r["ok"], true, "{r}");
    let back = Config::load(Some(&base)).unwrap();
    assert_eq!((back.threads, back.profiles[0].ai_mode.as_str(), back.ai.provider.as_str()), (7, "gone", "anthropic"));

    // what is chosen anew is still checked
    let r = h.req(r#"{"cmd":"set_config","config":{"actions":{"model":"llama3.1:8b"}}}"#);
    assert_eq!((r["ok"].as_bool(), r["field"].as_str()), (Some(false), Some("actions.model")), "{r}");
    let r = h.req(r#"{"cmd":"set_config","config":{"profiles":[{"name":"mail","match_class":[],"ai_mode":"other"}]}}"#);
    assert_eq!((r["ok"].as_bool(), r["field"].as_str()), (Some(false), Some("profiles[0].ai_mode")), "{r}");
}

/// With the old file alone an unknown mode stays the error it always was.
#[test]
fn an_unknown_mode_in_the_old_file_is_still_an_error() {
    let dir = daemon_common::temp_dir();
    let base = dir.path().join("config.toml");
    std::fs::write(&base, "[[profiles]]\nname = \"mail\"\nai_mode = \"gone\"\n").unwrap();
    let e = format!("{:#}", Config::load(Some(&base)).unwrap_err());
    assert!(e.contains("profiles[0].ai_mode: unknown mode"), "{e}");
}

/// Somebody edits `dictate.toml` by hand and does not reload: the next `set_config` keeps the edit, also in the same section,
/// and the daemon takes it over.
#[test]
fn a_change_by_hand_survives_the_next_set_config() {
    let h = Harness::start_with_file(rich());
    let base = PathBuf::from(h.req(r#"{"cmd":"get_config"}"#)["path"].as_str().unwrap());
    rich().save(&base).unwrap();
    let set = ConfigSet::of(&base);
    File::ALL.into_iter().for_each(|f| split(&set, f));
    assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
    let own = set.path(File::Dictate).unwrap();
    let edit = |from: &str, to: &str| {
        let text = std::fs::read_to_string(&own).unwrap();
        assert!(text.contains(from), "{text}");
        std::fs::write(&own, text.replacen(from, to, 1)).unwrap();
    };
    let config = || h.req(r#"{"cmd":"get_config"}"#)["config"].clone();

    let mut typing = config()["typing"].clone();
    assert_eq!(typing["delay_ms"], 7);
    edit("delay_ms = 7", "delay = 9");
    // a mistake in the file: nothing is written, and the answer names the file, not a field that the user has just changed
    let r = h.req(r#"{"cmd":"set_config","config":{"threads":6}}"#);
    assert!(r["ok"] == false && r["field"].is_null() && r["error"].as_str().unwrap().contains("dictate.toml"), "{r}");
    edit("delay = 9", "delay_ms = 9 # by hand");
    typing["trailing_space"] = (!typing["trailing_space"].as_bool().unwrap()).into();
    let r = h.req(&serde_json::json!({"cmd": "set_config", "config": {"typing": typing, "threads": 6}}).to_string());
    assert_eq!(r["ok"], true, "{r}");
    let text = std::fs::read_to_string(&own).unwrap();
    assert!(text.contains("delay_ms = 9 # by hand") && text.contains("threads = 6"), "{text}");
    let now = config();
    assert_eq!((&now["typing"]["delay_ms"], &now["threads"], &now["typing"]["trailing_space"]), (&9.into(), &6.into(), &typing["trailing_space"]));
    assert_eq!(serde_json::to_value(Config::load(Some(&base)).unwrap()).unwrap()["typing"], now["typing"]);
}

/// A change by hand that `reload` has taken over stays when a window saves that still shows the older state: the window sends
/// the state it started from along with its settings.
#[test]
fn an_older_window_does_not_undo_a_change_by_hand() {
    let h = Harness::start_with_file(rich());
    let base = PathBuf::from(h.req(r#"{"cmd":"get_config"}"#)["path"].as_str().unwrap());
    rich().save(&base).unwrap();
    assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
    let shown = h.req(r#"{"cmd":"get_config"}"#)["config"].clone();
    let text = std::fs::read_to_string(&base).unwrap();
    std::fs::write(&base, text.replacen("delay_ms = 7", "delay_ms = 9", 1)).unwrap();
    assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
    let mut typing = shown["typing"].clone();
    typing["trailing_space"] = (!typing["trailing_space"].as_bool().unwrap()).into();
    let request = |base: serde_json::Value| serde_json::json!({"cmd": "set_config", "config": {"typing": typing}, "base": base}).to_string();
    let r = h.req(&request(serde_json::json!({"typing": shown["typing"]})));
    assert_eq!(r["ok"], true, "{r}");
    let now = h.req(r#"{"cmd":"get_config"}"#)["config"].clone();
    assert_eq!((&now["typing"]["delay_ms"], &now["typing"]["trailing_space"]), (&9.into(), &typing["trailing_space"]));
    assert_eq!(Config::load(Some(&base)).unwrap().typing.delay_ms, 9);
    // a request without the older state replaces the section, as before
    assert_eq!(h.req(&request(serde_json::Value::Null))["ok"], true);
    assert_eq!(h.req(r#"{"cmd":"get_config"}"#)["config"]["typing"], typing);
}

/// A lost `ai.toml` neither lets dictation write AI settings into the old file nor stops the saving of its own.
#[test]
fn dictation_saves_next_to_a_lost_ai_file() {
    let h = Harness::start_with_file(rich());
    let base = PathBuf::from(h.req(r#"{"cmd":"get_config"}"#)["path"].as_str().unwrap());
    rich().save(&base).unwrap();
    let set = ConfigSet::of(&base);
    set.update(File::Ai, |_| Ok(()), |_| Ok(())).unwrap();
    std::fs::remove_file(set.path(File::Ai).unwrap()).unwrap();
    let ai = |text: &str| toml::from_str::<toml::Table>(text).unwrap()["ai"].clone();
    let before = ai(&std::fs::read_to_string(&base).unwrap());
    for reload in [false, true] {
        if reload {
            assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
        }
        let r = h.req(&serde_json::json!({"cmd": "set_config", "config": {"threads": 6 + u32::from(reload)}}).to_string());
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(ai(&std::fs::read_to_string(&base).unwrap()), before, "the old section stays as it is");
        let r = h.req(r#"{"cmd":"set_config","config":{"ai":{"provider":"openai","model":"x"}}}"#);
        assert!(r["ok"] == false && r["error"].as_str().unwrap().contains("ai.toml is missing"), "{r}");
    }
}

/// Without `ai.toml` next to `dictate.toml` a change of the AI settings names the file they belong in, not the old one.
#[test]
fn a_refused_change_never_points_to_the_old_file() {
    let h = Harness::start_with_file(rich());
    let base = PathBuf::from(h.req(r#"{"cmd":"get_config"}"#)["path"].as_str().unwrap());
    rich().save(&base).unwrap();
    split(&ConfigSet::of(&base), File::Dictate);
    assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
    for (patch, file) in [(r#"{"palette":{"project_depth":1}}"#, "palette.toml"), (r#"{"diagnose":{"rounds":5}}"#, "diagnose.toml")] {
        let r = h.req(&format!(r#"{{"cmd":"set_config","config":{patch}}}"#));
        let e = r["error"].as_str().unwrap();
        assert!(e.contains(file) && e.contains("does not exist yet") && !e.contains("config.toml"), "{e}");
    }
    let mut ai = h.req(r#"{"cmd":"get_config"}"#)["config"]["ai"].clone();
    ai["timeout_ms"] = 4321.into();
    let r = h.req(&serde_json::json!({"cmd": "set_config", "config": {"ai": ai}}).to_string());
    assert!(r["error"].as_str().unwrap().contains("ai.toml"), "{r}");
}
