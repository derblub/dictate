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

//! What `dictate config migrate` puts into the new files (phase 1, block 12d): the settings of the old `config.toml`, each in
//! the file of the program it belongs to. The steps of writing them are in `dictate-config-files`.
//!
//! [`Plan`] is the preview, and [`Plan::apply`] writes exactly it, or nothing if something has changed since. Before that the
//! plan has proved that the new files read as the same configuration. An API key in the wrong place never gets into a new file: in the
//! place of a model it is left out, anywhere else the split is refused until the user has taken it out. No text here repeats
//! a value or a name that the user has chosen.

use crate::{Config, PingTargetEntry, ProfileCfg};
use dictate_ai_config::{contains_key, is_key_model, is_key_path, names_are_free};
use dictate_config_files::{line_of, parse, Applied, ConfigSet, File, Planned, Reader, SCHEMA_VERSION};
use serde_json::{json, Value as Json};
use std::path::{Path, PathBuf};
use toml::{Table, Value};

/// The new files in the order in which they are written. `text.toml` is none of them: the old file has nothing for it.
const FILES: [File; 5] = [File::Ai, File::Actions, File::Palette, File::Diagnose, File::Dictate];

/// What the preview shows in the place of the path of the key file, as no message names that path, and of what may be a secret.
const HIDDEN: &str = "(as in config.toml, not shown here)";

/// Whether there is an old file `path` with a section that has no file of its own yet. Looks at names only.
pub fn is_possible(path: &Path) -> bool {
    let set = ConfigSet::of(path);
    set.path(File::Dictate).is_some() && path.exists() && FILES.into_iter().any(|f| !set.has(f))
}

/// The new files, not written yet.
#[derive(Clone, PartialEq, Eq)]
pub struct Plan {
    path: PathBuf,
    old: String,
    files: Vec<Planned>,
    /// The text of each file for the preview
    shown: Vec<String>,
    notes: Vec<String>,
}

/// The files hold what the user has written, so they are never printed this way.
impl std::fmt::Debug for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "({} files)", self.files.len())
    }
}

/// A setting that this version does not know.
struct Unknown {
    /// The section it stands in, empty at the top level
    section: String,
    line: Option<usize>,
    file: File,
    /// It may be a protection under a misspelled name: it stands in a section with such switches, or is a section itself
    protects: bool,
}

impl Plan {
    /// What a split of the configuration `path` would write. Writes nothing itself, not even a lock file.
    pub fn new(path: &Path) -> Result<Plan, String> {
        let set = ConfigSet::of(path);
        if set.path(File::Dictate).is_none() {
            return Err(format!("{} holds every section and stays one file. Only a file named config.toml is split", path.display()));
        }
        let mut plan = Plan { path: path.into(), old: String::new(), files: vec![], shown: vec![], notes: vec![] };
        // a file that is lost: its old section is what the user has replaced
        if let Some(f) = FILES.into_iter().find(|f| set.lost(*f) && !set.unfinished(*f)) {
            return Err(set.why_lost(f));
        }
        let new: Vec<File> = FILES.into_iter().filter(|f| !set.has(*f)).collect();
        if new.is_empty() {
            plan.notes.push("Every program has its own file already.".into());
            return Ok(plan);
        }
        plan.old = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                plan.notes.push(format!("There is no {}, so there is nothing to split.", path.display()));
                return Ok(plan);
            }
            Err(e) => return Err(format!("reading {}: {e}", path.display())),
        };
        let at = |e: String| format!("{}: {e}", path.display());
        let mut doc = parse(&plan.old).map_err(at)?;
        let mut unknown = if Config::from_toml(&plan.old).is_ok() { vec![] } else { take_unknown(&mut doc, &plan.old) };
        unknown.retain(|u| new.contains(&u.file));

        for f in FILES.into_iter().filter(|f| set.has(*f)) {
            let what = f.section().map_or("the settings of dictation".into(), |s| format!("section [{s}]"));
            plan.notes.push(format!("{} is there already and stays as it is: {what} in config.toml does not count.", f.name()));
        }
        for path in drop_model_keys(&mut doc, &new) {
            let steps: Vec<&str> = path.iter().map(String::as_str).collect();
            // the name of a mode is free text
            let field = if steps.len() > 2 { "ai.mode_models".into() } else { steps.join(".") };
            plan.notes.push(format!(
                "{field}{} looks like an API key and is left out, so the default applies. It still stands in config.toml: take it out there and make a new key.",
                in_line(line_of(&plan.old, &steps))
            ));
        }
        let mut refused = misplaced_keys(&doc, &plan.old, &new);
        refused.extend(unknown.iter().filter(|u| u.protects).map(|u| {
            format!(
                "- a setting {}{} is unknown to this version of dictate. It may be the misspelled name of one that protects you. Correct it in config.toml, or take it out",
                u.place(),
                in_line(u.line)
            )
        }));
        if !refused.is_empty() {
            return Err(format!("{} cannot be split yet, nothing is written:\n{}", path.display(), refused.join("\n")));
        }

        let before = read_all(&set, &[(None, &as_text(&doc)?)]).map_err(|e| format!("{e}. Correct it first, nothing is written"))?;
        for file in new {
            let mut table = set.seed_from(file, doc.clone())?;
            table.remove("schema_version");
            let text = |t: &Table| Ok::<_, String>(format!("schema_version = {SCHEMA_VERSION}\n{}", as_text(t)?));
            plan.files.push(Planned { file, text: text(&table)? });
            for v in hidden(&mut table, file) {
                *v = HIDDEN.into();
            }
            plan.shown.push(text(&table)?);
        }
        let texts: Vec<(Option<File>, &str)> = plan.files.iter().map(|p| (Some(p.file), p.text.as_str())).collect();
        let after = read_all(&set, &texts)?;
        if before != after {
            return Err("the new files would not hold the same settings, nothing is written. Please report this as a bug of dictate".into());
        }

        for (path, file) in doubtful(&doc).into_iter().filter(|(_, f)| !set.has(*f)) {
            let steps: Vec<&str> = path.iter().map(String::as_str).collect();
            let shown = if steps.len() > 2 { steps[..2].join(".") } else { steps.join(".") };
            plan.notes.push(format!(
                "{shown}{} may be a secret. It is taken over into {}, and the value is not shown here. Everybody who gets that file can read it.",
                in_line(line_of(&plan.old, &steps)),
                file.name()
            ));
        }
        for u in &unknown {
            plan.notes.push(format!(
                "A setting {}{} is unknown to this version of dictate and is not taken over. It still stands in config.toml.",
                u.place(),
                in_line(u.line)
            ));
        }
        if !set.has(File::Palette) && before.palette.enabled && before.palette.model != before.actions.model {
            plan.notes.push("Questions in the palette are answered by the model of the text actions from then on, no longer by the one of the palette.".into());
        }
        plan.notes.push("Comments of config.toml are not taken over. The file itself stays as it is, but no program reads it any more.".into());
        Ok(plan)
    }

    /// Whether there is nothing to write.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The names of the files and what each will hold, but for the path of the key file.
    pub fn files(&self) -> impl Iterator<Item = (&'static str, &str)> {
        self.files.iter().zip(&self.shown).map(|(p, shown)| (p.file.name(), shown.as_str()))
    }

    /// What a user should know, in whole sentences.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// Writes the files. If anything has changed since the plan was made, nothing is written.
    pub fn apply(&self) -> Result<Option<Applied>, String> {
        if Plan::new(&self.path)? != *self {
            return Err("The configuration was changed meanwhile, nothing is written. Look at the preview again".into());
        }
        ConfigSet::of(&self.path).apply_split(&self.old, &self.files)
    }
}

/// The whole configuration of `set` with `texts` in the place of some files.
fn read_all(set: &ConfigSet, texts: &[(Option<File>, &str)]) -> Result<Config, String> {
    let mut c = set.compose_over(Reader::Everything, texts)?;
    let doc = std::mem::take(&mut c.doc);
    // as for dictation: once the modes have a file of their own, a profile may name one that is gone
    let elsewhere = set.has(File::Ai);
    // no line: the text is not the one of the user
    Config::from_table(doc, &|_| elsewhere, &|_| None).map_err(|e| match e.downcast_ref::<crate::ConfigError>() {
        Some(c) => format!("{}: {e}", set.home_of(&c.field).display()),
        None => format!("{}: {e:#}", set.base().display()),
    })
}

fn as_text(t: &Table) -> Result<String, String> {
    toml::to_string_pretty(t).map_err(|_| "cannot write the settings as TOML".into())
}

fn in_line(line: Option<usize>) -> String {
    line.map(|n| format!(" (line {n})")).unwrap_or_default()
}

/// The file that the key at `path` of the old file moves to.
fn home(path: &[&str]) -> File {
    match path {
        ["features", "actions", ..] => File::Actions,
        ["actions", "terminal_classes", ..] => File::Dictate,
        [section, ..] => FILES.into_iter().find(|f| f.section() == Some(section)).unwrap_or(File::Dictate),
        [] => File::Dictate,
    }
}

impl Unknown {
    fn place(&self) -> String {
        if self.section.is_empty() {
            "at the top level".into()
        } else {
            format!("in [{}]", self.section)
        }
    }
}

/// Every setting that the old file may have, with an entry in each list of tables.
fn known_settings() -> Json {
    let mut all = Config::default().to_json();
    all["trailing_space"] = json!(true);
    all["ai"]["removed_modes"] = json!([]);
    all["profiles"] = json!([ProfileCfg::default()]);
    all["diagnose"]["ping_targets"] = json!([PingTargetEntry { name: String::new(), address: String::new() }]);
    all
}

/// Takes the settings out of `doc` that this version does not know.
fn take_unknown(doc: &mut Table, text: &str) -> Vec<Unknown> {
    fn walk(t: &mut Table, known: &Json, path: &mut Vec<String>, text: &str, out: &mut Vec<Unknown>) {
        let section = path.iter().map(|s| if s.parse::<usize>().is_ok() { "…" } else { s }).collect::<Vec<_>>().join(".");
        if names_are_free(&section) {
            return;
        }
        let names: Vec<String> = t.keys().cloned().collect();
        for name in names {
            path.push(name.clone());
            match (known.get(&name), t.get_mut(&name)) {
                (None, Some(_)) => {
                    let steps: Vec<&str> = path.iter().map(String::as_str).collect();
                    let is_section = |v: Value| v.is_table() || v.as_array().is_some_and(|a| a.iter().any(Value::is_table));
                    let protects = t.remove(&name).is_some_and(is_section) && section.is_empty()
                        || steps.len() > 1 && ["actions", "features", "history"].contains(&steps[0]);
                    out.push(Unknown { section: section.clone(), line: line_of(text, &steps), file: home(&steps), protects });
                }
                (Some(k @ Json::Object(_)), Some(Value::Table(t))) => walk(t, k, path, text, out),
                (Some(Json::Array(k)), Some(Value::Array(a))) if k.first().is_some_and(Json::is_object) => {
                    for (i, t) in a.iter_mut().enumerate().filter_map(|(i, v)| Some((i, v.as_table_mut()?))) {
                        path.push(i.to_string());
                        walk(t, &k[0], path, text, out);
                        path.pop();
                    }
                }
                _ => {}
            }
            path.pop();
        }
    }
    let mut out = vec![];
    walk(doc, &known_settings(), &mut vec![], text, &mut out);
    out
}

/// The models of the old file: the paths and what stands there.
fn models(doc: &Table) -> Vec<(Vec<String>, &str)> {
    let mut out = vec![];
    for section in FILES.iter().filter_map(|f| f.section()) {
        let Some(t) = doc.get(section).and_then(Value::as_table) else { continue };
        if let Some(m) = t.get("model").and_then(Value::as_str) {
            out.push((vec![section.into(), "model".into()], m));
        }
        for (mode, m) in t.get("mode_models").and_then(Value::as_table).filter(|_| section == "ai").into_iter().flatten() {
            out.extend(m.as_str().map(|m| (vec![section.into(), "mode_models".into(), mode.clone()], m)));
        }
    }
    out
}

/// Settings that work as they stand and may be a secret all the same, each with the file it goes to.
fn doubtful(doc: &Table) -> Vec<(Vec<String>, File)> {
    let mut out: Vec<Vec<String>> = models(doc).into_iter().filter(|(_, m)| looks_random(m)).map(|(path, _)| path).collect();
    if doc.get("palette").and_then(|p| p.get("web_search_url")).and_then(Value::as_str).is_some_and(has_token) {
        out.push(vec!["palette".into(), "web_search_url".into()]);
    }
    out.into_iter()
        .map(|path| {
            let file = home(&path.iter().map(String::as_str).collect::<Vec<_>>());
            (path, file)
        })
        .collect()
}

/// A long word of letters and digits, as keys without a known beginning are. A date in the name of a model is none.
fn looks_random(s: &str) -> bool {
    s.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w.len() >= 20 && w.bytes().any(|c| c.is_ascii_digit()) && w.bytes().any(|c| c.is_ascii_alphabetic()))
}

/// Whether an address has a parameter that is named like a secret, or a part that looks like one.
fn has_token(url: &str) -> bool {
    let name = |p: &str| {
        let name = p.split('=').next().unwrap_or_default().to_lowercase();
        ["key", "token", "secret", "pass", "pwd", "auth", "session", "sid", "sig", "credential", "jwt"].iter().any(|w| name.contains(w))
    };
    looks_random(url) || url.split(['?', '#']).skip(1).flat_map(|q| q.split(['&', ';'])).any(name)
}

/// The values in the table of `file` that the preview does not show.
fn hidden(table: &mut Table, file: File) -> Vec<&mut Value> {
    let mut out = vec![];
    for (name, v) in table.iter_mut() {
        match (file, name.as_str(), v) {
            (File::Ai, "api_key_file", v) if v.as_str() != Some("") => out.push(v),
            (File::Ai, "model", v) if v.as_str().is_some_and(looks_random) => out.push(v),
            (File::Ai, "mode_models", Value::Table(t)) => out.extend(t.iter_mut().map(|(_, v)| v).filter(|v| v.as_str().is_some_and(looks_random))),
            (File::Palette, "web_search_url", v) if v.as_str().is_some_and(has_token) => out.push(v),
            // a tool has its model in a section of its own
            (f, "ai", Value::Table(t)) if f != File::Ai => out.extend(t.get_mut("model").filter(|v| v.as_str().is_some_and(looks_random))),
            _ => {}
        }
    }
    out
}

/// Takes the models out that are API keys, for the files `new`, and returns where they stood.
fn drop_model_keys(doc: &mut Table, new: &[File]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = vec![];
    for section in new.iter().filter_map(|f| f.section()) {
        let Some(Value::Table(t)) = doc.get_mut(section) else { continue };
        if t.get("model").and_then(Value::as_str).is_some_and(is_key_model) {
            t.remove("model");
            out.push(vec![section.into(), "model".into()]);
        }
        if let Some(Value::Table(models)) = t.get_mut("mode_models").filter(|_| section == "ai") {
            models.retain(|mode, v| {
                let key = v.as_str().is_some_and(is_key_model);
                if key {
                    out.push(vec![section.into(), "mode_models".into(), mode.to_string()]);
                }
                !key
            });
        }
    }
    out
}

/// What keeps the files `new` from being written: an API key, or what may be one, in a place where only the user can say what
/// should stand there instead.
fn misplaced_keys(doc: &Table, text: &str, new: &[File]) -> Vec<String> {
    let mut out = vec![];
    let ai = doc.get("ai").filter(|_| new.contains(&File::Ai));
    let value = |key: &str| ai.and_then(|ai| ai.get(key)).and_then(Value::as_str).unwrap_or_default();
    if value("endpoint").contains(['?', '#']) {
        out.push(format!(
            "- ai.endpoint{}: what stands behind ? or # can be an API key. Choose the server in `dictate-text settings`, or take that part out of config.toml",
            in_line(line_of(text, &["ai", "endpoint"]))
        ));
    }
    if !is_key_path(value("api_key_file")) {
        out.push(format!(
            "- ai.api_key_file{}: must be the path of a file, not the key itself. Choose the file in `dictate-text settings`, or correct it in config.toml",
            in_line(line_of(text, &["ai", "api_key_file"]))
        ));
    }
    fn walk(v: &Value, path: &mut Vec<String>, found: &mut Vec<Vec<String>>) {
        match v {
            Value::String(s) if contains_key(s) => found.push(path.clone()),
            Value::Table(t) => {
                for (name, v) in t {
                    path.push(name.clone());
                    if contains_key(name) {
                        found.push(path.clone());
                    } else {
                        walk(v, path, found);
                    }
                    path.pop();
                }
            }
            Value::Array(a) => {
                for (i, v) in a.iter().enumerate() {
                    path.push(i.to_string());
                    walk(v, path, found);
                    path.pop();
                }
            }
            _ => {}
        }
    }
    let mut found = vec![];
    walk(&Value::Table(doc.clone()), &mut vec![], &mut found);
    for path in found {
        let steps: Vec<&str> = path.iter().map(String::as_str).collect();
        let named_above = matches!(steps[..], ["ai", "api_key_file"]) || matches!(steps[..], ["ai", "endpoint"]) && value("endpoint").contains(['?', '#']);
        if named_above || !new.contains(&home(&steps)) {
            continue;
        }
        // a name that the user has chosen is not repeated
        let shown = (1..steps.len()).find(|n| names_are_free(&steps[..*n].join("."))).map_or(&steps[..], |n| &steps[..n]);
        out.push(format!("- {}{}: looks like an API key. Take it out of config.toml", shown.join("."), in_line(line_of(text, &steps))));
    }
    out
}

#[cfg(test)]
mod tests;
