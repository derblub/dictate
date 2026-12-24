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
    let (_dir, mut w) = window(
        "server",
        "[ai]\npreset = \"custom\"\nprovider = \"openai\"\nmodel = \"sk-PRIVATE-3\"\napi_key_file = \"sk-PRIVATE-1\"\nendpoint = \"https://ai.example/v1?key=sk-PRIVATE-2\"\n",
    );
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
