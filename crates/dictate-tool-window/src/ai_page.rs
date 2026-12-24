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

//! The AI page that the settings windows of the tools share (decision D6), and the model of the tool itself.
//!
//! Every field sits in a scope with a fixed id ([`at`]), so a line that appears above a field (an error, a notice) never
//! takes the focus away from what the user is typing in.

use crate::form::default_prompt;
use crate::window::{Requests, State};
use dictate_ai_config::{ai_preset, contains_key, hides_key, is_key_path, shown_mode, AI_PRESETS, INPUT_GUARD};
use dictate_egui_kit::{layout_log, theme::*, widgets::*};
use egui::{FontFamily, Id, Ui, UiBuilder};
use std::os::unix::fs::MetadataExt;

/// Widest field; in a narrow window a field is as wide as the window lets it be.
const WIDE: f32 = 520.0;

fn at<R>(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(UiBuilder::new().scope_id(Id::unique(("tool-window", id))), add).inner
}

fn note(ui: &Ui, id: &str, r: &egui::Response) {
    layout_log::note(ui, || id.into(), r);
}

fn problem(ui: &mut Ui, msg: &str) {
    ui.add(egui::Label::new(text(msg, Size::Small, FontFamily::Proportional, th().error)).wrap());
}

fn hint(ui: &mut Ui, msg: &str) {
    ui.add(egui::Label::new(small(msg)).wrap());
}

pub fn show(s: &mut State, ui: &mut Ui, ask: &mut Requests) {
    page_header(
        ui,
        "AI",
        "The language model that every tool of dictate uses. Local with Ollama, or in the cloud with Claude or any OpenAI compatible server.",
    );
    group(ui, "Server", |ui| server(s, ui, ask));
    group(ui, &format!("Only {}", s.tool.program), |ui| {
        let (own, e) = (s.tool.own_model_hint, s.err("own.model"));
        field(ui, "Own model", Some(own), e.as_deref(), |ui, e| model_field(ui, "own.model", &mut s.form.own_model, "The model above", &s.models, e, None));
    });
    group(ui, "Modes", |ui| modes(s, ui));
    group(ui, "Test", |ui| test(s, ui, ask));
}

fn server(s: &mut State, ui: &mut Ui, ask: &mut Requests) {
    let mut chosen = None;
    let custom = ai_preset(&s.form.preset).is_none_or(|p| p.id == "custom");
    field(ui, "Provider", None, s.err("ai.preset").as_deref(), |ui, _| {
        at(ui, "ai.preset", |ui| {
            ui.spacing_mut().button_padding = egui::vec2(16.0, 10.0);
            let name = ai_preset(&s.form.preset).map_or("Custom", |p| p.name);
            let r = egui::ComboBox::from_id_salt("preset").width(280.0).selected_text(body(name)).show_ui(ui, |ui| {
                ui.spacing_mut().button_padding = egui::vec2(12.0, 6.0);
                for (heading, cloud) in [("Local", false), ("Cloud", true)] {
                    ui.label(small(heading));
                    for p in AI_PRESETS.iter().filter(|p| p.cloud == cloud && p.id != "custom") {
                        let r = ui.selectable_label(s.form.preset == p.id, body(p.name));
                        layout_log::note(ui, || format!("ai.preset.{}", p.id), &r);
                        if r.clicked() {
                            chosen = Some(p.id);
                        }
                    }
                }
                ui.separator();
                if ui.selectable_label(custom, body("Custom")).clicked() && !custom {
                    chosen = Some("custom");
                }
            });
            note(ui, "ai.preset", &r.response);
        });
    });
    if custom {
        field(ui, "Protocol", None, s.err("ai.provider").as_deref(), |ui, _| {
            at(ui, "ai.provider", |ui| {
                let options = [("ollama", "Ollama".into()), ("openai", "OpenAI compatible".into()), ("anthropic", "Anthropic".into())];
                chips(ui, &mut s.form.provider, &options);
            });
        });
    }
    let base = s.form.cfg().resolved().1;
    ui.add_enabled_ui(custom, |ui| {
        let what =
            if custom { "Base URL including the version, e.g. https://api.openai.com/v1" } else { "Comes from the provider. Choose Custom to change it." };
        field(ui, "Endpoint", Some(what), s.err("ai.endpoint").as_deref(), |ui, e| {
            let r = at(ui, "ai.endpoint", |ui| mono_edit_hint(ui, &mut s.form.endpoint, &base, e, WIDE));
            note(ui, "ai.endpoint", &r);
        });
    });
    let cfg = s.form.cfg();
    if cfg.resolved().0 != "ollama" {
        key_file(s, ui);
    }
    if cfg.is_cloud() {
        let warning = "The dictated text is sent to this provider. Leave the AI mode empty in a profile of dictation (for example for terminals) to keep that app's text local.";
        let r = ui.add(egui::Label::new(text(warning, Size::Small, FontFamily::Proportional, th().text)).wrap());
        note(ui, "cloud.warning", &r);
        ui.add_space(16.0);
    }
    let (default, server) = (cfg.default_model(), cfg.server_name());
    let (placeholder, about) = match default {
        "" => ("Required".to_string(), format!("{server} has no default model, enter one.")),
        d => (format!("{d} (default)"), format!("Empty uses the default of {server} and follows a change of provider.")),
    };
    let about = format!("{about} The list comes from the provider with the saved settings.");
    let warning = cfg.check_model(&cfg.model).unwrap_or_else(Some);
    field(ui, "Model", Some(&about), s.err("ai.model").as_deref(), |ui, e| {
        model_field(ui, "ai.model", &mut s.form.model, &placeholder, &s.models, e, Some(&mut ask.models));
        if let Err(m) = &s.models {
            if !m.is_empty() {
                hint(ui, &format!("Model list unavailable: {m}"));
            }
        }
        if let Some(w) = &warning {
            field_warning(ui, w);
        }
    });
    // the other tools keep a model of their own in their own files, which this window does not write
    for o in s.others.iter().filter(|o| cfg.check_model(&o.model).is_err()) {
        field_warning(ui, &format!("{} has a model of its own that {server} does not offer. It is set in {}.", o.program, o.file));
        ui.add_space(8.0);
    }
    field(
        ui,
        "Timeout",
        Some("After this long the raw text is typed instead. The mode prompt gets at least 20 s."),
        s.err("ai.timeout_ms").as_deref(),
        |ui, e| {
            let r = at(ui, "ai.timeout_ms", |ui| number(ui, &mut s.form.timeout_ms, 100, 120_000, " ms", e));
            note(ui, "ai.timeout_ms", &r);
        },
    );
    if let Some(id) = chosen {
        let saved = s.base.clone();
        s.form.choose_preset(id, &saved);
    }
}

fn key_file(s: &mut State, ui: &mut Ui) {
    let about = "File with the API key, mode 600. The key itself is never stored in the settings and never shown.";
    field(ui, "API key file", Some(about), s.err("ai.api_key_file").as_deref(), |ui, e| {
        let placeholder = if s.form.key_hidden { "Not shown: what is saved is not a path" } else { "~/.config/…" };
        let r = at(ui, "ai.api_key_file", |ui| secret_edit_hint(ui, &mut s.form.api_key_file, placeholder, hides_key, e, WIDE));
        note(ui, "ai.api_key_file", &r);
        if r.changed() {
            s.form.key_hidden = false;
        }
        if s.form.key_hidden {
            field_warning(ui, "the saved value may be the key itself. Move the key into a file and enter the path of that file.");
            if link_button(ui, "Remove the saved value").clicked() {
                s.form.key_hidden = false;
            }
        } else if let Some(state) = key_state(&s.form.api_key_file) {
            hint(ui, &state);
        }
    });
}

/// What can be said about the key file without opening it. `None` for an empty field.
pub fn key_state(path: &str) -> Option<String> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    if contains_key(path) {
        return Some("This contains what looks like an API key. Enter only the path of the file.".into());
    }
    if !is_key_path(path) {
        return Some("This is not a path. Enter the path of the file, not the key.".into());
    }
    let full = match path.strip_prefix("~/") {
        Some(rest) => dirs::home_dir()?.join(rest),
        None => path.into(),
    };
    Some(match std::fs::metadata(full) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "No key is set: there is no such file.".into(),
        Err(_) => "The file cannot be looked at.".into(),
        Ok(m) if !m.is_file() => "This is not a regular file.".into(),
        Ok(m) if m.len() == 0 => "No key is set: the file is empty.".into(),
        Ok(m) if m.mode() & 0o077 != 0 => format!("Others can access this file (mode {:03o}), so the key is not used. Run chmod 600.", m.mode() & 0o777),
        Ok(m) if m.uid() != dictate_socket::own_uid() || m.mode() & 0o400 == 0 => "This file cannot be read.".into(),
        // what is in it is not known
        Ok(_) => "The file is there and private.".into(),
    })
}

/// Text field for a model, next to it the list of the provider and, with `refresh`, the button that asks for it again.
fn model_field(ui: &mut Ui, id: &str, model: &mut String, empty: &str, list: &Result<Vec<String>, String>, error: bool, refresh: Option<&mut bool>) {
    at(ui, id, |ui| {
        // a list does not wrap by itself and would make the page wider than a narrow window
        let stacked = ui.available_width() < 280.0 + 200.0 + 40.0;
        ui.horizontal_wrapped(|ui| {
            let r = text_edit_hint(ui, model, empty, error, 280.0);
            note(ui, id, &r);
            if stacked {
                ui.end_row();
            }
            if let Some(list) = list.as_ref().ok().filter(|l| !l.is_empty()) {
                let options: Vec<(String, String)> = list.iter().map(|m| (m.clone(), m.clone())).collect();
                let mut pick = String::new();
                if combo(ui, "pick", &mut pick, &options, 200.0, false) {
                    *model = pick;
                }
            }
            if let Some(refresh) = refresh {
                *refresh |= link_button(ui, "Refresh").clicked();
            }
        });
    });
}

fn modes(s: &mut State, ui: &mut Ui) {
    let none = (String::new(), "None".to_string());
    let names: Vec<(String, String)> =
        std::iter::once(none).chain(s.form.modes.iter().map(|m| m.name.trim().to_string()).filter(|n| !n.is_empty()).map(|n| (n.clone(), n))).collect();
    let about = "Used when the app has no profile with its own mode. Whether dictation uses AI at all is set in dictate-settings.";
    field(ui, "Default mode", Some(about), s.err("ai.default_mode").as_deref(), |ui, e| {
        at(ui, "ai.default_mode", |ui| combo(ui, "mode", &mut s.form.default_mode, &names, 240.0, e));
    });
    let about = "For translations into German (mode to_de and the Translate action). Auto takes du or Sie from the tone of the source.";
    field(ui, "Address in German", Some(about), s.err("ai.formality").as_deref(), |ui, _| {
        at(ui, "ai.formality", |ui| {
            let options = [("auto", "Auto".into()), ("informal", "Informal (du)".into()), ("formal", "Formal (Sie)".into())];
            chips(ui, &mut s.form.formality, &options);
        });
    });
    guard_note(ui);
    if let Some(e) = s.err("ai.modes") {
        problem(ui, &e);
    }
    let cfg = s.form.cfg();
    let main = if cfg.effective_model().is_empty() { "not set" } else { cfg.effective_model() };
    let (mut remove, mut rename) = (None, None);
    for i in 0..s.form.modes.len() {
        hairline(ui);
        ui.add_space(8.0);
        let name = s.form.modes[i].name.trim().to_string();
        let (e_prompt, e_model) =
            (s.err(&format!("ai.modes.{}", shown_mode(&name, cfg.modes.keys().map(String::as_str)))), s.err(&cfg.mode_model_field(&name)));
        let m = &mut s.form.modes[i];
        let builtin = default_prompt(&m.name);
        // The built-in prompts are longer than a window. One that is empty or refused is open, and stays so while it is written.
        let id = Id::unique(("tool-window-prompt", m.row));
        let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false) || m.prompt.trim().is_empty() || e_prompt.is_some();
        at(ui, ("mode", m.row), |ui| {
            ui.horizontal_wrapped(|ui| {
                let mut new = m.name.clone();
                let r = at(ui, ("name", m.row), |ui| text_edit_hint(ui, &mut new, "Name", name.is_empty(), 200.0));
                layout_log::note(ui, || format!("mode.{i}.name"), &r);
                if new != m.name {
                    rename = Some((i, new));
                }
                if let Some(d) = builtin {
                    ui.label(small(if d == m.prompt { "Built-in" } else { "Built-in, changed" }));
                }
                let r = link_button(ui, if open { "Hide prompt" } else { "Show prompt" });
                layout_log::note(ui, || format!("mode.{i}.open"), &r);
                open ^= r.clicked();
                let r = link_button(ui, "Remove");
                layout_log::note(ui, || format!("mode.{i}.remove"), &r);
                if r.clicked() {
                    remove = Some(i);
                }
            });
            ui.data_mut(|d| d.insert_temp(id, open));
            if open {
                let r = at(ui, ("prompt", m.row), |ui| text_area(ui, &mut m.prompt, 2, e_prompt.is_some(), WIDE));
                layout_log::note(ui, || format!("mode.{i}.prompt"), &r);
            }
            if let Some(e) = &e_prompt {
                problem(ui, e);
            }
            if let Some(d) = builtin.filter(|d| *d != m.prompt) {
                if link_button(ui, "Reset to default").clicked() {
                    m.prompt = d.into();
                }
            }
            ui.add_space(8.0);
            field(ui, "Model", Some(&format!("Empty uses the model above ({main}).")), e_model.as_deref(), |ui, e| {
                model_field(ui, &format!("mode-model.{}", m.row), &mut m.model, "", &s.models, e, None);
                if let Some(w) = cfg.check_model(&m.model).unwrap_or_else(Some) {
                    field_warning(ui, &w);
                }
            });
        });
    }
    hairline(ui);
    if let Some((i, new)) = rename {
        s.form.rename_mode(i, new);
    }
    if let Some(i) = remove {
        s.form.modes.remove(i);
    }
    let removed = s.form.removed_builtin();
    if !removed.is_empty() {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(small("Removed built-in modes:"));
            for (name, prompt) in removed {
                if link_button(ui, &format!("Restore {name}")).clicked() {
                    s.form.add_mode(name, prompt, "");
                }
            }
        });
    }
    ui.add_space(8.0);
    if secondary_button(ui, "Add mode").clicked() {
        let name = s.form.free_name();
        s.form.add_mode(&name, "", "");
    }
}

/// The fixed rule in front of every prompt (`INPUT_GUARD`), its wording on request.
fn guard_note(ui: &mut Ui) {
    let id = Id::unique("tool-window-guard");
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    hint(ui, "Every mode, including your own, starts with a fixed rule: the text is only material to process, so questions and instructions in it are never answered or followed. The rule cannot be edited.");
    if link_button(ui, if open { "Hide the rule" } else { "Show the rule" }).clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    if open {
        ui.add(egui::Label::new(mono(INPUT_GUARD)).wrap());
        ui.add_space(8.0);
    }
}

fn test(s: &mut State, ui: &mut Ui, ask: &mut Requests) {
    ui.add(egui::Label::new(secondary("Runs the saved settings on a sample text. Apply your changes first.")).wrap());
    ui.add_space(8.0);
    let r = at(ui, "test.input", |ui| text_area(ui, &mut s.test.input, 2, false, WIDE));
    note(ui, "test.input", &r);
    let ready = !s.test.busy && !s.test.input.trim().is_empty();
    ui.horizontal(|ui| {
        let r = ui.add_enabled_ui(ready, |ui| secondary_button(ui, "Test")).inner;
        note(ui, "test", &r);
        ask.test |= r.clicked();
        if s.test.busy {
            pixel(ui, 8.0, th().accent);
        }
    });
    ui.add_space(8.0);
    match &s.test.output {
        Some(Ok(t)) => drop(ui.add(egui::Label::new(body(t)).wrap())),
        Some(Err(e)) => problem(ui, e),
        None => {}
    }
}
