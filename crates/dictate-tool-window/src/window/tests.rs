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
use crate::testing::drawn;

const TOOL: Tool = Tool { program: "dictate-text", program_window: "dictate-text-settings", title: "", file: File::Text, own_model_hint: "", own: None };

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

/// The file still matches when Apply starts. It changes while another writer holds the lock.
#[test]
fn apply_checks_the_contents_after_waiting_for_the_lock() {
    let (dir, mut s) = state("under-lock", "# original\n");
    s.form.timeout_ms = 9000;
    let path = dir.join("ai.toml");
    let lock = s.set.lock(File::Ai).unwrap();
    std::thread::scope(|scope| {
        let file = &path;
        scope.spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            std::fs::write(file, "").unwrap();
            drop(lock);
        });
        assert!(s.save().is_empty());
    });
    assert!(matches!(s.status, Status::Err(m) if m.contains("changed on disk")));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "");
    assert_eq!(s.form.timeout_ms, 9000);
    assert!(s.unreadable.is_some());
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
    assert!(s.lost.why.is_some() && s.conflicts.is_empty() && s.can_save());
    assert_eq!((s.form.timeout_ms, s.form.formality.as_str()), (9000, "formal"));
    s.revert();
    assert!(!s.dirty() && s.can_save());
    assert_eq!(s.save(), [File::Ai]);
    assert!(s.lost.why.is_none() && !s.can_save());
    assert_eq!((s.base.timeout_ms, s.base.formality.as_str()), (5000, "formal"));
    // a window that opens without the file starts with the defaults and can write them too
    std::fs::remove_file(dir.join("ai.toml")).unwrap();
    let mut new = State::new(TOOL, s.set.clone());
    assert!(new.lost.why.is_some() && new.form.formality == "auto");
    assert_eq!(new.save(), [File::Ai]);
    // an editor that deletes and writes again is no conflict
    std::fs::remove_file(dir.join("ai.toml")).unwrap();
    assert!(matches!(s.status, Status::Ok(_)));
    s.read();
    assert!(matches!(s.status, Status::None), "\"saved\" is no longer true");
    write(&dir, "timeout_ms = 7000\n");
    s.read();
    assert!(s.lost.why.is_none() && s.conflicts.is_empty() && !s.dirty());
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
    let behind = key_state(&format!("/run/openai{KEY}")).unwrap();
    assert!(!behind.contains("PRIVATE") && behind.contains("looks like an API key"), "{behind}");
    assert_eq!(key_state(" "), None);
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

/// What stands under the field of a model is a whole sentence, as a warning while it is typed and after a refused save, and it
/// stands there once.
#[test]
fn the_note_on_a_model_is_a_sentence() {
    let anthropic = "preset = \"anthropic\"\nprovider = \"anthropic\"\n";
    let (_dir, mut s) = state("model-note", anthropic);
    let count = |page: &str, line: &str| page.lines().filter(|l| *l == line).count();
    for (model, note) in [
        ("m2", "This is not a Claude model: the Anthropic API only serves claude-… models."),
        (KEY, "This looks like an API key, not like the name of a model. The key belongs in a file, and \"API key file\" takes the path of it."),
    ] {
        s.form.model = model.into();
        let page = drawn(&mut s);
        assert_eq!(count(&page, note), 1, "{page}");
        assert!(s.save().is_empty() && s.err("ai.model").is_some());
        let page = drawn(&mut s);
        assert_eq!(count(&page, note), 1, "{page}");
        assert!(!page.contains("Check:") && !page.lines().any(|l| l.starts_with("is ") || l.starts_with("looks ")), "{page}");
    }
    let (_dir, mut s) = state("model-note-local", "preset = \"ollama\"\nprovider = \"ollama\"\nmodel = \"claude-haiku-5-5\"\n");
    let page = drawn(&mut s);
    assert!(page.lines().any(|l| l.starts_with("This is a Claude model, but ") && l.ends_with(" protocol.")), "{page}");
}

/// A message about a refused save calls the setting as the page does, not by the key in the file.
#[test]
fn a_refused_ai_setting_has_the_name_of_its_field() {
    let (_dir, mut s) = state("field-names", "preset = \"anthropic\"\nprovider = \"anthropic\"\n");
    s.form.model = "m2".into();
    s.save();
    assert_eq!(s.status, Status::Err("Not saved: Model: is not a Claude model: the Anthropic API only serves claude-… models".into()));
    s.form.choose_preset("custom", &s.base.clone());
    let page = drawn(&mut s);
    for key in ["preset", "provider", "endpoint", "api_key_file", "model", "timeout_ms", "default_mode", "formality", "modes"] {
        let name = s.name_of(&format!("ai.{key}"));
        assert!(page.lines().any(|l| l == name) && name != key, "{key}: {name}");
    }
    assert_eq!((s.name_of("ai.mode_models.mine"), s.name_of("own.model")), ("Mode mine, model".into(), "Own model".into()));
}

/// The page in a window that gets real input. It keeps what each frame gives out: what it draws, what goes to the clipboard and to
/// the PRIMARY selection, and what assistive programs hear.
struct Window {
    ctx: egui::Context,
    _theme: theme::Live,
    time: f64,
    frame: String,
    commands: Vec<egui::OutputCommand>,
    /// The list beside the first field of a model
    list: Option<Rect>,
    /// The page has asked for the models
    asked: bool,
}

impl Window {
    fn open(s: &mut State) -> Window {
        let ctx = egui::Context::default();
        let _theme = theme::Live::start(&ctx);
        ctx.enable_accesskit();
        let mut w = Window { ctx, _theme, time: 0.0, frame: String::new(), commands: vec![], list: None, asked: false };
        w.frame(s, vec![]);
        w.frame(s, vec![]);
        w
    }

    fn frame(&mut self, s: &mut State, events: Vec<egui::Event>) {
        fn collect(shape: &egui::Shape, field: &mut Option<Rect>, list: &mut Option<Rect>, out: &mut String) {
            match shape {
                egui::Shape::Text(t) => {
                    *out += &format!("{}\n", t.galley.text());
                    if t.galley.text() == "API key file" {
                        *field = Some(t.visual_bounding_rect());
                    }
                    if t.galley.text() == "Choose…" {
                        list.get_or_insert(t.visual_bounding_rect());
                    }
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, field, list, out)),
                _ => {}
            }
        }
        self.time += 1.5; // what stays that long is a step for undo
        let screen_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(860.0, 6000.0)));
        let input = egui::RawInput { screen_rect, time: Some(self.time), events, focused: true, ..Default::default() };
        let mut full = self.ctx.clone().run_ui(input, |ui| {
            let mut ask = Requests::default();
            ai_page::show(s, ui, &mut ask);
            self.asked |= ask.models;
        });
        full.textures_delta.clear();
        let mut label = None;
        self.list = None;
        self.frame.clear();
        full.shapes.iter().for_each(|c| collect(&c.shape, &mut label, &mut self.list, &mut self.frame));
        self.frame += &format!("{:?}\n{:?}\n", full.platform_output.events, full.platform_output.accesskit_update);
        self.commands = full.platform_output.commands;
        self.ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, label.unwrap()));
    }

    /// Clicks into the field of the key file, which is below its label.
    fn click(&mut self, s: &mut State) {
        let label: Rect = self.ctx.data(|d| d.get_temp(egui::Id::NULL)).unwrap();
        let pos = pos2(label.left() + 100.0, label.bottom() + 25.0);
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(s, vec![egui::Event::PointerMoved(pos), button(true)]);
        self.frame(s, vec![button(false)]);
    }

    fn sent(&self) -> String {
        format!("{:?}", self.commands)
    }
}

#[test]
fn mode_controls_and_test_input_have_distinct_names() {
    let (_dir, mut s) = state("mode-names", CLOUD);
    for mode in &mut s.form.modes {
        mode.prompt.clear();
    }
    let w = Window::open(&mut s);
    assert!(s.form.modes.len() >= 2);
    for number in 1..=s.form.modes.len() {
        assert!(w.frame.contains(&format!("Remove mode {number}")));
        assert!(w.frame.contains(&format!("Prompt for mode {number}")));
    }
    assert!(w.frame.contains("AI test input"));
}

#[test]
fn both_tabs_reflect_a_click_in_the_same_frame() {
    let ctx = egui::Context::default();
    let _theme = theme::Live::start(&ctx);
    ctx.enable_accesskit();
    let mut tab = Tab::Ai;
    let mut frame = |events| {
        let out = ctx.run_ui(egui::RawInput { events, focused: true, ..Default::default() }, |ui| tabs(ui, "Settings", &mut tab));
        out.platform_output.accesskit_update.unwrap()
    };
    let tree = frame(vec![]);
    let rect = tree.nodes.iter().find(|(_, n)| n.label() == Some("Settings")).unwrap().1.bounds().unwrap();
    let pos = pos2((rect.x0 + 5.0) as f32, (rect.y0 + 5.0) as f32);
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(vec![egui::Event::PointerMoved(pos), button(true)]);
    let tree = frame(vec![button(false)]);
    assert_eq!(tab, Tab::Own);
    for (name, selected) in [("Settings", true), ("AI", false)] {
        let (_, node) = tree.nodes.iter().find(|(_, n)| n.label() == Some(name)).unwrap();
        assert_eq!(node.is_selected(), Some(selected));
    }
}

#[test]
fn model_and_endpoint_keep_ordinary_values_readable() {
    use crate::parts::{display_message, private_value};
    for ordinary in [
        "gpt-4o-mini",
        "claude-sonnet-4-5-20250929",
        "ollama/llama3.2:latest",
        "Qwen/Qwen2.5-Coder-32B-Instruct",
        "meta-llama/Meta-Llama-3-8B-Instruct",
        "http://localhost:11434/v1",
        "http://[::1]:8000",
        "http://127.0.0.1:8080/v1?format=json",
    ] {
        assert!(!private_value(ordinary), "{ordinary}");
        assert_eq!(display_message(ordinary), ordinary);
    }
    let generated = ["Az6yB2pQ", "wP9XmR7v", "K8dt3jU4", "zL1c5nFs"].concat();
    for sample in
        ["sk-PRIVATE", "https://user:example@localhost/v1", "http://localhost/?api_key=sample", "https://example.test/v1?foo=x&AccessToken=sample", &generated]
    {
        assert!(private_value(sample));
        assert!(!display_message(&format!("Server response: {sample}")).contains(sample));
    }
}

#[test]
fn conditional_editors_update_their_role_on_the_paste_frame() {
    use crate::parts::private_value;
    use egui::{Event, Role, TextStyle};
    for (style, sample) in [(TextStyle::Body, "sk-PRIVATE"), (TextStyle::Monospace, "http://localhost/?key=PRIVATE")] {
        let ctx = egui::Context::default();
        let _theme = theme::Live::start(&ctx);
        ctx.enable_accesskit();
        let mut value = String::new();
        let mut frame = |events| {
            let input = egui::RawInput { events, focused: true, ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                conditional_edit(ui, &mut value, "", private_value, false, 300.0, style.clone()).request_focus();
            });
            let output = &out.platform_output;
            assert!(!format!("{:?}{:?}{:?}", output.events, output.commands, output.accesskit_update).contains("PRIVATE"));
            let tree = out.platform_output.accesskit_update.unwrap();
            tree.nodes.iter().find(|(id, _)| *id == tree.focus).map(|(_, node)| node.role())
        };
        frame(vec![]);
        assert_eq!(frame(vec![]), Some(Role::TextInput));
        assert_eq!(frame(vec![Event::Paste(sample.into())]), Some(Role::PasswordInput));
        assert_eq!(frame(vec![]), Some(Role::PasswordInput));
        assert!(value == sample);
    }
}

#[test]
fn provider_feedback_and_address_hints_use_the_same_display_rules() {
    let (_dir, mut s) = state("provider-display", CLOUD);
    s.form.preset = "custom".into();
    s.form.provider = "openai".into();
    s.form.endpoint = "https://user:PRIVATE@localhost/v1".into();
    s.form.model = "sk-PRIVATE".into();
    s.models = Models::Failed("Reply for sk-PRIVATE".into());
    s.test.output = Some(Err("Reply for https://localhost/?token=PRIVATE".into()));
    assert!(!s.form.summary(&Unit::Server).contains("PRIVATE"));
    let w = Window::open(&mut s);
    assert!(!w.frame.contains("PRIVATE"));
    assert!(w.frame.contains("PasswordInput"));
}

fn key(key: egui::Key) -> egui::Event {
    egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }
}

fn ctrl(key: egui::Key) -> egui::Event {
    egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::CTRL | egui::Modifiers::COMMAND }
}

/// An invented key, long enough to be told from the name of a file.
const KEY: &str = concat!("sk", "-ant-PRIVATE-Zz9xW8vU7tS6rQ5pO4nM3lK2");

/// A key pasted without selecting the path first stands behind it. It is as hidden as one alone, also when it comes in two pieces
/// or in the same frame as the copy, and it is not saved.
#[test]
fn a_key_behind_a_path_is_given_away_nowhere() {
    use egui::{Event, Key};
    let paste = || Event::Paste(KEY.into());
    let write = || Event::Ime(egui::ImeEvent::Commit(KEY.into()));
    let all = || ctrl(Key::A);
    let ways: Vec<(&str, Vec<Vec<Event>>)> = vec![
        ("pasted", vec![vec![paste()], vec![]]),
        (
            "copied and cut",
            vec![vec![paste()], vec![all()], vec![Event::Copy], vec![Event::Cut], vec![ctrl(Key::Z)], vec![], vec![ctrl(Key::Y)], vec![ctrl(Key::Z)]],
        ),
        ("all in one frame", vec![vec![paste(), all(), Event::Copy, Event::Cut], vec![ctrl(Key::Z)], vec![]]),
        ("from the input method", vec![vec![write()], vec![all()], vec![Event::Cut]]),
        ("from the input method in one frame", vec![vec![write(), all(), Event::Cut], vec![]]),
        ("behind a space", vec![vec![Event::Text(" ".into()), paste()], vec![all()], vec![Event::Copy]]),
        ("before the path", vec![vec![key(Key::Home)], vec![key(Key::ArrowRight)], vec![paste()], vec![all()], vec![Event::Copy]]),
    ];
    let mut given = vec![];
    for (way, frames) in ways {
        let (dir, mut s) =
            state(&format!("behind-{}", way.len()), "preset = \"openai\"\nprovider = \"openai\"\nmodel = \"m\"\napi_key_file = \"/run/openai\"\n");
        let mut w = Window::open(&mut s);
        w.click(&mut s);
        w.frame(&mut s, vec![key(Key::End)]);
        let mut arrived = way.ends_with("in one frame");
        for (i, events) in frames.into_iter().enumerate() {
            w.frame(&mut s, events);
            arrived |= s.form.api_key_file.contains(KEY) && s.form.api_key_file.starts_with('/') && s.form.api_key_file.contains("run/openai");
            for (what, text) in [("shows", &w.frame), ("sends", &w.sent())] {
                if text.contains("PRIVATE") {
                    given.push(format!("{way}: frame {i} {what} it"));
                }
            }
        }
        assert!(arrived, "{way}: the input has not arrived");
        s.form.api_key_file = format!("/run/openai{KEY}");
        if !s.save().is_empty() || s.err("ai.api_key_file").is_none() || std::fs::read_to_string(dir.join("ai.toml")).unwrap().contains("PRIVATE") {
            given.push(format!("{way}: it is saved"));
        } else {
            assert_eq!(s.form.api_key_file, "/run/openai", "{way}: the saved path is back");
        }
    }
    assert!(given.is_empty(), "{given:#?}");
}

/// The field "Model" says at once that a key does not belong there, and no key gets into the file. No message repeats it.
#[test]
fn a_key_in_the_field_of_a_model_is_refused() {
    let (dir, mut s) = state("model-key", "preset = \"openai\"\nprovider = \"openai\"\nmodel = \"m\"\n[modes]\nmine = \"Do it.\"\n");
    let clean = s.form.clone();
    let of_mode = clean.cfg().mode_model_field("mine");
    for field in ["ai.model", of_mode.as_str(), "own.model"] {
        s.form = clean.clone();
        match field {
            "ai.model" => s.form.model = KEY.into(),
            "own.model" => s.form.own_model = KEY.into(),
            _ => s.form.modes.iter_mut().find(|m| m.name == "mine").unwrap().model = KEY.into(),
        }
        if field != "own.model" {
            assert!(drawn(&mut s).contains("looks like an API key"), "{field}: said while it is typed");
        }
        assert!(s.save().is_empty(), "{field}");
        let e = s.err(field).unwrap_or_else(|| panic!("{field}: {:?}", s.status));
        assert!(e.contains("looks like an API key") && !e.contains("PRIVATE") && !format!("{:?}", s.status).contains("PRIVATE"), "{field}: {e}");
        for file in std::fs::read_dir(&dir).unwrap() {
            assert!(!std::fs::read_to_string(file.unwrap().path()).unwrap().contains("PRIVATE"), "{field}");
        }
    }
}

/// The first frame counts as well: the field knows what it holds only after the input. And the key goes neither to the clipboard
/// nor to PRIMARY, from which the text actions read, also not on the way over undo.
#[test]
fn no_frame_and_no_selection_gives_a_typed_key_away() {
    use egui::{Event, Key};
    let paste = || Event::Paste("sk-PRIVATE".into());
    let undo = || ctrl(Key::Z);
    let redo = || ctrl(Key::Y);
    let all = || ctrl(Key::A);
    // each inner list is the input of one frame
    let ways: Vec<(&str, Vec<Vec<Event>>)> = vec![
        ("paste over a path", vec![vec![all()], vec![paste()], vec![]]),
        ("cut and undo", vec![vec![all()], vec![paste()], vec![all()], vec![Event::Copy], vec![Event::Cut], vec![undo()], vec![], vec![redo()], vec![undo()]]),
        ("all in one frame", vec![vec![all(), paste(), all(), Event::Copy, Event::Cut], vec![undo()], vec![]]),
        ("paste, select and undo in one frame", vec![vec![all(), paste(), all()], vec![], vec![undo()], vec![redo()], vec![]]),
        // a path until its first character goes
        ("without the slash", vec![vec![all()], vec![Event::Paste("/sk-PRIVATE".into())], vec![key(Key::Home)], vec![key(Key::Delete)], vec![]]),
    ];
    let mut given = vec![];
    for (way, frames) in ways {
        for old in ["/run/openai", ""] {
            let ai = format!("preset = \"openai\"\nprovider = \"openai\"\nmodel = \"m\"\napi_key_file = \"{old}\"\n");
            let (_dir, mut s) = state(&format!("frames-{}-{}", way.len(), old.len()), &ai);
            let mut w = Window::open(&mut s);
            w.click(&mut s);
            let mut arrived = false;
            for (i, events) in frames.iter().enumerate() {
                w.frame(&mut s, events.clone());
                arrived |= s.form.api_key_file == "sk-PRIVATE";
                let path = s.form.api_key_file.starts_with('/');
                for (what, text) in [("shows", &w.frame), ("sends", &w.sent())] {
                    if text.contains("PRIVATE") && !path {
                        given.push(format!("{way}, {old:?}: frame {i} {what} it"));
                    }
                }
            }
            assert!(arrived || way == "all in one frame", "{way}, {old:?}: the input has not arrived");
        }
    }
    assert!(given.is_empty(), "{given:#?}");
}

/// After the refused save the saved path is back. Undo does not bring the key back.
#[test]
fn undo_after_the_refused_save_does_not_bring_the_key_back() {
    let (_dir, mut s) = state("undo", "preset = \"openai\"\nprovider = \"openai\"\nmodel = \"m\"\napi_key_file = \"/run/openai\"\n");
    let mut w = Window::open(&mut s);
    w.click(&mut s);
    w.frame(&mut s, vec![ctrl(egui::Key::A)]);
    w.frame(&mut s, vec![egui::Event::Paste("sk-PRIVATE".into())]);
    w.frame(&mut s, vec![]);
    assert_eq!(s.form.api_key_file, "sk-PRIVATE");
    assert!(s.save().is_empty());
    for key in [Some(egui::Key::Z), Some(egui::Key::Z), Some(egui::Key::A), Some(egui::Key::Y), None] {
        w.frame(&mut s, key.map(ctrl).into_iter().collect());
        assert_eq!(s.form.api_key_file, "/run/openai", "{key:?}");
        assert!(!w.frame.contains("PRIVATE") && !w.sent().contains("PRIVATE"), "{key:?}: {} {}", w.frame, w.sent());
    }
}

/// A path is no secret: it can be read, copied, cut, brought back, and selected for PRIMARY.
#[test]
fn a_path_in_the_field_of_the_key_file_can_be_copied() {
    let (_dir, mut s) = state("copy-path", "preset = \"openai\"\nprovider = \"openai\"\nmodel = \"m\"\napi_key_file = \"/run/openai\"\n");
    let mut w = Window::open(&mut s);
    w.click(&mut s);
    w.frame(&mut s, vec![ctrl(egui::Key::A)]);
    assert!(w.frame.contains("/run/openai") && w.sent().contains("TextSelectionSettled(\"/run/openai\")"), "{}", w.sent());
    w.frame(&mut s, vec![egui::Event::Copy]);
    assert!(w.sent().contains("CopyText(\"/run/openai\")"), "{}", w.sent());
    w.frame(&mut s, vec![egui::Event::Cut]);
    assert!(w.sent().contains("CopyText(\"/run/openai\")") && s.form.api_key_file.is_empty());
    w.frame(&mut s, vec![ctrl(egui::Key::Z)]);
    assert_eq!(s.form.api_key_file, "/run/openai");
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
        assert!(s.notices().is_empty() && !s.dirty());
        s.form.timeout_ms = 9000;
        std::fs::remove_file(dir.join("ai.toml")).unwrap();
        if link {
            std::os::unix::fs::symlink(dir.join("nowhere"), dir.join("ai.toml.lock")).unwrap();
        }
        // saved before the watch has fired: the user hears of it before anything is written
        assert!(s.save().is_empty() && !dir.join("ai.toml").exists());
        for _ in 0..2 {
            let notice = s.notices().join("\n");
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
        assert!(s.notices().is_empty() && !s.dirty() && s.base.preset == "openai");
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
    assert!(!s.notices().join("\n").contains("defaults"));
    let mut new = State::new(TOOL, s.set.clone());
    for _ in 0..2 {
        assert!(new.notices().join("\n").contains("These are the defaults, not your former settings."), "{:?}", new.notices());
        new.read();
    }
}

/// The way out of a linked lock file takes the mark away, and the programs use the old section until the next save. A window that
/// has shown the loss does not turn to that section: Apply would write the old provider.
#[test]
fn a_window_that_has_shown_the_loss_stays_with_it() {
    let (dir, mut first) = state("lost-link", "");
    std::fs::write(dir.join("config.toml"), "[ai]\npreset = \"openai\"\nprovider = \"openai\"\nmodel = \"m\"\napi_key_file = \"/run/old\"\n").unwrap();
    first.read();
    first.form.timeout_ms = 5000;
    assert_eq!(first.save(), [File::Ai]);
    std::fs::remove_file(dir.join("ai.toml")).unwrap();
    std::fs::remove_file(dir.join("ai.toml.lock")).unwrap();
    std::os::unix::fs::symlink(dir.join("nowhere"), dir.join("ai.toml.lock")).unwrap();
    let mut s = State::new(TOOL, first.set.clone());
    assert!(!s.notices().is_empty() && s.form.api_key_file.is_empty());
    assert!(s.save().is_empty());
    assert!(matches!(&s.status, Status::Err(m) if m.contains("the old section [ai] of config.toml with its provider holds again")), "{:?}", s.status);
    std::fs::remove_file(dir.join("ai.toml.lock")).unwrap();
    s.read();
    let notice = s.notices().join("\n");
    assert!(notice.contains("use the section [ai] of config.toml instead") && notice.contains("These are the defaults"), "{notice}");
    assert!(s.form.api_key_file.is_empty() && s.form.preset != "openai" && s.can_save());
}

/// An address can carry a key behind the question mark, and the path of the request would come after it.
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

/// The old address has what may be a key. No new file holds it, and none is written that would send to another address by itself.
#[test]
fn an_old_address_with_a_query_is_not_taken_over() {
    for (name, part) in [("query", "?key=PRIVATE"), ("fragment", "#PRIVATE")] {
        for preset in ["custom", "openai"] {
            let dir = TestDir::new(&format!("tool-state-old-{name}-{preset}"));
            let old = format!("[ai]\npreset = \"{preset}\"\nprovider = \"openai\"\nmodel = \"m\"\nendpoint = \"https://llm.example/v1{part}\"\n");
            std::fs::write(dir.join("config.toml"), &old).unwrap();
            let open = || State::new(TOOL, ConfigSet::of(&dir.join("config.toml")));
            let mut s = open();
            let said = s.notices().join("\n");
            assert!(said.contains("the address in [ai]") && !said.contains("PRIVATE") && !s.dirty(), "{said}");
            let page = drawn(&mut s);
            assert!(page.contains("The saved address has a part behind") && page.contains("https://llm.example/v1") && !page.contains("PRIVATE"), "{page}");
            assert!(!format!("{:?}", s.form).contains("PRIVATE") && !s.form.summary(&Unit::Server).contains("PRIVATE"));
            // neither Apply alone nor another setting nor another model of the same server
            for change in [|_: &mut Form| {}, |f: &mut Form| f.timeout_ms = 9000, |f: &mut Form| f.model = "other".into()] {
                change(&mut s.form);
                assert!(s.save().is_empty() && s.err("ai.endpoint").is_some(), "{:?}", s.status);
                assert!(!dir.join("ai.toml").exists());
            }
            // the user decides: an address, or another provider with its own
            let ai = || std::fs::read_to_string(dir.join("ai.toml")).unwrap();
            s.form.endpoint = "https://new.example/v1".into();
            assert_eq!(s.save(), [File::Ai], "{:?}", s.status);
            assert!(ai().contains("https://new.example/v1") && ai().contains("timeout_ms = 9000") && !ai().contains("PRIVATE"), "{}", ai());
            assert!(s.notices().is_empty() && !s.dirty());
            std::fs::remove_file(dir.join("ai.toml")).unwrap();
            std::fs::remove_file(dir.join("ai.toml.lock")).unwrap();
            let mut s = open();
            s.form.choose_preset("anthropic", &s.base.clone());
            assert_eq!(s.save(), [File::Ai], "{:?}", s.status);
            assert!(ai().contains("anthropic") && ai().contains("endpoint = \"\"") && !ai().contains("PRIVATE"), "{}", ai());
            assert_eq!(std::fs::read_to_string(dir.join("config.toml")).unwrap(), old);
        }
    }
}

/// In an `ai.toml` made by hand such an address stays as it is: other settings can be saved, the server only with another address.
#[test]
fn a_hidden_address_in_the_file_is_kept_and_not_shown() {
    let line = "endpoint = \"https://llm.example/v1?key=PRIVATE\"";
    let (dir, mut s) = state("hidden-address", &format!("preset = \"custom\"\nprovider = \"openai\"\nmodel = \"m\"\n{line}\n"));
    assert!(s.notices().is_empty() && !drawn(&mut s).contains("PRIVATE"));
    s.form.timeout_ms = 9000;
    assert_eq!(s.save(), [File::Ai], "{:?}", s.status);
    assert!(std::fs::read_to_string(dir.join("ai.toml")).unwrap().contains(line));
    s.form.model = "other".into();
    assert!(s.save().is_empty() && s.err("ai.endpoint").is_some());
    s.form.endpoint = "https://llm.example/v1".into();
    assert_eq!(s.save(), [File::Ai], "{:?}", s.status);
    assert!(!std::fs::read_to_string(dir.join("ai.toml")).unwrap().contains("PRIVATE"));
}

/// The page AI alone, as in `dictate-text-settings`.
#[test]
fn the_timeout_at_its_limits_stays() {
    crate::testing::numbers_at_their_limits_stay(TOOL, &TestDir::new("tool-state-limits"));
}

const CLOUD: &str = "preset = \"anthropic\"\nprovider = \"anthropic\"\napi_key_file = \"/run/key\"\n";

/// Opening a window sends nothing to the provider. The user asks for the list by opening it, and with a server on another machine that
/// has an effect only while something uses AI.
#[test]
fn the_models_are_asked_for_only_when_the_user_opens_the_list() {
    let (dir, mut s) = state("models-asked", CLOUD);
    let mut w = Window::open(&mut s);
    assert!(!w.asked && s.models == Models::NotAsked, "looking at the page asks for nothing");
    let list = w.list.expect("the list is there before it was loaded").center();
    let button = |pressed| egui::Event::PointerButton { pos: list, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    // in one frame: the time between two frames here is too long for a click
    w.frame(&mut s, vec![egui::Event::PointerMoved(list), button(true), button(false)]);
    w.frame(&mut s, vec![]);
    assert!(w.asked);
    assert!(!s.ask_models() && s.models == Models::AiOff);
    w.frame(&mut s, vec![]);
    assert!(w.frame.contains("AI is off, so the provider is not asked"), "{}", w.frame);
    // open is not opened again
    w.asked = false;
    w.frame(&mut s, vec![]);
    assert!(!w.asked);
    std::fs::write(dir.join("config.toml"), "[features]\nai = true\n").unwrap();
    s.read();
    assert!(s.ask_models() && s.models == Models::Loading);
    s.take_in(Msg::Models(s.asked, Ok(["claude-x", "claude-y", "claude-z"].map(String::from).to_vec())));
    w.frame(&mut s, vec![]);
    w.frame(&mut s, vec![]);
    assert!(!w.asked);
}

#[test]
fn a_server_on_this_machine_may_always_be_asked() {
    let (_dir, mut s) = state("models-local", "preset = \"ollama\"\nprovider = \"ollama\"\n");
    assert!(s.ai_users.is_empty() && s.ask_models());
}

/// The test sends the sample text: nothing while AI is off, wherever the server is.
#[test]
fn the_test_sends_nothing_while_ai_is_off() {
    for ai in [CLOUD, "preset = \"ollama\"\nprovider = \"ollama\"\n"] {
        let (dir, mut s) = state("test-off", ai);
        s.test.input = "hello".into();
        assert!(s.ask_test().is_none() && !s.test.busy);
        assert_eq!(s.test.output, Some(Err(dictate_config_files::AI_OFF.into())));
        std::fs::write(dir.join("config.toml"), "[features]\nai = true\n").unwrap();
        s.read();
        assert_eq!(s.ask_test().unwrap().1, "hello");
        assert!(s.test.busy && s.test.output.is_none());
    }
}

/// The list belongs to the saved server: another one empties it, and a late answer of the old one does not come in.
#[test]
fn the_list_of_another_server_is_dropped() {
    let (dir, mut s) = state("models-server", "preset = \"ollama\"\nprovider = \"ollama\"\n");
    assert!(s.ask_models());
    let old = s.asked;
    write(&dir, "preset = \"custom\"\nprovider = \"ollama\"\nendpoint = \"http://127.0.0.1:9\"\n");
    s.read();
    assert_eq!(s.models, Models::NotAsked);
    s.take_in(Msg::Models(old, Ok(vec!["old".into()])));
    assert_eq!(s.models, Models::NotAsked);
    assert!(s.ask_models());
    s.take_in(Msg::Models(old, Ok(vec!["old".into()])));
    assert_eq!(s.models, Models::Loading);
    s.take_in(Msg::Models(s.asked, Err("no answer".into())));
    assert_eq!(s.models, Models::Failed("no answer".into()));
}

/// The list is opened before it is there. It then has the room for its entries, and not only for the line "Loading…".
#[test]
fn a_list_that_arrives_while_it_is_open_is_in_view() {
    let (_dir, mut s) = state("models-room", "preset = \"custom\"\nprovider = \"openai\"\nendpoint = \"http://127.0.0.1:9/v1\"\nmodel = \"own\"\n");
    let mut w = Window::open(&mut s);
    let pos = w.list.unwrap().center();
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    w.frame(&mut s, vec![egui::Event::PointerMoved(pos), button(true), button(false)]);
    assert!(s.ask_models());
    w.frame(&mut s, vec![]);
    s.take_in(Msg::Models(s.asked, Ok((1..=4).map(|i| format!("m{i}")).collect())));
    w.frame(&mut s, vec![]);
    w.frame(&mut s, vec![]);
    // what is outside of the popup is not painted
    assert!((1..=4).all(|i| w.frame.lines().any(|l| l == format!("m{i}"))), "{}", w.frame);
}
