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

const OLD: &str = "# mine\nlanguage = \"it\"\n[ai]\nmodel = \"m-ai\"\n[palette]\nenabled = true\nmodel = \"m-own\"\nproject_depth = 3\n\
    terminal = [\"kitty\", \"-e\"]\n[diagnose]\nenabled = true\n";

fn window(name: &str, old: &str) -> (TestDir, Window) {
    let dir = TestDir::new(&format!("palette-settings-{name}"));
    std::fs::write(dir.join("config.toml"), old).unwrap();
    let w = Window::open(TOOL, &dir.join("config.toml"));
    (dir, w)
}

fn text(dir: &TestDir) -> String {
    std::fs::read_to_string(dir.join("palette.toml")).unwrap()
}

/// The first save of somebody who has only the old file: everything that was set there comes along, the old file stays as it is,
/// and `dictate-palette` reads what the window shows.
#[test]
fn the_first_save_takes_the_old_settings_along() {
    let (dir, mut w) = window("first", OLD);
    assert!(!w.dirty() && !dir.join("palette.toml").exists());
    assert!(w.drawn().contains("Until you save here for the first time they use the model above"));
    w.set("project_command", json!(["claude"]));
    assert_eq!(w.save(), Ok(vec!["palette.toml"]));
    assert_eq!(std::fs::read_to_string(dir.join("config.toml")).unwrap(), OLD);
    let text = text(&dir);
    assert!(!text.contains("diagnose") && !text.contains("m-ai") && !text.contains("language"), "{text}");
    let c = Config::load(&dir.join("config.toml")).unwrap();
    assert_eq!((c.palette.project_depth, c.palette.model.as_str()), (3, "m-own"));
    assert_eq!((c.palette.terminal, c.palette.project_command), (vec!["kitty".to_string(), "-e".into()], vec!["claude".to_string()]));
    assert!(!w.dirty() && w.drawn().contains("They use the model of the text actions, too."));
}

/// Every setting reads back as it was entered; the file holds no default that nobody chose.
#[test]
fn the_file_holds_what_differs() {
    let (dir, mut w) = window("differs", "");
    let new = [
        ("enabled", json!(false)),
        ("project_roots", json!(["~/work", "/srv/git"])),
        ("project_depth", json!(4)),
        ("frecency", json!(false)),
        ("web_search_url", json!("https://example.org/search?s={query}")),
        ("terminal", json!(["wezterm", "start", "--"])),
        ("project_command", json!(["claude"])),
        ("clipboard_command", json!(["copyq", "toggle"])),
        ("emoji_command", json!(["bemoji"])),
    ];
    for (key, v) in &new {
        w.set(key, v.clone());
    }
    assert!(w.save().is_ok());
    let said = text(&dir);
    assert!(!said.contains("timeout_ms") && !said.contains("model"), "{said}");
    let read = Palette::default().read(&ConfigSet::of(&dir.join("config.toml")), None).unwrap();
    for (key, v) in &new {
        assert_eq!(read.get(*key), Some(v), "{key}");
    }
}

/// The text actions read the switch of the palette and its model for questions: they see what is saved here. The switch of the
/// diagnosis, which the palette reads, stays where it is.
#[test]
fn the_text_actions_see_what_is_saved() {
    let (dir, mut w) = window("others", OLD);
    let actions = || dictate_tool_config::actions::Config::load(&dir.join("config.toml")).unwrap().palette;
    assert!(actions().enabled);
    w.set("enabled", json!(false));
    assert!(w.save().is_ok());
    assert!(!actions().enabled && Config::load(&dir.join("config.toml")).unwrap().diagnose.enabled);
}

/// Mistakes stand at their field while they are typed, in the words of the program. An entry that was just added is none yet.
#[test]
fn a_mistake_is_shown_while_it_is_typed_and_never_saved() {
    let many = |n: usize| (0..n).map(|i| format!("/r{i}")).collect::<Vec<_>>();
    for (key, v, message) in [
        ("project_roots", json!(["~", "relative"]), "must be an absolute path or start with ~/"),
        ("project_roots", json!(many(MAX_ROOTS + 1)), "at most 32 roots, got 33"),
        ("web_search_url", json!("http://example.org/?q={query}"), "must start with https://"),
        ("terminal", json!(["-e"]), "must be a program, not an option"),
        ("project_command", json!(["bin/term"]), "must be a program name or an absolute path"),
        ("clipboard_command", json!(["copyq toggle"]), "must be one program name; put each argument in its own entry"),
        ("emoji_command", json!(many(33)), "at most 32 entries, got 33"),
    ] {
        let (dir, mut w) = window("typing", "");
        w.set(key, v);
        let page = w.drawn();
        assert_eq!(page.lines().filter(|l| *l == message).count(), 1, "{key}: {page}");
        assert!(w.save().unwrap_err().contains(message), "{key}");
        assert!(!dir.join("palette.toml").exists());
    }
    for (key, v, name) in [("project_roots", json!(["~", ""]), "Project roots"), ("terminal", json!(["kitty", ""]), "Terminal")] {
        let (dir, mut w) = window("empty", "");
        w.set(key, v);
        assert!(!w.drawn().contains("must not be empty"), "{key}");
        assert_eq!(w.save(), Err(format!("Not saved: {name}, entry 2: must not be empty")));
        assert!(w.drawn().lines().any(|l| l == "must not be empty") && !dir.join("palette.toml").exists(), "{key}");
    }
}

/// The page names where the line goes, and no key, also where one stands in the place of the address.
#[test]
fn the_page_shows_the_server_and_no_key() {
    let (dir, mut w) = window("server", "");
    let ai = "schema_version = 2\npreset = \"custom\"\nprovider = \"openai\"\nmodel = \"sk-PRIVATE-3\"\napi_key_file = \"sk-PRIVATE-1\"\nendpoint = \"https://ai.example/v1?key=sk-PRIVATE-2\"\n";
    std::fs::write(dir.join("ai.toml"), ai).unwrap();
    w.read();
    let page = w.drawn();
    assert!(page.contains("ai.example") && page.contains("Cloud") && page.contains("The line goes to this provider"), "{page}");
    assert!(page.contains("(not shown, it looks like an API key)") && !page.contains("PRIVATE"), "{page}");
}

/// `palette.toml` disappears after a save: the old section, with the palette switched on, takes its place neither in the program nor in the
/// window. Both pages are saved together then.
#[test]
fn a_lost_file_never_brings_the_old_section_back() {
    let (dir, mut w) = window("lost", "[palette]\nenabled = true\nproject_depth = 3\n[ai]\nmodel = \"m\"\n");
    let config = dir.join("config.toml");
    w.set("enabled", json!(false));
    w.set("project_depth", json!(2));
    w.set_ai_timeout(9000);
    assert_eq!(w.save(), Ok(vec!["ai.toml", "palette.toml"]));
    std::fs::remove_file(dir.join("palette.toml")).unwrap();
    let e = Config::load(&config).unwrap_err();
    assert!(e.contains("palette.toml is missing") && e.contains("`dictate-palette settings`"), "{e}");
    w.set("project_depth", json!(4));
    assert!(w.save().unwrap_err().contains("changed on disk") && !dir.join("palette.toml").exists());
    let said = w.notices().join("\n");
    assert!(said.contains("palette.toml is missing") && said.contains("click Apply"), "{said}");
    // what the text actions do for the palette is off as well, and a window that opens now says so beside the defaults
    let page = Window::open(TOOL, &config).drawn();
    assert!(page.contains("They are off while palette.toml is missing.") && !page.contains("Until you save here"), "{page}");
    assert!(!dictate_tool_config::actions::Config::load(&config).unwrap().palette.enabled);
    assert_eq!(w.save(), Ok(vec!["palette.toml"]));
    assert!(w.notices().is_empty());
    let c = Config::load(&config).unwrap().palette;
    assert_eq!((c.enabled, c.project_depth), (false, 4));
    assert!(Window::open(TOOL, &config).drawn().contains("The palette is off"));
    w.set("enabled", json!(true));
    assert!(w.save().is_ok() && w.drawn().contains("They use the model of the text actions, too."));
}

/// A key that stands in the place of `palette.model` in the old file is not taken over, and the window says it without the key.
#[test]
fn a_key_in_the_place_of_the_old_model_stays_there() {
    let old = concat!("[palette]\nenabled = true\nproject_depth = 3\nmodel = \"sk", "-ant-PRIVATE-Zz9xW8vU7tS6rQ5pO4nM3lK2\"\n[ai]\nmodel = \"m\"\n");
    let (dir, mut w) = window("old-key", old);
    let said = w.notices().join("\n");
    assert!(said.contains("[palette]") && said.contains("looks like an API key") && !w.dirty(), "{said}");
    assert!(!(said + &w.drawn()).contains("PRIVATE"));
    assert_eq!(w.save(), Ok(vec!["palette.toml"]));
    assert!(w.notices().is_empty() && !text(&dir).contains("PRIVATE") && text(&dir).contains("project_depth = 3"));
    assert_eq!(std::fs::read_to_string(dir.join("config.toml")).unwrap(), old);
    assert!(Config::load(&dir.join("config.toml")).unwrap().palette.model.is_empty());
}

#[test]
fn every_setting_has_a_name() {
    let own = Palette::default();
    for key in own.defaults().keys() {
        assert_ne!(own.name(key), *key);
    }
}

/// The fields offer exactly what the program takes, so looking at a page never changes a valid number.
#[test]
fn numbers_at_their_limits_stay() {
    let dir = TestDir::new("palette-settings-limits");
    dictate_tool_window::testing::numbers_at_their_limits_stay(TOOL, &dir);
}
