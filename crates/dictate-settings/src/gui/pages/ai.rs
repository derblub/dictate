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

//! Page AI: whether dictation uses AI (`features.ai`, a key of dictation), and the way to the AI settings. Those belong to the
//! tools and are changed in the window of `dictate-text` only (phase 1, block 12b-3, decision D6); this page shows what
//! holds and writes none of it.

use crate::gui::{layout_log, theme::*, widgets::*, App};
use egui::{FontFamily, Label, Ui};

fn problem(ui: &mut Ui, msg: &str) -> egui::Response {
    ui.add(Label::new(text(msg, Size::Small, FontFamily::Proportional, th().error)).wrap())
}

pub fn show(app: &mut App, ui: &mut Ui) {
    page_header(ui, "AI", "Optional clean-up of dictated text by a language model, on this computer or in the cloud.");
    feature_switch(ui, &mut app.edited.features.ai, "Enabled", "Disabled");

    // Dictation refuses the switch while the settings behind it do not fit; their fields are in the other window
    let errors = app.ai_errors();
    if !errors.is_empty() {
        for e in &errors {
            let r = problem(ui, e);
            layout_log::note(ui, || "ai.error".into(), &r);
        }
        ui.add(Label::new(small("Correct this in the AI settings, then click Apply here again.")).wrap());
        ui.add_space(24.0);
    }

    let ai = &app.edited.ai;
    // without its settings AI is off, and the notice above the page says so: the defaults in their place are nobody's choice
    if app.ai_off.is_none() {
        group(ui, "In use", |ui| {
            field(ui, "Server", None, None, |ui, _| {
                ui.scope(|ui| {
                    // two words, not a row of controls
                    ui.spacing_mut().interact_size.y = 20.0;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(mono(ai.host()));
                        ui.label(small(if ai.is_cloud() { "Cloud" } else { "Local" }));
                    });
                });
                if ai.is_cloud() {
                    let warning = "The dictated text is sent to this provider. Leave the AI mode empty in a profile (for example for terminals) to keep that app's text local.";
                    let r = ui.add(Label::new(text(warning, Size::Small, FontFamily::Proportional, th().text)).wrap());
                    layout_log::note(ui, || "ai.cloud".into(), &r);
                }
            });
            let model = ai.effective_model();
            field(ui, "Model", None, None, |ui, _| {
                ui.add(Label::new(if model.is_empty() { secondary("Not set yet") } else { body(model) }).wrap());
            });
            let (mode, hint) = match ai.default_mode.as_str() {
                "" => ("None", "Only text for an app whose profile has an AI mode is cleaned up."),
                m => (m, "Used when the app has no profile with its own mode."),
            };
            field(ui, "Default mode", Some(hint), None, |ui, _| ui.add(Label::new(body(mode)).wrap()));
        });
    }

    group(ui, "AI settings", |ui| {
        let what = "Server, API key file, model, modes and prompts are set in a window of their own. The text actions, the palette and the diagnosis use the same settings, also while the clean-up is off here.";
        ui.add(Label::new(secondary(what)).wrap());
        ui.add_space(12.0);
        let r = secondary_button(ui, "Open the AI settings");
        layout_log::note(ui, || "ai.open".into(), &r);
        if r.clicked() {
            app.open_ai_settings();
        }
        ui.add_space(8.0);
        if let Some(m) = app.ai_window.problem() {
            let r = problem(ui, m);
            layout_log::note(ui, || "ai.open.problem".into(), &r);
        } else if app.ai_window.is_open() {
            let r = ui.add(Label::new(small("The window is open. What you save there appears here.")).wrap());
            layout_log::note(ui, || "ai.open.running".into(), &r);
        }
    });
}
