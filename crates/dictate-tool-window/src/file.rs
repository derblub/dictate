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
use crate::own::{to_toml, Own};
use dictate_ai_config::{ai_section, builtin_mode, is_key_model, is_key_path, AiCfg, LineOf};
use dictate_config_files::{ConfigSet, File, Reader, SCHEMA_VERSION};
use std::cell::RefCell;
use std::collections::BTreeSet;
use toml::Table;
use toml_edit::{value, DocumentMut, Item, TableLike, Value};

/// The programs with a model of their own, and the file that holds it.
const TOOLS: [(&str, File); 4] =
    [("dictate-text", File::Text), ("dictate-actions", File::Actions), ("dictate-palette", File::Palette), ("dictate-diagnose", File::Diagnose)];

/// A new file without any setting
const EMPTY: &str = "schema_version = 2
";

#[derive(Clone, Debug, Default)]
pub struct Disk {
    pub form: Form,
    /// Other tools with a model of their own
    pub others: Vec<Other>,
    /// The files that were written once and are gone, of `ai.toml` and the one of the tool. `form` holds the defaults for them.
    pub lost: Vec<File>,
    /// The files that are not there yet and whose old section has an API key in the place of a model. `form` holds an empty model.
    pub stray_key: Vec<File>,
    /// [`uses_ai`]
    pub uses_ai: bool,
}

/// The model that another tool has for itself, which a window only shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Other {
    pub program: &'static str,
    pub model: String,
    /// Name of the file that holds it now: the one of the tool, or the old one
    pub file: String,
}

/// The settings as the files hold them now. `page`: the settings that only this tool has.
pub fn load(set: &ConfigSet, own: File, page: Option<&mut (dyn Own + 'static)>) -> Result<Disk, String> {
    let c = set.compose(Reader::Text)?;
    let mut ai = section(c.doc.get("ai"), &|key| c.line_of(key)).map_err(|e| format!("{}: {e}", set.home_of("ai").display()))?;
    let lost: Vec<File> = [File::Ai, own].into_iter().filter(|f| c.lost(*f)).collect();
    let mut stray_key = Vec::new();
    if !c.has(File::Ai) && drop_keys(&mut ai) {
        stray_key.push(File::Ai);
    }
    let mut own_model = own_model(set, own)?;
    if !c.has(own) && is_key_model(&own_model) {
        own_model.clear();
        stray_key.push(own);
    }
    // a mistake in the file of another tool is the business of that tool
    let others = TOOLS.into_iter().filter(|(_, f)| *f != own).filter_map(|(program, f)| other(set, program, f)).collect();
    let mut form = Form::new(&ai, &own_model);
    if let Some(page) = page {
        // the program refuses to read a set without the file that is lost
        form.own = page.read(set, c.lost(own).then_some(EMPTY))?;
    }
    Ok(Disk { form, others, lost, stray_key, uses_ai: uses_ai(set, own) })
}

/// Whether something that uses AI is switched on: dictation, the text actions or the diagnosis. The palette is on from the start and asks
/// a model only on request, so its switch says nothing about AI and counts only in its own window. What cannot be read counts as off.
fn uses_ai(set: &ConfigSet, own: File) -> bool {
    let on = |reader, file, section: &str, key: &str, default: bool| {
        let Ok(c) = set.compose(reader) else { return false };
        !c.lost(file) && c.doc.get(section).and_then(|s| s.get(key)).map_or(default, |v| v.as_bool() == Some(true))
    };
    on(Reader::Dictation, File::Dictate, "features", "ai", false)
        || on(Reader::Actions, File::Actions, "features", "actions", false)
        || on(Reader::Diagnose, File::Diagnose, "diagnose", "enabled", false)
        || own == File::Palette && on(Reader::Palette, File::Palette, "palette", "enabled", true)
}

/// Takes out what stands in the place of a model and looks like an API key. Whether there was one.
fn drop_keys(ai: &mut AiCfg) -> bool {
    let found = is_key_model(&ai.model) || ai.mode_models.values().any(|m| is_key_model(m));
    if is_key_model(&ai.model) {
        ai.model.clear();
    }
    ai.mode_models.retain(|_, m| !is_key_model(m));
    found
}

/// [`drop_keys`] for `doc`, the text that a new `file` starts with.
fn drop_keys_in(doc: &mut DocumentMut, file: File) {
    let is_key = |v: Option<&Item>| v.and_then(Item::as_str).is_some_and(is_key_model);
    let own = if file == File::Ai { None } else { Some("ai") };
    let models = match own {
        None => Some(doc.as_table_mut() as &mut dyn TableLike),
        Some(table) => doc.get_mut(table).and_then(Item::as_table_like_mut),
    };
    if let Some(t) = models.filter(|t| is_key(t.get("model"))) {
        t.remove("model");
    }
    if let Some(table) = own.filter(|t| doc.get(t).and_then(Item::as_table_like).is_some_and(TableLike::is_empty)) {
        doc.remove(table);
    }
    if let Some(t) = doc.get_mut("mode_models").and_then(Item::as_table_like_mut).filter(|_| own.is_none()) {
        let keys: Vec<String> = t.iter().filter(|(_, v)| is_key(Some(v))).map(|(name, _)| name.to_string()).collect();
        keys.iter().for_each(|name| drop(t.remove(name)));
    }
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

/// What the window knows about a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Known {
    /// Not there yet: the settings come from the old file, or are the defaults
    Missing,
    /// The same, and the old section has an API key in the place of a model. The user has been told that the new file is written
    /// without it.
    StrayKey,
    There,
    /// It was there and is gone, and the user has been told
    Lost,
}

impl Known {
    /// Whether the user has been told that a save writes the file in any case.
    fn is_written(self) -> bool {
        matches!(self, Known::Lost | Known::StrayKey)
    }
}

/// What the window knows about the two files that it writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Files {
    pub ai: Known,
    pub own: Known,
}

/// Saves what differs between `base`, the state of the files that the window has seen, and `mine`. Returns the files that
/// were written, also when the second one fails after the first.
///
/// With [`Known::Lost`] all of `mine` goes into a new file, and nothing out of the old section. A loss that the user does not
/// know of yet is a conflict: somebody may have deleted the file on purpose.
pub fn save(set: &ConfigSet, own: File, page: Option<&mut (dyn Own + 'static)>, base: &Form, mine: &Form, known: Files) -> (Vec<File>, Result<(), SaveError>) {
    let mut written = Vec::new();
    let mut base = base.clone();
    // a new file starts with the defaults
    if known.ai == Known::Lost {
        let own = std::mem::take(&mut base.own);
        base = Form::new(&AiCfg::default(), &base.own_model);
        base.own = own;
    }
    if known.own == Known::Lost {
        base.own = page.as_ref().map(|p| p.defaults()).unwrap_or_default();
        base.own_model.clear();
    }
    let result = save_into(set, own, page, &base, mine, known, &mut written);
    (written, result)
}

fn save_into(
    set: &ConfigSet,
    own: File,
    page: Option<&mut (dyn Own + 'static)>,
    base: &Form,
    mine: &Form,
    known: Files,
    written: &mut Vec<File>,
) -> Result<(), SaveError> {
    mine.check(base).map_err(|e| SaveError::Field(e.field, e.msg))?;
    if let Some(page) = &page {
        // before the first file is written, so that a mistake here does not leave half of the changes saved
        page.check(&mine.own).map_err(refused)?;
    }
    let (own_changes, changes): (BTreeSet<Unit>, BTreeSet<Unit>) = mine.changes(base).into_iter().partition(Unit::is_own);
    // with a value left in the old section that must not come along, a new ai.toml waits for the user; the file of the tool does not
    let left = mine.key_hidden || mine.hidden_address().is_some();
    let new_ai = matches!(known.ai, Known::Missing | Known::StrayKey);
    if new_ai && left && (!changes.is_empty() || own_changes.is_empty() && !known.own.is_written()) {
        let e = mine.check_hidden_address().and_then(|()| mine.check_key_file());
        e.map_err(|e| SaveError::Field(e.field, e.msg))?;
    }
    if !changes.is_empty() || known.ai.is_written() && !(new_ai && left) {
        let mut stop = None;
        let change = |doc: &mut DocumentMut| {
            start(set, File::Ai, known.ai, doc, &mut stop)?;
            write_ai(doc, !set.has(File::Ai), base, mine, &mut stop)
        };
        let r = set.update(File::Ai, change, check_ai);
        finish(r, stop)?;
        written.push(File::Ai);
    }
    if !own_changes.is_empty() || known.own.is_written() {
        let mut stop = None;
        let defaults = page.as_ref().map(|p| p.defaults()).unwrap_or_default();
        // what the program would read if its file held `text`
        let page = RefCell::new(page);
        let read = |text: &str| page.borrow_mut().as_mut().map(|p| p.read(set, Some(text))).transpose();
        let change = |doc: &mut DocumentMut| {
            start(set, own, known.own, doc, &mut stop)?;
            let now = read(&doc.to_string())?.unwrap_or_default();
            for key in own_changes.iter().filter_map(|u| if let Unit::Own(key) = u { Some(key) } else { None }) {
                let (now, base, mine) = (now.get(key), base.own.get(key), mine.own.get(key));
                if now != base && now != mine {
                    stop = Some(SaveError::Conflict);
                    return Err(String::new());
                }
                write_own(doc, key, mine, defaults.get(key))?;
            }
            if !own_changes.contains(&Unit::OwnModel) {
                return Ok(());
            }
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
        let check = |text: &str| set.compose_with(reader_of(own), Some((Some(own), text))).and_then(|_| read(text)).map(drop);
        let r = set.update(own, change, check);
        finish(r, stop)?;
        written.push(own);
    }
    Ok(())
}

/// Looks at `file` under the lock, so nobody deletes or creates it unseen in between, and lets a new one start without what the
/// user has not seen: the old section in the place of a lost file, or a key in the place of a model.
fn start(set: &ConfigSet, file: File, known: Known, doc: &mut DocumentMut, stop: &mut Option<SaveError>) -> Result<(), String> {
    if set.has(file) || file.section().is_none() {
        return Ok(());
    }
    match known {
        Known::Lost => {
            // without the mark of a program `doc` holds the old section
            *doc = DocumentMut::new();
            doc.insert("schema_version", value(SCHEMA_VERSION));
        }
        Known::Missing | Known::StrayKey if !set.lost(file) => drop_keys_in(doc, file),
        _ => {
            *stop = Some(SaveError::Conflict);
            return Err(String::new());
        }
    }
    Ok(())
}

fn finish(r: Result<(), String>, stop: Option<SaveError>) -> Result<(), SaveError> {
    match (r, stop) {
        (_, Some(stop)) => Err(stop),
        (r, None) => r.map_err(SaveError::Other),
    }
}

/// A message of the program that begins with its field.
fn refused(m: String) -> SaveError {
    match m.split_once(": ") {
        Some((field, msg)) => SaveError::Field(field.into(), msg.into()),
        None => SaveError::Other(m),
    }
}

/// Writes a setting of the tool. An entry of a table with its default value goes, so that a better default of a later version
/// holds; any other default is written only over a value that is there.
fn write_own(doc: &mut DocumentMut, key: &str, v: Option<&serde_json::Value>, default: Option<&serde_json::Value>) -> Result<(), String> {
    let wrong = || format!("{key}: a value of the wrong type");
    match (key.split_once('.'), v) {
        (Some((table, name)), v) => {
            let v = v.filter(|v| Some(*v) != default).map(|v| to_toml(v).ok_or_else(wrong)).transpose()?;
            entry(doc, table, name, v)?;
        }
        (None, None) => drop(doc.remove(key)),
        (None, Some(v)) => {
            if doc.contains_key(key) || Some(v) != default {
                set(doc.as_table_mut(), key, to_toml(v).ok_or_else(wrong)?);
            }
        }
    }
    Ok(())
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

/// Carries the changes of the user over to `doc`, the file as it is under the lock. Only keys that change are touched. A `new_file`
/// holds the old section, and no address with a hidden part out of it.
fn write_ai(doc: &mut DocumentMut, new_file: bool, base: &Form, mine: &Form, stop: &mut Option<SaveError>) -> Result<(), String> {
    // the settings of the tool stand in another file, they are no change of anybody here
    let mut now = Form::new(&read_ai(&doc.to_string())?, &base.own_model);
    now.own = base.own.clone();
    let (mut new, mut conflicts) = (mine.clone(), BTreeSet::new());
    new.follow(base, &now, &mut conflicts);
    if !conflicts.is_empty() {
        *stop = Some(SaveError::Conflict);
        return Err(String::new());
    }
    // together with what somebody else has saved meanwhile
    if let Err(e) = new.check(&now).and_then(|()| if new_file { new.check_hidden_address() } else { Ok(()) }) {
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
            Unit::OwnModel | Unit::Own(_) => {}
        }
    }
    Ok(())
}

/// The file form of one mode: only what differs from the built-in modes, and the names of the built-in modes that are gone
/// (the reverse of `dictate_ai_config::expand_modes`).
fn write_mode(doc: &mut DocumentMut, name: &str, cfg: &AiCfg) -> Result<(), String> {
    let prompt = cfg.modes.get(name);
    entry(doc, "modes", name, prompt.filter(|p| Some(p.as_str()) != builtin_mode(name)).map(Value::from))?;
    entry(doc, "mode_models", name, cfg.mode_models.get(name).map(Value::from))?;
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
fn entry(doc: &mut DocumentMut, table: &str, name: &str, v: Option<Value>) -> Result<(), String> {
    if doc.get(table).is_none() {
        if v.is_none() {
            return Ok(());
        }
        doc.insert(table, toml_edit::table());
    }
    let t = doc.get_mut(table).and_then(Item::as_table_like_mut).ok_or_else(|| format!("{table}: must be a table"))?;
    match v {
        Some(v) => set(t, name, v),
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
