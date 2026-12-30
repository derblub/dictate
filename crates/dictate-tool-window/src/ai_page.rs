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

use crate::form::default_prompt;
use crate::parts::{
    at, display_message, guard_note, hint, model_field, model_notes, note, private_value, problem, shown_model, ModelList, Models, AI_OFF, WIDE,
};
use crate::window::{Requests, State};
use dictate_ai_config::{ai_preset, contains_key, hides_key, is_key_path, shown_mode, AI_PRESETS};
use dictate_egui_kit::{layout_log, theme::*, widgets::*};
use egui::{FontFamily, Id, Ui};
use std::os::unix::fs::MetadataExt;

pub fn show(s: &mut State, ui: &mut Ui, ask: &mut Requests) {
    page_header(
        ui,
        "AI",
        "The language model that every tool of dictate uses. Local with Ollama, or in the cloud with Claude or any OpenAI compatible server.",
    );
    group(ui, "Server", |ui| server(s, ui, ask));
    // a tool with a page of its own has its model there
    if s.own.is_none() {
        group(ui, &format!("Only {}", s.tool.program), |ui| {
            let own = s.tool.own_model_hint;
            let (e, _) = model_notes(&s.form.cfg(), &s.form.own_model, s.err("own.model"));
            field(ui, "Own model", Some(own), e.as_deref(), |ui, e| {
                model_field(ui, "own.model", &mut s.form.own_model, "The model above", e, ModelList { models: &s.models, refresh: false, ask: &mut ask.models })
            });
        });
    }
    group(ui, "Modes", |ui| modes(s, ui, ask));
    group(ui, "Test", |ui| test(s, ui, ask));
}

fn server(s: &mut State, ui: &mut Ui, ask: &mut Requests) {
    let mut chosen = None;
    let custom = ai_preset(&s.form.preset).is_none_or(|p| p.id == "custom");
    field(ui, "Provider", None, s.err("ai.preset").as_deref(), |ui, _| {
        at(ui, "ai.preset", |ui| {
            ui.spacing_mut().button_padding = egui::vec2(16.0, 10.0);
            let name = ai_preset(&s.form.preset).map_or("Custom", |p| p.name);
            let mut selected_custom = false;
            let r = egui::ComboBox::from_id_salt("preset").width(280.0).selected_text(body(name)).show_ui(ui, |ui| {
                ui.spacing_mut().button_padding = egui::vec2(12.0, 6.0);
                for (heading, cloud) in [("Local", false), ("Cloud", true)] {
                    ui.label(small(heading));
                    for p in AI_PRESETS.iter().filter(|p| p.cloud == cloud && p.id != "custom") {
                        let r = ui.selectable_label(s.form.preset == p.id, body(p.name));
                        layout_log::note(ui, || format!("ai.preset.{}", p.id), &r);
                        if r.clicked() {
                            chosen = Some(p.id);
                            ui.close();
                        }
                    }
                }
                ui.separator();
                if ui.selectable_label(custom, body("Custom")).clicked() {
                    selected_custom = true;
                    if !custom {
                        chosen = Some("custom");
                    }
                    ui.close();
                }
            });
            let selected = chosen.and_then(ai_preset).map_or(name, |p| p.name);
            combo_state(&r, selected_custom || chosen.is_some(), Some(selected));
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
        field(ui, "Endpoint", Some(what), s.err("ai.endpoint").as_deref().map(display_message), |ui, e| {
            let r = at(ui, "ai.endpoint", |ui| secret_edit_hint(ui, &mut s.form.endpoint, display_message(&base), private_value, e, WIDE));
            note(ui, "ai.endpoint", &r);
        });
    });
    if s.form.hidden_address().is_some() {
        field_warning(ui, "The saved address has a part behind ? or #, which may be a key. It is not shown, and nothing is sent to this address.");
        if !custom {
            ui.horizontal_wrapped(|ui| {
                let r = link_button(ui, "Use the address of the provider");
                note(ui, "ai.endpoint.drop", &r);
                if r.clicked() {
                    s.form.address_hidden = None;
                }
            });
        }
        ui.add_space(16.0);
    }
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
    let about = format!("{about} The list comes from the provider with the saved settings, when you open it.");
    let (e_model, warning) = model_notes(&cfg, &cfg.model, s.err("ai.model"));
    field(ui, "Model", Some(&about), e_model.as_deref(), |ui, e| {
        model_field(ui, "ai.model", &mut s.form.model, &placeholder, e, ModelList { models: &s.models, refresh: true, ask: &mut ask.models });
        // also what "Refresh" led to
        match &s.models {
            Models::Failed(m) => hint(ui, &format!("Model list unavailable: {}", display_message(m))),
            Models::AiOff => hint(ui, AI_OFF),
            _ => {}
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
            let r = at(ui, "ai.timeout_ms", |ui| number(ui, &mut s.form.timeout_ms, dictate_ai_config::limits::AI_TIMEOUT_MS, " ms", e));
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
            field_warning(ui, "The saved value may be the key itself. Move the key into a file and enter the path of that file.");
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

fn modes(s: &mut State, ui: &mut Ui, ask: &mut Requests) {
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
    guard_note(
        ui,
        "Every mode, including your own, starts with a fixed rule: the text is only material to process, so questions and instructions in it are never answered or followed. The rule cannot be edited.",
    );
    if let Some(e) = s.err("ai.modes") {
        problem(ui, &e);
    }
    let cfg = s.form.cfg();
    let main = shown_model(cfg.effective_model(), "not set");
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
                let action = if open { "Hide prompt" } else { "Show prompt" };
                let r = link_button(ui, action).accessible_name(format!("{action} for mode {}", i + 1));
                layout_log::note(ui, || format!("mode.{i}.open"), &r);
                open ^= r.clicked();
                let r = link_button(ui, "Remove").accessible_name(format!("Remove mode {}", i + 1));
                layout_log::note(ui, || format!("mode.{i}.remove"), &r);
                if r.clicked() {
                    remove = Some(i);
                }
            });
            ui.data_mut(|d| d.insert_temp(id, open));
            if open {
                let r = at(ui, ("prompt", m.row), |ui| text_area(ui, &mut m.prompt, 2, e_prompt.is_some(), WIDE))
                    .accessible_name(format!("Prompt for mode {}", i + 1));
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
            let (e_model, warning) = model_notes(&cfg, &m.model, e_model);
            field(ui, "Model", Some(&format!("Empty uses the model above ({main}).")), e_model.as_deref(), |ui, e| {
                model_field(ui, &format!("mode-model.{}", m.row), &mut m.model, "", e, ModelList { models: &s.models, refresh: false, ask: &mut ask.models });
                if let Some(w) = &warning {
                    field_warning(ui, w);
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

/// Stands above the test while nothing uses AI
const TEST_IS_OFF: &str = "AI is off: neither dictation, the text actions nor the diagnosis uses it. The test sends nothing until one of them is on.";

/// What uses AI, and where the sample text goes
fn test_goes_to(s: &State) -> String {
    let ai = s.base.cfg();
    let host = dictate_ai_config::parse_endpoint(&ai.resolved().1).map_or_else(|_| "the saved server".into(), |e| e.host);
    format!("AI is on for {}. The test sends the text below to {host}{}.", s.ai_users.join(", "), if ai.is_cloud() { " (cloud)" } else { "" })
}

fn test(s: &mut State, ui: &mut Ui, ask: &mut Requests) {
    ui.add(egui::Label::new(secondary("Runs the saved settings on a sample text. Apply your changes first.")).wrap());
    ui.add_space(4.0);
    // what holds, before the user presses the button
    let on = !s.ai_users.is_empty();
    let r = ui.add(egui::Label::new(if on { small(test_goes_to(s)) } else { text(TEST_IS_OFF, Size::Small, FontFamily::Proportional, th().text) }).wrap());
    note(ui, if on { "test.on" } else { "test.off" }, &r);
    ui.add_space(8.0);
    let r = at(ui, "test.input", |ui| text_area(ui, &mut s.test.input, 2, false, WIDE)).accessible_name("AI test input");
    note(ui, "test.input", &r);
    let ready = on && !s.test.busy && !s.test.input.trim().is_empty();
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
        Some(Ok(t)) => drop(ui.add(egui::Label::new(body(display_message(t))).wrap())),
        Some(Err(e)) => problem(ui, display_message(e)),
        None => {}
    }
}
