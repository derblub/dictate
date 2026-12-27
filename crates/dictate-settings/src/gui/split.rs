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
use crate::config::{is_possible, ApplyError, Plan};
use egui::{FontFamily, Frame, Label, Margin, Ui};
use serde_json::json;

/// What the page shows of it.
#[derive(Default)]
pub enum Split {
    #[default]
    Closed,
    Pending,
    Shown(Box<Plan>),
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
        // A missing reply or a concurrent edit can leave every filename present without a confirmed split.
        show_refusal(&app.split, ui);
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
        Split::Pending => {}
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
            show_refusal(&app.split, ui);
        }
    }
    if write {
        app.write_split();
    } else if close {
        app.split = Split::Closed;
    }
}

fn show_refusal(split: &Split, ui: &mut Ui) {
    if let Split::Refused(why) = split {
        ui.add_space(8.0);
        let r = ui.add(Label::new(text(why, Size::Small, FontFamily::Proportional, th().error)).wrap());
        layout_log::note(ui, || "split.refused".into(), &r);
    }
}

impl App {
    pub fn show_split(&mut self) {
        let path = self.config_path.clone();
        self.split = Split::Pending;
        self.background(move || {
            let split = match Plan::new(&path) {
                Ok(plan) if plan.is_empty() => Split::Closed,
                Ok(plan) => Split::Shown(Box::new(plan)),
                Err(why) => Split::Refused(why),
            };
            move |app: &mut App| {
                app.split = if app.config_path == path { split } else { Split::Closed };
            }
        });
    }

    /// Writes what the page shows, and nothing if something has changed since.
    pub fn write_split(&mut self) {
        let Split::Shown(plan) = std::mem::take(&mut self.split) else { return };
        self.split = Split::Pending;
        self.background(move || {
            let result = plan.apply();
            let reload = matches!(result, Ok(Some(_)) | Err(ApplyError::Unconfirmed(_)));
            let split = match result {
                Ok(Some(names)) => Split::Done(format!("Written: {}. To go back, run dictate config migrate --rollback in a terminal.", names.join(", "))),
                Ok(None) => Split::Closed,
                Err(ApplyError::Refused(why) | ApplyError::Unconfirmed(why)) => Split::Refused(why),
            };
            move |app: &mut App| {
                app.split = split;
                if reload {
                    if app.online {
                        app.net.request(Tag::Reload, json!({"cmd": "reload"}));
                    } else {
                        app.refresh();
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::Page;
    use crate::test_dir::TestDir;

    #[test]
    fn released_files_round_trip_through_the_window() {
        use crate::gui::store;
        for old in [
            include_str!("../../../../tests/fixtures/config/v0.1.0.toml"),
            include_str!("../../../../tests/fixtures/config/v0.2.1.toml"),
            include_str!("../../../../tests/fixtures/config/v0.3.2.toml"),
            include_str!("../../../../tests/fixtures/config/v0.4.0.toml"),
        ] {
            let dir = TestDir::new("window-release");
            let path = dir.join("config.toml");
            std::fs::write(&path, old).unwrap();
            let before = store::load(&path).unwrap();
            let plan = Plan::new(&path).unwrap();
            let shown: Vec<_> = plan.files().map(|(name, text)| (dir.join(name), text.to_owned())).collect();
            assert_eq!(shown.len(), 5);
            assert!(shown.iter().all(|(path, _)| !path.exists()));
            assert_eq!(plan.apply().unwrap().unwrap().len(), shown.len());
            for (file, preview) in shown {
                let visible = |s: &str| s.lines().filter(|l| !l.starts_with("api_key_file")).map(String::from).collect::<Vec<_>>();
                assert_eq!(visible(&std::fs::read_to_string(file).unwrap()), visible(&preview));
            }
            let after = store::load(&path).unwrap();
            assert_eq!(before.typing, after.typing);
            assert_eq!(before.actions.terminal_classes, after.actions.terminal_classes);
            assert_eq!(before.threads, after.threads);
            crate::config::ConfigSet::of(&path).undo_split().unwrap().unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
            assert_eq!(store::load(&path).unwrap(), before);
        }
    }

    #[test]
    fn a_preview_cannot_be_applied_from_another_connection() {
        let dir = TestDir::new("window-private");
        let path = dir.join("config.toml");
        std::fs::write(&path, "threads = 3\n").unwrap();
        let pending = Plan::new(&path).unwrap();
        assert!(crate::config::request::<serde_json::Value>(dictate_protocol::window::Request::Apply).is_err());
        drop(pending);
        assert!(!dir.join("dictate.toml").exists());
    }

    #[test]
    fn the_window_stops_on_unknown_settings_and_invalid_legacy_values() {
        let dir = TestDir::new("window-unknown");
        let path = dir.join("config.toml");
        for section in ["", "[ai]", "[actions]", "[palette]", "[diagnose]"] {
            let old = format!("{section}\nunknown_setting = 1\n");
            std::fs::write(&path, &old).unwrap();
            assert!(matches!(Plan::new(&path), Err(e) if e.contains("is unknown")));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
            assert!(!dir.join("dictate.toml").exists());
        }
        std::fs::write(&path, "threads = 'invalid'\n").unwrap();
        assert!(crate::gui::store::load(&path).is_err());
        assert!(Plan::new(&path).is_err());
    }

    #[test]
    fn offline_save_preserves_edits_made_while_waiting_for_the_file() {
        let dir = TestDir::new("window-pending-save");
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
        app.config_path = dir.join("config.toml");
        std::fs::write(&app.config_path, "threads = 3\n").unwrap();
        app.on_connected(false);
        let lock = crate::config::ConfigSet::of(&app.config_path).lock_old().unwrap().unwrap();
        app.start_jobs();
        app.edited.threads = 4;
        app.apply();
        assert!(app.applying);
        app.edited.threads = 5;
        drop(lock);
        let reply = app.rx.recv_timeout(std::time::Duration::from_secs(8)).unwrap();
        app.handle(reply);
        assert!(app.dirty() && !app.applying);
        assert_eq!((app.saved.threads, app.edited.threads), (4, 5));
        assert_eq!(crate::gui::store::load(&app.config_path).unwrap().threads, 4);
    }

    #[test]
    fn applying_a_stalled_preview_keeps_the_window_responsive_and_edits_intact() {
        use std::time::{Duration, Instant};
        let dir = TestDir::new("window-stalled-apply");
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
        app.config_path = dir.join("config.toml");
        std::fs::write(&app.config_path, "threads = 3\n").unwrap();
        app.on_connected(false);
        app.show_split();
        let Split::Shown(plan) = &app.split else { panic!("no preview") };
        let pid = plan.suspend();
        app.start_jobs();
        let start = Instant::now();
        app.write_split();
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(matches!(app.split, Split::Pending));
        app.edited.threads = 5;
        let reply = app.rx.recv_timeout(Duration::from_secs(16)).unwrap();
        app.handle(reply);
        assert!(matches!(&app.split, Split::Refused(message) if message.contains("stopped responding")));
        assert!(app.dirty() && app.edited.threads == 5 && app.saved.threads == 3);
        assert!(!dir.join("dictate.toml").exists());
        for _ in 0..100 {
            if !std::path::Path::new("/proc").join(pid.to_string()).exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("preview helper was not reaped");
    }

    #[test]
    fn window_recovers_a_lost_split_reply_by_checking_the_files() {
        for changed in [false, true] {
            let dir = TestDir::new("window-lost-reply");
            let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
            app.config_path = dir.join("config.toml");
            std::fs::write(&app.config_path, "threads = 3\n").unwrap();
            app.on_connected(false);
            app.show_split();
            let Split::Shown(plan) = &mut app.split else { panic!("no preview") };
            let output = dir.join("dictate.toml");
            plan.lose_reply(move || {
                assert!(output.exists());
                if changed {
                    std::fs::write(output, "schema_version = 2\nthreads = 4\n").unwrap();
                }
            });
            app.edited.threads = 5;
            app.write_split();
            assert!(!is_possible(&app.config_path));
            let drawn = crate::gui::tests::drawn(&mut app, show);
            if changed {
                assert!(matches!(app.split, Split::Refused(_)) && drawn.contains("Could not confirm"));
            } else {
                assert!(matches!(app.split, Split::Done(_)) && drawn.contains("Written:"), "completed split was not recognized");
            }
            assert_eq!(app.source, Some(dir.join("dictate.toml")));
            assert!(app.dirty() && app.edited.threads == 5);
        }
    }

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
