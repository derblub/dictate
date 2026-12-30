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
use crate::gui::theme::*;
use crate::gui::{layout_log, net::Tag, widgets::*, App};
use egui::Ui;
use serde_json::json;

pub fn show(app: &mut App, ui: &mut Ui) {
    page_header(ui, "History", "What you dictated, kept on this computer only.");
    let e_max = app.err("history.max_entries");
    let e_days = app.err("history.retention_days");
    feature_switch(ui, &mut app.edited.features.history, "History");

    if !app.edited.features.history {
        ui.add(egui::Label::new(secondary("History is off. Nothing is saved. Enable it and press Apply to keep new dictations; they stay on this computer for the days set below, in a file only you can read.")).wrap());
        ui.add_space(8.0);
        ui.add(egui::Label::new(small("Turning it off does not delete what is already saved: it is removed when it expires, or press Clear history.")).wrap());
    }
    group(ui, "Keep", |ui| {
        field(
            ui,
            "Days to keep",
            Some("Older entries are deleted automatically. 0 keeps entries until the limit below pushes them out."),
            e_days.as_deref(),
            |ui, e| {
                let r = number(ui, &mut app.edited.history.retention_days, limits::HISTORY_RETENTION_DAYS, " days", e);
                layout_log::note(ui, || "history.retention_days".into(), &r);
            },
        );
        field(ui, "Entries to keep", None, e_max.as_deref(), |ui, e| {
            number(ui, &mut app.edited.history.max_entries, limits::HISTORY_MAX_ENTRIES, "", e);
        });
    });
    if !app.edited.features.history {
        if app.online {
            history_error(app, ui);
            history_clear_row(app, ui);
        }
        return;
    }
    group(ui, "Entries", |ui| {
        if !app.online {
            ui.label(secondary("The list needs the running daemon."));
            return;
        }
        // Suche: läuft im Daemon, der Suchbegriff wird nirgends gespeichert oder geloggt
        let mut search = false;
        ui.horizontal(|ui| {
            let r = text_edit_hint(ui, &mut app.history_query, "Search what you dictated", false, 320.0).accessible_name("Search what you dictated");
            layout_log::note(ui, || "history.search".into(), &r);
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                search = true;
            }
            let b = secondary_button(ui, "Search");
            layout_log::note(ui, || "history.search_go".into(), &b);
            if b.clicked() {
                search = true;
            }
            if !app.history_query.is_empty() && link_button(ui, "Show all").clicked() {
                app.history_query.clear();
                search = true;
            }
        });
        if search {
            app.request_history();
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(secondary("Show"));
            let mut show = app.history_show.clone();
            if chips(ui, &mut show, &[("text", "Text".to_string()), ("raw", "Raw speech".to_string())]) {
                app.history_show = show;
            }
        });
        ui.add_space(8.0);
        history_clear_row(app, ui);
        ui.add_space(8.0);
        history_error(app, ui);
        if app.history.is_empty() && app.history_error.is_none() {
            ui.label(secondary(if app.history_query.trim().is_empty() { "Nothing here yet." } else { "No matches." }));
        }
        let mut copy = None;
        let mut delete = None;
        let raw = app.history_show == "raw";
        for (i, e) in app.history.iter().enumerate() {
            hairline(ui);
            let time = e.ts.replace('T', " ").chars().take(16).collect::<String>();
            let row = ui.horizontal_top(|ui| {
                cell(ui, egui::vec2(120.0, 24.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    ui.add_space(6.0);
                    metadata(ui, small(&time));
                    if !e.app.is_empty() {
                        metadata(ui, mono(&e.app));
                    }
                });
                cell(ui, egui::vec2(400.0, 24.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    ui.add_space(6.0);
                    entry_text(ui, i + 1, &time, &e.app, if raw { &e.raw } else { &e.text });
                    ui.add_space(6.0);
                });
                if entry_action(ui, "Copy", i + 1).clicked() {
                    copy = Some(if raw { e.raw.clone() } else { e.text.clone() });
                }
                let d = entry_action(ui, "Delete", i + 1);
                layout_log::note(ui, || format!("history.delete[{i}]"), &d);
                if d.clicked() && !e.id.is_empty() {
                    delete = Some(e.id.clone());
                }
                ui.unique_id()
            });
            if !ui.is_rect_visible(row.response.rect) {
                ui.ctx().accesskit_node_builder(row.inner, |node| node.set_hidden());
            }
        }
        hairline(ui);
        if let Some(t) = copy {
            ui.ctx().copy_text(t);
        }
        if let Some(id) = delete {
            app.net.request(Tag::HistoryDelete, json!({"cmd":"history_delete","id":id}));
        }
    });
}

// The entry itself supplies the timestamp and application as a single accessible name.
fn metadata(ui: &mut Ui, text: egui::RichText) {
    let r = ui.label(text);
    ui.ctx().accesskit_node_builder(r.id, |node| {
        node.clear_value();
        node.set_hidden();
    });
}

fn entry_action(ui: &mut Ui, action: &str, number: usize) -> egui::Response {
    let r = link_button(ui, action);
    if ui.is_rect_visible(r.rect) {
        r.accessible_name(format!("{action} history entry {number}"))
    } else {
        ui.ctx().accesskit_node_builder(r.id, |node| {
            node.clear_label();
            node.set_hidden();
        });
        r
    }
}

fn entry_text(ui: &mut Ui, number: usize, time: &str, app: &str, content: &str) {
    // Keep every row in the keyboard order so Reveal can scroll it into view.
    let (pos, galley, r) = egui::Label::new(body(content)).wrap().sense(egui::Sense::click()).layout_in_ui(ui);
    if !ui.is_rect_visible(r.rect) {
        ui.ctx().accesskit_node_builder(r.id, |node| node.set_hidden());
        return;
    }
    if r.clicked() || r.drag_started() {
        r.request_focus();
    }
    let name = format!("History entry {number}, {time} {app}");
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name.trim_end()));
    if r.has_focus() {
        ui.ctx().accesskit_node_builder(r.id, |node| node.set_description(content));
        ui.painter().rect_stroke(r.rect.expand(2.0), CONTROL, egui::Stroke::new(2.0, th().accent), egui::StrokeKind::Outside);
    }
    // egui also emits text runs for selectable labels. Only the focused entry needs them.
    if ui.style().interaction.selectable_labels && (r.has_focus() || !ui.ctx().has_accesskit_node(r.id)) {
        egui::text_selection::LabelSelectionState::label_text_selection(ui, &r, pos, galley, th().text, egui::Stroke::NONE);
    } else {
        ui.painter().galley(pos, galley, th().text);
    }
}

fn history_error(app: &App, ui: &mut Ui) {
    if let Some(m) = &app.history_error {
        let r = ui.add(egui::Label::new(text(m, Size::Small, egui::FontFamily::Proportional, th().error)).wrap());
        announce(&r);
        layout_log::note(ui, || "history.error".into(), &r);
        ui.add_space(8.0);
    }
}

/// „Clear history“ mit Bestätigung und „Reload“
fn history_clear_row(app: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        if app.confirm_clear {
            let r = secondary_button(ui, "Really delete all");
            layout_log::note(ui, || "history.clear_confirm".into(), &r);
            if r.clicked() {
                app.net.request(Tag::HistoryClear, json!({"cmd":"history_clear"}));
            }
            if link_button(ui, "Keep").clicked() {
                app.confirm_clear = false;
            }
        } else {
            let r = secondary_button(ui, "Clear history");
            layout_log::note(ui, || "history.clear".into(), &r);
            if r.clicked() {
                app.confirm_clear = true;
            }
        }
        if app.edited.features.history && secondary_button(ui, "Reload").clicked() {
            app.request_history();
        }
    });
}
