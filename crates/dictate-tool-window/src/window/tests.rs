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
use crate::test_dir::TestDir;

const TOOL: Tool = Tool { program: "dictate-text", program_window: "dictate-text-settings", title: "", file: File::Text, own_model_hint: "" };

fn state(name: &str, ai: &str) -> (TestDir, State) {
    let dir = TestDir::new(&format!("tool-state-{name}"));
    let set = ConfigSet::of(&dir.join("config.toml"));
    if !ai.is_empty() {
        std::fs::write(dir.join("ai.toml"), format!("schema_version = 2\n{ai}")).unwrap();
    }
    (dir, State::new(TOOL, set))
}

fn write(dir: &TestDir, ai: &str) {
    std::fs::write(dir.join("ai.toml"), format!("schema_version = 2\n{ai}")).unwrap();
}

#[test]
fn a_window_opens_without_changes_and_follows_the_file() {
    let (dir, mut s) = state("follow", "");
    assert!(!s.dirty() && !s.can_save() && s.unreadable.is_none());
    write(&dir, "timeout_ms = 7000\n");
    s.read();
    assert!(!s.dirty());
    assert_eq!(s.form.timeout_ms, 7000);
}

/// The way of a conflict: seen while typing, saving is off, the user decides, saving is on again.
#[test]
fn a_conflict_waits_for_the_user() {
    for keep_mine in [true, false] {
        let (dir, mut s) = state(&format!("conflict-{keep_mine}"), "timeout_ms = 5000\n");
        s.form.timeout_ms = 9000;
        s.form.formality = "formal".into();
        write(&dir, "timeout_ms = 7000\n");
        s.read();
        assert_eq!((s.form.timeout_ms, s.can_save()), (9000, false));
        assert!(s.save().is_empty());
        s.resolve(&Unit::Timeout, keep_mine);
        assert_eq!(s.save(), [File::Ai]);
        assert_eq!((s.base.timeout_ms, s.base.formality.as_str()), (if keep_mine { 9000 } else { 7000 }, "formal"));
        assert!(!s.dirty() && matches!(s.status, Status::Ok(_)));
    }
}

/// The watch has not fired yet when the user saves: the same conflict, found by the save itself.
#[test]
fn a_save_that_finds_a_change_shows_it() {
    let (dir, mut s) = state("late", "timeout_ms = 5000\n");
    s.form.timeout_ms = 9000;
    write(&dir, "timeout_ms = 7000\n");
    assert!(s.save().is_empty());
    assert_eq!((s.conflicts.len(), s.form.timeout_ms, s.base.timeout_ms), (1, 9000, 7000));
    assert!(matches!(s.status, Status::Err(_)));
    // typing the value of the disk ends the conflict too
    s.form.timeout_ms = 7000;
    s.settle();
    assert!(s.conflicts.is_empty() && !s.dirty());
}

#[test]
fn a_mistake_on_disk_keeps_what_was_typed_and_stops_saving() {
    let (dir, mut s) = state("mistake", "timeout_ms = 5000\n");
    s.form.default_mode = "clean".into();
    write(&dir, "timeout_ms = \n");
    s.read();
    assert!(s.unreadable.is_some() && !s.can_save());
    assert_eq!(s.form.default_mode, "clean");
    write(&dir, "timeout_ms = 6000\n");
    s.read();
    assert!(s.unreadable.is_none() && s.can_save());
    assert_eq!((s.form.timeout_ms, s.form.default_mode.as_str()), (6000, "clean"));
}

/// `ai.toml` disappears: the window says so and keeps what it shows, untouched settings included. Apply writes it all again.
#[test]
fn a_lost_file_empties_nothing_and_can_be_written_again() {
    let (dir, mut s) = state("lost", "");
    s.form.timeout_ms = 5000;
    s.form.formality = "formal".into();
    assert_eq!(s.save(), [File::Ai]);
    s.form.timeout_ms = 9000;
    std::fs::remove_file(dir.join("ai.toml")).unwrap();
    // the watch has not fired yet: the user hears of it before anything is written
    assert!(s.save().is_empty() && !dir.join("ai.toml").exists());
    assert!(s.lost.is_some() && s.conflicts.is_empty() && s.can_save());
    assert_eq!((s.form.timeout_ms, s.form.formality.as_str()), (9000, "formal"));
    s.revert();
    assert!(!s.dirty() && s.can_save());
    assert_eq!(s.save(), [File::Ai]);
    assert!(s.lost.is_none() && !s.can_save());
    assert_eq!((s.base.timeout_ms, s.base.formality.as_str()), (5000, "formal"));
    // a window that opens without the file starts with the defaults and can write them too
    std::fs::remove_file(dir.join("ai.toml")).unwrap();
    let mut new = State::new(TOOL, s.set.clone());
    assert!(new.lost.is_some() && new.form.formality == "auto");
    assert_eq!(new.save(), [File::Ai]);
    // an editor that deletes and writes again is no conflict
    std::fs::remove_file(dir.join("ai.toml")).unwrap();
    assert!(matches!(s.status, Status::Ok(_)));
    s.read();
    assert!(matches!(s.status, Status::None), "\"saved\" is no longer true");
    write(&dir, "timeout_ms = 7000\n");
    s.read();
    assert!(s.lost.is_none() && s.conflicts.is_empty() && !s.dirty());
    assert_eq!(s.form.timeout_ms, 7000);
}

#[test]
fn a_refused_value_is_shown_at_its_field_until_the_next_save() {
    let (dir, mut s) = state("field", "");
    s.form.add_mode("clean", "x", "");
    assert!(s.save().is_empty() && s.err("ai.modes").is_some());
    assert!(!dir.join("ai.toml").exists());
    s.form.modes.pop();
    s.form.timeout_ms = 9000;
    assert_eq!(s.save(), [File::Ai]);
    assert!(s.err("ai.modes").is_none());
}

#[test]
fn a_single_file_with_every_section_is_only_shown() {
    let dir = TestDir::new("tool-state-single");
    std::fs::write(dir.join("other.toml"), "[ai]\ntimeout_ms = 7000\n").unwrap();
    let mut s = State::new(TOOL, ConfigSet::of(&dir.join("other.toml")));
    assert_eq!(s.form.timeout_ms, 7000);
    s.form.timeout_ms = 9000;
    assert!(s.read_only().is_some() && !s.can_save() && s.save().is_empty());
}

/// The key file is judged without being opened: a file that nobody may read says the same.
#[test]
fn the_key_state_never_needs_the_content() {
    use crate::ai_page::key_state;
    use std::os::unix::fs::PermissionsExt;
    let dir = TestDir::new("tool-state-key");
    let file = dir.join("key");
    let state = |mode: u32| {
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        key_state(file.to_str().unwrap()).unwrap()
    };
    std::fs::write(&file, "PRIVATE").unwrap();
    // not "a key is set": the content is not known, it may be a line break
    assert_eq!((state(0o600), state(0o000)), ("The file is there and private.".to_string(), "This file cannot be read.".to_string()));
    assert!(state(0o644).contains("chmod 600"));
    std::fs::write(&file, "").unwrap();
    assert!(state(0o600).starts_with("No key is set"));
    assert!(key_state(dir.join("gone").to_str().unwrap()).unwrap().starts_with("No key is set"));
    assert!(!key_state("sk-PRIVATE").unwrap().contains("PRIVATE"));
    assert_eq!(key_state(" "), None);
}

/// Everything that the page writes on the screen, in a window that is high enough to show all of it.
fn drawn(s: &mut State) -> String {
    fn collect(shape: &egui::Shape, out: &mut String) {
        match shape {
            egui::Shape::Text(t) => *out += &format!("{}\n", t.galley.text()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }
    let ctx = egui::Context::default();
    let _theme = theme::Live::start(&ctx);
    let mut out = String::new();
    for _ in 0..2 {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(860.0, 6000.0))), ..Default::default() };
        let full = ctx.run_ui(input, |ui| ai_page::show(s, ui, &mut Requests::default()));
        out.clear();
        full.shapes.iter().for_each(|c| collect(&c.shape, &mut out));
    }
    out
}

/// The obvious mistake: the key itself goes into the field of its file. It is dots from the first character on that begins no
/// path, and a refused save takes it out of the field.
#[test]
fn a_key_typed_in_place_of_its_file_is_never_readable() {
    let ai = "preset = \"openai\"\nprovider = \"openai\"\nmodel = \"m\"\napi_key_file = \"/run/openai\"\n";
    let (dir, mut s) = state("typed-key", ai);
    assert!(drawn(&mut s).contains("/run/openai"));
    for path in ["~", "~/.config/zz", " /run/zz"] {
        s.form.api_key_file = path.into();
        assert!(drawn(&mut s).lines().any(|l| l == path), "{path:?}");
    }
    for typed in ["sk-PRIVATE", " sk-PRIVATE", "PRIVATE/x", "~PRIVATE"] {
        s.form.api_key_file = typed.into();
        let page = drawn(&mut s);
        assert!(!page.contains("PRIVATE") && page.contains("•••"), "{typed:?}");
        assert!(s.save().is_empty() && s.err("ai.api_key_file").is_some());
        assert_eq!(s.form.api_key_file, "/run/openai", "the saved path is back");
        assert!(!s.dirty() && !format!("{:?}", s.status).contains("PRIVATE") && !drawn(&mut s).contains("PRIVATE"));
    }
    // the saved file belongs to the saved provider, so it does not come back for another one
    let saved = s.base.clone();
    s.form.choose_preset("anthropic", &saved);
    s.form.api_key_file = "sk-PRIVATE".into();
    assert!(s.save().is_empty() && s.form.api_key_file.is_empty());
    assert!(!std::fs::read_to_string(dir.join("ai.toml")).unwrap().contains("PRIVATE"));
}

/// An `ai.toml` made by hand has no mark, so the programs go back to the old section when it is gone. An open window has seen the
/// file: it says so, and it never puts the old provider in the place of what it shows.
#[test]
fn a_file_that_the_window_has_seen_never_turns_into_the_old_section() {
    for link in [false, true] {
        let ai = "preset = \"openai\"\nprovider = \"openai\"\nmodel = \"m\"\napi_key_file = \"/run/openai\"\n";
        let (dir, mut s) = state(&format!("seen-{link}"), ai);
        std::fs::write(dir.join("config.toml"), "[ai]\npreset = \"anthropic\"\nprovider = \"anthropic\"\napi_key_file = \"/run/old\"\n").unwrap();
        s.read();
        assert!(s.notice().is_none() && !s.dirty());
        s.form.timeout_ms = 9000;
        std::fs::remove_file(dir.join("ai.toml")).unwrap();
        if link {
            std::os::unix::fs::symlink(dir.join("nowhere"), dir.join("ai.toml.lock")).unwrap();
        }
        // saved before the watch has fired: the user hears of it before anything is written
        assert!(s.save().is_empty() && !dir.join("ai.toml").exists());
        for _ in 0..2 {
            let notice = s.notice().unwrap();
            assert!(notice.contains("ai.toml is ") && notice.contains("Apply writes what this window shows") && !notice.contains("defaults"), "{notice}");
            assert_eq!((s.form.preset.as_str(), s.form.api_key_file.as_str(), s.form.timeout_ms), ("openai", "/run/openai", 9000));
            assert!(s.conflicts.is_empty() && s.can_save());
            s.read();
        }
        if link {
            assert!(s.save().is_empty());
            assert!(matches!(&s.status, Status::Err(m) if m.contains("ai.toml.lock") && m.contains("Delete it")), "{:?}", s.status);
            std::fs::remove_file(dir.join("ai.toml.lock")).unwrap();
        }
        assert_eq!(s.save(), [File::Ai]);
        let text = std::fs::read_to_string(dir.join("ai.toml")).unwrap();
        assert!(text.contains("/run/openai") && text.contains("9000") && !text.contains("anthropic") && !text.contains("/run/old"), "{text}");
        assert!(s.notice().is_none() && !s.dirty() && s.base.preset == "openai");
    }
}

/// A window that opens when `ai.toml` is already lost has nothing to show but the defaults, and says that they are that.
#[test]
fn defaults_in_place_of_lost_settings_are_named() {
    let (dir, mut s) = state("lost-at-opening", "");
    s.form.timeout_ms = 5000;
    assert_eq!(s.save(), [File::Ai]);
    std::fs::remove_file(dir.join("ai.toml")).unwrap();
    s.read();
    assert!(!s.notice().unwrap().contains("defaults"));
    let mut new = State::new(TOOL, s.set.clone());
    for _ in 0..2 {
        assert!(new.notice().unwrap().contains("These are the defaults, not your former settings."), "{:?}", new.notice());
        new.read();
    }
}

/// An address can carry a key behind the question mark. It would never work, because the path of the request comes after it.
#[test]
fn an_address_with_a_query_is_not_saved() {
    let (dir, mut s) = state("query", "");
    s.form.choose_preset("custom", &Form::default());
    (s.form.provider, s.form.model) = ("openai".into(), "m".into());
    for bad in ["https://llm.example/v1?key=PRIVATE", "https://llm.example/v1#PRIVATE"] {
        s.form.endpoint = bad.into();
        assert!(s.save().is_empty() && s.err("ai.endpoint").is_some_and(|e| !e.contains("PRIVATE")), "{:?}", s.status);
        assert!(!dir.join("ai.toml").exists());
        assert!(!s.form.summary(&Unit::Server).contains("PRIVATE"), "{}", s.form.summary(&Unit::Server));
    }
    s.form.endpoint = "https://llm.example/v1".into();
    assert_eq!(s.save(), [File::Ai]);
}
