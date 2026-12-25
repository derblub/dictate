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

const OLD: &str = "# mine\nlanguage = \"it\"\n[ai]\nmodel = \"m-ai\"\n[diagnose]\nenabled = true\nmodel = \"m-own\"\nrounds = 2 # fewer\n\
    [[diagnose.ping_targets]]\nname = \"nas\"\naddress = \"nas.example.org\"\n[palette]\nproject_depth = 3\n";

fn window(name: &str, old: &str) -> (TestDir, Window) {
    let dir = TestDir::new(&format!("diagnose-settings-{name}"));
    std::fs::write(dir.join("config.toml"), old).unwrap();
    let w = Window::open(TOOL, &dir.join("config.toml"));
    (dir, w)
}

fn text(dir: &TestDir) -> String {
    std::fs::read_to_string(dir.join("diagnose.toml")).unwrap()
}

/// The first save of somebody who has only the old file: everything that was set there comes along, the old file stays as it is,
/// and `dictate-diagnose` reads what the window shows.
#[test]
fn the_first_save_takes_the_old_settings_along() {
    let (dir, mut w) = window("first", OLD);
    assert!(!w.dirty() && !dir.join("diagnose.toml").exists());
    w.set("report_kib", json!(96));
    assert_eq!(w.save(), Ok(vec!["diagnose.toml"]));
    assert_eq!(std::fs::read_to_string(dir.join("config.toml")).unwrap(), OLD);
    let text = text(&dir);
    assert!(!text.contains("project_depth") && !text.contains("m-ai") && !text.contains("language"), "{text}");
    let d = Config::load(&dir.join("config.toml")).unwrap().diagnose;
    assert_eq!((d.enabled, d.rounds, d.report_kib, d.model.as_str()), (true, 2, 96, "m-own"));
    assert_eq!(d.ping_targets, [PingTargetEntry { name: "nas".into(), address: "nas.example.org".into() }]);
    assert!(!w.dirty());
}

/// Every setting reads back as it was entered; the file holds no default that nobody chose.
#[test]
fn the_file_holds_what_differs() {
    let (dir, mut w) = window("differs", "");
    let new = [
        ("enabled", json!(true)),
        ("report_kib", json!(96)),
        ("rounds", json!(5)),
        ("temp_log_dir", json!("~/logs/temps")),
        ("ping_targets", json!([{"name": "gateway", "address": "192.0.2.1"}, {"name": "nas", "address": "nas.example.org"}])),
        ("pseudonymize", json!(false)),
        ("boot_hint", json!(false)),
    ];
    for (key, v) in &new {
        w.set(key, v.clone());
    }
    assert!(w.save().is_ok());
    let said = text(&dir);
    assert!(!said.contains("timeout_ms") && !said.contains("model"), "{said}");
    let read = Diagnose.read(&ConfigSet::of(&dir.join("config.toml")), None).unwrap();
    for (key, v) in &new {
        assert_eq!(read.get(*key), Some(v), "{key}");
    }
}

/// The palette reads the switch of the diagnosis: it sees what is saved here.
#[test]
fn the_palette_sees_what_is_saved() {
    let (dir, mut w) = window("others", OLD);
    let palette = || dictate_tool_config::palette::Config::load(&dir.join("config.toml")).unwrap();
    assert!(palette().diagnose.enabled);
    w.set("enabled", json!(false));
    assert!(w.save().is_ok());
    assert!(!palette().diagnose.enabled && palette().palette.project_depth == 3);
}

/// Mistakes stand at their field while they are typed, in the words of the program. A target that was just added is none yet.
#[test]
fn a_mistake_is_shown_while_it_is_typed_and_never_saved() {
    let target = |name: &str, address: &str| json!({"name": name, "address": address});
    let many = (0..=MAX_PING_TARGETS).map(|i| target(&format!("t{i}"), "192.0.2.1")).collect::<Vec<_>>();
    for (key, v, shown, message) in [
        ("temp_log_dir", json!("relative/dir"), "", "must be an absolute path or start with ~/"),
        ("temp_log_dir", json!("/a/../b"), "", "must not contain .."),
        ("ping_targets", json!([target("-c1", "192.0.2.1")]), "Target 1, name: ", "must start with a letter or digit"),
        ("ping_targets", json!([target("nas", "192.0.2.1"), target("NAS", "192.0.2.2")]), "Target 2, name: ", "duplicate target name"),
        (
            "ping_targets",
            json!([target("nas", "-oProxy")]),
            "Target 1, address: ",
            "must be an IP address or a host name (letters, digits and -, dot-separated)",
        ),
        ("ping_targets", json!(many), "", "at most 16 targets, got 17"),
    ] {
        let (dir, mut w) = window("typing", "");
        w.set(key, v);
        let page = w.drawn();
        assert_eq!(page.lines().filter(|l| *l == format!("{shown}{message}")).count(), 1, "{message}: {page}");
        assert!(w.save().unwrap_err().contains(message), "{message}");
        assert!(!dir.join("diagnose.toml").exists());
    }
    let (dir, mut w) = window("empty", "");
    w.set("ping_targets", json!([target("nas", "192.0.2.1"), target("", "")]));
    assert!(!w.drawn().contains("must not be empty"));
    assert_eq!(w.save(), Err("Not saved: Ping targets, entry 2, name: must not be empty".into()));
    assert!(w.drawn().contains("Target 2, name: must not be empty") && !dir.join("diagnose.toml").exists());
}

/// Without a model of its own the diagnosis takes the one of the AI settings, on a Claude server a stronger one. The page says
/// what the program does.
#[test]
fn the_page_names_the_model_that_applies() {
    for (name, ai, said) in [
        (
            "claude",
            "preset = \"anthropic\"\nprovider = \"anthropic\"\nmodel = \"claude-haiku-5-5\"",
            "Empty uses claude-sonnet-5-5: the default for a Claude server",
        ),
        ("local", "model = \"llama3.1:8b\"", "Empty uses llama3.1:8b, the model of the AI settings."),
        ("none", "preset = \"openai\"\nprovider = \"openai\"", "Empty uses the model of the AI settings, which is not set yet."),
    ] {
        let (dir, mut w) = window(name, &format!("[ai]\n{ai}\n"));
        assert!(w.drawn().contains(said), "{}", w.drawn());
        let c = Config::load(&dir.join("config.toml")).unwrap();
        assert!(c.diagnose.model_for(&c.ai).is_empty() || said.contains(c.diagnose.model_for(&c.ai)));
    }
}

/// The page names where the report goes, and no key, also where one stands in the place of the address.
#[test]
fn the_page_shows_the_server_and_no_key() {
    let (dir, mut w) = window("server", "");
    let ai = "schema_version = 2\npreset = \"custom\"\nprovider = \"openai\"\nmodel = \"sk-PRIVATE-3\"\napi_key_file = \"sk-PRIVATE-1\"\nendpoint = \"https://ai.example/v1?key=sk-PRIVATE-2\"\n";
    std::fs::write(dir.join("ai.toml"), ai).unwrap();
    w.read();
    w.set("pseudonymize", json!(false));
    let page = w.drawn();
    assert!(page.contains("Cloud") && page.contains("The report goes to this provider"), "{page}");
    assert!(page.contains("Off: these values go to ai.example as they are."), "{page}");
    assert!(page.contains("(not shown, it looks like an API key)") && !page.contains("PRIVATE"), "{page}");
}

/// `diagnose.toml` disappears after a save: the old section, with `pseudonymize = false`, takes its place neither in the program nor in the
/// window. Both pages are saved together then.
#[test]
fn a_lost_file_never_brings_the_old_section_back() {
    let (dir, mut w) = window("lost", "[diagnose]\nenabled = true\npseudonymize = false\nrounds = 2\n[ai]\nmodel = \"m\"\n");
    let config = dir.join("config.toml");
    w.set("pseudonymize", json!(true));
    w.set("rounds", json!(4));
    w.set_ai_timeout(9000);
    assert_eq!(w.save(), Ok(vec!["ai.toml", "diagnose.toml"]));
    std::fs::remove_file(dir.join("diagnose.toml")).unwrap();
    let e = Config::load(&config).unwrap_err();
    assert!(e.contains("diagnose.toml is missing") && e.contains("`dictate-diagnose settings`"), "{e}");
    w.set("rounds", json!(5));
    assert!(w.save().unwrap_err().contains("changed on disk") && !dir.join("diagnose.toml").exists());
    let said = w.notices().join("\n");
    assert!(said.contains("diagnose.toml is missing") && said.contains("click Apply"), "{said}");
    assert_eq!(w.save(), Ok(vec!["diagnose.toml"]));
    assert!(w.notices().is_empty());
    let c = Config::load(&config).unwrap().diagnose;
    assert_eq!((c.enabled, c.pseudonymize, c.rounds), (true, true, 5));
}

/// A key that stands in the place of `diagnose.model` in the old file is not taken over, and the window says it without the key.
#[test]
fn a_key_in_the_place_of_the_old_model_stays_there() {
    let old = concat!("[diagnose]\nenabled = true\nrounds = 3\nmodel = \"sk", "-ant-PRIVATE-Zz9xW8vU7tS6rQ5pO4nM3lK2\"\n[ai]\nmodel = \"m\"\n");
    let (dir, mut w) = window("old-key", old);
    let said = w.notices().join("\n");
    assert!(said.contains("[diagnose]") && said.contains("looks like an API key") && !w.dirty(), "{said}");
    assert!(!(said + &w.drawn()).contains("PRIVATE"));
    assert_eq!(w.save(), Ok(vec!["diagnose.toml"]));
    assert!(w.notices().is_empty() && !text(&dir).contains("PRIVATE") && text(&dir).contains("rounds = 3"));
    assert_eq!(std::fs::read_to_string(dir.join("config.toml")).unwrap(), old);
    assert!(Config::load(&dir.join("config.toml")).unwrap().diagnose.model.is_empty());
}

#[test]
fn every_setting_has_a_name() {
    for key in Diagnose.defaults().keys() {
        assert_ne!(Diagnose.name(key), *key);
    }
}

/// The fields offer exactly what the program takes, so looking at a page never changes a valid number.
#[test]
fn numbers_at_their_limits_stay() {
    let dir = TestDir::new("diagnose-settings-limits");
    dictate_tool_window::testing::numbers_at_their_limits_stay(TOOL, &dir);
}
