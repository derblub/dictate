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

//! Page Tools: the way to the settings windows of the tools, which are programs of their own (phase 1, block 12c), and what dictation
//! and the tools share: the list of the terminals (`actions.terminal_classes`, a setting of dictation).

use crate::gui::tool_window::Tool;
use crate::gui::{layout_log, theme::*, widgets::*, App};
use egui::{FontFamily, Label, Ui};

/// The button that opens the settings window of `tool`, and what is in its way. `id`: prefix in the layout log.
pub fn open_button(app: &mut App, ui: &mut Ui, tool: Tool, label: &str, id: &str) {
    let r = secondary_button(ui, label);
    layout_log::note(ui, || format!("{id}.open"), &r);
    if r.clicked() {
        app.open_tool(tool);
    }
    ui.add_space(8.0);
    let window = app.tool_window(tool);
    if let Some(m) = window.problem() {
        let r = ui.add(Label::new(text(m, Size::Small, FontFamily::Proportional, th().error)).wrap());
        layout_log::note(ui, || format!("{id}.open.problem"), &r);
    } else if window.is_open() {
        let m = if tool == Tool::Text { "The window is open. What you save there appears here." } else { "The window is open." };
        let r = ui.add(Label::new(small(m)).wrap());
        layout_log::note(ui, || format!("{id}.open.running"), &r);
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    page_header(ui, "Tools", "Programs of their own that work with dictation. Each has a window for its settings.");

    group(ui, "Text actions", |ui| {
        ui.add(Label::new(secondary("Explain, translate or rephrase selected text with the AI server. Mod+I opens the panel.")).wrap());
        ui.add_space(12.0);
        open_button(app, ui, Tool::Actions, "Open the text action settings", "actions");
    });
    group(ui, "Command palette", |ui| {
        let what = "One input line for windows, apps, projects, web searches and questions. Mod+Alt+Space opens it.";
        ui.add(Label::new(secondary(what)).wrap());
        ui.add_space(12.0);
        open_button(app, ui, Tool::Palette, "Open the palette settings", "palette");
    });
    group(ui, "Diagnosis", |ui| {
        let what = "Reads the state and the logs of this computer and asks the AI for likely causes. Off until you turn it on. Mod+Shift+I opens it.";
        ui.add(Label::new(secondary(what)).wrap());
        ui.add_space(12.0);
        open_button(app, ui, Tool::Diagnose, "Open the diagnosis settings", "diagnose");
    });

    let (error, bad) = (app.err_under("actions.terminal_classes"), app.err_index("actions.terminal_classes"));
    group(ui, "Terminals", |ui| {
        field(
            ui,
            "Terminal classes",
            Some("In these windows line breaks are typed as Return, elsewhere as Shift+Return, and text is never pasted. The text actions never replace a selection there, because typed text would run as a command. Exact app_id (or the X11 class of a program under XWayland), case does not matter."),
            error.as_deref(),
            |ui, _| {
                string_list_marked(ui, &mut app.edited.actions.terminal_classes, "Add app_id", "Remove", true, 280.0, bad);
            },
        );
        ui.horizontal_wrapped(|ui| {
            ui.label(small("Find an app_id: run"));
            ui.label(mono("niri msg windows"));
            ui.label(small("and look for App ID."));
            if link_button(ui, "Copy").clicked() {
                ui.ctx().copy_text("niri msg windows".into());
            }
        });
    });
}
