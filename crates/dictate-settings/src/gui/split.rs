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

//! Splitting `config.toml` into the files of the programs, on the page General: first what would be written, then a button that
//! writes exactly that (`dictate config migrate` does the same, phase 1, block 12d). Nothing is split without that button.

use super::net::Tag;
use super::theme::*;
use super::{layout_log, widgets::*, App};
use crate::config::migrate::{is_possible, Plan};
use egui::{FontFamily, Frame, Label, Margin, Ui};
use serde_json::json;

/// What the page shows of it.
#[derive(Default)]
pub enum Split {
    #[default]
    Closed,
    Shown(Plan),
    /// Why it cannot be split
    Refused(String),
    Done(String),
}

pub fn show(app: &mut App, ui: &mut Ui) {
    if let Split::Done(m) = &app.split {
        ui.add_space(12.0);
        let r = ui.add(Label::new(small(m)).wrap());
        layout_log::note(ui, || "split.done".into(), &r);
    }
    if !is_possible(&app.config_path) {
        return;
    }
    ui.add_space(12.0);
    let what = "config.toml holds the settings of dictation and of the tools together. You can split it into one file for each program and one for the AI settings that they share. You do not have to: everything works without it, and config.toml itself is not changed.";
    ui.add(Label::new(secondary(what)).wrap());
    ui.add_space(12.0);
    let mut write = false;
    let mut close = false;
    let dirty = app.dirty();
    match &app.split {
        Split::Shown(plan) => {
            for (name, text) in plan.files() {
                ui.label(mono(name));
                Frame::new().fill(th().raised).corner_radius(CONTROL).inner_margin(Margin::same(12)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(Label::new(mono(text.trim_end())).wrap());
                });
                ui.add_space(12.0);
            }
            for note in plan.notes() {
                ui.add(Label::new(small(note)).wrap());
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let r = primary_button(ui, "Write these files", !dirty);
                layout_log::note(ui, || "split.write".into(), &r);
                write = r.clicked() && !dirty;
                let r = secondary_button(ui, "Close");
                layout_log::note(ui, || "split.close".into(), &r);
                close = r.clicked();
            });
            if dirty {
                ui.add(Label::new(small("Apply or revert your changes in this window first.")).wrap());
            }
        }
        _ => {
            let r = secondary_button(ui, "Show the new files");
            layout_log::note(ui, || "split.show".into(), &r);
            if r.clicked() {
                app.show_split();
            }
            if let Split::Refused(why) = &app.split {
                ui.add_space(8.0);
                let r = ui.add(Label::new(text(why, Size::Small, FontFamily::Proportional, th().error)).wrap());
                layout_log::note(ui, || "split.refused".into(), &r);
            }
        }
    }
    if write {
        app.write_split();
    } else if close {
        app.split = Split::Closed;
    }
}

impl App {
    pub fn show_split(&mut self) {
        self.split = match Plan::new(&self.config_path) {
            Ok(plan) if plan.is_empty() => Split::Closed,
            Ok(plan) => Split::Shown(plan),
            Err(why) => Split::Refused(why),
        };
    }

    /// Writes what the page shows, and nothing if something has changed since.
    pub fn write_split(&mut self) {
        let Split::Shown(plan) = std::mem::take(&mut self.split) else { return };
        self.split = match plan.apply() {
            Ok(Some(done)) => {
                let names: Vec<&str> = done.written.iter().map(|f| f.name()).collect();
                Split::Done(format!("Written: {}. To go back, run `dictate config migrate --rollback` in a terminal.", names.join(", ")))
            }
            Ok(None) => Split::Closed,
            Err(why) => Split::Refused(why),
        };
        // dictation reads its new file now, and this window shows what it has then
        if self.online {
            self.net.request(Tag::Reload, json!({"cmd": "reload"}));
        } else {
            self.refresh();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::Page;
    use crate::test_dir::TestDir;

    #[test]
    fn the_window_writes_what_it_has_shown() {
        let dir = TestDir::new("dictate-gui-split");
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
        app.config_path = dir.join("config.toml");
        let old = "threads = 3\n[palette]\nproject_depth = 1\n";
        std::fs::write(&app.config_path, old).unwrap();
        app.on_connected(false);
        app.show_split();
        assert!(!dir.join("dictate.toml").exists() && !dir.join("dictate.toml.lock").exists(), "a look writes nothing");
        let Split::Shown(plan) = &app.split else { panic!("no preview") };
        let shown: Vec<(String, String)> = plan.files().map(|(name, text)| (name.into(), text.into())).collect();

        // changed after the look
        std::fs::write(&app.config_path, "threads = 4\n").unwrap();
        app.write_split();
        assert!(matches!(&app.split, Split::Refused(e) if e.contains("changed meanwhile")) && !dir.join("dictate.toml").exists());

        std::fs::write(&app.config_path, old).unwrap();
        app.show_split();
        app.write_split();
        assert!(matches!(&app.split, Split::Done(m) if m.contains("dictate.toml") && m.contains("--rollback")));
        for (name, text) in shown {
            assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), text);
        }
        assert_eq!(std::fs::read_to_string(&app.config_path).unwrap(), old);

        // from then on the window saves into the new file
        app.edited.threads = 5;
        app.apply();
        assert!(std::fs::read_to_string(dir.join("dictate.toml")).unwrap().contains("threads = 5"), "{:?}", app.status);
        assert_eq!(std::fs::read_to_string(&app.config_path).unwrap(), old);
        app.show_split();
        assert!(matches!(app.split, Split::Closed), "there is nothing left to split");
    }

    #[test]
    fn a_key_in_the_wrong_place_is_not_shown() {
        let dir = TestDir::new("dictate-gui-split-key");
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
        app.config_path = dir.join("config.toml");
        std::fs::write(&app.config_path, "[ai]\nendpoint = \"https://ai.example/v1?key=PRIVATE\"\n").unwrap();
        app.show_split();
        assert!(matches!(&app.split, Split::Refused(e) if e.contains("ai.endpoint (line 2)") && !e.contains("PRIVATE")));
    }
}
