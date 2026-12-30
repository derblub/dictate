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

use crate::gui::pages::model as model_page;
use crate::gui::theme::*;
use crate::gui::{widgets::*, App};
use dictate_models::Engine;
use egui::Ui;

pub fn show(app: &mut App, ui: &mut Ui) {
    page_header(ui, "Vocabulary", "Teach it your words and fix what it keeps getting wrong.");
    let profile_whisper = model_page::any_profile_uses_engine(&app.edited, Engine::Whisper);
    let profile_parakeet = model_page::any_profile_uses_engine(&app.edited, Engine::Parakeet);
    let terms_hint = model_page::vocabulary_terms_hint(&app.edited.model, profile_whisper, profile_parakeet);
    let (e_terms, bad_term) = (app.err_under("vocabulary.terms"), app.err_index("vocabulary.terms"));
    let e_replacements = app.err("vocabulary.replacements");
    let s = &mut app.edited;
    feature_switch(ui, &mut s.features.vocabulary, "Vocabulary");
    group(ui, "Terms", |ui| {
        ui.add(egui::Label::new(secondary(terms_hint)).wrap());
        ui.add_space(8.0);
        string_list_marked(ui, &mut s.vocabulary.terms, "Add term", "Remove", false, 360.0, bad_term);
        if let Some(e) = &e_terms {
            field_error(ui, e);
        }
    });
    group(ui, "Replacements", |ui| {
        ui.add(egui::Label::new(secondary("Applied after recognition, on whole words, ignoring case.")).wrap());
        ui.add_space(8.0);
        let mut remove = None;
        // two fields, the word between them and the button beside them, also in the smallest window
        let width = ((ui.available_width() - 180.0) / 2.0).min(240.0);
        let duplicates = e_replacements.as_ref().map(|_| s.vocabulary.duplicate_rows());
        for (i, (from, to)) in s.vocabulary.replacements.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let bad = duplicates.as_ref().is_some_and(|rows| from.trim().is_empty() || rows.contains(&i));
                text_edit(ui, from, bad, width).accessible_name(format!("Original word {}", i + 1));
                ui.label(secondary("becomes"));
                text_edit(ui, to, false, width).accessible_name(format!("Replacement {}", i + 1));
                if link_button(ui, "Remove").accessible_name(format!("Remove replacement {}", i + 1)).clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            s.vocabulary.replacements.remove(i);
        }
        if secondary_button(ui, "Add replacement").clicked() {
            s.vocabulary.replacements.push((String::new(), String::new()));
        }
        if let Some(e) = &e_replacements {
            field_error(ui, e);
        }
    });
}
