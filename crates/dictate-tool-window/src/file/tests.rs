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
use crate::form::default_prompt;
use crate::test_dir::TestDir;
use dictate_config::Config;
use std::os::unix::fs::PermissionsExt;

const OLD: &str = "# mine\nlanguage = \"en\"\n[ai]\nprovider = \"anthropic\"\npreset = \"anthropic\"\napi_key_file = \"~/k\"\nremoved_modes = [\"email\"]\n[ai.modes]\nmine = \"Do it.\"\n[diagnose]\nmodel = \"claude-sonnet-5-5\"\n";

// for a tool without settings besides its model
fn load(set: &ConfigSet, own: File) -> Result<Disk, String> {
    super::load(set, own, None)
}

fn save(set: &ConfigSet, own: File, base: &Form, mine: &Form, known: Known) -> (Vec<File>, Result<(), SaveError>) {
    super::save(set, own, None, base, mine, Files { ai: known, own: Known::Missing })
}

fn set(name: &str, old: &str) -> (TestDir, ConfigSet) {
    let dir = TestDir::new(&format!("tool-window-{name}"));
    std::fs::write(dir.join("config.toml"), old).unwrap();
    let set = ConfigSet::of(&dir.join("config.toml"));
    (dir, set)
}

fn open(set: &ConfigSet) -> (Form, Form) {
    let f = load(set, File::Text).unwrap().form;
    (f.clone(), f)
}

fn put_file(set: &ConfigSet, f: File, text: &str) {
    std::fs::write(set.path(f).unwrap(), text).unwrap();
}

fn listing(dir: &TestDir) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

/// The first save of a user who has only the old file: `ai.toml` appears with everything that was set there, the old file
/// stays as it is, and dictation reads what the window shows.
#[test]
fn the_first_save_takes_the_old_settings_along() {
    let (dir, set) = set("first", OLD);
    let (base, mut mine) = open(&set);
    assert_eq!(listing(&dir), ["config.toml"], "reading creates nothing");
    mine.timeout_ms = 9000;
    let (written, r) = save(&set, File::Text, &base, &mine, Known::Missing);
    assert_eq!((written, r), (vec![File::Ai], Ok(())));
    assert_eq!(std::fs::read_to_string(set.base()).unwrap(), OLD);
    assert_eq!(listing(&dir), ["ai.toml", "ai.toml.lock", "config.toml"]);
    let mode = std::fs::metadata(dir.join("ai.toml")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let dictation = Config::load_or_default(set.base()).unwrap();
    assert_eq!(dictation.ai, mine.cfg());
    assert_eq!((dictation.ai.timeout_ms, dictation.ai.api_key_file.as_str(), dictation.language.as_str()), (9000, "~/k", "en"));
    assert!(!open(&set).0.dirty(&mine));
}

/// Every change of a mode reads back as it was typed, and the file holds no built-in prompt.
#[test]
fn modes_are_written_as_changes_to_the_built_in_ones() {
    let (dir, set) = set("modes", OLD);
    let step = |change: &dyn Fn(&mut Form)| {
        let (base, mut mine) = open(&set);
        change(&mut mine);
        assert_eq!(save(&set, File::Text, &base, &mine, Known::Missing).1, Ok(()));
        assert_eq!(open(&set).0.cfg(), mine.cfg());
        assert_eq!(Config::load_or_default(set.base()).unwrap().ai, mine.cfg());
        std::fs::read_to_string(dir.join("ai.toml")).unwrap()
    };
    let at = |f: &Form, n: &str| f.modes.iter().position(|m| m.name == n).unwrap();
    let text = step(&|f| {
        let i = at(f, "mine");
        f.default_mode = "mine".into();
        f.modes[i].model = "claude-opus-5-5".into();
        f.rename_mode(i, "ours".into());
    });
    assert!(text.contains("ours = \"Do it.\"") && text.contains("default_mode = \"ours\"") && !text.contains("mine"), "{text}");
    let text = step(&|f| {
        let i = at(f, "clean");
        f.modes[i].prompt = "Two\nlines.".into();
        f.modes.retain(|m| m.name != "to_en" && m.name != "ours");
        f.default_mode.clear();
    });
    assert!(text.contains("\"to_en\"") && text.contains("\"email\"") && !text.contains("ours"), "{text}");
    let text = step(&|f| {
        for (name, prompt) in f.removed_builtin() {
            f.add_mode(name, prompt, "");
        }
        let i = at(f, "clean");
        f.modes[i].prompt = default_prompt("clean").unwrap().into();
    });
    assert!(!text.contains("modes") && !text.contains("mode_models"), "nothing differs from the built-in modes: {text}");
}

#[test]
fn saving_keeps_comments_and_unrelated_keys() {
    let (dir, set) = set("comments", OLD);
    put_file(&set, File::Ai, "schema_version = 2\n# why\ntimeout_ms = 5000 # slow line\nformality = \"formal\"\n[modes] # own\nmine = \"Do it.\" # mine\n");
    let (base, mut mine) = open(&set);
    mine.timeout_ms = 9000;
    mine.add_mode("more", "x", "");
    save(&set, File::Text, &base, &mine, Known::Missing).1.unwrap();
    let text = std::fs::read_to_string(dir.join("ai.toml")).unwrap();
    let want = "schema_version = 2\n# why\ntimeout_ms = 9000 # slow line\nformality = \"formal\"\n[modes] # own\nmine = \"Do it.\" # mine\nmore = \"x\"\n";
    assert_eq!(text, want);
}

/// The file changed between the last look of the window and the save, and nothing has told the window: seen under the lock.
#[test]
fn a_change_behind_the_back_of_the_window_is_never_overwritten() {
    let (dir, set) = set("behind", OLD);
    put_file(&set, File::Ai, "schema_version = 2\ntimeout_ms = 5000\n");
    let (base, mut mine) = open(&set);
    let theirs = "schema_version = 2\ntimeout_ms = 6000\nformality = \"formal\"\n";
    put_file(&set, File::Ai, theirs);
    mine.timeout_ms = 9000;
    assert_eq!(save(&set, File::Text, &base, &mine, Known::Missing), (vec![], Err(SaveError::Conflict)));
    assert_eq!(std::fs::read_to_string(dir.join("ai.toml")).unwrap(), theirs);
    // another setting than the one that changed: both stay
    let mut mine = base.clone();
    mine.default_mode = "clean".into();
    save(&set, File::Text, &base, &mine, Known::Missing).1.unwrap();
    let now = open(&set).0;
    assert_eq!((now.timeout_ms, now.formality.as_str(), now.default_mode.as_str()), (6000, "formal", "clean"));
}

/// Each change alone is fine, together they are not: the mode was removed while the user made it the default.
#[test]
fn the_sum_of_two_changes_is_checked_too() {
    let (_dir, set) = set("sum", "");
    let (base, mut mine) = open(&set);
    mine.default_mode = "email".into();
    put_file(&set, File::Ai, "schema_version = 2\nremoved_modes = [\"email\"]\n");
    let (written, r) = save(&set, File::Text, &base, &mine, Known::Missing);
    assert!(written.is_empty() && matches!(&r, Err(SaveError::Field(f, _)) if f == "ai.default_mode"), "{r:?}");
}

#[test]
fn the_own_model_goes_to_the_file_of_the_tool_only() {
    let (dir, set) = set("own", OLD);
    let (base, mut mine) = open(&set);
    mine.own_model = "claude-opus-5-5".into();
    assert_eq!(save(&set, File::Text, &base, &mine, Known::Missing), (vec![File::Text], Ok(())));
    assert!(!dir.join("ai.toml").exists());
    let text = std::fs::read_to_string(dir.join("text.toml")).unwrap();
    assert!(text.contains("model = \"claude-opus-5-5\"") && !text.contains("key") && !text.contains("provider"), "{text}");
    let c = set.compose(Reader::Text).unwrap();
    assert_eq!(c.text_model, "claude-opus-5-5");
    // changed by somebody else: a conflict as well, and the same choice made twice is none
    let (base, mut mine) = open(&set);
    put_file(&set, File::Text, "schema_version = 2\n[ai]\nmodel = \"claude-sonnet-5-5\"\n");
    mine.own_model.clear();
    assert_eq!(save(&set, File::Text, &base, &mine, Known::Missing).1, Err(SaveError::Conflict));
    mine.own_model = "claude-sonnet-5-5".into();
    assert_eq!(save(&set, File::Text, &base, &mine, Known::Missing).1, Ok(()));
}

fn of_tool(program: &'static str, model: &str, file: &str) -> Other {
    Other { program, model: model.into(), file: file.into() }
}

/// With the file that holds the model, because the window tells the user to change it there.
#[test]
fn the_models_of_the_other_tools_are_read_and_their_mistakes_ignored() {
    let (_dir, set) = set("others", OLD);
    assert_eq!(load(&set, File::Text).unwrap().others, [of_tool("dictate-diagnose", "claude-sonnet-5-5", "config.toml")]);
    put_file(&set, File::Palette, "schema_version = 2\n[ai]\nmodel = \"fast\"\n");
    put_file(&set, File::Diagnose, "broken [");
    assert_eq!(load(&set, File::Text).unwrap().others, [of_tool("dictate-palette", "fast", "palette.toml")]);
}

/// A key that somebody has put into the wrong place reaches neither `ai.toml` nor a message, wherever it stands.
#[test]
fn a_key_never_gets_into_the_new_file() {
    const KEY: &str = "sk-PRIVATE-0123456789abcdef";
    let server = "provider = \"anthropic\"\n";
    for (i, line) in [format!("api_key_file = \"{KEY}\""), format!("api_key = \"{KEY}\""), format!("endpoint = \"https://u:{KEY}@host\"")].iter().enumerate() {
        let (dir, set) = set(&format!("key-{i}"), &format!("[ai]\n{server}{line}\n"));
        let said = match load(&set, File::Text) {
            Err(e) => e,
            Ok(d) => {
                let mut mine = d.form.clone();
                mine.timeout_ms = 9000;
                format!("{:?} {:?}", d.form, save(&set, File::Text, &d.form, &mine, Known::Missing).1.unwrap_err())
            }
        };
        assert!(!said.contains("PRIVATE"), "{said}");
        // the writer itself refuses, whatever a window asks for
        let e = set.update(File::Ai, |_| Ok(()), check_ai).unwrap_err();
        assert!(e.starts_with("ai.toml: ") && !e.contains("PRIVATE"), "{e}");
        assert!(!dir.join("ai.toml").exists());
    }
}

#[test]
fn a_file_with_a_mistake_or_a_link_is_not_written() {
    let (dir, set) = set("broken", OLD);
    let (base, mut mine) = open(&set);
    mine.timeout_ms = 9000;
    put_file(&set, File::Ai, "schema_version = 2\ntimeout_ms = \n");
    assert!(load(&set, File::Text).unwrap_err().contains("line 2"));
    assert!(matches!(save(&set, File::Text, &base, &mine, Known::Missing).1, Err(SaveError::Other(_))));
    put_file(&set, File::Ai, "schema_version = 2\n\ntimeout = 1\n");
    let said = "ai: unknown setting (line 3), did you mean `timeout_ms`?";
    assert!(load(&set, File::Text).unwrap_err().ends_with(said));
    assert!(matches!(save(&set, File::Text, &base, &mine, Known::Missing).1, Err(SaveError::Other(m)) if m.ends_with(said)));
    std::fs::rename(dir.join("ai.toml"), dir.join("elsewhere")).unwrap();
    std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("ai.toml")).unwrap();
    assert!(matches!(save(&set, File::Text, &base, &mine, Known::Missing).1, Err(SaveError::Other(m)) if m.contains("link")));
}

/// Somebody deletes `ai.toml` while `config.toml` still holds the old provider: nothing brings that back, and a new file is written
/// only by a user who has been told.
#[test]
fn a_lost_file_never_brings_the_old_provider_back() {
    let (dir, set) = set("lost", OLD);
    let (base, mut mine) = open(&set);
    mine.choose_preset("openai", &base);
    mine.model = "m".into();
    save(&set, File::Text, &base, &mine, Known::Missing).1.unwrap();
    let base = load(&set, File::Text).unwrap().form;
    std::fs::remove_file(dir.join("ai.toml")).unwrap();
    let disk = load(&set, File::Text).unwrap();
    assert!(disk.lost == [File::Ai] && disk.form.preset.is_empty() && disk.form.provider == "ollama");
    let mut mine = base.clone();
    mine.timeout_ms = 9000;
    assert_eq!(save(&set, File::Text, &base, &mine, Known::Missing), (vec![], Err(SaveError::Conflict)));
    assert!(!dir.join("ai.toml").exists());
    assert_eq!(save(&set, File::Text, &base, &mine, Known::Lost), (vec![File::Ai], Ok(())));
    let now = load(&set, File::Text).unwrap();
    assert!(now.lost.is_empty() && now.form.changes(&mine).is_empty());
    // in the meantime another program has written the file: its settings are not replaced
    let mut other = mine.clone();
    other.timeout_ms = 7000;
    assert_eq!(save(&set, File::Text, &base, &other, Known::Lost), (vec![], Err(SaveError::Conflict)));
}

/// Many windows at once: each adds a mode, none is lost.
#[test]
fn windows_that_save_at_once_lose_nothing() {
    let (_dir, set) = set("at-once", OLD);
    let (base, _) = open(&set);
    std::thread::scope(|s| {
        for i in 0..8 {
            let (set, base) = (&set, &base);
            s.spawn(move || {
                let mut mine = base.clone();
                mine.add_mode(&format!("w{i}"), "x", "");
                save(set, File::Text, base, &mine, Known::Missing).1.unwrap();
            });
        }
    });
    let now = open(&set).0;
    assert!((0..8).all(|i| now.mode(&format!("w{i}")).is_some()) && now.mode("mine").is_some());
}

/// Which switches count as "AI is on", in the old file and in the new ones.
#[test]
fn what_uses_ai() {
    let dir = TestDir::new("tool-uses-ai");
    let set = ConfigSet::of(&dir.join("config.toml"));
    assert!(!uses_ai(&set, File::Text), "nothing is on from the start");
    assert!(uses_ai(&set, File::Palette), "the palette in its own window");
    for (old, new, text) in [
        ("[features]\nai = true\n", "dictate.toml", "[features]\nai = true\n"),
        ("[features]\nactions = true\n", "actions.toml", "enabled = true\n"),
        ("[diagnose]\nenabled = true\n", "diagnose.toml", "enabled = true\n"),
    ] {
        std::fs::write(set.base(), old).unwrap();
        assert!(uses_ai(&set, File::Text), "{old}");
        std::fs::remove_file(set.base()).unwrap();
        std::fs::write(dir.join(new), format!("schema_version = 2\n{text}")).unwrap();
        assert!(uses_ai(&set, File::Text), "{new}");
        std::fs::remove_file(dir.join(new)).unwrap();
    }
    std::fs::write(set.base(), "[palette]\nenabled = false\n").unwrap();
    assert!(!uses_ai(&set, File::Palette));
    std::fs::write(set.base(), "[features\n").unwrap();
    assert!(!uses_ai(&set, File::Palette) && !uses_ai(&set, File::Text), "what cannot be read is off");
}
