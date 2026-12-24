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

//! Reading and saving the settings of a window: `ai.toml`, which all tools share, and `[ai] model` in the file of the tool.
//!
//! Saving goes through the locked writer of `dictate-config-files`: what the file holds under the lock is compared with what
//! the window has seen, so a change by somebody else is never overwritten without a word. Errors name the file and the
//! field and quote no value.

use crate::form::{Form, Unit};
use dictate_ai_config::{ai_section, builtin_mode, is_key_path, AiCfg, LineOf};
use dictate_config_files::{ConfigSet, File, Reader};
use std::collections::BTreeSet;
use toml::Table;
use toml_edit::{value, DocumentMut, Item, TableLike, Value};

/// The programs with a model of their own, and the file that holds it.
const TOOLS: [(&str, File); 4] =
    [("dictate-text", File::Text), ("dictate-actions", File::Actions), ("dictate-palette", File::Palette), ("dictate-diagnose", File::Diagnose)];

/// The files whose change concerns a window. `None` in the set: a single file with every section.
pub const WATCHED: [File; 5] = [File::Ai, File::Text, File::Actions, File::Palette, File::Diagnose];

#[derive(Clone, Debug, Default)]
pub struct Disk {
    pub form: Form,
    /// Other tools with a model of their own
    pub others: Vec<Other>,
    /// `ai.toml` was written once and is gone: what the user reads about it. `form` holds the defaults then.
    pub lost: Option<String>,
}

/// The model that another tool has for itself, which a window only shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Other {
    pub program: &'static str,
    pub model: String,
    /// Name of the file that holds it now: the one of the tool, or the old one
    pub file: String,
}

/// The settings as the files hold them now.
pub fn load(set: &ConfigSet, own: File) -> Result<Disk, String> {
    let c = set.compose(Reader::Text)?;
    let ai = section(c.doc.get("ai"), &|key| c.line_of(key)).map_err(|e| format!("{}: {e}", set.home_of("ai").display()))?;
    let own_model = own_model(set, own)?;
    // a mistake in the file of another tool is the business of that tool
    let others = TOOLS.into_iter().filter(|(_, f)| *f != own).filter_map(|(program, f)| other(set, program, f)).collect();
    Ok(Disk { form: Form::new(&ai, &own_model), others, lost: c.ai_off })
}

fn section(v: Option<&toml::Value>, line_of: LineOf) -> Result<AiCfg, String> {
    ai_section(v.map(serde_json::to_value).transpose().map_err(|_| "ai: a value of the wrong type".to_string())?, line_of)
}

/// `[ai] model` of the file of a tool, or its model in the old file.
fn own_model(set: &ConfigSet, file: File) -> Result<String, String> {
    let t = match set.read(file)? {
        Some(text) => dictate_config_files::parse(&text).map_err(|e| format!("{}: {e}", file.name()))?,
        None => set.seed(file)?,
    };
    Ok(model_in(&t))
}

fn model_in(t: &Table) -> String {
    t.get("ai").and_then(|ai| ai.get("model")).and_then(toml::Value::as_str).unwrap_or_default().to_string()
}

fn other(set: &ConfigSet, program: &'static str, file: File) -> Option<Other> {
    let model = own_model(set, file).ok().filter(|m| !m.trim().is_empty())?;
    let old = || set.base().file_name().unwrap_or_default().to_string_lossy().into_owned();
    Some(Other { program, model, file: if set.has(file) { file.name().into() } else { old() } })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveError {
    /// Somebody else has changed the same settings meanwhile. Nothing is written; reading again shows what.
    Conflict,
    /// A value that cannot be saved: the field and the reason
    Field(String, String),
    Other(String),
}

/// What the window knows about `ai.toml`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Known {
    /// Not there yet: the settings come from the old file, or are the defaults
    Missing,
    There,
    /// It was there and is gone, and the user has been told
    Lost,
}

/// Saves what differs between `base`, the state of the files that the window has seen, and `mine`. Returns the files that
/// were written, also when the second one fails after the first.
///
/// With [`Known::Lost`] all of `mine` goes into a new `ai.toml`, and nothing out of the old section. A loss that the user does not
/// know of yet is a conflict: somebody may have deleted the file on purpose.
pub fn save(set: &ConfigSet, own: File, base: &Form, mine: &Form, known: Known) -> (Vec<File>, Result<(), SaveError>) {
    let mut written = Vec::new();
    // a new file starts with the defaults
    let base = if known == Known::Lost { &Form::new(&AiCfg::default(), &base.own_model) } else { base };
    let result = save_into(set, own, base, mine, known, &mut written);
    (written, result)
}

fn save_into(set: &ConfigSet, own: File, base: &Form, mine: &Form, known: Known, written: &mut Vec<File>) -> Result<(), SaveError> {
    mine.check(base).map_err(|e| SaveError::Field(e.field, e.msg))?;
    let mut changes = mine.changes(base);
    let own_changed = changes.remove(&Unit::OwnModel);
    if !changes.is_empty() || known == Known::Lost {
        let mut stop = None;
        let change = |doc: &mut DocumentMut| {
            // under the lock, so nobody deletes or creates it unseen in between
            let gone = !set.has(File::Ai);
            if known != Known::Lost && (set.lost(File::Ai) || known == Known::There && gone) {
                stop = Some(SaveError::Conflict);
                return Err(String::new());
            }
            if known == Known::Lost && gone {
                // without the mark of a program `doc` holds the old section
                *doc = DocumentMut::new();
            }
            write_ai(doc, base, mine, &mut stop)
        };
        let r = set.update(File::Ai, change, check_ai);
        finish(r, stop)?;
        written.push(File::Ai);
    }
    if own_changed {
        let mut stop = None;
        let change = |doc: &mut DocumentMut| {
            let now = doc.get("ai").and_then(|ai| ai.get("model")).and_then(Item::as_str).unwrap_or_default().trim().to_string();
            if now != base.own_model.trim() && now != mine.own_model.trim() {
                stop = Some(SaveError::Conflict);
                return Err(String::new());
            }
            if doc.get("ai").is_none() {
                doc.insert("ai", toml_edit::table());
            }
            let ai = doc.get_mut("ai").and_then(Item::as_table_like_mut).ok_or("ai: must be a table")?;
            put(ai, "model", mine.own_model.trim().into(), "".into());
            Ok(())
        };
        let r = set.update(own, change, |text| set.compose_with(reader_of(own), Some((Some(own), text))).map(drop));
        finish(r, stop)?;
        written.push(own);
    }
    Ok(())
}

fn finish(r: Result<(), String>, stop: Option<SaveError>) -> Result<(), SaveError> {
    match (r, stop) {
        (_, Some(stop)) => Err(stop),
        (r, None) => r.map_err(SaveError::Other),
    }
}

fn reader_of(file: File) -> Reader {
    match file {
        File::Actions => Reader::Actions,
        File::Palette => Reader::Palette,
        File::Diagnose => Reader::Diagnose,
        File::Text | File::Ai | File::Dictate => Reader::Text,
    }
}

/// The section as the tools read it, from the text of `ai.toml`.
fn read_ai(text: &str) -> Result<AiCfg, String> {
    let mut t = dictate_config_files::parse(text)?;
    t.remove("schema_version");
    // the keys of the section stand at the top level of this file
    section(Some(&toml::Value::Table(t)), &|key| key.split_first().and_then(|(_, key)| dictate_config_files::line_of(text, key)))
}

/// The last look at the new text: what every tool checks when it reads the file, and that the key file is a path. An API key
/// in the wrong place never gets into `ai.toml`, not even one that stood in the old file.
fn check_ai(text: &str) -> Result<(), String> {
    let ai = read_ai(text).map_err(|e| format!("{}: {e}", File::Ai.name()))?;
    if !is_key_path(&ai.api_key_file) {
        return Err(format!("{}: api_key_file: must be the path of a file, not the key itself", File::Ai.name()));
    }
    Ok(())
}

/// Carries the changes of the user over to `doc`, the file as it is under the lock. Only keys that change are touched.
fn write_ai(doc: &mut DocumentMut, base: &Form, mine: &Form, stop: &mut Option<SaveError>) -> Result<(), String> {
    let now = Form::new(&read_ai(&doc.to_string())?, &base.own_model);
    let (mut new, mut conflicts) = (mine.clone(), BTreeSet::new());
    new.follow(base, &now, &mut conflicts);
    if !conflicts.is_empty() {
        *stop = Some(SaveError::Conflict);
        return Err(String::new());
    }
    // together with what somebody else has saved meanwhile
    if let Err(e) = new.check(&now) {
        *stop = Some(SaveError::Field(e.field, e.msg));
        return Err(String::new());
    }
    let (cfg, d) = (new.cfg(), AiCfg::default());
    for unit in new.changes(&now) {
        match &unit {
            Unit::Server => {
                put(doc.as_table_mut(), "preset", (&cfg.preset).into(), d.preset.clone().into());
                put(doc.as_table_mut(), "provider", (&cfg.provider).into(), d.provider.clone().into());
                put(doc.as_table_mut(), "endpoint", (&cfg.endpoint).into(), d.endpoint.clone().into());
                put(doc.as_table_mut(), "model", (&cfg.model).into(), d.model.clone().into());
                put(doc.as_table_mut(), "api_key_file", (&cfg.api_key_file).into(), d.api_key_file.clone().into());
            }
            Unit::Timeout => put(doc.as_table_mut(), "timeout_ms", (cfg.timeout_ms as i64).into(), (d.timeout_ms as i64).into()),
            Unit::DefaultMode => put(doc.as_table_mut(), "default_mode", (&cfg.default_mode).into(), d.default_mode.clone().into()),
            Unit::Formality => put(doc.as_table_mut(), "formality", (&cfg.formality).into(), d.formality.clone().into()),
            Unit::Mode(name) => write_mode(doc, name, &cfg)?,
            Unit::OwnModel => {}
        }
    }
    Ok(())
}

/// The file form of one mode: only what differs from the built-in modes, and the names of the built-in modes that are gone
/// (the reverse of `dictate_ai_config::expand_modes`).
fn write_mode(doc: &mut DocumentMut, name: &str, cfg: &AiCfg) -> Result<(), String> {
    let prompt = cfg.modes.get(name);
    entry(doc, "modes", name, prompt.filter(|p| Some(p.as_str()) != builtin_mode(name)))?;
    entry(doc, "mode_models", name, cfg.mode_models.get(name))?;
    if builtin_mode(name).is_some() {
        if doc.get("removed_modes").is_none() {
            doc.insert("removed_modes", value(toml_edit::Array::new()));
        }
        let list = doc.get_mut("removed_modes").and_then(Item::as_array_mut).ok_or("removed_modes: must be a list")?;
        list.retain(|v| v.as_str() != Some(name));
        if prompt.is_none() {
            list.push(name);
        }
        if list.is_empty() {
            doc.remove("removed_modes");
        }
    }
    Ok(())
}

/// Sets `table.name`, or removes it, and with its last entry the table.
fn entry(doc: &mut DocumentMut, table: &str, name: &str, v: Option<&String>) -> Result<(), String> {
    if doc.get(table).is_none() {
        if v.is_none() {
            return Ok(());
        }
        doc.insert(table, toml_edit::table());
    }
    let t = doc.get_mut(table).and_then(Item::as_table_like_mut).ok_or_else(|| format!("{table}: must be a table"))?;
    match v {
        Some(v) => set(t, name, v.into()),
        None => drop(t.remove(name)),
    }
    if t.is_empty() {
        doc.remove(table);
    }
    Ok(())
}

/// Sets `key`. A default is written only over a value that is there.
fn put(t: &mut dyn TableLike, key: &str, v: Value, default: Value) {
    if t.contains_key(key) || v.to_string() != default.to_string() {
        set(t, key, v);
    }
}

/// Sets `key` and keeps the comment behind a value that is there.
fn set(t: &mut dyn TableLike, key: &str, mut v: Value) {
    match t.get_mut(key) {
        Some(Item::Value(old)) => {
            *v.decor_mut() = old.decor().clone();
            *old = v;
        }
        _ => drop(t.insert(key, value(v))),
    }
}

#[cfg(test)]
mod tests;
