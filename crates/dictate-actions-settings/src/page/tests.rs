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

use super::*;
use crate::TOOL;
use dictate_tool_window::testing::Window;
use serde_json::json;
use test_dir::TestDir;

const OLD: &str = "# mine\nlanguage = \"it\"\n[features]\nactions = true\nhistory = true\n[ai]\nmodel = \"m-ai\"\n[actions]\nmodel = \"m-own\"\n\
    max_chars = 500\nterminal_classes = [\"foot\"]\n[actions.prompts]\nexplain = \"Short.\"\n";

fn window(name: &str, old: &str) -> (TestDir, Window) {
    let dir = TestDir::new(&format!("actions-settings-{name}"));
    std::fs::write(dir.join("config.toml"), old).unwrap();
    let w = Window::open(TOOL, &dir.join("config.toml"));
    (dir, w)
}

fn text(dir: &TestDir) -> String {
    std::fs::read_to_string(dir.join("actions.toml")).unwrap()
}

/// The first save of somebody who has only the old file: everything that was set there comes along, the old file stays as it is,
/// and `dictate-actions` reads what the window shows. The terminals stay a setting of dictation.
#[test]
fn the_first_save_takes_the_old_settings_along() {
    let (dir, mut w) = window("first", OLD);
    assert!(!w.dirty() && !dir.join("actions.toml").exists());
    w.set("max_chars", json!(900));
    assert_eq!(w.save(), Ok(vec!["actions.toml"]));
    assert_eq!(std::fs::read_to_string(dir.join("config.toml")).unwrap(), OLD);
    let text = text(&dir);
    assert!(!text.contains("terminal") && !text.contains("history") && !text.contains("m-ai"), "{text}");
    let c = Config::load(&dir.join("config.toml")).unwrap();
    assert!(c.features.actions);
    assert_eq!((c.actions.max_chars, c.actions.model.as_str(), c.actions.prompts["explain"].as_str()), (900, "m-own", "Short."));
    assert_eq!((c.actions.terminal_classes.as_slice(), c.language.as_str()), (["foot".to_string()].as_slice(), "it"));
    assert!(!w.dirty());
}

/// Every setting reads back as it was entered; the file holds no default that nobody chose and no built-in prompt.
#[test]
fn the_file_holds_what_differs() {
    let (dir, mut w) = window("differs", "");
    let new = [
        ("enabled", json!(true)),
        ("timeout_ms", json!(5000)),
        ("secrets", json!("block")),
        ("language", json!("en")),
        ("include_ai_modes", json!(false)),
        ("prompts.translate", json!("Two\nlines.")),
    ];
    for (key, v) in &new {
        w.set(key, v.clone());
    }
    assert!(w.save().is_ok());
    let said = text(&dir);
    assert!(!said.contains("max_chars") && !said.contains("explain") && !said.contains("model"), "{said}");
    let read = Actions::default().read(&ConfigSet::of(&dir.join("config.toml")), None).unwrap();
    for (key, v) in &new {
        assert_eq!(read.get(*key), Some(v), "{key}");
    }
    // back to the default: the prompt leaves the file, a switch that stands there is changed
    w.set("prompts.translate", Actions::default().defaults()["prompts.translate"].clone());
    w.set("enabled", json!(false));
    assert!(w.save().is_ok());
    let said = text(&dir);
    assert!(!said.contains("prompts") && said.contains("enabled = false"), "{said}");
}

/// Apply can arrive before the next file event, including while an editor has truncated the file.
#[test]
fn apply_waits_for_the_window_to_see_the_exact_file() {
    for name in ["actions.toml", "ai.toml"] {
        for (case, replacement) in [
            ("empty", Some("")),
            ("removed", None),
            ("invalid", Some("[")),
            ("unreadable", Some("directory")),
            ("comment", Some("schema_version = 2\n# by hand\n")),
        ] {
            let (dir, mut w) = window(&format!("before-watch-{name}-{case}"), "");
            let path = dir.join(name);
            std::fs::write(&path, "schema_version = 2\n").unwrap();
            w.read();
            if name == "ai.toml" {
                w.set_ai_timeout(9000);
            } else {
                w.set("timeout_ms", json!(9000));
            }
            std::fs::remove_file(&path).unwrap();
            match replacement {
                Some("directory") => std::fs::create_dir(&path).unwrap(),
                Some(text) => std::fs::write(&path, text).unwrap(),
                None => {}
            }
            assert!(matches!(w.save(), Err(e) if e.contains("changed on disk")), "{name}, {case}");
            assert!(w.dirty());
            match replacement {
                Some("directory") => assert!(path.is_dir() && w.unreadable().is_some()),
                Some(text) => assert_eq!(std::fs::read_to_string(&path).unwrap(), text),
                None => assert!(!path.exists()),
            }
            if case == "comment" {
                assert!(w.save().is_ok());
                let saved = std::fs::read_to_string(path).unwrap();
                assert!(saved.contains("# by hand") && saved.contains("9000"));
            }
        }
    }
}

/// Somebody edits the file by hand while the window is open: another setting is taken over, the same one is a conflict, also when
/// the window has not noticed yet. A comment stays.
#[test]
fn a_change_by_hand_is_never_overwritten() {
    let (dir, mut w) = window("by-hand", "");
    let write = |text: &str| std::fs::write(dir.join("actions.toml"), format!("schema_version = 2\n{text}")).unwrap();
    write("max_chars = 500 # enough\n");
    w.read();
    w.set("timeout_ms", json!(5000));
    write("max_chars = 700 # enough\n");
    assert!(w.save().unwrap_err().contains("changed on disk"));
    assert!(w.conflicts().is_empty() && w.dirty());
    assert!(w.save().is_ok());
    assert!(text(&dir).contains("max_chars = 700 # enough") && text(&dir).contains("timeout_ms = 5000"), "{}", text(&dir));
    w.set("max_chars", json!(900));
    write("max_chars = 800\n");
    assert!(w.save().unwrap_err().contains("changed on disk"));
    assert_eq!(w.conflicts(), ["Longest selection"]);
    assert!(text(&dir).contains("800") && w.save().is_err());
}

/// What the program would refuse is not written: the message is at the field, and its page comes into view.
#[test]
fn a_value_that_the_program_refuses_is_shown_at_its_field() {
    let (dir, mut w) = window("refused", "");
    w.set("prompts.explain", json!(" "));
    assert!(w.save().unwrap_err().contains("must not be empty"));
    assert!(!dir.join("actions.toml").exists());
    let page = w.drawn();
    assert!(page.contains("Explain") && page.lines().any(|l| l == "must not be empty"), "{page}");
    // a mistake of somebody else in the file is named, and nothing is written over it
    std::fs::write(dir.join("actions.toml"), "schema_version = 2\nmax_chars = 5\n").unwrap();
    w.read();
    w.set("prompts.explain", json!("Short."));
    assert!(w.save().is_err());
    assert!(w.unreadable().unwrap().contains("actions.max_chars: must be between 100 and"), "{:?}", w.unreadable());
}

/// The page names where the text goes, and no key, also where one stands in the place of the address.
#[test]
fn the_page_shows_the_server_and_no_key() {
    let (dir, mut w) = window("server", "");
    let ai = "schema_version = 2\npreset = \"custom\"\nprovider = \"openai\"\nmodel = \"sk-PRIVATE-3\"\napi_key_file = \"sk-PRIVATE-1\"\nendpoint = \"https://ai.example/v1?key=sk-PRIVATE-2\"\n";
    std::fs::write(dir.join("ai.toml"), ai).unwrap();
    w.read();
    let page = w.drawn();
    assert!(page.contains("ai.example") && page.contains("Cloud") && page.contains("is sent to this provider"), "{page}");
    assert!(page.contains("(not shown, it looks like an API key)") && !page.contains("PRIVATE"), "{page}");
}

#[test]
fn every_setting_has_a_name() {
    let own = Actions::default();
    for key in own.defaults().keys() {
        assert_ne!(own.name(key), *key);
    }
}

/// A setting of each page in one Apply, also while `ai.toml` is lost, when every Apply writes that file as well.
#[test]
fn both_pages_are_saved_together() {
    let (dir, mut w) = window("both", OLD);
    let ai = |dir: &TestDir| std::fs::read_to_string(dir.join("ai.toml")).unwrap();
    w.set("max_chars", json!(900));
    w.set_ai_timeout(9000);
    assert_eq!(w.save(), Ok(vec!["ai.toml", "actions.toml"]));
    assert!(ai(&dir).contains("timeout_ms = 9000") && text(&dir).contains("max_chars = 900"));

    std::fs::remove_file(dir.join("ai.toml")).unwrap();
    w.read();
    w.set("max_chars", json!(1000));
    assert_eq!(w.save(), Ok(vec!["ai.toml", "actions.toml"]));
    assert!(ai(&dir).contains("timeout_ms = 9000") && text(&dir).contains("max_chars = 1000"));
    w.set("max_chars", json!(1100));
    w.set_ai_timeout(8000);
    // somebody else's change of the same setting is still a conflict, and nothing of the tool is written
    std::fs::write(dir.join("actions.toml"), "schema_version = 2\nmax_chars = 700\n").unwrap();
    assert!(w.save().unwrap_err().contains("changed on disk"));
    assert_eq!(w.conflicts(), ["Longest selection"]);
    assert!(ai(&dir).contains("timeout_ms = 9000"));
    assert!(text(&dir).contains("max_chars = 700"));
}

/// `actions.toml` disappears after a save: the old section, with its weaker setting, takes its place neither in the program nor in
/// the window. The window says so and writes what it shows.
#[test]
fn a_lost_file_never_brings_the_old_section_back() {
    let old = "[features]\nactions = true\n[actions]\nsecrets = \"local_only\"\nmax_chars = 500\n[ai]\nmodel = \"m\"\n";
    let (dir, mut w) = window("lost", old);
    let config = dir.join("config.toml");
    let remove = || std::fs::remove_file(dir.join("actions.toml")).unwrap();
    w.set("secrets", json!("block"));
    w.set("max_chars", json!(900));
    assert!(w.save().is_ok() && w.notices().is_empty());

    remove();
    let e = Config::load(&config).unwrap_err();
    assert!(e.contains("actions.toml is missing") && e.contains("`dictate-actions settings`") && e.contains("actions.toml.lock"), "{e}");
    // the window has not noticed yet: the user hears of it before anything is written
    w.set("timeout_ms", json!(5000));
    assert!(w.save().unwrap_err().contains("changed on disk") && !dir.join("actions.toml").exists());
    let said = w.notices().join("\n");
    assert!(said.contains("actions.toml is missing") && said.contains("click Apply") && !said.contains("defaults"), "{said}");
    assert!(w.conflicts().is_empty() && w.unreadable().is_none());
    assert_eq!(w.save(), Ok(vec!["actions.toml"]));
    let c = Config::load(&config).unwrap();
    assert!(c.features.actions && w.notices().is_empty() && !w.dirty());
    assert_eq!((c.actions.secrets.as_str(), c.actions.max_chars, c.actions.timeout_ms), ("block", 900, 5000));

    // without a change as well, and a window that opens now has nothing but the defaults
    remove();
    let mut new = Window::open(TOOL, &config);
    let said = new.notices().join("\n");
    assert!(said.contains("actions.toml is missing") && said.contains("These are the defaults, not your former settings."), "{said}");
    assert_eq!(new.save(), Ok(vec!["actions.toml"]));
    let c = Config::load(&config).unwrap();
    assert_eq!((c.features.actions, c.actions.max_chars), (false, 8000), "nothing of the old section");

    // a file made by hand has no mark: the program uses the old section again, the open window says it and keeps what it shows
    std::fs::remove_file(dir.join("actions.toml.lock")).unwrap();
    std::fs::write(dir.join("actions.toml"), "schema_version = 2\nenabled = true\nsecrets = \"block\"\n").unwrap();
    let mut w = Window::open(TOOL, &config);
    remove();
    assert_eq!(Config::load(&config).unwrap().actions.max_chars, 500);
    w.read();
    let said = w.notices().join("\n");
    assert!(said.contains("actions.toml is gone, dictate-actions uses the section [actions] of config.toml instead"), "{said}");
    assert_eq!(w.save(), Ok(vec!["actions.toml"]));
    let c = Config::load(&config).unwrap();
    assert_eq!((c.actions.secrets.as_str(), c.actions.max_chars), ("block", 8000));
    assert_eq!(std::fs::read_to_string(&config).unwrap(), old);
}

/// A key that stands in the place of a model in the old file is not taken over, and the window says it without the key.
#[test]
fn a_key_in_the_place_of_the_old_model_stays_there() {
    const KEY: &str = concat!("sk", "-ant-PRIVATE-Zz9xW8vU7tS6rQ5pO4nM3lK2");
    let old = |own: &str, ai: &str| format!("[features]\nactions = true\n[actions]\nmax_chars = 500\nmodel = \"{own}\"\n[ai]\nmodel = \"{ai}\"\n");
    let said = |w: &mut Window| w.notices().join("\n") + &w.drawn();
    for (name, own, ai, section, files) in [
        ("own", KEY, "m", "[actions]", vec!["actions.toml"]),
        ("ai", "m", KEY, "[ai]", vec!["ai.toml"]),
        ("both", KEY, KEY, "[actions]", vec!["ai.toml", "actions.toml"]),
    ] {
        let old = old(own, ai);
        let (dir, mut w) = window(&format!("old-key-{name}"), &old);
        let page = said(&mut w);
        assert!(!page.contains("PRIVATE") && page.contains(section) && page.contains("looks like an API key"), "{name}: {page}");
        assert!(!w.dirty());
        // Apply is all that the user has to do
        assert_eq!(w.save(), Ok(files), "{name}");
        assert!(w.notices().is_empty(), "{name}: {:?}", w.notices());
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(path == dir.join("config.toml") || !text.contains("PRIVATE"), "{name}: {}", path.display());
        }
        assert_eq!(std::fs::read_to_string(dir.join("config.toml")).unwrap(), old);
        let c = Config::load(&dir.join("config.toml")).unwrap();
        assert!(c.features.actions && c.actions.max_chars == 500, "the rest comes along");
        assert!(!c.actions.model.contains("PRIVATE") && !c.ai.model.contains("PRIVATE"));
    }
    // a change of another setting leaves it out as well
    let (dir, mut w) = window("old-key-change", &old(KEY, "m"));
    w.set("max_chars", json!(900));
    assert_eq!(w.save(), Ok(vec!["actions.toml"]));
    assert!(text(&dir).contains("900") && !text(&dir).contains("PRIVATE"));
}

/// An old address that may hold a key keeps nobody from saving the page of the tool. It is in no new file, and what the program
/// reads is the old address, which it refuses, never the one of a provider that nobody has chosen.
#[test]
fn an_old_address_with_a_key_stays_there() {
    const KEY: &str = concat!("sk", "-ant-PRIVATE-Zz9xW8vU7tS6rQ5pO4nM3lK2");
    for (name, model) in [("model", "m"), ("key", KEY)] {
        let old = format!("[actions]\nmax_chars = 500\n[ai]\npreset = \"openai\"\nprovider = \"openai\"\nmodel = \"{model}\"\nendpoint = \"https://ai.example/v1?key={KEY}\"\n");
        let (dir, mut w) = window(&format!("old-address-{name}"), &old);
        let config = dir.join("config.toml");
        let said = w.notices().join("\n") + &w.drawn() + &w.drawn_ai();
        assert!(said.contains("the address in [ai]") && said.contains("ai.example") && !said.contains("PRIVATE"), "{said}");
        w.set("max_chars", json!(900));
        assert_eq!(w.save(), Ok(vec!["actions.toml"]));
        assert!(!text(&dir).contains("PRIVATE") && !dir.join("ai.toml").exists());
        let c = Config::load(&config).unwrap();
        assert!(c.ai.endpoint.starts_with("https://ai.example/v1?") && c.ai.check_address().is_err());
        assert!(w.notices().join("\n").contains("the address in [ai]"));
        w.set_ai_address("https://new.example/v1");
        if name == "key" {
            // the model that was left out has to be chosen, this server has no default
            assert!(w.save().is_err() && !dir.join("ai.toml").exists());
            continue;
        }
        assert_eq!(w.save(), Ok(vec!["ai.toml"]));
        let c = Config::load(&config).unwrap();
        assert_eq!((c.ai.endpoint.as_str(), c.ai.model.as_str()), ("https://new.example/v1", "m"));
        assert!(w.notices().is_empty() && !std::fs::read_to_string(dir.join("ai.toml")).unwrap().contains("PRIVATE"));
        assert_eq!(std::fs::read_to_string(&config).unwrap(), old);
    }
}

/// A name and a password in the address are refused by every reader, so the window cannot take them over.
#[test]
fn an_old_address_with_a_password_is_refused() {
    let old = "[ai]\npreset = \"custom\"\nprovider = \"openai\"\nmodel = \"m\"\nendpoint = \"https://me:PRIVATE@ai.example/v1\"\n";
    let (dir, mut w) = window("old-password", old);
    let said = w.unreadable().unwrap().to_string();
    assert!(said.contains("must not contain a user name or password") && !(said + &w.drawn() + &w.drawn_ai()).contains("PRIVATE"));
    w.set("max_chars", json!(900));
    assert!(w.save().is_err() && !dir.join("actions.toml").exists() && !dir.join("ai.toml").exists());
    assert!(Config::load(&dir.join("config.toml")).unwrap_err().contains("must not contain a user name or password"));
    assert_eq!(std::fs::read_to_string(dir.join("config.toml")).unwrap(), old);
}

/// The fields offer exactly what the program takes, so looking at a page never changes a valid number.
#[test]
fn numbers_at_their_limits_stay() {
    let dir = TestDir::new("actions-settings-limits");
    dictate_tool_window::testing::numbers_at_their_limits_stay(TOOL, &dir);
}
