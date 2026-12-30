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

//! The parts from which the pages of the settings windows are built.
//!
//! Every field sits in a scope with a fixed id ([`at`]), so a line that appears above a field (an error, a notice) never
//! takes the focus away from what the user is typing in.

use dictate_ai_config::{is_key_model, AiCfg, INPUT_GUARD};
use dictate_egui_kit::{layout_log, theme::*, widgets::*};
use egui::{Id, Ui, UiBuilder};

/// Widest field; in a narrow window a field is as wide as the window lets it be.
pub const WIDE: f32 = 520.0;

pub fn at<R>(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(UiBuilder::new().scope_id(Id::unique(("tool-window", id))), add).inner
}

pub fn note(ui: &Ui, id: &str, r: &egui::Response) {
    layout_log::note(ui, || id.into(), r);
}

pub fn problem(ui: &mut Ui, msg: &str) {
    field_error(ui, msg);
}

/// Keep ordinary names and local server addresses readable as they are edited.
pub(crate) fn private_value(value: &str) -> bool {
    let value = value.trim();
    let authority = value.split_once("://").map_or(value, |(_, rest)| rest).split(['/', '?', '#']).next().unwrap_or_default();
    if (value.contains("://") || authority.contains(':')) && authority.contains('@') || is_key_model(value) {
        return true;
    }
    value
        .split(['/', '?', '&', '#', ';', ':', '='])
        .any(|part| ["hf_", "xai-", "sk-", "gsk_", "AIza", "AQ."].iter().any(|prefix| part.starts_with(prefix)) || dictate_guard::secrets::random_token(part))
        || value.split(['?', '&', '#', ';']).skip(1).any(|param| {
            let Some((name, _)) = param.split_once('=') else { return false };
            let name = name.to_ascii_lowercase().replace(['-', '_'], "");
            matches!(
                name.as_str(),
                "key"
                    | "apikey"
                    | "xapikey"
                    | "token"
                    | "accesstoken"
                    | "authtoken"
                    | "auth"
                    | "authorization"
                    | "password"
                    | "secret"
                    | "clientsecret"
                    | "sig"
                    | "signature"
            )
        })
}

pub(crate) fn display_message(message: &str) -> &str {
    if message.split_whitespace().any(|word| private_value(word.trim_matches(['"', '\'', '(', ')', ',', '.']))) {
        "••••"
    } else {
        message
    }
}

/// What stands under the field of a model: the error after a refused save (`refused`), or else a warning. What the name in the field
/// deserves now comes first, because the user may have typed another one since. The messages begin with "is not a Claude model", as
/// behind the name of a field, and become whole sentences here.
pub fn model_notes(cfg: &AiCfg, model: &str, refused: Option<String>) -> (Option<String>, Option<String>) {
    let now = cfg.check_model(model).unwrap_or_else(Some);
    let (error, warning) = if refused.is_some() { (now.or(refused), None) } else { (None, now) };
    let sentence = |m: String| format!("This {}{}", display_message(&m), if m.ends_with('.') { "" } else { "." });
    (error.map(sentence), warning.map(sentence))
}

pub fn hint(ui: &mut Ui, msg: &str) {
    ui.add(egui::Label::new(small(msg)).wrap());
}

/// The model of the AI settings in a text of a page, `empty` when there is none. A key that an older version has saved in its place
/// is not shown.
pub fn shown_model<'a>(model: &'a str, empty: &'a str) -> &'a str {
    match model.trim() {
        "" => empty,
        m if private_value(m) => "not shown, it looks like an API key",
        m => m,
    }
}

/// The models that the provider offers. Asking for them sends the API key to the provider, so it happens only on request of the
/// user (the list is opened, or "Refresh") and, for a server on another machine, only while something uses AI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Models {
    #[default]
    NotAsked,
    /// Nothing uses AI, so nothing was asked
    AiOff,
    Loading,
    Loaded(Vec<String>),
    Failed(String),
}

pub const AI_OFF: &str = "AI is off, so the provider is not asked for its models. Turn AI on first, or type the name.";

/// The list of the provider beside a field.
pub struct ModelList<'a> {
    pub models: &'a Models,
    /// With the button that asks for it again
    pub refresh: bool,
    /// Set when the user opens a list that is not there yet, or wants it again
    pub ask: &'a mut bool,
}

/// Text field for a model, next to it the list of the provider.
pub fn model_field(ui: &mut Ui, id: &str, model: &mut String, empty: &str, error: bool, list: ModelList) {
    at(ui, id, |ui| {
        // a list does not wrap by itself and would make the page wider than a narrow window
        let stacked = ui.available_width() < 280.0 + 200.0 + 40.0;
        ui.horizontal_wrapped(|ui| {
            let r = conditional_edit(ui, model, display_message(empty), private_value, error, 280.0, egui::TextStyle::Body);
            note(ui, id, &r);
            if stacked {
                ui.end_row();
            }
            if let Some(pick) = model_list(ui, id, list.models, list.ask) {
                *model = pick;
            }
            if list.refresh {
                *list.ask |= link_button(ui, "Refresh").clicked();
            }
        });
    });
}

/// The list itself. Returns what the user has chosen.
fn model_list(ui: &mut Ui, id: &str, list: &Models, ask: &mut bool) -> Option<String> {
    let was_open = ui.scope_id().with("model-list-open");
    let before = ui.data(|d| d.get_temp::<bool>(was_open)).unwrap_or(false);
    let there = matches!(list, Models::Loaded(_));
    let mut pick = None;
    let r = ui
        .scope(|ui| {
            ui.spacing_mut().button_padding = egui::vec2(16.0, 10.0);
            egui::ComboBox::from_id_salt("pick").width(200.0).selected_text(body("Choose…")).show_ui(ui, |ui| {
                ui.spacing_mut().button_padding = egui::vec2(12.0, 6.0);
                let mut say = |m: &str| {
                    ui.set_max_width(320.0);
                    hint(ui, m);
                };
                match list {
                    // The popup keeps the height it opens with and only shrinks later, so it opens with room for the list.
                    _ if !there && (!before || matches!(list, Models::NotAsked | Models::Loading)) => {
                        say("Loading…");
                        ui.set_min_height(ui.spacing().combo_height);
                    }
                    Models::NotAsked | Models::Loading => {}
                    Models::AiOff => say(AI_OFF),
                    Models::Failed(m) => say(&format!("Model list unavailable: {}", display_message(m))),
                    Models::Loaded(names) if names.is_empty() => say("The provider names no models."),
                    Models::Loaded(names) => {
                        for name in names {
                            if ui.selectable_label(false, body(display_message(name))).clicked() {
                                pick = Some(name.clone());
                                ui.close();
                            }
                        }
                    }
                }
            })
        })
        .inner;
    combo_state(&r, pick.is_some(), pick.as_deref().map(display_message));
    note(ui, &format!("{id}.list"), &r.response);
    // the content is drawn only while the list is open
    let open = r.inner.is_some();
    ui.data_mut(|d| d.insert_temp(was_open, open));
    *ask |= open && !before && !there && *list != Models::Loading;
    pick
}

/// The fixed rule in front of every prompt (`INPUT_GUARD`): `what` says what it is for, its wording comes on request.
pub fn guard_note(ui: &mut Ui, what: &str) {
    let id = Id::unique("tool-window-guard");
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    hint(ui, what);
    ui.scope(|ui| {
        // in line with the text above it
        ui.spacing_mut().button_padding.x = 0.0;
        if link_button(ui, if open { "Hide the rule" } else { "Show the rule" }).clicked() {
            open = !open;
            ui.data_mut(|d| d.insert_temp(id, open));
        }
    });
    if open {
        ui.add(egui::Label::new(mono(INPUT_GUARD)).wrap());
        ui.add_space(8.0);
    }
}

/// A list with a small square in front of each line.
pub fn bullets(ui: &mut Ui, lines: &[&str]) {
    ui.scope(|ui| {
        // as high as the text and not as a control, so that the list stands close
        let row = ui.text_style_height(&egui::TextStyle::Body);
        ui.spacing_mut().interact_size.y = row;
        for line in lines {
            ui.horizontal_top(|ui| {
                // the square is in the middle of the first line
                ui.vertical(|ui| {
                    ui.add_space((row - 6.0) / 2.0);
                    pixel(ui, 6.0, th().soft);
                });
                ui.add(egui::Label::new(secondary(*line)).wrap());
            });
        }
    });
}

/// A list of texts, each with a button that removes it. `bad`: the entry has a mistake.
pub fn list(ui: &mut Ui, id: &str, items: &mut Vec<String>, add: &str, bad: impl Fn(usize) -> bool) {
    at(ui, id, |ui| {
        let mut remove = None;
        for (i, item) in items.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                // the button stays in a narrow window
                let r = mono_edit(ui, item, bad(i), (ui.available_width() - 100.0).clamp(120.0, 400.0));
                layout_log::note(ui, || format!("{id}[{i}]"), &r);
                let r = link_button(ui, "Remove");
                layout_log::note(ui, || format!("{id}[{i}].remove"), &r);
                if r.clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            items.remove(i);
        }
        let r = secondary_button(ui, add);
        layout_log::note(ui, || format!("{id}.add"), &r);
        if r.clicked() {
            items.push(String::new());
        }
    });
}

/// A row of a table of keys: the key and what it does.
pub fn key_row(ui: &mut Ui, key: &str, what: &str) {
    hairline(ui);
    ui.horizontal(|ui| {
        let width = if ui.available_width() < 480.0 { 104.0 } else { 160.0 };
        cell(ui, egui::vec2(width, 32.0), egui::Layout::left_to_right(egui::Align::Center), |ui| ui.label(mono(key)));
        ui.add(egui::Label::new(body(what)).wrap());
    });
}
