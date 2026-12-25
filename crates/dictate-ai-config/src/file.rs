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

//! The section `[ai]` as it stands in the configuration file, and its checks: one place for the daemon's configuration
//! (`dictate-config`, `Config::from_toml` and `Config::validate`) and for `dictate-text`, which reads the same section
//! read-only (phase 1, block 8). Moved unchanged from `dictate-config`; field paths and messages are the same.

use crate::actions::ACTION_PROMPTS;
use crate::cfg::{builtin_mode, is_superseded_mode_prompt, AiCfg, BUILTIN_MODES};
use crate::preset::ai_preset;
use crate::prompts::FORMALITY;
use serde_json::{Map, Value};
use std::fmt;

/// A check that failed: the field path (`ai.timeout_ms`) and the message. Same form as `ConfigError` of `dictate-config`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    pub field: String,
    pub msg: String,
}

impl fmt::Display for FieldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.field.is_empty() {
            write!(f, "{}", self.msg)
        } else {
            write!(f, "{}: {}", self.field, self.msg)
        }
    }
}

impl std::error::Error for FieldError {}

/// `name` as a message may show it. The name of a mode is free text from the file, so an API key pasted in the wrong place can
/// stand there. Shown are only names of letters, digits, spaces, `_` and `-` without a word as long as a key. An unknown
/// setting is never named ([`unknown_key`]); of the known ones, one is long.
pub fn shown_name(name: &str) -> &str {
    let plain = name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '));
    if name == "keyboard_only_app_ids" || plain && name.split(' ').all(|w| w.chars().count() < 20) {
        name
    } else {
        "(name not shown)"
    }
}

/// The mode `name` out of `names` as a field may name it: [`shown_name`], and for a name that is not shown its place in the
/// alphabetical order, so that the settings window finds the field the error belongs to.
pub fn shown_mode<'a>(name: &str, names: impl IntoIterator<Item = &'a str>) -> String {
    if shown_name(name) == name {
        return name.into();
    }
    let before = names.into_iter().filter(|n| *n < name).count();
    format!("(name not shown, no. {} in alphabetical order)", before + 1)
}

/// Whether the user chooses the names of the entries in the table at `path`. A message shows such a name only if it is that of
/// a mode or of a built-in action ([`refused`]): any other may be a personal word or a key.
pub fn names_are_free(path: &str) -> bool {
    matches!(path, "ai.modes" | "ai.mode_models" | "actions.prompts" | "vocabulary.replacements")
}

/// The name of an entry in a table with free names ([`names_are_free`]), if a message may show it.
fn shown_entry<'a>(table: &str, name: &'a str) -> Option<&'a str> {
    match table {
        "ai.modes" | "ai.mode_models" => Some(name).filter(|n| shown_name(n) == *n),
        "actions.prompts" => Some(name).filter(|n| ACTION_PROMPTS.iter().any(|(action, _)| action == n)),
        _ => None,
    }
}

/// A step on the way to a key of the configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step<'a> {
    /// The entry of a list, from 0
    Index(usize),
    Name(&'a str),
    Unknown,
}

/// The line of the key at a path (an entry of a list by its number) in the file that was read; `None` without a file, as for
/// the settings of a request.
pub type LineOf<'a> = &'a dyn Fn(&[&str]) -> Option<usize>;

/// The path of a field for a message (`profiles[0].name`), every name in it as [`shown_name`] gives it.
fn shown_path(path: &[Step]) -> String {
    let mut out = String::new();
    for step in path {
        let name = match step {
            Step::Index(i) => {
                out.push_str(&format!("[{i}]"));
                continue;
            }
            Step::Name(name) => shown_name(name),
            Step::Unknown => "?",
        };
        out.push_str(if out.is_empty() { "" } else { "." });
        out.push_str(name);
    }
    out
}

/// The table and the way to its entry, if `path` leads into an entry whose name no message shows.
fn hidden_entry<'a>(path: &[Step<'a>]) -> Option<(String, [&'a str; 3])> {
    let [Step::Name(section), Step::Name(table), Step::Name(name), ..] = *path else { return None };
    let shown = format!("{section}.{table}");
    (names_are_free(&shown) && shown_entry(&shown, name).is_none()).then_some((shown, [section, table, name]))
}

/// The error for a value that serde refused at `path` with the message `msg`. It names the field, for an unknown setting its
/// section and its line, and nothing that stands in the file.
pub fn refused(path: &[Step], msg: &str, line_of: LineOf) -> FieldError {
    let Some((name, known)) = msg.strip_prefix("unknown field `").and_then(split_unknown) else {
        return match hidden_entry(path) {
            Some((table, names)) => {
                let entry = line_of(&names).map_or_else(|| "an entry".into(), |n| format!("the entry in line {n}"));
                FieldError { field: table, msg: format!("{entry}: {}", serde_message(msg)) }
            }
            None => FieldError { field: shown_path(path), msg: serde_message(msg) },
        };
    };
    // the path ends with the unknown name
    let section = match path.split_last() {
        Some((Step::Name(last), section)) if *last == name => section,
        _ => path,
    };
    let steps: Vec<String> = section
        .iter()
        .map(|s| match s {
            Step::Index(i) => i.to_string(),
            Step::Name(n) => n.to_string(),
            Step::Unknown => String::new(),
        })
        .chain([name.to_string()])
        .collect();
    let line = line_of(&steps.iter().map(String::as_str).collect::<Vec<_>>());
    FieldError { field: shown_path(section), msg: unknown_key("setting", name, &known, line) }
}

/// The name and the known names in the rest of serde's message "unknown field `name`, expected one of `a`, `b`". What serde
/// expected comes last and is its own text; the name before it may contain anything.
fn split_unknown(rest: &str) -> Option<(&str, Vec<&str>)> {
    let i = ["`, expected ", "`, there are no "].iter().filter_map(|sep| rest.rfind(sep)).max()?;
    Some((&rest[..i], rest[i + 1..].split('`').skip(1).step_by(2).collect()))
}

/// The message for a name that is none of the `known` ones, such as a mistyped setting: the line, and the name that was
/// probably meant. The name itself is not repeated: it comes from the file and may be anything, also an API key.
pub fn unknown_key(what: &str, name: &str, known: &[&str], line: Option<usize>) -> String {
    let line = line.map(|n| format!(" (line {n})")).unwrap_or_default();
    let list = || known.iter().map(|k| format!("`{k}`")).collect::<Vec<_>>().join(", ");
    match similar(name, known) {
        Some(meant) => format!("unknown {what}{line}, did you mean `{meant}`?"),
        None if known.is_empty() => format!("unknown {what}{line}"),
        None => format!("unknown {what}{line}, expected one of {}", list()),
    }
}

/// The one of `known` that `name` probably means: at most every third character differs, or it is the beginning of the name.
fn similar<'a>(name: &str, known: &[&'a str]) -> Option<&'a str> {
    let name: Vec<char> = name.to_lowercase().replace(['-', ' '], "_").chars().collect();
    if name.len() > 40 {
        return None;
    }
    let near = known.iter().filter_map(|k| {
        let to: Vec<char> = k.chars().collect();
        let (d, limit) = (distance(&name, &to), name.len().max(to.len()) / 3);
        (d <= limit || name.len() >= 4 && to.starts_with(&name)).then_some(((d, name.len().abs_diff(to.len())), *k))
    });
    near.min_by_key(|(d, _)| *d).map(|(_, k)| k)
}

/// How many characters are to be added, removed, replaced or swapped with their neighbour to get from `a` to `b`.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut rows: Vec<Vec<usize>> = vec![(0..=b.len()).collect()];
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let replaced = rows[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]);
            let mut d = replaced.min(rows[i - 1][j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d = d.min(rows[i - 2][j - 2] + 1);
            }
            row.push(d);
        }
        rows.push(row);
    }
    rows[a.len()][b.len()]
}

/// The message of serde for a configuration without the value it quotes: `invalid type: string, expected u64` instead of
/// `invalid type: string "...", expected u64`.
fn serde_message(msg: &str) -> String {
    for kind in ["invalid type: ", "invalid value: "] {
        if let Some((found, expected)) = msg.strip_prefix(kind).and_then(|rest| rest.rsplit_once(", expected ")) {
            let found = found.split(['"', '`']).next().unwrap_or_default().trim();
            return format!("{kind}{found}, expected {expected}");
        }
    }
    // fixed texts: a key that is missing, and the message of `overlay.transparency`
    if msg.starts_with("missing field `") || msg == "must be true or false" {
        return msg.into();
    }
    "a value of the wrong type".into()
}

fn err<T>(field: impl Into<String>, msg: impl Into<String>) -> Result<T, FieldError> {
    Err(FieldError { field: field.into(), msg: msg.into() })
}

/// File form of the modes to the full list, on the section `ai` (a JSON object after TOML): `[ai.modes]` adds to or
/// changes [`BUILTIN_MODES`], `ai.removed_modes` removes built-in modes, and an entry that froze a replaced built-in
/// prompt word for word ([`is_superseded_mode_prompt`]) is no change. Afterwards `modes` holds every mode in effect and
/// `removed_modes` is gone.
pub fn expand_modes(ai: &mut Map<String, Value>) -> Result<(), FieldError> {
    let removed: Vec<String> = match ai.remove("removed_modes") {
        None => Vec::new(),
        Some(Value::Array(a)) => {
            let mut names = Vec::new();
            for (i, x) in a.into_iter().enumerate() {
                let Value::String(name) = x else { return err(format!("ai.removed_modes[{i}]"), "must be the name of a built-in mode") };
                if builtin_mode(&name).is_none() {
                    let known: Vec<&str> = BUILTIN_MODES.iter().map(|(n, _)| *n).collect();
                    return err(format!("ai.removed_modes[{i}]"), format!("is not a built-in mode (built-in: {})", known.join(", ")));
                }
                names.push(name);
            }
            names
        }
        Some(_) => return err("ai.removed_modes", "must be a list of built-in mode names"),
    };
    let overrides = match ai.remove("modes") {
        None => Map::new(),
        // an entry that froze a replaced built-in prompt word for word is no change: the current built-in applies
        Some(Value::Object(mut m)) => {
            m.retain(|name, text| !text.as_str().is_some_and(|t| is_superseded_mode_prompt(name, t)));
            m
        }
        Some(other) => {
            ai.insert("modes".into(), other);
            return Ok(());
        }
    };
    if let Some((i, name)) = removed.iter().enumerate().find(|(_, n)| overrides.contains_key(*n)) {
        return err(format!("ai.removed_modes[{i}]"), format!("\"{name}\" is also set in [ai.modes]; keep only one of the two"));
    }
    let mut modes: Map<String, Value> =
        BUILTIN_MODES.iter().filter(|(n, _)| !removed.iter().any(|r| r == n)).map(|(n, p)| (n.to_string(), Value::String(p.to_string()))).collect();
    modes.extend(overrides);
    ai.insert("modes".into(), Value::Object(modes));
    Ok(())
}

impl AiCfg {
    /// The field of the model of the mode `name` in an error (`ai.mode_models.clean`).
    pub fn mode_model_field(&self, name: &str) -> String {
        format!("ai.mode_models.{}", shown_mode(name, self.mode_models.keys().map(String::as_str)))
    }

    /// Ranges and references inside the section, in the order `Config::validate` checks them; the error names the field.
    /// References from other sections (`profiles[i].ai_mode`, the models of the tools) stay with the configuration.
    pub fn check(&self) -> Result<(), FieldError> {
        fn one_of(field: &str, v: &str, allowed: &[&str]) -> Result<(), FieldError> {
            if !allowed.contains(&v) {
                return err(field, format!("must be one of {}", allowed.join(", ")));
            }
            Ok(())
        }
        one_of("ai.provider", &self.provider, &["ollama", "openai", "anthropic"])?;
        if !self.preset.is_empty() && ai_preset(&self.preset).is_none() {
            return err("ai.preset", "unknown preset");
        }
        // Leer ist erlaubt (Preset-Basis bzw. Standard des Protokolls); gesetzt muss es eine saubere URL sein
        let http_url = self.endpoint.starts_with("http://") || self.endpoint.starts_with("https://");
        if !self.endpoint.trim().is_empty() && !http_url {
            return err("ai.endpoint", "must start with http:// or https://");
        }
        if let Err(m) = self.check_endpoint() {
            return err("ai.endpoint", m);
        }
        let (lo, hi) = crate::limits::AI_TIMEOUT_MS;
        if self.timeout_ms < lo || self.timeout_ms > hi {
            return err("ai.timeout_ms", format!("must be between {lo} and {hi}, got {}", self.timeout_ms));
        }
        for (name, text) in &self.modes {
            if name.trim().is_empty() {
                return err("ai.modes", "a mode needs a non-empty name");
            }
            if text.trim().is_empty() {
                return err(format!("ai.modes.{}", shown_mode(name, self.modes.keys().map(String::as_str))), "must not be empty");
            }
        }
        if !self.default_mode.is_empty() && !self.modes.contains_key(&self.default_mode) {
            return err("ai.default_mode", "unknown mode (see [ai.modes])");
        }
        one_of("ai.formality", &self.formality, &FORMALITY)?;
        for (name, model) in &self.mode_models {
            if !self.modes.contains_key(name) {
                return err("ai.mode_models", format!("unknown mode \"{}\" (see [ai.modes])", shown_name(name)));
            }
            if model.trim().is_empty() {
                return err(self.mode_model_field(name), "must not be empty (remove the entry to use ai.model)");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The message for `msg` at `[section]`, which stands in line 7.
    fn message(msg: &str) -> String {
        refused(&[Step::Name("section")], msg, &|path| (path[0] == "section").then_some(7)).to_string()
    }

    #[test]
    fn a_message_of_serde_keeps_what_was_expected_and_drops_the_value() {
        for (msg, shown) in [
            ("invalid type: string \"sk-1\", expected u64", "section: invalid type: string, expected u64"),
            ("invalid type: string \"a, expected `b`\", expected u64", "section: invalid type: string, expected u64"),
            ("invalid value: integer `-5`, expected u8", "section: invalid value: integer, expected u8"),
            ("invalid type: map, expected a string", "section: invalid type: map, expected a string"),
            ("missing field `name`", "section: missing field `name`"),
            ("must be true or false", "section: must be true or false"),
            ("something about sk-1", "section: a value of the wrong type"),
        ] {
            assert_eq!(message(msg), shown, "{msg}");
        }
    }

    #[test]
    fn an_unknown_setting_gives_its_line_and_the_name_that_was_meant() {
        for (msg, shown) in [
            ("unknown field `modle`, expected one of `mode`, `model`", "did you mean `model`?"),
            ("unknown field `sk.1`, expected `model`", "expected one of `model`"),
            ("unknown field `a`, expected `b1`, expected `model`", "expected one of `model`"),
            ("unknown field `sk-1`, expected `a` or `b`", "expected one of `a`, `b`"),
        ] {
            assert_eq!(message(msg), format!("section: unknown setting (line 7), {shown}"), "{msg}");
        }
        assert_eq!(message("unknown field `sk-1`, there are no fields"), "section: unknown setting (line 7)");
        // with the name at the end of the path, in a list, at the top level and without a file
        let msg = "unknown field `nmae`, expected `name`";
        let e = refused(&[Step::Name("profiles"), Step::Index(2), Step::Name("nmae")], msg, &|path| (path == ["profiles", "2", "nmae"]).then_some(9));
        assert_eq!(e.to_string(), "profiles[2]: unknown setting (line 9), did you mean `name`?");
        let e = refused(&[Step::Name("nmae")], msg, &|_| None);
        assert_eq!((e.field.as_str(), e.to_string().as_str()), ("", "unknown setting, did you mean `name`?"));
    }

    /// In some tables the user chooses the names. Only that of a mode and of a built-in action is shown, for any other the table
    /// and the line: a replacement of the vocabulary is personal, and a short key looks like a name.
    #[test]
    fn a_name_of_the_user_is_given_by_its_table_and_its_line() {
        let msg = "invalid type: integer `5`, expected a string";
        let at = |table: &[&str], name: &str| {
            let path: Vec<Step> = table.iter().chain([&name]).map(|n| Step::Name(n)).collect();
            let line_of = |path: &[&str]| (path[..path.len() - 1] == *table && path[path.len() - 1] == name).then_some(7);
            (refused(&path, msg, &line_of), refused(&path, msg, &|_| None))
        };
        for (table, name) in [
            (["vocabulary", "replacements"], "frau example"),
            (["actions", "prompts"], "0123456789abcdef"),
            (["ai", "modes"], "0123456789abcdefghijk"),
            (["ai", "mode_models"], "a.b"),
        ] {
            let (with_line, without) = at(&table, name);
            assert_eq!(with_line, FieldError { field: table.join("."), msg: "the entry in line 7: invalid type: integer, expected a string".into() });
            assert_eq!(without, FieldError { field: table.join("."), msg: "an entry: invalid type: integer, expected a string".into() });
        }
        for (table, name) in [(["actions", "prompts"], "explain"), (["ai", "modes"], "mail kurz"), (["ai", "mode_models"], "to_de")] {
            assert_eq!(at(&table, name).0.to_string(), format!("{}.{name}: invalid type: integer, expected a string", table.join(".")));
        }
    }

    #[test]
    fn a_similar_name_is_a_mistyped_or_a_shortened_one() {
        let known = ["timeout_ms", "delay_ms", "api_key_file", "on"];
        for (name, meant) in [
            ("timeout", Some("timeout_ms")),
            ("Delay-MS", Some("delay_ms")),
            ("delay", Some("delay_ms")),
            ("api_key", Some("api_key_file")),
            ("apikeyfile", Some("api_key_file")),
            ("no", None),
            ("del", None),
            ("", None),
            ("language", None),
            ("hunter2-geheim", None),
        ] {
            assert_eq!(similar(name, &known), meant, "{name}");
        }
        assert_eq!(similar(&"timeout_ms".repeat(1000), &known), None);
    }

    #[test]
    fn names_are_shown_unless_they_may_be_a_key() {
        for name in ["to_de", "mail2", "E-Mail kurz", "Übersetzen", "keyboard_only_app_ids", ""] {
            assert_eq!(shown_name(name), name);
        }
        for name in ["0123456789abcdefghij", "abcdefghijKLMNOPQRSTUV", "abcdefghijklmnopqrstuvwxyz", "mail sk_ABCDEFGHIJKLMNOPQRST", "a`b", "a.b"] {
            assert_eq!(shown_name(name), "(name not shown)", "{name}");
        }
    }

    /// A field that does not show the name of its mode still belongs to one mode.
    #[test]
    fn a_mode_that_is_not_shown_has_its_place() {
        let names = ["b", "a.1", "c.3", "a.2"];
        let shown = names.map(|n| shown_mode(n, names));
        assert_eq!(shown[0], "b");
        assert_eq!(shown[1..], [1, 4, 2].map(|n| format!("(name not shown, no. {n} in alphabetical order)")));
    }
}
