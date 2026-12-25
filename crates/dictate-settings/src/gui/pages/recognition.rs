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

use crate::config::limits;
use crate::gui::pages::model as model_page;
use crate::gui::theme::*;
use crate::gui::{layout_log, widgets::*, App};
use egui::Ui;

pub fn show(app: &mut App, ui: &mut Ui) {
    page_header(ui, "Recognition", "How pauses, limits and unwanted phrases are handled.");
    let errs: Vec<Option<String>> = ["commit_silence_ms", "max_phrase_ms", "step_ms", "final_beam_size", "max_listen_s", "initial_prompt", "blocklist"]
        .iter()
        .map(|k| app.err(k))
        .collect();
    let (e_blocklist, bad_phrase) = (app.err_under("blocklist"), app.err_index("blocklist"));
    let s = &mut app.edited;
    group(ui, "Timing", |ui| {
        field(ui, "Pause that ends a phrase", Some("Silence after which a phrase is fixed in place."), errs[0].as_deref(), |ui, e| {
            number(ui, &mut s.commit_silence_ms, limits::COMMIT_SILENCE_MS, " ms", e);
        });
        field(ui, "Longest phrase", Some("A phrase is cut after this long, even without a pause."), errs[1].as_deref(), |ui, e| {
            number(ui, &mut s.max_phrase_ms, limits::MAX_PHRASE_MS, " ms", e);
        });
        field(ui, "Update interval", Some("How often the live text is recomputed."), errs[2].as_deref(), |ui, e| {
            number(ui, &mut s.step_ms, limits::STEP_MS, " ms", e);
        });
        field(ui, "Longest recording", Some("0 means no limit."), errs[4].as_deref(), |ui, e| {
            number(ui, &mut s.max_listen_s, limits::MAX_LISTEN_S, " s", e);
        });
    });
    group(ui, "Quality", |ui| {
        let beam_hint = model_page::beam_size_hint(&s.model);
        let prompt_hint = model_page::initial_prompt_hint(&s.model);
        let command_hint = model_page::command_prompt_hint(&s.model);
        field(ui, "Final pass beam size", Some(beam_hint), errs[3].as_deref(), |ui, e| {
            number(ui, &mut s.final_beam_size, limits::FINAL_BEAM_SIZE, "", e);
        });
        field(ui, "Initial prompt", Some(prompt_hint), errs[5].as_deref(), |ui, e| {
            text_area(ui, &mut s.initial_prompt, 3, e, 520.0);
        });
        field(ui, "German command words as a hint", Some(command_hint), None, |ui, _| {
            let r = toggle_chip(ui, &mut s.command_prompt, "On", "Off");
            layout_log::note(ui, || "recognition.command_prompt".into(), &r);
        });
    });
    group(ui, "Blocklist", |ui| {
        ui.add(egui::Label::new(secondary("Phrases the recognizer invents in silence. They are dropped when they are the whole result.")).wrap());
        ui.add_space(8.0);
        string_list_marked(ui, &mut s.blocklist, "Add phrase", "Remove", false, 440.0, bad_phrase);
        if let Some(e) = &e_blocklist {
            field_error(ui, e);
        }
    });
}
