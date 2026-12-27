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

//! The configuration files of dictate as a set (phase 1, block 12): one file per program next to the old
//! `config.toml`, and `ai.toml`, which all tools share.
//!
//! **One rule for every key:** it comes from its new file if that file exists, otherwise from its section in the old
//! file ([`ConfigSet::compose`]). The result has the shape of the old file, so each program keeps its own types, checks
//! and messages, and a user who never migrates sees no difference. Nothing here creates a file on its own, and nothing
//! ever writes the old file. The one exception is a file that a program has written and that is gone ([`ConfigSet::lost`]): its old
//! section holds what the user has replaced, so it does not count any more. Without `ai.toml` there is no AI then, and a program
//! without its own file stops ([`ConfigSet::why_lost`]).
//!
//! Splitting the old file (`dictate config migrate`) is [`ConfigSet::apply_split`] and [`ConfigSet::undo_split`]: the order of
//! the steps, so that an interruption at any point changes no setting. What goes into the files is decided in `dictate-config`.
//!
//! This crate knows which file holds which key, not what a value means. It is a leaf, so dictation can read the shared
//! `ai.toml` without linking the provider client, and the tools share it without linking the configuration of dictation.
//!
//! Errors name the file and the key. They never quote a value.

mod split;
mod write;

pub use split::{Applied, Planned, Undone, MANIFEST_NAME};
pub use write::{Lock, OldLock, Snapshot, LOCK_WAIT};

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use toml::{Table, Value};

/// Version of the new files, the key `schema_version` that each of them carries.
pub const SCHEMA_VERSION: i64 = 2;
const SCHEMA_KEY: &str = "schema_version";

/// The old file with every section. Its path also names the set: `--config` and the field `config` of the requests.
pub const OLD_NAME: &str = "config.toml";

/// The answer to a test (`ai_test`) while nothing uses AI ([`ConfigSet::ai_users`]), wherever it is refused
pub const AI_OFF: &str = "AI is off, so nothing was sent. Turn on AI for dictation, the text actions or the diagnosis first.";

/// A file of the new layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum File {
    /// Dictation
    Dictate,
    /// Provider, endpoint, path of the key file, default model and modes, shared by the tools
    Ai,
    /// `dictate-text`: only the model override
    Text,
    Actions,
    Palette,
    Diagnose,
}

impl File {
    pub const ALL: [File; 6] = [File::Dictate, File::Ai, File::Text, File::Actions, File::Palette, File::Diagnose];

    pub fn name(self) -> &'static str {
        match self {
            File::Dictate => "dictate.toml",
            File::Ai => "ai.toml",
            File::Text => "text.toml",
            File::Actions => "actions.toml",
            File::Palette => "palette.toml",
            File::Diagnose => "diagnose.toml",
        }
    }

    /// The section of the old file that this file replaces. `None`: dictation (everything else) and `text.toml` (nothing).
    pub fn section(self) -> Option<&'static str> {
        match self {
            File::Ai => Some("ai"),
            File::Actions => Some("actions"),
            File::Palette => Some("palette"),
            File::Diagnose => Some("diagnose"),
            File::Dictate | File::Text => None,
        }
    }
}

/// The files with a section in the old file.
pub const SECTIONS: [File; 4] = [File::Ai, File::Actions, File::Palette, File::Diagnose];

/// Who reads the set. A program reads only the files it needs, so a mistake in another program's file does not stop it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// `dictate.toml`, and `ai.toml` for the mode names, the default mode and the timeout. The file of a tool is not read:
    /// its section is then missing in the result.
    Dictation,
    Text,
    /// Also the language and the terminals of dictation, and whether the palette is on
    Actions,
    /// Also whether the diagnosis is on
    Palette,
    Diagnose,
    /// All settings, to compare them before and after the old file is split. A file whose first write was interrupted
    /// ([`ConfigSet::unfinished`]) is not lost for it: its old section still holds.
    Everything,
}

impl Reader {
    fn reads(self) -> &'static [File] {
        match self {
            Reader::Dictation => &[File::Dictate, File::Ai],
            Reader::Text => &[File::Ai, File::Text],
            Reader::Actions => &[File::Dictate, File::Ai, File::Actions, File::Palette],
            Reader::Palette => &[File::Ai, File::Palette, File::Diagnose],
            Reader::Diagnose => &[File::Ai, File::Diagnose],
            Reader::Everything => &[File::Dictate, File::Ai, File::Actions, File::Palette, File::Diagnose],
        }
    }

    /// The files whose absence sends this reader to the old file.
    fn falls_back(self) -> &'static [File] {
        match self {
            Reader::Dictation => &[File::Dictate, File::Ai, File::Actions, File::Palette, File::Diagnose],
            Reader::Text => &[File::Ai],
            other => other.reads(),
        }
    }

    /// The files without which this reader stops once they are lost. Without the others it goes on. The text actions need the list
    /// of terminals in `dictate.toml`: a text that replaces a selection there would run as a command.
    fn needs(self) -> &'static [File] {
        match self {
            Reader::Dictation => &[File::Dictate],
            Reader::Actions => &[File::Actions, File::Dictate],
            Reader::Palette => &[File::Palette],
            Reader::Diagnose => &[File::Diagnose],
            Reader::Text => &[],
            Reader::Everything => self.reads(),
        }
    }
}

/// The set as one document in the shape of the old file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Composed {
    pub doc: Table,
    /// `[ai] model` of `text.toml`; empty = no override (only for [`Reader::Text`])
    pub text_model: String,
    /// Why there is no AI: `ai.toml` is lost ([`ConfigSet::lost`]) or dictation could not read it.
    /// [`Composed::doc`] has no section `[ai]` then.
    pub ai_off: Option<String>,
    present: Vec<File>,
    gone: Vec<File>,
    texts: Texts,
}

/// The files as they were read (`None`: the old one), for [`Composed::line_of`]. They hold what the document leaves out,
/// comments and broken values, so they are never printed; two sets are equal when their documents are.
#[derive(Clone, Default)]
struct Texts(Vec<(Option<File>, String)>);

impl std::fmt::Debug for Texts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "({} files)", self.0.len())
    }
}

impl PartialEq for Texts {
    fn eq(&self, _: &Texts) -> bool {
        true
    }
}

impl Composed {
    /// Whether the keys of `file` come from that file (`false`: from the old one).
    pub fn has(&self, file: File) -> bool {
        self.present.contains(&file)
    }

    /// Whether `file` was lost when this was read ([`ConfigSet::lost`]). [`Composed::doc`] holds nothing of its old section.
    pub fn lost(&self, file: File) -> bool {
        self.gone.contains(&file)
    }

    /// The line of the key at `path` of [`Composed::doc`] (an entry of a list by its number) in the file it comes from.
    pub fn line_of(&self, path: &[&str]) -> Option<usize> {
        let (file, there) = place(path, &|f| self.has(f));
        let (_, text) = self.texts.0.iter().find(|(f, _)| *f == file)?;
        line_of(text, &there)
    }
}

/// Where the key at `path` of the old shape stands when the files `has` exist: the file (`None`: the old one) and its path
/// there. The counterpart of [`to_old_shape`].
fn place<'a>(path: &[&'a str], has: &dyn Fn(File) -> bool) -> (Option<File>, Vec<&'a str>) {
    let old = |file: Option<File>| (file, path.to_vec());
    let dictation = has(File::Dictate).then_some(File::Dictate);
    match path {
        ["features", "actions"] if has(File::Actions) => (Some(File::Actions), vec!["enabled"]),
        ["features", "actions"] => old(None),
        // its own home, whatever its place in the old shape
        ["actions", rest @ ..] if rest.first() == Some(&"terminal_classes") => match dictation {
            Some(f) => (Some(f), ["typing"].into_iter().chain(rest.iter().copied()).collect()),
            None => old(None),
        },
        [section, rest @ ..] => match SECTIONS.into_iter().find(|f| f.section() == Some(section)) {
            Some(f) if !has(f) => old(None),
            Some(f) if f != File::Ai && rest == ["model"] => (Some(f), vec!["ai", "model"]),
            Some(f) => (Some(f), rest.to_vec()),
            None => old(dictation),
        },
        [] => old(dictation),
    }
}

/// The line of the key at `path` (an entry of a list by its number) in the TOML file `text`.
pub fn line_of(text: &str, path: &[&str]) -> Option<usize> {
    use toml::de::{DeTable, DeValue};
    let doc = DeTable::parse(text).ok()?;
    let (first, rest) = path.split_first()?;
    let entry = |t: &DeTable, key: &str| t.iter().find(|(k, _)| k.get_ref().as_ref() == key).map(|(k, _)| k.span().start);
    let mut start = entry(doc.get_ref(), first)?;
    let mut value = doc.get_ref().get(*first)?;
    for step in rest {
        (start, value) = match value.get_ref() {
            DeValue::Table(t) => (entry(t, step)?, t.get(*step)?),
            DeValue::Array(a) => {
                let v = a.get(step.parse::<usize>().ok()?)?;
                (v.span().start, v)
            }
            _ => return None,
        };
    }
    line_at(text, start)
}

/// The number of the line that holds the byte `at`.
fn line_at(text: &str, at: usize) -> Option<usize> {
    text.get(..at).map(|before| before.matches('\n').count() + 1)
}

/// Where the configuration of one installation is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigSet {
    base: PathBuf,
}

impl ConfigSet {
    /// The set that `path` names. New files are looked for next to a file named [`OLD_NAME`]; a file of any other name
    /// (`--config FILE`) stands alone and holds every section, as before.
    pub fn of(path: &Path) -> ConfigSet {
        ConfigSet { base: path.to_path_buf() }
    }

    /// The old file, which names the set. It may be missing.
    pub fn base(&self) -> &Path {
        &self.base
    }

    /// Whether there may be work for the split preview. The plan itself checks the contents.
    pub fn can_split(&self) -> bool {
        self.path(File::Dictate).is_some() && self.base().exists() && SECTIONS.into_iter().chain([File::Dictate]).any(|f| !self.has(f))
    }

    fn split(&self) -> bool {
        self.base.file_name().is_some_and(|n| n == OLD_NAME)
    }

    /// The path of a new file; `None` when the configuration is a single file.
    pub fn path(&self, file: File) -> Option<PathBuf> {
        self.split().then(|| self.base.with_file_name(file.name()))
    }

    /// Whether the new file is there. A link counts, also a dangling one: reading it then fails instead of falling back
    /// to the old file unnoticed.
    pub fn has(&self, file: File) -> bool {
        self.path(file).is_some_and(|p| std::fs::symlink_metadata(p).is_ok())
    }

    /// The file that holds the settings of dictation.
    pub fn dictation_file(&self) -> PathBuf {
        self.path(File::Dictate).filter(|_| self.has(File::Dictate)).unwrap_or_else(|| self.base.clone())
    }

    /// The file that holds the key `field` (`actions.timeout_ms`), for messages. What follows a colon does not count.
    pub fn home_of(&self, field: &str) -> PathBuf {
        let field = field.split(':').next().unwrap_or_default();
        let path: Vec<&str> = field.split(['.', '[']).collect();
        let (file, _) = place(&path, &|f| self.has(f));
        file.and_then(|f| self.path(f)).unwrap_or_else(|| self.base.clone())
    }

    /// The text of a new file, `None` if it is missing.
    pub fn read(&self, file: File) -> Result<Option<String>, String> {
        match self.path(file) {
            Some(p) if self.has(file) => std::fs::read_to_string(&p).map(Some).map_err(|e| format!("reading {}: {e}", p.display())),
            _ => Ok(None),
        }
    }

    /// The old file as a table and its text, or `text` in its place.
    fn read_old(&self, text: Option<&str>) -> Result<(Table, String), String> {
        let text = match text.map_or_else(|| std::fs::read_to_string(&self.base), |t| Ok(t.to_string())) {
            Ok(t) => t,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok((Table::new(), String::new())),
            Err(e) => return Err(format!("reading {}: {e}", self.base.display())),
        };
        let doc = parse(&text).map_err(|e| self.at(&self.base, &e))?;
        let named_directly = File::ALL.iter().any(|f| self.base.file_name().is_some_and(|n| n == f.name()));
        if named_directly && doc.contains_key(SCHEMA_KEY) {
            let e = format!("{SCHEMA_KEY}: this is a file of the new layout; name the {OLD_NAME} of its folder instead (the file itself may be missing)");
            return Err(self.at(&self.base, &e));
        }
        Ok((doc, text))
    }

    fn at(&self, path: &Path, e: &str) -> String {
        format!("{}: {e}", path.display())
    }

    /// What is switched on and uses AI: dictation, the text actions, the diagnosis. The palette is on from the start and asks a
    /// model only on request, so its switch says nothing about AI: it counts only for a request of its own window (`own`).
    /// What cannot be read or was lost counts as off. Nothing in the list: AI is off, and a test sends nothing
    /// ([`AI_OFF`]).
    pub fn ai_users(&self, own: Option<File>) -> Vec<&'static str> {
        let on = |reader, file, section: &str, key: &str, default: bool| {
            let Ok(c) = self.compose(reader) else { return false };
            !c.lost(file) && c.doc.get(section).and_then(|s| s.get(key)).map_or(default, |v| v.as_bool() == Some(true))
        };
        let users = [
            ("dictation", on(Reader::Dictation, File::Dictate, "features", "ai", false)),
            ("the text actions", on(Reader::Actions, File::Actions, "features", "actions", false)),
            ("the diagnosis", on(Reader::Diagnose, File::Diagnose, "diagnose", "enabled", false)),
            ("the command palette", own == Some(File::Palette) && on(Reader::Palette, File::Palette, "palette", "enabled", true)),
        ];
        users.into_iter().filter(|(_, on)| *on).map(|(name, _)| name).collect()
    }

    /// The set as `reader` sees it.
    pub fn compose(&self, reader: Reader) -> Result<Composed, String> {
        self.compose_with(reader, None)
    }

    /// [`ConfigSet::compose`] with `text` in the place of the content of one file (`None`: the old one), to check it before
    /// it is written.
    pub fn compose_with(&self, reader: Reader, replaced: Option<(Option<File>, &str)>) -> Result<Composed, String> {
        self.compose_over(reader, replaced.as_slice())
    }

    /// [`ConfigSet::compose_with`] for several files at once.
    pub fn compose_over(&self, reader: Reader, replaced: &[(Option<File>, &str)]) -> Result<Composed, String> {
        self.compose_inner(reader, replaced, false)
    }

    /// Only a local dictation load may continue without a readable AI file. In particular, keep the checks
    /// for migration and for provider requests (`ai_users`) strict.
    pub fn for_dictation(&self, replacement: Option<(Option<File>, &str)>) -> Result<Composed, String> {
        self.compose_inner(Reader::Dictation, replacement.as_slice(), true)
    }

    fn compose_inner(&self, reader: Reader, replaced: &[(Option<File>, &str)], local_fallback: bool) -> Result<Composed, String> {
        let text_of = |f: Option<File>| replaced.iter().find(|(r, _)| *r == f).map(|(_, text)| *text);
        let present: Vec<File> = File::ALL.into_iter().filter(|f| self.has(*f) || text_of(Some(*f)).is_some()).collect();
        let has = |f: File| present.contains(&f);
        let texts = std::cell::RefCell::new(Vec::new());
        let new = |f: File| -> Result<Option<Table>, String> {
            if !has(f) || !reader.reads().contains(&f) {
                return Ok(None);
            }
            let text = match text_of(Some(f)) {
                Some(text) => text.to_string(),
                None => self.read(f)?.unwrap_or_default(),
            };
            let path = self.path(f).unwrap_or_default();
            let table = parse(&text).and_then(|t| to_old_shape(f, t)).map_err(|e| self.at(&path, &e))?;
            texts.borrow_mut().push((Some(f), text));
            Ok(Some(table))
        };
        let mut old = Table::new();
        if !reader.falls_back().iter().all(|f| has(*f)) {
            let (table, text) = self.read_old(text_of(None))?;
            old = table;
            texts.borrow_mut().push((None, text));
        }
        // written once and gone: the old section holds what the user has replaced, maybe a cloud provider or a weaker safeguard
        // (not `lost`, which looks for the file again: it may be back by now, but this reading goes without it)
        let is_gone = |f: File| !has(f) && self.was_written(f) && !(reader == Reader::Everything && self.unfinished(f));
        if let Some(f) = reader.needs().iter().find(|f| is_gone(**f)) {
            return Err(self.why_lost(*f));
        }
        let gone: Vec<File> = SECTIONS.into_iter().filter(|f| is_gone(*f)).collect();
        for f in &gone {
            match (f, old.get_mut("actions")) {
                (File::Actions, Some(Value::Table(t))) => t.retain(|k, _| k == "terminal_classes"),
                (File::Actions, _) => {}
                (f, _) => drop(f.section().and_then(|s| old.remove(s))),
            }
        }
        if gone.contains(&File::Actions) {
            take_in(&mut old, "features", "actions");
        }
        let ai_off = gone.contains(&File::Ai).then(|| self.why_lost(File::Ai));
        let mut out = Composed { present: present.clone(), gone, ai_off, ..Composed::default() };
        if present.is_empty() {
            (out.doc, out.texts) = (old, Texts(texts.take()));
            return Ok(out);
        }

        let old_switch = take_in(&mut old, "features", "actions");
        let mut sections: Vec<(File, Option<Value>)> = SECTIONS.into_iter().map(|f| (f, f.section().and_then(|s| old.remove(s)))).collect();
        let mut terminals = sections.iter_mut().find(|(f, _)| *f == File::Actions).and_then(|(_, v)| v.as_mut()?.as_table_mut()?.remove("terminal_classes"));
        let mut switch = old_switch.filter(|_| !has(File::Actions));
        let mut doc = if has(File::Dictate) { Table::new() } else { old };
        if let Some(mut t) = new(File::Dictate)? {
            terminals = take_in(&mut t, "typing", "terminal_classes");
            doc = t;
        } else if has(File::Dictate) {
            terminals = None;
        }
        for (f, v) in &mut sections {
            if has(*f) {
                let section = match new(*f) {
                    Err(_) if local_fallback && *f == File::Ai => {
                        // Never substitute the old provider. Tools and migration still require a valid file.
                        out.ai_off = Some("AI is off because ai.toml could not be read. Check the file".into());
                        None
                    }
                    other => other?,
                };
                *v = section.map(|mut t| {
                    if *f == File::Actions {
                        switch = t.remove("enabled");
                    }
                    Value::Table(t)
                });
            }
        }
        for (f, v) in sections {
            if let (Some(section), Some(v)) = (f.section(), v) {
                doc.insert(section.into(), v);
            }
        }
        put_in(&mut doc, "features", "actions", switch);
        put_in(&mut doc, "actions", "terminal_classes", terminals);
        if let Some(t) = new(File::Text)? {
            out.text_model = t.get("model").and_then(Value::as_str).unwrap_or_default().to_string();
        }
        (out.doc, out.texts) = (doc, Texts(texts.take()));
        Ok(out)
    }

    /// The values that `file` would start with: its keys in the old file, in the new shape. Comments stay in the old file. A
    /// lost file starts empty: its old section is what the user had replaced.
    pub fn seed(&self, file: File) -> Result<Table, String> {
        if file != File::Text && self.lost(file) && !self.unfinished(file) {
            return self.seed_from(file, Table::new());
        }
        self.seed_from(file, self.read_old(None)?.0)
    }

    /// [`ConfigSet::seed`] from `old`, the document of the old file.
    pub fn seed_from(&self, file: File, mut old: Table) -> Result<Table, String> {
        let mut out = Table::new();
        out.insert(SCHEMA_KEY.into(), Value::Integer(SCHEMA_VERSION));
        let switch = take_in(&mut old, "features", "actions");
        if file == File::Dictate {
            let terminals = take_in(&mut old, "actions", "terminal_classes");
            put_in(&mut old, "typing", "terminal_classes", terminals);
            old.retain(|k, _| !SECTIONS.iter().any(|f| f.section() == Some(k)));
            out.extend(old);
            return Ok(out);
        }
        let mut t = match file.section().and_then(|s| old.remove(s)) {
            None => Table::new(),
            Some(Value::Table(t)) => t,
            Some(_) => return Err(self.at(&self.base, &format!("{}: must be a table", file.section().unwrap_or_default()))),
        };
        if file != File::Ai {
            if file == File::Actions {
                t.remove("terminal_classes");
            }
            let model = t.remove("model");
            put_in(&mut t, "ai", "model", model);
        }
        if let (File::Actions, Some(on)) = (file, switch) {
            out.insert("enabled".into(), on);
        }
        out.extend(t);
        Ok(out)
    }
}

/// `message()` instead of `Display`: the latter quotes the line of the file. The number of the line is enough to find it.
pub fn parse(text: &str) -> Result<Table, String> {
    toml::from_str(text).map_err(|e: toml::de::Error| {
        let line = e.span().and_then(|s| line_at(text, s.start)).map(|n| format!("line {n}: "));
        format!("not a valid TOML file ({}{})", line.unwrap_or_default(), e.message().trim())
    })
}

/// Removes `table.key`; `None` when there is no such table or key.
fn take_in(doc: &mut Table, table: &str, key: &str) -> Option<Value> {
    doc.get_mut(table)?.as_table_mut()?.remove(key)
}

/// Sets `table.key` when there is a value. Something else than a table under that name stays for the reader to refuse.
fn put_in(doc: &mut Table, table: &str, key: &str, v: Option<Value>) {
    let Some(v) = v else { return };
    if let Value::Table(t) = doc.entry(table).or_insert_with(|| Value::Table(Table::new())) {
        t.insert(key.into(), v);
    }
}

/// A new file in the shape of its section of the old file. A key that has its home in another file is an error, so no key
/// ever has two homes; the readers refuse other unknown keys.
fn to_old_shape(file: File, mut t: Table) -> Result<Table, String> {
    match t.remove(SCHEMA_KEY) {
        Some(Value::Integer(SCHEMA_VERSION)) => {}
        Some(Value::Integer(n)) if n > SCHEMA_VERSION => return Err(format!("{SCHEMA_KEY}: written by a newer version of dictate")),
        _ => return Err(format!("{SCHEMA_KEY}: must be {SCHEMA_VERSION}")),
    }
    let elsewhere = |key: &str, home: File, as_key: &str| Err(format!("{key}: belongs in {} ({as_key})", home.name()));
    match file {
        File::Ai => return Ok(t),
        File::Dictate => {
            for f in SECTIONS {
                if let Some(s) = f.section().filter(|s| t.contains_key(*s)) {
                    return elsewhere(s, f, "at the top level");
                }
            }
            if t.get("features").and_then(|f| f.get("actions")).is_some() {
                return elsewhere("features.actions", File::Actions, "enabled");
            }
            return Ok(t);
        }
        File::Text | File::Actions | File::Palette | File::Diagnose => {}
    }
    if t.contains_key("model") {
        return Err("model: the model of this program is the key model of its section [ai]".into());
    }
    if file == File::Actions && t.contains_key("terminal_classes") {
        return elsewhere("terminal_classes", File::Dictate, "typing.terminal_classes");
    }
    if let Some(ai) = t.remove("ai") {
        let Value::Table(mut ai) = ai else { return Err("ai: must be a table".into()) };
        match ai.remove("model") {
            None => {}
            Some(m @ Value::String(_)) => {
                t.insert("model".into(), m);
            }
            Some(_) => return Err("ai.model: a value of the wrong type".into()),
        }
        if !ai.is_empty() {
            return Err(format!("ai: only model can be set here, everything else belongs in {}", File::Ai.name()));
        }
    }
    if file == File::Text && t.keys().any(|k| k != "model") {
        return Err("only the section [ai] with the key model can be set here".into());
    }
    Ok(t)
}

#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;
#[cfg(test)]
mod tests;
