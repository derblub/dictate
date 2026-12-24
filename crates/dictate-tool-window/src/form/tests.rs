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

fn form(f: impl FnOnce(&mut Form)) -> Form {
    let mut x = Form::new(&AiCfg::default(), "");
    f(&mut x);
    x
}

fn names(f: &Form) -> Vec<&str> {
    f.modes.iter().map(|m| m.name.as_str()).collect()
}

fn set_prompt(f: &mut Form, name: &str, prompt: &str) {
    f.modes.iter_mut().find(|m| m.name == name).unwrap().prompt = prompt.into();
}

#[test]
fn a_form_gives_back_the_settings_it_was_made_from() {
    let mut ai = AiCfg { model: "m".into(), default_mode: "clean".into(), ..AiCfg::default() };
    ai.modes.insert("mine".into(), "Do it.".into());
    ai.mode_models.insert("mine".into(), "other".into());
    assert_eq!(Form::new(&ai, "").cfg(), ai);
    assert!(!Form::new(&ai, "").dirty(&Form::new(&ai, "")));
}

/// What only one side has changed is taken over without a question, whichever side it is.
#[test]
fn changes_of_different_settings_come_together() {
    let base = form(|_| {});
    let mut mine = form(|f| f.timeout_ms = 9000);
    set_prompt(&mut mine, "clean", "Mine.");
    let disk = form(|f| {
        f.formality = "formal".into();
        f.add_mode("theirs", "Theirs.", "");
        f.modes.retain(|m| m.name != "email");
    });
    let mut conflicts = BTreeSet::new();
    mine.follow(&base, &disk, &mut conflicts);
    assert!(conflicts.is_empty());
    assert_eq!((mine.timeout_ms, mine.formality.as_str()), (9000, "formal"));
    assert_eq!(mine.mode("clean").unwrap().prompt, "Mine.");
    assert!(mine.mode("theirs").is_some() && mine.mode("email").is_none());
    assert_eq!(mine.changes(&disk), BTreeSet::from([Unit::Timeout, Unit::Mode("clean".into())]));
}

#[test]
fn a_conflict_keeps_what_was_typed_until_the_two_agree() {
    let base = form(|_| {});
    let mut mine = form(|f| f.timeout_ms = 9000);
    set_prompt(&mut mine, "clean", "Mine.");
    let mut disk = form(|f| f.timeout_ms = 5000);
    disk.modes.retain(|m| m.name != "clean");
    let mut conflicts = BTreeSet::new();
    mine.follow(&base, &disk, &mut conflicts);
    assert_eq!(conflicts, BTreeSet::from([Unit::Timeout, Unit::Mode("clean".into())]));
    assert_eq!((mine.timeout_ms, mine.mode("clean").unwrap().prompt.as_str()), (9000, "Mine."));
    // reading the same state again decides nothing
    mine.follow(&disk, &disk.clone(), &mut conflicts);
    assert_eq!(conflicts.len(), 2);
    let agreed = form(|f| f.timeout_ms = 9000);
    mine.follow(&disk, &agreed, &mut conflicts);
    assert!(!conflicts.contains(&Unit::Timeout));
}

/// Merged field by field, the key file of one provider would be used at the address of the other.
#[test]
fn server_and_key_file_never_come_from_two_sides() {
    let base = form(|f| (f.preset, f.provider) = ("anthropic".into(), "anthropic".into()));
    let mut mine = base.clone();
    mine.api_key_file = "~/anthropic-key".into();
    let mut disk = base.clone();
    (disk.preset, disk.provider) = ("openai".into(), "openai".into());
    let mut conflicts = BTreeSet::new();
    mine.follow(&base, &disk, &mut conflicts);
    assert_eq!(conflicts, BTreeSet::from([Unit::Server]));
    assert_eq!((mine.preset.as_str(), mine.api_key_file.as_str()), ("anthropic", "~/anthropic-key"));
    mine.take(&disk, &Unit::Server);
    assert_eq!((mine.preset.as_str(), mine.api_key_file.as_str()), ("openai", ""));
}

#[test]
fn a_new_name_takes_model_and_default_along() {
    let mut f = form(|f| f.default_mode = "to_de".into());
    let i = f.modes.iter().position(|m| m.name == "to_de").unwrap();
    f.modes[i].model = "big".into();
    f.rename_mode(i, "german".into());
    let cfg = f.cfg();
    assert_eq!((cfg.default_mode.as_str(), cfg.mode_models.get("german").map(String::as_str)), ("german", Some("big")));
    assert!(!cfg.modes.contains_key("to_de"));
    // on the way to its name a row may pass the name of another one: that one keeps the default
    f.add_mode("german", "x", "");
    let last = f.modes.len() - 1;
    f.rename_mode(last, "germany".into());
    assert_eq!(f.default_mode, "german");
}

#[test]
fn another_provider_drops_key_endpoint_and_foreign_models() {
    let saved = form(|f| {
        (f.preset, f.provider, f.api_key_file) = ("anthropic".into(), "anthropic".into(), "~/k".into());
        (f.model, f.own_model) = ("claude-sonnet-5-5".into(), "claude-haiku-5-5".into());
        f.modes[0].model = "claude-opus-5-5".into();
    });
    let mut f = saved.clone();
    f.choose_preset("openai", &saved);
    assert_eq!((f.provider.as_str(), f.api_key_file.as_str(), f.model.as_str(), f.own_model.as_str()), ("openai", "", "", ""));
    assert!(f.modes.iter().all(|m| m.model.is_empty()));
    f.choose_preset("anthropic", &saved);
    assert!(!f.dirty(&saved), "back to the saved provider brings its values back");
    f.choose_preset("custom", &saved);
    assert_eq!((f.endpoint.as_str(), f.api_key_file.as_str()), ("https://api.anthropic.com", "~/k"));
}

const KEY: &str = "sk-ant-PRIVATE-0123456789abcdef";

#[test]
fn a_key_in_place_of_its_path_is_neither_shown_nor_saved() {
    let ai = AiCfg { preset: "anthropic".into(), provider: "anthropic".into(), api_key_file: KEY.into(), ..AiCfg::default() };
    let hidden = Form::new(&ai, "");
    assert!(hidden.key_hidden && !format!("{hidden:?}").contains("PRIVATE"));
    let base = hidden.clone();
    let mut mine = hidden.clone();
    assert!(!mine.dirty(&base), "opening the page changes nothing");
    mine.timeout_ms = 9000;
    let e = mine.check(&base).unwrap_err();
    assert_eq!(e.field, "ai.api_key_file");
    // the same for a key that the user pastes now
    (mine.key_hidden, mine.api_key_file) = (false, KEY.into());
    let e = mine.check(&base).unwrap_err();
    assert!(e.field == "ai.api_key_file" && !e.to_string().contains("PRIVATE"), "{e}");
    assert!(!mine.summary(&Unit::Server).contains("PRIVATE"));
    for good in ["", "~/key", "/run/key"] {
        mine.api_key_file = good.into();
        mine.check(&base).unwrap();
    }
}

#[test]
fn what_cannot_be_saved_names_its_field() {
    let base = form(|_| {});
    let field = |f: &dyn Fn(&mut Form)| {
        let mut x = base.clone();
        f(&mut x);
        x.check(&base).unwrap_err().field
    };
    let claude = |f: &mut Form| (f.preset, f.provider) = ("anthropic".into(), "anthropic".into());
    assert_eq!(field(&|f| f.timeout_ms = 5), "ai.timeout_ms");
    assert_eq!(field(&|f| f.default_mode = "gone".into()), "ai.default_mode");
    assert_eq!(field(&|f| f.add_mode(" ", "x", "")), "ai.modes");
    assert_eq!(field(&|f| f.add_mode("clean", "x", "")), "ai.modes");
    assert_eq!(field(&|f| f.add_mode("new", " ", "")), "ai.modes.new");
    assert_eq!(field(&|f| (f.preset, f.provider) = ("openai".into(), "openai".into())), "ai.model");
    assert_eq!(
        field(&|f| {
            claude(f);
            f.model = "qwen2.5".into()
        }),
        "ai.model"
    );
    assert_eq!(
        field(&|f| {
            claude(f);
            f.own_model = "qwen2.5".into()
        }),
        "own.model"
    );
    assert_eq!(
        field(&|f| {
            claude(f);
            f.modes[0].model = "qwen2.5".into()
        }),
        "ai.mode_models.clean"
    );
}

/// A model that does not fit but stood there before does not block the saving of something else.
/// The check does not repeat every name of a mode; its error still belongs to one field of the page, also if two names
/// are not shown.
#[test]
fn an_error_of_the_model_of_a_mode_is_at_its_field() {
    let modes = ["Mail (kurz)", "Kundenkorrespondenzen", "to_de", "Brief (lang)"];
    for wrong in modes {
        let f = form(|f| {
            (f.preset, f.provider, f.model) = ("openai".into(), "openai".into(), "gpt-5".into());
            f.modes.retain(|m| m.name != "to_de");
            for m in modes {
                f.add_mode(m, "Correct it.", if m == wrong { "claude-haiku-5-5" } else { "gpt-5-mini" });
            }
        });
        let e = f.check(&form(|_| {})).unwrap_err();
        let at: Vec<&str> = f.modes.iter().map(|m| m.name.as_str()).filter(|n| f.cfg().mode_model_field(n) == e.field).collect();
        assert_eq!(at, [wrong], "{e:?}");
    }
}

#[test]
fn an_old_mismatch_blocks_nothing_else() {
    let base = form(|f| (f.preset, f.provider, f.model) = ("anthropic".into(), "anthropic".into(), "qwen2.5".into()));
    let mut mine = base.clone();
    mine.timeout_ms = 9000;
    mine.check(&base).unwrap();
}

#[test]
fn restored_and_new_modes_get_names_and_rows_of_their_own() {
    let mut f = form(|f| f.modes.retain(|m| m.name != "email"));
    assert_eq!(f.removed_builtin().iter().map(|(n, _)| *n).collect::<Vec<_>>(), ["email"]);
    f.add_mode("mode6", "x", "");
    let name = f.free_name();
    assert!(!names(&f).contains(&name.as_str()));
    f.add_mode(&name, "y", "");
    let rows: BTreeSet<u64> = f.modes.iter().map(|m| m.row).collect();
    assert_eq!(rows.len(), f.modes.len());
}
