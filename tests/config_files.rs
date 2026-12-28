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

use daemon_common::{temp_dir, Harness, Sub, TempDir};
use dictate::config::Config;
use dictate::protocol::{Event, State};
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

/// The window of the text actions has saved `actions.toml`, and dictation has not been told. The settings window saves a switch of
/// dictation and the terminals: they are in the same sections as settings of the text actions, which it sends as it has read them.
#[test]
fn the_terminals_and_the_switches_are_saved_next_to_the_file_of_the_actions() {
    let h = Harness::start_with_file(rich());
    let base = PathBuf::from(h.req(r#"{"cmd":"get_config"}"#)["path"].as_str().unwrap());
    rich().save(&base).unwrap();
    assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
    let shown = h.req(r#"{"cmd":"get_config"}"#)["config"].clone();
    let own = "schema_version = 2\nenabled = false\nmax_chars = 900\n";
    std::fs::write(ConfigSet::of(&base).path(File::Actions).unwrap(), own).unwrap();
    let mut wanted = shown.clone();
    wanted["features"]["history"] = false.into();
    wanted["actions"]["terminal_classes"] = serde_json::json!(["kitty"]);
    let sections = |v: &serde_json::Value| serde_json::json!({"features": v["features"], "actions": v["actions"]});
    let r = h.req(&serde_json::json!({"cmd": "set_config", "config": sections(&wanted), "base": sections(&shown)}).to_string());
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(files(base.parent().unwrap())["actions.toml"], own);
    let actions = dictate_actions::config::Config::load(&base).unwrap();
    assert_eq!((actions.features.actions, actions.actions.max_chars, actions.actions.terminal_classes), (false, 900, vec!["kitty".to_string()]));
    // the section of the old file stays as it was
    let old: toml::Table = toml::from_str(&std::fs::read_to_string(&base).unwrap()).unwrap();
    assert_eq!((&old["features"]["actions"], &old["actions"]["max_chars"]), (&true.into(), &500.into()));
    assert_eq!(h.req(r#"{"cmd":"get_config"}"#)["config"]["features"]["history"], false);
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

/// A model of a tool that does not fit the server stops every change of the AI switch. The window of the tool writes a file and sends
/// `reload`: dictation then lets go of the old section.
#[test]
fn a_model_corrected_in_the_file_of_a_tool_counts_after_a_reload() {
    for (file, section, on) in
        [(File::Actions, "actions", ""), (File::Palette, "palette", "enabled = true\n"), (File::Diagnose, "diagnose", "enabled = true\n")]
    {
        let dir = daemon_common::temp_dir();
        let base = dir.path().join("config.toml");
        let old = format!("[ai]\npreset = \"anthropic\"\nprovider = \"anthropic\"\n[{section}]\n{on}model = \"llama3\"\n");
        std::fs::write(&base, old).unwrap();
        let h = Harness::start_at(&base);
        h.wait_state("idle");
        let save = || h.req(r#"{"cmd":"set_config","config":{"features":{"ai":true}}}"#);
        let r = save();
        assert!(r["ok"] == false && r["error"].as_str().unwrap().contains(&format!("{section}.model")), "{section}: {r}");
        let set = ConfigSet::of(&base);
        std::fs::write(set.path(file).unwrap(), format!("schema_version = 2\n{on}[ai]\nmodel = \"claude-sonnet-5-5\"\n")).unwrap();
        assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true, "{section}");
        let r = save();
        assert_eq!(r["ok"], true, "{section}: {r}");
    }
}

/// `rich()` in a directory of its own, with an `ai.toml` that was written once and is gone.
fn lost_ai() -> (TempDir, PathBuf, ConfigSet) {
    let dir = temp_dir();
    let base = dir.join("cfg/config.toml");
    rich().save(&base).unwrap();
    let set = ConfigSet::of(&base);
    set.update(File::Ai, |_| Ok(()), |_| Ok(())).unwrap();
    std::fs::remove_file(set.path(File::Ai).unwrap()).unwrap();
    (dir, base, set)
}

/// The notices of one dictation into an app without a profile; the text comes in any case.
fn notices(h: &Harness, s: &mut Sub) -> Vec<String> {
    *h.ctl.finish_text.lock().unwrap() = Some("hello world".into());
    assert_eq!(h.req(r#"{"cmd":"start","app":"no-profile"}"#)["ok"], true);
    h.cmd("stop");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    s.until_state(State::Idle);
    assert!(matches!(ev.last(), Some(Event::Final { text, .. }) if text.starts_with("hello world")), "{ev:?}");
    ev.into_iter().filter_map(|e| if let Event::Error { msg, .. } = e { Some(msg) } else { None }).collect()
}

#[test]
fn a_broken_ai_file_leaves_local_dictation_available() {
    let (_dir, base, set) = lost_ai();
    let path = set.path(File::Ai).unwrap();
    for body in ["PRIVATE = =", "schema_version = 3", "schema_version = 2\ntimeout_ms = \"PRIVATE\"", "schema_version = 2\ntimeout_ms = 5"] {
        std::fs::write(&path, body).unwrap();
        assert!(dictate_text::config::load(&base).is_err());
        assert!(dictate::config::migrate::Plan::new(&base).is_err());
        let cfg = Config::load(Some(&base)).unwrap();
        assert!(cfg.ai.default_mode.is_empty() && cfg.ai.api_key_file.is_empty());
        assert_eq!(cfg.profiles[0].ai_mode, "mine");
        let h = Harness::start_at(&base);
        h.wait_state("idle");
        let mut s = h.subscribe();
        s.until_state(State::Idle);
        let first = notices(&h, &mut s);
        assert_eq!(first.len(), 1);
        assert!(first[0].contains("ai.toml") && !first[0].contains("PRIVATE"));
        assert_eq!(h.req(r#"{"cmd":"set_config","config":{"threads":2}}"#)["ok"], true);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
        std::fs::write(&path, "schema_version = 2\ntimeout_ms = 4321\n").unwrap();
        let reply = h.req(r#"{"cmd":"reload"}"#);
        assert!(reply["ok"] == true && reply.get("ai_off").is_none());
        assert_eq!(h.req(r#"{"cmd":"get_config"}"#)["config"]["ai"]["timeout_ms"], 4321);
        std::fs::write(&path, body).unwrap();
        assert!(h.req(r#"{"cmd":"reload"}"#)["ai_off"].is_string());
    }
    std::fs::write(set.path(File::Dictate).unwrap(), "schema_version = 2\nthreads = 999\n").unwrap();
    assert!(Config::load(Some(&base)).is_err());
}

/// A lost `ai.toml` takes the default mode with it, so a dictation would not even ask for the correction. The daemon says why
/// when it loads the settings and with the first dictation, after a `reload` as after a restart.
#[test]
fn the_reason_why_ai_is_off_survives_a_reload_and_a_restart() {
    let (_dir, base, set) = lost_ai();
    let says_why = |m: &str| assert!(m.contains("ai.toml is missing") && m.contains("ai.toml.lock"), "{m}");
    for restart in [false, true] {
        let h = if restart {
            Harness::start_at(&base)
        } else {
            // it knew the file, and reads the settings again
            set.update(File::Ai, |_| Ok(()), |_| Ok(())).unwrap();
            let h = Harness::start_at(&base);
            assert!(h.req(r#"{"cmd":"get_config"}"#).get("ai_off").is_none());
            std::fs::remove_file(set.path(File::Ai).unwrap()).unwrap();
            h
        };
        h.wait_state("idle");
        let mut s = h.subscribe();
        s.until_state(State::Idle);
        if !restart {
            let r = h.req(r#"{"cmd":"reload"}"#);
            assert_eq!(r["ok"], true, "{r}");
            says_why(r["ai_off"].as_str().unwrap());
            let ev = s.until(|e| matches!(e, Event::Error { .. }));
            let Some(Event::Error { msg, .. }) = ev.last() else { panic!("{ev:?}") };
            says_why(msg);
        }
        let first = notices(&h, &mut s);
        assert_eq!(first.len(), 1, "restart {restart}: {first:?}");
        says_why(&first[0]);
        assert_eq!(notices(&h, &mut s), [""; 0], "once is enough");
        // the window can show it, also after it has saved something else
        for _ in 0..2 {
            says_why(h.req(r#"{"cmd":"get_config"}"#)["ai_off"].as_str().unwrap());
            assert_eq!(h.req(r#"{"cmd":"set_config","config":{"threads":2}}"#)["ok"], true);
        }
        assert_eq!(notices(&h, &mut s), [""; 0]);
    }
    // without AI nobody has to hear about it
    let mut c = Config::load(Some(&base)).unwrap();
    c.features.ai = false;
    c.save(&base).unwrap();
    let h = Harness::start_at(&base);
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
    assert_eq!(notices(&h, &mut s), [""; 0]);
    // both ways out that the message names: the file is back, or the old section applies again
    std::fs::write(set.path(File::Ai).unwrap(), "schema_version = 2\ntimeout_ms = 4321\n").unwrap();
    assert!(h.req(r#"{"cmd":"reload"}"#).get("ai_off").is_none());
    let ai = |h: &Harness| h.req(r#"{"cmd":"get_config"}"#)["config"]["ai"].clone();
    assert_eq!(ai(&h)["timeout_ms"], 4321);
    std::fs::remove_file(set.path(File::Ai).unwrap()).unwrap();
    assert!(h.req(r#"{"cmd":"reload"}"#).get("ai_off").is_some());
    std::fs::remove_file(base.with_file_name("ai.toml.lock")).unwrap();
    assert!(h.req(r#"{"cmd":"reload"}"#).get("ai_off").is_none());
    assert_eq!(ai(&h)["default_mode"], "mine");
}

/// `config.toml` alone, changed by hand while the daemon runs, without a `reload`: a mistake in it is never saved over, and a
/// change that is right stays and takes effect with the save.
#[test]
fn a_running_daemon_saves_over_no_mistake_and_no_change_by_hand() {
    let dir = temp_dir();
    let base = dir.join("cfg/config.toml");
    rich().save(&base).unwrap();
    let h = Harness::start_at(&base);
    let good = std::fs::read_to_string(&base).unwrap();
    let before = h.req(r#"{"cmd":"get_config"}"#)["config"].clone();
    let save = || h.req(r#"{"cmd":"set_config","config":{"max_gain_db":7}}"#);
    for (from, to) in
        [("threads = 3", "# mine\nthread = 3"), ("threads = 3", "threads = 999"), ("delay_ms = 7", "delay_ms = \"7\""), ("language = \"en\"", "language = = 1")]
    {
        let broken = good.replacen(from, to, 1);
        assert_ne!(broken, good);
        std::fs::write(&base, &broken).unwrap();
        let r = save();
        assert!(r["ok"] == false && r["error"].as_str().unwrap().contains("config.toml"), "{to}: {r}");
        assert!(r.get("field").is_none(), "the mistake is in no field of the window: {r}");
        assert_eq!(std::fs::read_to_string(&base).unwrap(), broken, "{to}");
        assert_eq!(h.req(r#"{"cmd":"get_config"}"#)["config"], before);
    }
    std::fs::write(&base, good.replacen("delay_ms = 7", "# slower\ndelay_ms = 9", 1)).unwrap();
    assert_eq!(save()["ok"], true);
    let now = h.req(r#"{"cmd":"get_config"}"#)["config"].clone();
    assert_eq!((&now["typing"]["delay_ms"], &now["max_gain_db"], &now["threads"]), (&9.into(), &7.into(), &3.into()));
    assert!(std::fs::read_to_string(&base).unwrap().contains("# slower\ndelay_ms = 9"));
    // gone: the settings in effect are the only copy, so all of them are written
    std::fs::remove_file(&base).unwrap();
    assert_eq!(h.req(r#"{"cmd":"set_config","config":{"max_gain_db":8}}"#)["ok"], true);
    let c = Config::load(Some(&base)).unwrap();
    assert_eq!((c.typing.delay_ms, c.max_gain_db, c.threads, c.profiles.len()), (9, 8, 3, 1));
}

/// Entries added to lists by hand, without a `reload`, stay when a program changes the same list: both changes are in the file
/// and take effect. What cannot go together changes nothing and is reported with its field; after a `reload` it is saved.
#[test]
fn a_list_changed_by_hand_is_never_replaced() {
    for own_file in [false, true] {
        let dir = temp_dir();
        let base = dir.join("cfg/config.toml");
        let mut c = rich();
        c.vocabulary.terms = vec!["Alpha".into(), "Beta".into()];
        c.save(&base).unwrap();
        let set = ConfigSet::of(&base);
        if own_file {
            split(&set, File::Dictate);
        }
        let h = Harness::start_at(&base);
        let path = set.dictation_file();
        let read = || std::fs::read_to_string(&path).unwrap();
        let config = || h.req(r#"{"cmd":"get_config"}"#)["config"].clone();
        let save = |section: &str, value: &serde_json::Value| h.req(&serde_json::json!({"cmd": "set_config", "config": {section: value}}).to_string());
        let by_hand = |change: &dyn Fn(&mut toml::Table)| {
            let mut doc: toml::Table = read().parse().unwrap();
            change(&mut doc);
            std::fs::write(&path, doc.to_string()).unwrap();
        };

        let mut vocabulary = config()["vocabulary"].clone();
        by_hand(&|doc| {
            doc["vocabulary"]["terms"] = vec!["Beta", "Hand"].into();
            doc["vocabulary"]["replacements"].as_table_mut().unwrap().insert("by hand".into(), "by-hand".into());
        });
        vocabulary["terms"] = serde_json::json!(["Alpha", "Beta", "Window"]);
        vocabulary["replacements"]["window"] = "Window".into();
        let r = save("vocabulary", &vocabulary);
        assert_eq!(r["ok"], true, "{r}");
        let saved = Config::load(Some(&base)).unwrap().vocabulary;
        assert_eq!(saved.terms, ["Beta", "Hand", "Window"], "{own_file}");
        assert_eq!(saved.replacements.keys().collect::<Vec<_>>(), ["by hand", "post gress", "window"]);
        assert_eq!(config()["vocabulary"], serde_json::to_value(&saved).unwrap(), "both take effect");

        // the same profile changed on both sides, and one number: no way to keep both
        let before = config();
        let mut profiles = before["profiles"].clone();
        profiles[0]["name"] = "window".into();
        by_hand(&|doc| {
            doc["profiles"][0]["name"] = "hand".into();
            doc["threads"] = 5.into();
        });
        let text = read();
        for (field, value) in [("profiles", profiles), ("threads", 6.into())] {
            let r = save(field, &value);
            assert_eq!((r["ok"].as_bool(), r["field"].as_str()), (Some(false), Some(field)), "{r}");
            let e = r["error"].as_str().unwrap();
            assert!(e.contains(path.file_name().unwrap().to_str().unwrap()) && !e.contains("hand") && !e.contains("window"), "{e}");
            assert_eq!(read(), text, "nothing is written");
            assert_eq!(config(), before, "nothing takes effect");
        }
        assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
        assert_eq!(save("threads", &6.into())["ok"], true);
        let c = Config::load(Some(&base)).unwrap();
        assert_eq!((c.threads, c.profiles[0].name.as_str()), (6, "hand"));
    }
}

/// The request of a window that still shows `shown` for the sections in `wanted`.
fn older_window(h: &Harness, shown: &serde_json::Value, wanted: serde_json::Value) -> serde_json::Value {
    let base: serde_json::Map<_, _> = wanted.as_object().unwrap().keys().map(|k| (k.clone(), shown[k].clone())).collect();
    h.req(&serde_json::json!({"cmd": "set_config", "config": wanted, "base": base}).to_string())
}

/// The daemon has taken over a change by hand (`reload`, the same after the window of the AI settings has saved, or a restart), and a
/// window that still shows the older state saves. The entries of a set go together; a number or a profile that both have
/// changed is refused, however often the window asks.
#[test]
fn an_older_window_replaces_nothing_after_a_reload() {
    for way in ["reload", "ai window", "restart"] {
        let dir = temp_dir();
        let base = dir.join("cfg/config.toml");
        let mut c = rich();
        (c.vocabulary.terms, c.blocklist) = (vec!["Alpha".into(), "Beta".into()], vec!["old".into()]);
        c.save(&base).unwrap();
        let set = ConfigSet::of(&base);
        if way == "ai window" {
            File::ALL.into_iter().for_each(|f| split(&set, f));
        }
        let mut h = Harness::start_at(&base);
        let shown = h.req(r#"{"cmd":"get_config"}"#)["config"].clone();

        let path = set.dictation_file();
        let read = || std::fs::read_to_string(&path).unwrap();
        let mut doc: toml::Table = read().parse().unwrap();
        doc["threads"] = 5.into();
        doc["typing"]["delay_ms"] = 9.into();
        doc["blocklist"] = vec!["old", "hand"].into();
        doc["vocabulary"]["terms"] = vec!["Beta", "Hand"].into();
        doc["profiles"][0]["name"] = "hand".into();
        std::fs::write(&path, doc.to_string()).unwrap();
        if way == "ai window" {
            let ai = set.path(File::Ai).unwrap();
            let text = std::fs::read_to_string(&ai).unwrap();
            assert!(text.contains("timeout_ms = 9000"), "{text}");
            std::fs::write(&ai, text.replacen("timeout_ms = 9000", "timeout_ms = 8000", 1)).unwrap();
        }
        if way == "restart" {
            drop(h);
            h = Harness::start_at(&base);
        } else {
            assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
        }
        let now = h.req(r#"{"cmd":"get_config"}"#)["config"].clone();
        assert_eq!(now["ai"]["timeout_ms"], if way == "ai window" { 8000 } else { 9000 });

        let text = read();
        let (mut typing, mut profiles) = (shown["typing"].clone(), shown["profiles"].clone());
        typing["delay_ms"] = 8.into();
        profiles.as_array_mut().unwrap().push(serde_json::json!({"name": "window"}));
        for (section, field, value) in [("threads", "threads", 6.into()), ("typing", "typing.delay_ms", typing), ("profiles", "profiles", profiles)] {
            for _ in 0..2 {
                let r = older_window(&h, &shown, serde_json::json!({section: value}));
                assert_eq!((r["ok"].as_bool(), r["field"].as_str()), (Some(false), Some(field)), "{way}: {r}");
                let e = r["error"].as_str().unwrap();
                assert!(
                    e.contains("press Revert") && !e.contains("in effect now") && !e.contains("estart") && !e.contains("hand") && !e.contains("window"),
                    "{e}"
                );
                assert_eq!(read(), text, "nothing is written");
                assert_eq!(h.req(r#"{"cmd":"get_config"}"#)["config"], now, "nothing takes effect");
            }
        }

        let (mut vocabulary, mut typing) = (shown["vocabulary"].clone(), shown["typing"].clone());
        vocabulary["terms"] = serde_json::json!(["Alpha", "Beta", "Window"]);
        typing["trailing_space"] = (!typing["trailing_space"].as_bool().unwrap()).into();
        let r = older_window(&h, &shown, serde_json::json!({"vocabulary": vocabulary, "blocklist": ["window"], "typing": typing}));
        assert_eq!(r["ok"], true, "{way}: {r}");
        let c = Config::load(Some(&base)).unwrap();
        assert_eq!((c.vocabulary.terms, c.blocklist), (vec!["Beta".into(), "Hand".into(), "Window".into()], vec!["hand".into(), "window".into()]), "{way}");
        assert_eq!((c.threads, c.typing.delay_ms, c.profiles[0].name.as_str()), (5, 9, "hand"), "{way}");
        assert_eq!(serde_json::json!(c.typing.trailing_space), typing["trailing_space"], "{way}");
    }
}

/// The file has changed and nobody has told dictation. What the message of the refused save says works: Revert reads the new
/// state, the change goes through there, and the one made by hand stays. Without Revert the save is refused again.
#[test]
fn the_advice_of_a_refused_save_loses_nothing() {
    let dir = temp_dir();
    let base = dir.join("cfg/config.toml");
    rich().save(&base).unwrap();
    let h = Harness::start_at(&base);
    let config = || h.req(r#"{"cmd":"get_config"}"#)["config"].clone();
    let shown = config();
    let mut doc: toml::Table = std::fs::read_to_string(&base).unwrap().parse().unwrap();
    doc["profiles"].as_array_mut().unwrap().push(toml::Table::from_iter([("name".to_string(), "hand".into())]).into());
    std::fs::write(&base, doc.to_string()).unwrap();
    let with_mine = |shown: &serde_json::Value| {
        let mut profiles = shown["profiles"].clone();
        profiles.as_array_mut().unwrap().push(serde_json::json!({"name": "window"}));
        serde_json::json!({ "profiles": profiles })
    };
    // the first refusal has read the file, and says so
    for read in [true, false] {
        let r = older_window(&h, &shown, with_mine(&shown));
        let e = r["error"].as_str().unwrap();
        assert!(r["ok"] == false && r["field"] == "profiles" && e.contains("press Revert") && e.contains("not saved yet"), "{r}");
        assert_eq!(e.contains("The file is in effect now."), read, "{e}");
    }
    let shown = config();
    assert_eq!(shown["profiles"][1]["name"], "hand");
    assert_eq!(older_window(&h, &shown, with_mine(&shown))["ok"], true);
    let names: Vec<String> = Config::load(Some(&base)).unwrap().profiles.into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["mail", "hand", "window"]);
}

/// The same in the middle of a dictation: the file waits for its end, and the message says so. Revert shows the new state already.
#[test]
fn a_save_refused_during_a_dictation_says_when_the_file_takes_effect() {
    let dir = temp_dir();
    let base = dir.join("cfg/config.toml");
    rich().save(&base).unwrap();
    let h = Harness::start_at(&base);
    h.wait_state("idle");
    let shown = h.req(r#"{"cmd":"get_config"}"#)["config"].clone();
    h.cmd("start");
    h.wait_state("listening");
    let mut doc: toml::Table = std::fs::read_to_string(&base).unwrap().parse().unwrap();
    doc["threads"] = 5.into();
    std::fs::write(&base, doc.to_string()).unwrap();
    let r = older_window(&h, &shown, serde_json::json!({"threads": 6}));
    let e = r["error"].as_str().unwrap();
    assert!(r["ok"] == false && r["field"] == "threads" && e.contains("press Revert"), "{r}");
    assert!(e.contains("The file takes effect after this dictation.") && !e.contains("in effect now"), "{e}");
    assert_eq!(h.req(r#"{"cmd":"get_config"}"#)["config"]["threads"], 5);
    h.cmd("stop");
    h.wait_state("idle");
}

/// A file with an AI server that has no default model, and without a model: everything else can be saved, AI can be switched off,
/// and a change of the AI settings still asks for the model.
#[test]
fn a_missing_model_blocks_only_the_ai_settings() {
    let dir = temp_dir();
    let base = dir.join("cfg/config.toml");
    std::fs::create_dir_all(base.parent().unwrap()).unwrap();
    std::fs::write(&base, "[features]\nai = true\n[ai]\nprovider = \"openai\"\n").unwrap();
    let h = Harness::start_at(&base);
    let r = h.req(r#"{"cmd":"set_config","config":{"max_gain_db":8}}"#);
    assert_eq!(r["ok"], true, "{r}");
    let config = h.req(r#"{"cmd":"get_config"}"#)["config"].clone();
    let save = |section: &str, value: &serde_json::Value| h.req(&serde_json::json!({"cmd": "set_config", "config": {section: value}}).to_string());
    let (mut ai, mut features) = (config["ai"].clone(), config["features"].clone());
    ai["timeout_ms"] = 9000.into();
    features["actions"] = true.into();
    for (section, value) in [("ai", &ai), ("features", &features)] {
        let r = save(section, value);
        assert!(r["ok"] == false && r["field"] == "ai.model", "{section}: {r}");
    }
    (features["ai"], features["actions"]) = (false.into(), false.into());
    assert_eq!(save("features", &features)["ok"], true);
    features["ai"] = true.into();
    assert_eq!(save("features", &features)["field"], "ai.model", "switching it on again asks for the model");
    let c = Config::load(Some(&base)).unwrap();
    assert_eq!((c.max_gain_db, c.features.ai), (8, false));
}

/// An address with a query, saved by an older version, stops nobody from changing something else.
#[test]
fn an_old_address_with_a_query_blocks_only_itself() {
    let dir = temp_dir();
    let base = dir.join("cfg/config.toml");
    std::fs::create_dir_all(base.parent().unwrap()).unwrap();
    std::fs::write(&base, "[features]\nai = true\n[ai]\nprovider = \"openai\"\nmodel = \"m\"\nendpoint = \"https://llm.example/v1?key=PRIVATE\"\n").unwrap();
    let h = Harness::start_at(&base);
    let r = h.req(r#"{"cmd":"set_config","config":{"max_gain_db":8}}"#);
    assert_eq!(r["ok"], true, "{r}");
    let mut ai = h.req(r#"{"cmd":"get_config"}"#)["config"]["ai"].clone();
    ai["endpoint"] = "https://llm.example/v2?key=PRIVATE".into();
    let r = h.req(&serde_json::json!({"cmd": "set_config", "config": {"ai": ai}}).to_string());
    assert!(r["ok"] == false && r["field"] == "ai.endpoint" && !r["error"].as_str().unwrap().contains("PRIVATE"), "{r}");
    let c = Config::load(Some(&base)).unwrap();
    assert_eq!((c.max_gain_db, c.ai.endpoint.as_str()), (8, "https://llm.example/v1?key=PRIVATE"));
}

/// The same for a key in the place of a model, wherever a model can stand: an old one stops nothing else, a new one is refused.
#[test]
fn an_old_key_in_the_place_of_a_model_blocks_only_itself() {
    let (old, new) = (concat!("sk", "-ant-PRIVATE-0123456789abcdef"), concat!("sk", "-ant-PRIVATE-fedcba9876543210"));
    let dir = temp_dir();
    let base = dir.join("cfg/config.toml");
    std::fs::create_dir_all(base.parent().unwrap()).unwrap();
    let text = format!(
        "[features]\nai = true\nactions = true\n[ai]\nprovider = \"openai\"\nmodel = \"{old}\"\nendpoint = \"https://llm.example/v1\"\n\
         [ai.mode_models]\nclean = \"{old}\"\n[actions]\nmodel = \"{old}\"\n[palette]\nenabled = true\nmodel = \"{old}\"\n[diagnose]\nenabled = true\nmodel = \"{old}\"\n"
    );
    std::fs::write(&base, text).unwrap();
    let h = Harness::start_at(&base);
    let r = h.req(r#"{"cmd":"set_config","config":{"max_gain_db":8}}"#);
    assert_eq!(r["ok"], true, "{r}");
    let config = h.req(r#"{"cmd":"get_config"}"#)["config"].clone();
    for (section, field) in
        [("ai", "ai.model"), ("ai", "ai.mode_models.clean"), ("actions", "actions.model"), ("palette", "palette.model"), ("diagnose", "diagnose.model")]
    {
        let mut changed = config[section].clone();
        match field {
            "ai.mode_models.clean" => changed["mode_models"]["clean"] = new.into(),
            _ => changed["model"] = new.into(),
        }
        let r = h.req(&serde_json::json!({"cmd": "set_config", "config": {section: changed}}).to_string());
        let e = r["error"].as_str().unwrap_or_default();
        assert!(r["ok"] == false && r["field"] == field && e.contains("looks like an API key") && !e.contains("PRIVATE"), "{field}: {r}");
    }
    let c = Config::load(Some(&base)).unwrap();
    assert_eq!((c.max_gain_db, c.ai.model.as_str(), c.actions.model.as_str()), (8, old, old));
}

/// The old `config.toml` is no substitute for a `dictate.toml` that the running daemon had read and that is gone.
#[test]
fn a_running_daemon_does_not_fall_back_from_a_vanished_dictate_file() {
    let dir = temp_dir();
    let base = dir.join("cfg/config.toml");
    rich().save(&base).unwrap();
    let old = std::fs::read_to_string(&base).unwrap();
    let set = ConfigSet::of(&base);
    let own = set.path(File::Dictate).unwrap();
    let h = Harness::start_at(&base);
    let set_threads = |n: u32| h.req(&serde_json::json!({"cmd": "set_config", "config": {"threads": n}}).to_string());
    let threads = || h.req(r#"{"cmd":"get_config"}"#)["config"]["threads"].clone();
    // the file came while the daemon ran, and the daemon has read it with a save or with a reload
    for reload in [false, true] {
        split(&set, File::Dictate);
        if reload {
            assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
        } else {
            assert_eq!(set_threads(5)["ok"], true);
        }
        let before = threads();
        let text = std::fs::read_to_string(&own).unwrap();
        std::fs::remove_file(&own).unwrap();
        for r in [set_threads(6), h.req(r#"{"cmd":"reload"}"#)] {
            let e = r["error"].as_str().unwrap_or_else(|| panic!("reload {reload}: {r}"));
            assert!(r["ok"] == false && e.contains("dictate.toml is gone"), "{e}");
        }
        assert!(!own.exists() && std::fs::read_to_string(&base).unwrap() == old, "nothing is written");
        assert_eq!(threads(), before);
        // both ways out that the message names
        std::fs::write(&own, text).unwrap();
        assert_eq!(set_threads(6)["ok"], true);
        assert_eq!(threads(), 6);
        assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
        std::fs::remove_file(&own).unwrap();
        // neither does the next start take the old values without a word, until the user deletes the lock file as well
        let e = format!("{:#}", Config::load(Some(&base)).unwrap_err());
        let said = h.req(r#"{"cmd":"reload"}"#)["error"].as_str().unwrap().to_string();
        assert!([&e, &said].iter().all(|m| m.contains("dictate.toml.lock too")), "{e} / {said}");
        std::fs::remove_file(own.with_file_name("dictate.toml.lock")).unwrap();
        drop(Harness::start_at(&base));
        assert_eq!(Config::load(Some(&base)).unwrap().threads, 3);
    }
}

/// `config.toml` alone is gone while the daemon runs, or a link that leads nowhere: a `reload`, which the window of a tool sends
/// after every save, does not take the defaults over without a word. A save writes the settings in effect.
#[test]
fn a_reload_without_the_file_does_not_take_the_defaults() {
    let dir = temp_dir();
    let base = dir.join("cfg/config.toml");
    rich().save(&base).unwrap();
    let h = Harness::start_at(&base);
    let config = || h.req(r#"{"cmd":"get_config"}"#)["config"].clone();
    let before = config();
    for link in [false, true] {
        std::fs::remove_file(&base).unwrap();
        if link {
            std::os::unix::fs::symlink(dir.join("nowhere"), &base).unwrap();
        }
        let r = h.req(r#"{"cmd":"reload"}"#);
        assert!(r["ok"] == false && r["error"].as_str().unwrap().contains("config.toml is gone"), "link {link}: {r}");
        assert_eq!(config(), before);
        if link {
            std::fs::remove_file(&base).unwrap();
        }
        assert_eq!(h.req(r#"{"cmd":"set_config","config":{"threads":3}}"#)["ok"], true);
        assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
        assert_eq!(config(), before);
    }
    // new files in its place are no loss
    for file in [File::Dictate, File::Ai] {
        split(&ConfigSet::of(&base), file);
    }
    std::fs::remove_file(&base).unwrap();
    let r = h.req(r#"{"cmd":"reload"}"#);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(config()["threads"], 3);
    // and a daemon that started without any file has lost none
    let none = dir.join("none/config.toml");
    std::fs::create_dir_all(none.parent().unwrap()).unwrap();
    std::fs::write(&none, "").unwrap();
    let h = {
        let cfg = Config::load(Some(&none)).unwrap();
        std::fs::remove_file(&none).unwrap();
        let ctl = daemon_common::Ctl { config_path: std::sync::Mutex::new(Some(none.clone())), ..Default::default() };
        Harness::start_with_file_ctl(cfg, std::sync::Arc::new(ctl))
    };
    assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
}

/// A safeguard that the user has made stronger never falls back to the weaker value of the old file: the tool refuses instead, and
/// what another program reads of it counts as off.
#[test]
fn a_lost_file_of_a_tool_never_weakens_a_safeguard() {
    let dir = daemon_common::temp_dir();
    let base = dir.path().join("config.toml");
    let old = "[features]\nactions = true\n[actions]\nsecrets = \"local_only\"\n[palette]\nenabled = true\n[diagnose]\nenabled = true\npseudonymize = false\n";
    std::fs::write(&base, old).unwrap();
    let set = ConfigSet::of(&base);
    let h = Harness::start_at(&base);
    h.wait_state("idle");
    let write = |file: File, line: &str| {
        set.update(
            file,
            |doc| {
                for key in ["enabled", "secrets", "pseudonymize"] {
                    doc.remove(key);
                }
                *doc = format!("{line}\n{doc}").parse().map_err(|_| "no TOML")?;
                Ok(())
            },
            |_| Ok(()),
        )
        .unwrap();
        std::fs::remove_file(set.path(file).unwrap()).unwrap();
    };
    let actions = || dictate_actions::config::Config::load(&base);
    let palette = || dictate_palette::config::Config::load(&base);
    let diagnose = || dictate_diagnose::config::Config::load(&base);
    assert!(actions().unwrap().palette.enabled && palette().unwrap().diagnose.enabled && !diagnose().unwrap().diagnose.pseudonymize);

    write(File::Diagnose, "enabled = false\npseudonymize = true");
    assert!(diagnose().unwrap_err().contains("diagnose.toml is missing"));
    assert!(!palette().unwrap().diagnose.enabled);
    write(File::Palette, "enabled = false");
    assert!(palette().unwrap_err().contains("palette.toml is missing"));
    assert!(!actions().unwrap().palette.enabled, "the clipboard and the questions of the palette");
    write(File::Actions, "secrets = \"block\"");
    assert!(actions().unwrap_err().contains("actions.toml is missing"));

    // dictation goes on, writes none of it and names the file
    assert_eq!(h.req(r#"{"cmd":"reload"}"#)["ok"], true);
    assert_eq!(h.req(r#"{"cmd":"set_config","config":{"threads":2,"actions":{"terminal_classes":["foot"]}}}"#)["ok"], true);
    for (config, name) in [
        (r#"{"palette":{"enabled":true,"project_depth":3}}"#, "palette.toml"),
        (r#"{"features":{"actions":true}}"#, "actions.toml"),
        (r#"{"diagnose":{"enabled":true}}"#, "diagnose.toml"),
    ] {
        let r = h.req(&format!(r#"{{"cmd":"set_config","config":{config}}}"#));
        assert!(r["error"].as_str().is_some_and(|e| e.contains(&format!("{name} is missing"))), "{r}");
    }
    let text = std::fs::read_to_string(&base).unwrap();
    assert!(text.contains("secrets = \"local_only\"") && text.contains("pseudonymize = false") && text.contains("actions = true"), "{text}");
    assert!(text.contains("terminal_classes = [\"foot\"]"), "the list belongs to dictation: {text}");
}
