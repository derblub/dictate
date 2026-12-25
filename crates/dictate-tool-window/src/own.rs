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

//! The settings that only one tool has: its own file without the model. The window program brings them as an [`Own`]; reading,
//! the merge with a file that changes meanwhile, conflicts and saving are the same as for the AI settings.

use crate::parts::{hint, model_field, model_notes, note, problem, ModelList, Models};
use dictate_ai_config::{parse_endpoint, AiCfg};
use dictate_config_files::ConfigSet;
use dictate_egui_kit::{theme::*, widgets::*};
use egui::{FontFamily, Ui};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// The settings by their key in the file (`max_chars`), an entry of a table as `table.entry` (`prompts.explain`). All of them,
/// also those with their default value: which ones the file holds is the business of the writer.
pub type Values = BTreeMap<String, Value>;

/// The last answer of the program to each request without fields that the page has made; `None`: not there yet.
pub type Answers = BTreeMap<&'static str, Option<Result<(), String>>>;

/// The page of a tool in its window.
pub trait Own {
    /// Name of the page
    fn label(&self) -> &'static str;
    /// What the program of the tool would read now, with `text` in the place of its file. Everything that it refuses is an error.
    fn read(&mut self, set: &ConfigSet, text: Option<&str>) -> Result<Values, String>;
    fn defaults(&self) -> Values;
    /// The checks of the program, before anything is written. The message begins with the field.
    fn check(&self, values: &Values) -> Result<(), String>;
    /// What a user calls the setting `key`
    fn name(&self, key: &str) -> String;
    fn show(&mut self, ui: &mut Ui, page: &mut Page);
}

/// What a page works with in one frame.
pub struct Page<'a> {
    pub values: &'a mut Values,
    /// The settings as the files hold them
    pub saved: &'a Values,
    /// `[ai] model` of the tool, empty: the shared one
    pub model: &'a mut String,
    /// The shared AI settings as this window shows them
    pub ai: AiCfg,
    pub(crate) models: &'a Models,
    /// Set by the page: the user wants the list of models
    pub(crate) ask_models: bool,
    /// Field and message of the last refused save
    pub(crate) error: Option<&'a (String, String)>,
    /// Set by the page: go to the AI settings
    pub(crate) open_ai: bool,
    /// Set by the page: the request that the program of the tool shall get
    pub(crate) call: Option<&'static str>,
    pub(crate) answers: &'a Answers,
}

impl Page<'_> {
    /// What was refused about `field` (`actions.max_chars`).
    pub fn err(&self, field: &str) -> Option<String> {
        self.error.filter(|(f, _)| f == field).map(|(_, m)| m.clone())
    }

    /// What was refused about the list `field` (`palette.terminal`), and which of its entries.
    pub fn err_in(&self, field: &str) -> (Option<String>, Option<usize>) {
        let inside = |f: &str| f.strip_prefix(field)?.strip_prefix('[')?.split_once(']')?.0.parse().ok();
        match self.error {
            Some((f, m)) if f == field || inside(f).is_some() => (Some(m.clone()), inside(f)),
            _ => (None, None),
        }
    }

    /// Sends the request `cmd` to the program of the tool.
    pub fn call(&mut self, cmd: &'static str) {
        self.call = Some(cmd);
    }

    /// Writes what the program answered to `cmd`, `done` if it did it.
    pub fn answer(&self, ui: &mut Ui, cmd: &str, done: &str) {
        let Some(answer) = self.answers.get(cmd) else { return };
        let r = ui.scope(|ui| match answer {
            None => hint(ui, "…"),
            Some(Ok(())) => hint(ui, done),
            Some(Err(m)) => problem(ui, m),
        });
        if let Some(answer) = answer {
            note(ui, &format!("{cmd}.{}", if answer.is_ok() { "done" } else { "failed" }), &r.response);
        }
    }

    /// The host that gets the requests of the tool.
    pub fn host(&self) -> String {
        // an address that cannot be read may be a key in the wrong place
        parse_endpoint(&self.ai.resolved().1).map_or_else(|_| "not a valid address".into(), |e| e.host)
    }

    /// Where the requests of the tool go, `cloud` or `local` says what that means, and the way to change it.
    pub fn server(&mut self, ui: &mut Ui, cloud: &str, local: &str) {
        ui.scope(|ui| {
            // two words, not a row of controls
            ui.spacing_mut().interact_size.y = 20.0;
            ui.horizontal_wrapped(|ui| {
                ui.label(mono(self.host()));
                ui.label(small(if self.ai.is_cloud() { "Cloud" } else { "Local" }));
            });
        });
        ui.add_space(4.0);
        if self.ai.is_cloud() {
            let r = ui.add(egui::Label::new(text(cloud, Size::Small, FontFamily::Proportional, th().text)).wrap());
            note(ui, "own.cloud", &r);
        } else {
            hint(ui, local);
        }
        ui.scope(|ui| {
            ui.spacing_mut().button_padding.x = 0.0;
            let r = link_button(ui, "Change the server, key file and modes");
            note(ui, "own.open_ai", &r);
            self.open_ai |= r.clicked();
        });
        ui.add_space(16.0);
    }

    /// The model of the tool itself.
    pub fn model(&mut self, ui: &mut Ui, about: &str) {
        let (e, warning) = model_notes(&self.ai, self.model, self.err("own.model"));
        field(ui, "Model", Some(about), e.as_deref(), |ui, e| {
            model_field(
                ui,
                "own.model",
                self.model,
                "The model of the AI settings",
                e,
                ModelList { models: self.models, refresh: false, ask: &mut self.ask_models },
            );
            if let Some(w) = &warning {
                field_warning(ui, w);
            }
        });
    }
}

/// `value` by its keys, the entries of the tables in `tables` one by one.
pub fn flat(value: Value, tables: &[&str]) -> Values {
    let Value::Object(object) = value else { return Values::new() };
    let mut out = Values::new();
    for (key, v) in object {
        match v {
            Value::Object(entries) if tables.contains(&key.as_str()) => out.extend(entries.into_iter().map(|(name, v)| (format!("{key}.{name}"), v))),
            v => drop(out.insert(key, v)),
        }
    }
    out
}

/// The reverse of [`flat`].
pub fn nested(values: &Values) -> Value {
    let mut out = Map::new();
    for (key, v) in values {
        match key.split_once('.') {
            None => drop(out.insert(key.clone(), v.clone())),
            Some((table, name)) => {
                if let Value::Object(t) = out.entry(table).or_insert_with(|| Value::Object(Map::new())) {
                    t.insert(name.into(), v.clone());
                }
            }
        }
    }
    Value::Object(out)
}

/// A value for the file. `None`: a type that no setting has.
pub(crate) fn to_toml(v: &Value) -> Option<toml_edit::Value> {
    Some(match v {
        Value::Bool(b) => (*b).into(),
        Value::String(s) => s.into(),
        Value::Number(n) => n.as_i64()?.into(),
        Value::Array(a) => toml_edit::Value::Array(a.iter().map(to_toml).collect::<Option<_>>()?),
        Value::Object(o) => toml_edit::Value::InlineTable(o.iter().map(|(k, v)| Some((k.as_str(), to_toml(v)?))).collect::<Option<_>>()?),
        Value::Null => return None,
    })
}

/// A value in a few words, for the choice between two versions.
pub(crate) fn summary(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "removed".into(),
        Some(Value::Bool(b)) => if *b { "on" } else { "off" }.into(),
        Some(Value::String(s)) if s.trim().is_empty() => "empty".into(),
        Some(Value::String(s)) => short(s),
        Some(Value::Array(a)) if a.is_empty() => "empty".into(),
        Some(v) => short(&v.to_string()),
    }
}

/// The beginning of a longer text, in one line.
pub(crate) fn short(s: &str) -> String {
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let start: String = line.chars().take(80).collect();
    let dots = if start.len() < line.len() { "…" } else { "" };
    format!("“{start}{dots}”")
}
