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

/// `name` as a message may show it. The name of a key or of a mode comes from the file, so an API key pasted in the wrong place
/// can stand there. Shown are only names of letters, digits, spaces, `_` and `-` without a word as long as a key (lower case
/// and `_` alone may be long, like the keys of the settings).
pub fn shown_name(name: &str) -> &str {
    let plain = name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '));
    let setting = |w: &str| w.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    if plain && name.split(' ').all(|w| w.chars().count() < 20 || setting(w)) {
        name
    } else {
        "(name not shown)"
    }
}

/// The message of serde for a configuration without the value it quotes: `invalid type: string, expected u64` instead of
/// `invalid type: string "...", expected u64`. An unknown key keeps its name if [`shown_name`] shows it.
pub fn serde_message(msg: &str) -> String {
    // what serde expected comes last and is its own text; what stands before it may contain anything
    let named = |rest: &str| {
        let i = ["`, expected ", "`, there are no "].iter().filter_map(|sep| rest.rfind(sep)).max()?;
        Some((shown_name(&rest[..i]).to_string(), rest[i..].to_string()))
    };
    if let Some((name, expected)) = msg.strip_prefix("unknown field `").and_then(named) {
        return format!("unknown field `{name}{expected}");
    }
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

/// The section `[ai]` of a configuration file read by a separate program (read-only, plan section 2.4): `section` is the
/// value of the key `ai` after TOML (`None` when the file has no such section, which gives the defaults). The file form
/// of the modes is expanded ([`expand_modes`]) and the checks of the section run ([`AiCfg::check`]), so every program
/// sees the modes the daemon sees. `dictate-text` and `dictate-actions` read the section through this one function
/// (phase 1, block 9).
///
/// Errors name the field and never quote a value: a key pasted in the wrong field must not end up in a message. The name of a
/// mode is shown if [`shown_name`] shows it.
pub fn ai_from_value(section: Option<Value>) -> Result<AiCfg, String> {
    let Some(mut v) = section else { return Ok(AiCfg::default()) };
    let Some(map) = v.as_object_mut() else { return Err("ai: must be a table".into()) };
    expand_modes(map).map_err(|e| e.to_string())?;
    let cfg: AiCfg = serde_json::from_value(v).map_err(|e| type_error("ai", &e))?;
    cfg.check().map_err(|e| e.to_string())?;
    Ok(cfg)
}

/// The error of serde for the section `section` as the separate programs report it, without anything the file says
/// ([`serde_message`]): an unknown key is named, any other error names only the section.
pub fn type_error(section: &str, e: &serde_json::Error) -> String {
    let msg = serde_message(&e.to_string());
    match msg.strip_prefix("unknown field `").and_then(|rest| rest.split_once('`')) {
        Some((key, _)) => format!("{section}: unknown field `{key}`"),
        None => format!("{section}: a key has a value of the wrong type (see the settings window or the README for the keys of [{section}])"),
    }
}

impl AiCfg {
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
        if self.timeout_ms < 100 || self.timeout_ms > 120_000 {
            return err("ai.timeout_ms", format!("must be between 100 and 120000, got {}", self.timeout_ms));
        }
        for (name, text) in &self.modes {
            if name.trim().is_empty() {
                return err("ai.modes", "a mode needs a non-empty name");
            }
            if text.trim().is_empty() {
                return err(format!("ai.modes.{}", shown_name(name)), "must not be empty");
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
                return err(format!("ai.mode_models.{}", shown_name(name)), "must not be empty (remove the entry to use ai.model)");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_of_serde_keeps_what_was_expected_and_drops_the_value() {
        for (msg, shown) in [
            ("invalid type: string \"sk-1\", expected u64", "invalid type: string, expected u64"),
            ("invalid type: string \"a, expected `b`\", expected u64", "invalid type: string, expected u64"),
            ("invalid value: integer `-5`, expected u8", "invalid value: integer, expected u8"),
            ("invalid type: map, expected a string", "invalid type: map, expected a string"),
            ("unknown field `modle`, expected one of `model`, `modes`", "unknown field `modle`, expected one of `model`, `modes`"),
            ("unknown field `sk.1`, expected `model`", "unknown field `(name not shown)`, expected `model`"),
            ("unknown field `a`, expected `b1`, expected `model`", "unknown field `(name not shown)`, expected `model`"),
            ("missing field `name`", "missing field `name`"),
            ("must be true or false", "must be true or false"),
            ("something about sk-1", "a value of the wrong type"),
        ] {
            assert_eq!(serde_message(msg), shown, "{msg}");
        }
    }

    #[test]
    fn names_are_shown_unless_they_may_be_a_key() {
        for name in ["to_de", "mail2", "E-Mail kurz", "Übersetzen", "keyboard_only_app_ids", ""] {
            assert_eq!(shown_name(name), name);
        }
        for name in ["0123456789abcdefghij", "abcdefghijKLMNOPQRSTUV", "mail sk_ABCDEFGHIJKLMNOPQRST", "a`b", "a.b"] {
            assert_eq!(shown_name(name), "(name not shown)", "{name}");
        }
    }
}
