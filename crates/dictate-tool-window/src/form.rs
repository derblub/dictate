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

//! The values of the AI page and what happens when the file changes while the user is typing: no drawing, no file access.
//!
//! A [`Form`] is compared by [`Unit`], the smallest part that makes sense on its own. The server, its key file and its model
//! are one unit: merged field by field, the key of one provider could end up at the address of another.

use crate::own::{self, short, Values};
use crate::parts::shown_model;
use dictate_ai_config::{ai_preset, builtin_mode, is_key_path, shown_name, AiCfg, FieldError, BUILTIN_MODES};
use std::collections::BTreeSet;

/// A mode as one row of the page. Its own model travels with it, also when the mode gets another name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mode {
    /// Tells the rows apart for the widgets, whatever the name is while the user types. Never compared between forms.
    pub row: u64,
    pub name: String,
    pub prompt: String,
    /// Empty: the default model
    pub model: String,
}

#[derive(Clone, Debug, Default)]
pub struct Form {
    /// Provider preset, empty or `custom` = free
    pub preset: String,
    pub provider: String,
    pub endpoint: String,
    /// The file holds an address with a part behind `?` or `#`, which may be a key: this is the address without that part, and
    /// `endpoint` is empty. It counts as long as the user enters no other one ([`Form::hidden_address`]).
    pub address_hidden: Option<String>,
    pub model: String,
    pub api_key_file: String,
    /// The file holds something that is no path (a pasted key, perhaps): it is not shown, and `api_key_file` is empty.
    pub key_hidden: bool,
    pub timeout_ms: u64,
    pub default_mode: String,
    pub formality: String,
    pub modes: Vec<Mode>,
    /// `[ai] model` in the file of the tool itself, empty: the model of `ai.toml`
    pub own_model: String,
    /// The other settings of the file of the tool ([`crate::own::Own`])
    pub own: Values,
    next_row: u64,
}

/// A part of the settings that changes as a whole.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unit {
    /// Provider, endpoint, key file and model
    Server,
    Timeout,
    DefaultMode,
    Formality,
    /// Prompt and model of the mode of this name; a mode that is missing counts as a value too
    Mode(String),
    OwnModel,
    /// A setting of the tool itself, by its key
    Own(String),
}

impl Unit {
    /// Whether it stands in the file of the tool, not in `ai.toml`.
    pub fn is_own(&self) -> bool {
        matches!(self, Unit::OwnModel | Unit::Own(_))
    }

    pub fn label(&self) -> String {
        match self {
            Unit::Server => "Server, key file and model".into(),
            Unit::Timeout => "Timeout".into(),
            Unit::DefaultMode => "Default mode".into(),
            Unit::Formality => "Address in German".into(),
            Unit::Mode(name) => format!("Mode {}", shown_name(name)),
            Unit::OwnModel => "Own model".into(),
            Unit::Own(key) => key.clone(),
        }
    }
}

fn err<T>(field: impl Into<String>, msg: impl Into<String>) -> Result<T, FieldError> {
    Err(FieldError { field: field.into(), msg: msg.into() })
}

impl Form {
    pub fn new(ai: &AiCfg, own_model: &str) -> Form {
        let hidden = !is_key_path(&ai.api_key_file);
        let address_hidden = ai.endpoint.split_once(['?', '#']).map(|(address, _)| address.trim().to_string());
        let mut f = Form {
            preset: ai.preset.clone(),
            provider: ai.provider.clone(),
            endpoint: if address_hidden.is_some() { String::new() } else { ai.endpoint.clone() },
            address_hidden,
            model: ai.model.clone(),
            api_key_file: if hidden { String::new() } else { ai.api_key_file.clone() },
            key_hidden: hidden,
            timeout_ms: ai.timeout_ms,
            default_mode: ai.default_mode.clone(),
            formality: ai.formality.clone(),
            own_model: own_model.into(),
            ..Form::default()
        };
        for (name, prompt) in &ai.modes {
            f.add_mode(name, prompt, ai.mode_models.get(name).map_or("", String::as_str));
        }
        f
    }

    pub fn add_mode(&mut self, name: &str, prompt: &str, model: &str) {
        self.modes.push(Mode { row: self.next_row, name: name.into(), prompt: prompt.into(), model: model.into() });
        self.next_row += 1;
    }

    /// A name for a new mode that no other one has.
    pub fn free_name(&self) -> String {
        (self.modes.len() + 1..).map(|i| format!("mode{i}")).find(|n| self.mode(n).is_none()).unwrap_or_default()
    }

    pub fn mode(&self, name: &str) -> Option<&Mode> {
        self.modes.iter().find(|m| m.name.trim() == name)
    }

    /// The settings as the programs see them, without spaces around the values of single lines.
    ///
    /// A hidden address stands in it without its hidden part, so that the pages name the server that is meant.
    pub fn cfg(&self) -> AiCfg {
        let t = |s: &str| s.trim().to_string();
        AiCfg {
            preset: self.preset.clone(),
            provider: self.provider.clone(),
            endpoint: t(self.hidden_address().unwrap_or(&self.endpoint)),
            model: t(&self.model),
            api_key_file: t(&self.api_key_file),
            timeout_ms: self.timeout_ms,
            default_mode: self.default_mode.clone(),
            formality: self.formality.clone(),
            modes: self.modes.iter().map(|m| (t(&m.name), m.prompt.clone())).collect(),
            mode_models: self.modes.iter().filter(|m| !m.model.trim().is_empty()).map(|m| (t(&m.name), t(&m.model))).collect(),
            // says that a file is lost, and stands in none
            off: None,
        }
    }

    /// The saved address without the part that is not shown, as long as the user has entered no other one. It is never saved by
    /// itself: requests would go to an address that nobody has chosen.
    pub fn hidden_address(&self) -> Option<&str> {
        self.address_hidden.as_deref().filter(|_| self.endpoint.trim().is_empty())
    }

    /// Gives the mode in row `i` another name. The default mode follows, unless another row still has the old name.
    pub fn rename_mode(&mut self, i: usize, new: String) {
        let old = std::mem::replace(&mut self.modes[i].name, new);
        if self.default_mode == old.trim() && !old.trim().is_empty() && self.mode(old.trim()).is_none() {
            self.default_mode = self.modes[i].name.trim().to_string();
        }
    }

    /// Chooses the provider `id`. Another provider is another server: no endpoint (the one of the preset), no key file (a key
    /// belongs to one provider), and a model stays only if the new server certainly offers it. Back to the provider of
    /// `saved` brings its values back. Custom keeps the server and frees protocol and endpoint.
    pub fn choose_preset(&mut self, id: &str, saved: &Form) {
        let Some(p) = ai_preset(id).filter(|_| self.preset != id) else { return };
        if id == "custom" {
            if self.endpoint.trim().is_empty() {
                self.endpoint = self.cfg().resolved().1;
            }
            self.preset = id.into();
            return;
        }
        if saved.preset == id {
            self.take(saved, &Unit::Server);
            self.own_model = saved.own_model.clone();
            for m in &mut self.modes {
                m.model = saved.mode(m.name.trim()).map_or(String::new(), |s| s.model.clone());
            }
            return;
        }
        (self.preset, self.provider) = (p.id.into(), p.protocol.into());
        self.endpoint.clear();
        self.address_hidden = None;
        self.api_key_file.clear();
        self.key_hidden = false;
        let server = self.cfg();
        let models = [&mut self.model, &mut self.own_model].into_iter().chain(self.modes.iter_mut().map(|m| &mut m.model));
        models.filter(|m| !server.serves_model(m)).for_each(String::clear);
    }

    /// Whether `unit` has the same value in both.
    fn same(&self, other: &Form, unit: &Unit) -> bool {
        let eq = |a: &str, b: &str| a.trim() == b.trim();
        match unit {
            Unit::Server => {
                self.preset == other.preset
                    && self.provider == other.provider
                    && self.key_hidden == other.key_hidden
                    && eq(&self.endpoint, &other.endpoint)
                    && self.hidden_address() == other.hidden_address()
                    && eq(&self.api_key_file, &other.api_key_file)
                    && eq(&self.model, &other.model)
            }
            Unit::Timeout => self.timeout_ms == other.timeout_ms,
            Unit::DefaultMode => self.default_mode == other.default_mode,
            Unit::Formality => self.formality == other.formality,
            Unit::OwnModel => eq(&self.own_model, &other.own_model),
            Unit::Own(key) => self.own.get(key) == other.own.get(key),
            Unit::Mode(n) => match (self.mode(n), other.mode(n)) {
                (Some(a), Some(b)) => a.prompt == b.prompt && eq(&a.model, &b.model),
                (a, b) => a.is_none() && b.is_none(),
            },
        }
    }

    /// Takes the value of `unit` from `other`.
    pub fn take(&mut self, other: &Form, unit: &Unit) {
        match unit {
            Unit::Server => {
                (self.preset, self.provider, self.endpoint) = (other.preset.clone(), other.provider.clone(), other.endpoint.clone());
                self.address_hidden = other.address_hidden.clone();
                (self.api_key_file, self.key_hidden, self.model) = (other.api_key_file.clone(), other.key_hidden, other.model.clone());
            }
            Unit::Timeout => self.timeout_ms = other.timeout_ms,
            Unit::DefaultMode => self.default_mode = other.default_mode.clone(),
            Unit::Formality => self.formality = other.formality.clone(),
            Unit::OwnModel => self.own_model = other.own_model.clone(),
            Unit::Own(key) => match other.own.get(key) {
                Some(v) => drop(self.own.insert(key.clone(), v.clone())),
                None => drop(self.own.remove(key)),
            },
            Unit::Mode(n) => match (self.modes.iter().position(|m| m.name.trim() == n), other.mode(n)) {
                (Some(i), Some(m)) => (self.modes[i].prompt, self.modes[i].model) = (m.prompt.clone(), m.model.clone()),
                (Some(i), None) => drop(self.modes.remove(i)),
                (None, Some(m)) => self.add_mode(n, &m.prompt, &m.model),
                (None, None) => {}
            },
        }
    }

    /// The units in which this form differs from `base`.
    pub fn changes(&self, base: &Form) -> BTreeSet<Unit> {
        units(&[self, base]).into_iter().filter(|u| !self.same(base, u)).collect()
    }

    /// Whether there is something to save. A second row with a taken name is a change that [`Form::changes`] cannot name.
    pub fn dirty(&self, base: &Form) -> bool {
        self.modes.len() != base.modes.len() || !self.changes(base).is_empty()
    }

    /// `disk` is what the files hold now, `base` what they held when this form last looked. What the user has not touched
    /// follows the disk; what only the user changed stays; a unit that both changed differently stays as typed and goes into
    /// `conflicts`, where it remains until the user decides or the two agree.
    pub fn follow(&mut self, base: &Form, disk: &Form, conflicts: &mut BTreeSet<Unit>) {
        for u in units(&[base, self, disk]) {
            if self.same(disk, &u) {
                conflicts.remove(&u);
            } else if self.same(base, &u) {
                self.take(disk, &u);
                conflicts.remove(&u);
            } else if !base.same(disk, &u) {
                conflicts.insert(u);
            }
        }
    }

    /// What must hold before this form replaces `disk`: the checks of the readers, and for what changes also that the server
    /// can run the model and that the key file is a path. The readers do not check the latter two, so a file written by hand
    /// loads. No message quotes a value.
    pub fn check(&self, disk: &Form) -> Result<(), FieldError> {
        let mut seen = BTreeSet::new();
        for m in &self.modes {
            if m.name.trim().is_empty() {
                return err("ai.modes", "a mode needs a name");
            }
            if !seen.insert(m.name.trim()) {
                return err("ai.modes", format!("two modes have the name {}", shown_name(m.name.trim())));
            }
        }
        let changes = self.changes(disk);
        // the file of the tool holds no key file, so its model can be saved whatever stands there
        if changes.iter().any(|u| !u.is_own()) {
            self.check_key_file()?;
        }
        let cfg = self.cfg();
        cfg.check()?;
        let server = changes.contains(&Unit::Server);
        if server {
            self.check_hidden_address()?;
            cfg.check_address().or_else(|m| err("ai.endpoint", m))?;
            if cfg.effective_model().is_empty() {
                return err("ai.model", format!("is required: {} has no default model, enter the name of one of its models", cfg.server_name()));
            }
            cfg.check_model(cfg.effective_model()).or_else(|m| err("ai.model", m))?;
        }
        for (name, model) in &cfg.mode_models {
            if server || changes.contains(&Unit::Mode(name.clone())) {
                cfg.check_model(model).or_else(|m| err(cfg.mode_model_field(name), m))?;
            }
        }
        if server || changes.contains(&Unit::OwnModel) {
            cfg.check_model(&self.own_model).or_else(|m| err("own.model", m))?;
        }
        Ok(())
    }

    pub fn check_key_file(&self) -> Result<(), FieldError> {
        match self.key_hidden || !is_key_path(&self.api_key_file) {
            true => err("ai.api_key_file", "must be only the path of a file, starting with / or ~/, without the key itself"),
            false => Ok(()),
        }
    }

    /// An address with a hidden part is not taken over into another file, and not changed by the way.
    pub fn check_hidden_address(&self) -> Result<(), FieldError> {
        match self.hidden_address() {
            Some(_) => err("ai.endpoint", "enter the address without the part behind ? or #, which may be a key"),
            None => Ok(()),
        }
    }

    /// The value of `unit` in a few words, for the choice between two versions. A key file that is no path stays hidden.
    pub fn summary(&self, unit: &Unit) -> String {
        let or = |s: &str, empty: &str| if s.trim().is_empty() { empty.to_string() } else { s.trim().to_string() };
        match unit {
            Unit::Server => {
                let cfg = self.cfg();
                let key = if self.key_hidden || !is_key_path(&self.api_key_file) { "not a path".into() } else { or(&self.api_key_file, "none") };
                let name = ai_preset(&self.preset).map_or("Custom", |p| p.name);
                let address = cfg.resolved().1;
                let address = crate::parts::display_message(address.split(['?', '#']).next().unwrap_or_default());
                format!("{name}, {address}, model {}, key file {key}", shown_model(cfg.effective_model(), "not set"))
            }
            Unit::Timeout => format!("{} ms", self.timeout_ms),
            Unit::DefaultMode => or(&self.default_mode, "None"),
            Unit::Formality => self.formality.clone(),
            Unit::OwnModel => shown_model(&self.own_model, "the model of ai.toml").into(),
            Unit::Own(key) => own::summary(self.own.get(key)),
            Unit::Mode(n) => match self.mode(n) {
                None => "removed".into(),
                Some(m) => format!("{}, model {}", short(&m.prompt), shown_model(&m.model, "as above")),
            },
        }
    }

    /// The built-in modes that this form does not have.
    pub fn removed_builtin(&self) -> Vec<(&'static str, &'static str)> {
        BUILTIN_MODES.into_iter().filter(|(n, _)| self.mode(n).is_none()).collect()
    }
}

/// The prompt that the mode `name` has without a change by the user.
pub fn default_prompt(name: &str) -> Option<&'static str> {
    builtin_mode(name.trim())
}

fn units(forms: &[&Form]) -> BTreeSet<Unit> {
    let modes = forms.iter().flat_map(|f| &f.modes).map(|m| Unit::Mode(m.name.trim().into()));
    let own = forms.iter().flat_map(|f| f.own.keys()).map(|k| Unit::Own(k.clone()));
    [Unit::Server, Unit::Timeout, Unit::DefaultMode, Unit::Formality, Unit::OwnModel].into_iter().chain(modes).chain(own).collect()
}

#[cfg(test)]
mod tests;
