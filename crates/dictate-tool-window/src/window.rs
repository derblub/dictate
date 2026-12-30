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

//! The frame of a settings window: it reads the files, follows them while they change, saves, and shows what is unsaved and
//! what is in conflict. The parts with a decision in them ([`State`]) work without a window.

use crate::file::{self, Files, Known, SaveError};
use crate::form::{Form, Unit};
use crate::net::{Msg, Net};
use crate::own::{Answers, Own, Page};
use crate::parts::{note, Models};
use crate::{ai_page, Tool};
use dictate_ai_config::{field_label, is_key_path};
use dictate_config_files::{ConfigSet, File, OLD_NAME};
use dictate_egui_kit::{layout_log, reveal::Reveal, theme, theme::*, watch::Watch, widgets::*};
use egui::{pos2, vec2, FontFamily, Id, Key, Modifiers, Rect, Ui, UiBuilder};
use std::collections::BTreeSet;
use std::sync::mpsc::{channel, Receiver};

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    None,
    Ok(String),
    Err(String),
}

#[derive(Default)]
pub struct Test {
    pub input: String,
    pub output: Option<Result<String, String>>,
    pub busy: bool,
}

/// What the page asks for in one frame.
#[derive(Default)]
pub struct Requests {
    pub models: bool,
    pub test: bool,
    /// A request to the program of the tool
    pub call: Option<&'static str>,
}

/// The page in view, for a tool that has one of its own beside the AI settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Own,
    Ai,
}

/// A file that is not there any more.
#[derive(Clone, Debug, Default)]
pub struct Lost {
    /// What the programs do now. The window keeps what it shows, and saving writes all of it to a new file.
    pub why: Option<String>,
    /// The window has read the file or has shown that it is lost. Without the file it is lost from then on, also without the mark
    /// of a program ([`ConfigSet::lost`]): the old section is still not what the user had.
    seen: bool,
    /// What the window shows are the defaults, because the settings were lost before it opened
    defaults: bool,
}

impl Lost {
    /// `marked`: the files that were lost when they were read. `then_use`: who goes back to the old section without the mark.
    fn look(&mut self, set: &ConfigSet, file: File, marked: &[File], loaded: bool, then_use: &str) {
        let (there, marked) = (set.has(file), marked.contains(&file));
        self.seen |= there || marked;
        let path = set.path(file).unwrap_or_default();
        let path = path.display();
        self.why = if marked {
            let off = if file == File::Ai { "AI is off: " } else { "" };
            Some(format!("{off}{path} is missing"))
        } else if self.seen && !there {
            Some(format!("{path} is gone, {then_use} the section [{}] of {OLD_NAME} instead", file.section().unwrap_or_default()))
        } else {
            None
        };
        self.defaults = self.why.is_some() && (self.defaults || !loaded);
    }

    fn notice(&self, file: File) -> Option<String> {
        let defaults = if self.defaults { " These are the defaults, not your former settings." } else { "" };
        let m = self.why.as_ref()?;
        Some(format!("{m}. Put it back, or click Apply. Apply writes what this window shows to a new {}.{defaults}", file.name()))
    }

    fn known(&self, stray_key: bool) -> Known {
        match (&self.why, self.seen) {
            (Some(_), _) => Known::Lost,
            (None, true) => Known::There,
            (None, false) if stray_key => Known::StrayKey,
            (None, false) => Known::Missing,
        }
    }
}

/// The settings of one window: the state of the files as last seen, what the user has made of it, and where the two collide.
pub struct State {
    pub tool: Tool,
    pub own: Option<Box<dyn Own>>,
    pub tab: Tab,
    pub set: ConfigSet,
    pub base: Form,
    pub form: Form,
    pub conflicts: BTreeSet<Unit>,
    pub others: Vec<file::Other>,
    /// Why the files cannot be read now. What the user has typed stays, saving waits until they can.
    pub unreadable: Option<String>,
    /// `ai.toml`
    pub lost: Lost,
    /// The file of the tool
    pub lost_own: Lost,
    /// The files whose old section has an API key in the place of a model ([`file::Disk::stray_key`])
    pub stray_key: Vec<File>,
    seen: file::Snapshot,
    loaded: bool,
    /// Field and message of the last refused save
    error: Option<(String, String)>,
    pub status: Status,
    pub models: Models,
    /// Number of the last request for `models`; the answer to an older one may come from another server
    asked: u64,
    /// What is switched on and uses AI ([`file::Disk::ai_users`]); nothing: AI is off
    pub ai_users: Vec<&'static str>,
    pub test: Test,
    pub answers: Answers,
}

impl State {
    pub fn new(tool: Tool, set: ConfigSet) -> State {
        let own = tool.own.map(|page| page());
        let mut s = State {
            tool,
            tab: if own.is_some() { Tab::Own } else { Tab::Ai },
            own,
            set,
            base: Form::default(),
            form: Form::default(),
            conflicts: BTreeSet::new(),
            others: Vec::new(),
            unreadable: None,
            lost: Lost::default(),
            lost_own: Lost::default(),
            stray_key: Vec::new(),
            seen: file::Snapshot::default(),
            loaded: false,
            error: None,
            status: Status::None,
            models: Models::NotAsked,
            asked: 0,
            ai_users: Vec::new(),
            test: Test::default(),
            answers: Answers::new(),
        };
        s.read();
        s
    }

    /// Reads the files again. What the user has not touched follows them, the rest stays as typed ([`Form::follow`]).
    pub fn read(&mut self) {
        let loaded = file::Snapshot::read(&self.set, self.tool.file).and_then(|seen| {
            let disk = file::load(&self.set, self.tool.file, self.own.as_deref_mut())?;
            if !seen.matches(&self.set, self.tool.file) {
                return Err("The settings have changed on disk meanwhile.".into());
            }
            self.seen = seen;
            Ok(disk)
        });
        match loaded {
            Err(e) => {
                self.unreadable = Some(e);
                self.ai_users.clear();
            }
            Ok(mut disk) => {
                self.unreadable = None;
                let own = self.tool.file;
                self.lost.look(&self.set, File::Ai, &disk.lost, self.loaded, "the programs use");
                if own.section().is_some() {
                    self.lost_own.look(&self.set, own, &disk.lost, self.loaded, &format!("{} uses", self.tool.program));
                }
                self.stray_key = disk.stray_key;
                self.stray_key.retain(|f| if *f == own { self.lost_own.why.is_none() } else { self.lost.why.is_none() });
                if self.loaded {
                    // the defaults are no decision of anybody: they replace nothing that the window shows
                    if self.lost.why.is_some() {
                        let own = std::mem::replace(&mut disk.form, self.base.clone());
                        (disk.form.own, disk.form.own_model) = (own.own, own.own_model);
                    }
                    if self.lost_own.why.is_some() {
                        (disk.form.own, disk.form.own_model) = (self.base.own.clone(), self.base.own_model.clone());
                    }
                }
                self.others = disk.others;
                self.ai_users = disk.ai_users;
                if self.loaded {
                    self.form.follow(&self.base, &disk.form, &mut self.conflicts);
                } else {
                    self.form = disk.form.clone();
                    self.loaded = true;
                }
                let server = |f: &Form| (f.cfg().resolved(), f.api_key_file.clone());
                if server(&self.base) != server(&disk.form) {
                    // the list of another server
                    self.models = Models::NotAsked;
                }
                self.base = disk.form;
            }
        }
        if (self.unreadable.is_some() || !self.notices().is_empty()) && matches!(self.status, Status::Ok(_)) {
            self.status = Status::None; // "saved" beside the notice would contradict it
        }
    }

    /// What the user reads about files that are gone, and about keys in the wrong place of the old one.
    pub fn notices(&self) -> Vec<String> {
        let gone = [(File::Ai, &self.lost), (self.tool.file, &self.lost_own)].into_iter().filter_map(|(f, l)| l.notice(f));
        let sections: Vec<String> = self.stray_key.iter().map(|f| format!("[{}]", f.section().unwrap_or_default())).collect();
        let key = (!sections.is_empty()).then(|| {
            format!(
                "In {OLD_NAME} what looks like an API key stands in the place of a model, in {}. It is not taken over. Choose a model if you \
                 need one and click Apply. {OLD_NAME} stays as it is: remove the key there and make a new one.",
                sections.join(" and ")
            )
        });
        let address = self.old_address_hidden().then(|| {
            format!(
                "In {OLD_NAME} the address in [ai] has a part behind ? or #, which may be a key. It is not taken over, and nothing is sent \
                 there. Enter an address on the page AI, then remove the key from {OLD_NAME} and make a new one."
            )
        });
        gone.chain(key).chain(address).collect()
    }

    /// The old section has an address that no new file takes over ([`Form::hidden_address`]).
    fn old_address_hidden(&self) -> bool {
        self.base.hidden_address().is_some() && !self.lost.seen
    }

    /// Why this configuration cannot be written by a window at all.
    pub fn read_only(&self) -> Option<String> {
        let one = self.set.path(File::Ai).is_none();
        let sections = match self.tool.file.section() {
            Some(s) => format!("Its sections [{s}] and [ai] are"),
            None => "Its section [ai] is".into(),
        };
        one.then(|| format!("{} is a single file with every section. {sections} changed there, not in this window.", self.set.base().display()))
    }

    pub fn err(&self, field: &str) -> Option<String> {
        self.error.as_ref().filter(|(f, _)| f == field).map(|(_, m)| m.clone())
    }

    pub fn dirty(&self) -> bool {
        self.loaded && self.form.dirty(&self.base)
    }

    pub fn can_save(&self) -> bool {
        (self.dirty() || !self.notices().is_empty()) && self.conflicts.is_empty() && self.unreadable.is_none() && self.read_only().is_none()
    }

    /// Saves and returns the files that were written.
    pub fn save(&mut self) -> Vec<File> {
        if !self.can_save() {
            return Vec::new();
        }
        (self.error, self.status) = (None, Status::None);
        let stray = |f: File| self.stray_key.contains(&f);
        let known = Files { seen: &self.seen, ai: self.lost.known(stray(File::Ai)), own: self.lost_own.known(stray(self.tool.file)) };
        let (written, result) = file::save(&self.set, self.tool.file, self.own.as_deref_mut(), &self.base, &self.form, known);
        // also after an error: one file may be written, and after a conflict this shows what has changed
        self.read();
        self.drop_typed_key();
        let names: Vec<&str> = written.iter().map(|f| f.name()).collect();
        let saved = if names.is_empty() { String::new() } else { format!("{} saved. ", names.join(" and ")) };
        self.status = match result {
            Ok(()) => Status::Ok(saved.trim_end().into()),
            Err(SaveError::Conflict) => Status::Err(format!("{saved}Not saved: the settings have changed on disk meanwhile.")),
            Err(SaveError::Other(m)) => Status::Err(format!("{saved}Not saved: {m}")),
            Err(SaveError::Field(field, m)) => {
                let shown = format!("{saved}Not saved: {}: {m}", self.name_of(&field));
                if self.own.is_some() {
                    self.tab = if field.starts_with("ai.") { Tab::Ai } else { Tab::Own };
                }
                self.error = Some((field, m));
                Status::Err(shown)
            }
        };
        written
    }

    /// After a refused save: what stands in the field of the key file and is no path may be the key, so it goes. The saved path
    /// comes back, unless it belongs to another server.
    fn drop_typed_key(&mut self) {
        if is_key_path(&self.form.api_key_file) {
            return;
        }
        let (f, b) = (&self.form, &self.base);
        let same_server =
            f.preset == b.preset && f.provider == b.provider && f.endpoint.trim() == b.endpoint.trim() && f.hidden_address() == b.hidden_address();
        (self.form.api_key_file, self.form.key_hidden) = if same_server { (b.api_key_file.clone(), b.key_hidden) } else { (String::new(), false) };
    }

    pub fn revert(&mut self) {
        self.form = self.base.clone();
        self.conflicts.clear();
        (self.error, self.status) = (None, Status::None);
    }

    /// The user chooses between the two versions of `unit`. After [`State::read`] the version of the disk is in `base`.
    pub fn resolve(&mut self, unit: &Unit, keep_mine: bool) {
        if !keep_mine {
            self.form.take(&self.base, unit);
        }
        self.conflicts.remove(unit);
    }

    /// What a user calls `unit`.
    pub fn label(&self, unit: &Unit) -> String {
        match (&self.own, unit) {
            (Some(own), Unit::Own(key)) => own.name(key),
            _ => unit.label(),
        }
    }

    /// The setting that was refused, as its page names it: `palette.project_roots[2]` is "Project roots, entry 3".
    fn name_of(&self, field: &str) -> String {
        let key = field.split_once('.').map_or(field, |(_, key)| key);
        if field.starts_with("ai.") {
            return field_label(key);
        }
        let Some(own) = self.own.as_ref().filter(|_| !field.starts_with("own.")) else {
            return if self.own.is_some() { "Model" } else { "Own model" }.into();
        };
        let Some((list, (entry, rest))) = key.split_once('[').and_then(|(list, at)| Some((list, at.split_once(']')?))) else { return own.name(key) };
        let entry = entry.parse::<usize>().map_or_else(|_| entry.into(), |i| (i + 1).to_string());
        format!("{}, entry {entry}{}", own.name(list), rest.replace('.', ", "))
    }

    /// The page in view.
    pub fn page(&mut self, ui: &mut Ui, ask: &mut Requests) {
        let Some(own) = self.own.as_mut().filter(|_| self.tab == Tab::Own) else { return ai_page::show(self, ui, ask) };
        let (ai, form) = (self.form.cfg(), &mut self.form);
        let mut page = Page {
            values: &mut form.own,
            saved: &self.base.own,
            model: &mut form.own_model,
            ai,
            models: &self.models,
            ask_models: false,
            error: self.error.as_ref(),
            open_ai: false,
            call: None,
            answers: &self.answers,
        };
        own.show(ui, &mut page);
        let (open_ai, call) = (page.open_ai, page.call);
        ask.models |= page.ask_models;
        if open_ai {
            self.tab = Tab::Ai;
        }
        if let Some(cmd) = call {
            self.answers.insert(cmd, None);
            ask.call = call;
        }
    }

    /// Forgets a conflict whose two versions have become equal by typing.
    fn settle(&mut self) {
        if !self.conflicts.is_empty() {
            let changes = self.form.changes(&self.base);
            self.conflicts.retain(|u| changes.contains(u));
        }
    }

    /// The user wants the list of models. Whether the provider may be asked: a server on this machine always, another one only while
    /// something uses AI.
    fn ask_models(&mut self) -> bool {
        let may = self.loaded && (!self.ai_users.is_empty() || !self.base.cfg().is_cloud());
        self.models = if may { Models::Loading } else { Models::AiOff };
        self.asked += 1;
        may
    }

    /// The user wants to test the saved settings: mode, text and time limit of the request. `None` while nothing uses AI: then nothing is
    /// sent, also not to a server on this machine, and the page says why.
    fn ask_test(&mut self) -> Option<(String, String, u64)> {
        if self.ai_users.is_empty() {
            self.test.output = Some(Err(dictate_config_files::AI_OFF.into()));
            return None;
        }
        let ai = self.base.cfg();
        let mode = if ai.default_mode.is_empty() { ai.modes.keys().next().cloned().unwrap_or_default() } else { ai.default_mode.clone() };
        (self.test.busy, self.test.output) = (true, None);
        let limit = dictate_ai_config::call_timeout_ms(&ai, &mode);
        Some((mode, self.test.input.clone(), limit))
    }

    pub fn take_in(&mut self, m: Msg) {
        match m {
            Msg::Models(n, r) if n == self.asked && self.models == Models::Loading => self.models = r.map_or_else(Models::Failed, Models::Loaded),
            Msg::Models(..) => {}
            Msg::Test(r) => {
                self.test.busy = false;
                self.test.output = Some(r);
            }
            Msg::Called(cmd, r) => drop(self.answers.insert(cmd, Some(r))),
            Msg::Reloaded(Some(Err(m))) => self.status = Status::Err(format!("Saved, but dictation did not take it over: {m}")),
            Msg::Reloaded(_) => {}
        }
    }
}

pub struct App {
    pub state: State,
    net: Net,
    rx: Receiver<Msg>,
    watches: Vec<Watch>,
    theme: theme::Live,
    /// Height of the bar at the bottom as drawn last
    bar_height: f32,
    /// Keeps the focus and a refused field in view; a conflict in the bar must not cover them
    reveal: Reveal,
}

fn tabs(ui: &mut Ui, own: &str, active: &mut Tab) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        tab_list(ui);
        let responses = [(Tab::Own, own, "tab.own"), (Tab::Ai, "AI", "tab.ai")].map(|(tab, label, id)| {
            let r = chip(ui, label, *active == tab);
            note(ui, id, &r);
            if r.clicked() {
                *active = tab;
            }
            (tab, label, r)
        });
        for (tab, label, r) in responses {
            tab_state(&r, label, *active == tab);
        }
    });
}

impl App {
    pub fn new(ctx: &egui::Context, tool: Tool, set: ConfigSet) -> App {
        let theme = theme::Live::start(ctx);
        // before the first read, so that no change falls in between
        let mut paths = vec![set.base().to_path_buf()];
        paths.extend(File::ALL.into_iter().filter_map(|f| set.path(f)));
        let watches = paths
            .iter()
            .map(|p| {
                let ctx = ctx.clone();
                Watch::spawn(p, tool.program_window, move || ctx.request_repaint())
            })
            .collect();
        let (tx, rx) = channel();
        let net = Net { ctx: ctx.clone(), tx, set: set.clone() };
        App { state: State::new(tool, set), net, rx, watches, theme, bar_height: 80.0, reveal: Reveal::default() }
    }

    fn save(&mut self) {
        let written = self.state.save();
        if self.state.error.is_some() {
            self.reveal.refused();
        }
        if !written.is_empty() {
            // also after the file of the tool: dictation takes the old section for the tool as long as it knows of no other file, and
            // a mistake there keeps `dictate-settings` from saving anything
            self.net.reload();
        }
    }

    fn page(&mut self, ui: &mut Ui) {
        logo(ui, 16.0);
        ui.add_space(24.0);
        if let Some(own) = &self.state.own {
            tabs(ui, own.label(), &mut self.state.tab);
            ui.add_space(24.0);
        }
        if let Some(m) = self.state.read_only() {
            ui.add(egui::Label::new(text(m, Size::Body, FontFamily::Proportional, th().error)).wrap());
            ui.add_space(24.0);
        }
        if !self.state.loaded {
            return;
        }
        let mut ask = Requests::default();
        self.state.page(ui, &mut ask);
        if ask.models && self.state.ask_models() {
            self.net.models(self.state.asked);
        }
        if let Some(cmd) = ask.call {
            self.net.call(self.state.tool.program, cmd);
        }
        if let Some((mode, input, limit)) = ask.test.then(|| self.state.ask_test()).flatten() {
            self.net.test(self.state.tool.program, mode, input, limit);
        }
    }

    /// What the user has just run into first, then what needs a choice, then what is wrong with the files.
    fn messages(&mut self, ui: &mut Ui, failed: Option<String>, notices: Vec<String>) {
        if let Some(m) = failed {
            let r = ui.add(egui::Label::new(text(m, Size::Small, FontFamily::Proportional, th().error)).wrap());
            announce(&r);
            note(ui, "status.error", &r);
            ui.add_space(8.0);
        }
        if !self.state.conflicts.is_empty() {
            ui.add(egui::Label::new(body("Changed on disk while you were editing. Choose for each what holds:")).wrap());
            for (i, unit) in self.state.conflicts.clone().iter().enumerate() {
                ui.add_space(8.0);
                ui.add(egui::Label::new(small(format!("{}: on disk {}", self.state.label(unit), self.state.base.summary(unit)))).wrap());
                ui.horizontal_wrapped(|ui| {
                    for (keep, label, id) in [(true, "Keep mine", "mine"), (false, "Take the one on disk", "disk")] {
                        let r = secondary_button(ui, label);
                        layout_log::note(ui, || format!("conflict.{i}.{id}"), &r);
                        if r.clicked() {
                            self.state.resolve(unit, keep);
                        }
                    }
                });
            }
            ui.add_space(12.0);
        }
        for m in notices {
            let r = ui.add(egui::Label::new(text(m, Size::Small, FontFamily::Proportional, th().error)).wrap());
            announce(&r);
            note(ui, "notice", &r);
            ui.add_space(12.0);
        }
    }

    /// Messages and buttons: always in view, wherever the user is on the page.
    fn bar(&mut self, ui: &mut Ui) {
        hairline(ui);
        ui.add_space(12.0);
        let notices: Vec<_> = self.state.unreadable.clone().into_iter().chain(self.state.notices()).collect();
        let failed = if let Status::Err(m) = &self.state.status { Some(m.clone()) } else { None };
        if !notices.is_empty() || failed.is_some() || !self.state.conflicts.is_empty() {
            messages(ui, (failed.clone(), notices.clone()), |ui| self.messages(ui, failed, notices));
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let apply = primary_button(ui, "Apply", self.state.can_save());
            note(ui, "apply", &apply);
            if apply.clicked() {
                self.save();
            }
            let dirty = self.state.dirty();
            let revert = ui.add_enabled_ui(dirty, |ui| secondary_button(ui, "Revert")).inner;
            note(ui, "revert", &revert);
            if revert.clicked() {
                self.state.revert();
            }
            match &self.state.status {
                Status::Ok(m) if !dirty => announce(&ui.label(small(m))),
                _ if dirty => announce(&ui.label(small("Unsaved changes"))),
                _ => {}
            }
        });
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(m) = self.rx.try_recv() {
            self.state.take_in(m);
        }
        // `filter` and not `any`: every watch must be emptied
        if self.watches.iter().filter(|w| w.take().is_some()).count() > 0 {
            self.state.read();
        }
        self.theme.poll(ctx);
    }

    /// The page is drawn before the bar, so that the Tab key goes through the fields first and ends at the buttons.
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        settings_language(ui);
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            self.save();
        }
        self.state.settle();
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, th().surface);
        let side = if full.width() < 700.0 { 20.0 } else { 48.0 };
        let split = full.bottom() - self.bar_height;
        let area = |id: &str, top: f32, bottom: f32| {
            let rect = Rect::from_min_max(pos2(full.left() + side, top), pos2(full.right() - side, bottom.max(top)));
            UiBuilder::new().scope_id(Id::unique(("tool-window", id))).max_rect(rect)
        };
        ui.scope_builder(area("page", full.top() + 24.0, split), |ui| {
            ui.set_clip_rect(ui.max_rect().expand2(vec2(side, 0.0)));
            ui.ctx().accesskit_node_builder(ui.unique_id(), |node| node.set_role(egui::Role::Main));
            // each page keeps its own place
            egui::ScrollArea::vertical().id_salt(self.state.tab).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(720.0));
                self.page(ui);
                self.reveal.show(ui, self.bar_height);
                ui.add_space(24.0);
            });
        });
        let bar = ui.scope_builder(area("bar", split, full.bottom()), |ui| {
            ui.set_max_width(ui.available_width().min(720.0));
            self.bar(ui);
            ui.add_space(16.0);
        });
        let height = bar.response.rect.height();
        if (height - self.bar_height).abs() > 0.5 {
            self.bar_height = height;
            ui.ctx().request_repaint();
        }
        layout_log::flush();
        self.theme.painted(ui);
    }
}

/// The set that `--config` names, or the one of the session.
pub fn set_from(config: Option<std::path::PathBuf>) -> Result<ConfigSet, String> {
    let path = match config {
        Some(p) => std::path::absolute(&p).map_err(|e| format!("{}: {e}", p.display()))?,
        None => dictate_socket::client::default_config_path(std::env::var_os("XDG_CONFIG_HOME"), std::env::var_os("HOME"))
            .ok_or_else(|| format!("neither XDG_CONFIG_HOME nor HOME is set; name the {OLD_NAME} with --config PATH"))?,
    };
    Ok(ConfigSet::of(&path))
}

#[cfg(test)]
mod tests;
