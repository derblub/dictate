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

//! The sections of the configuration file of dictation that the text actions read, read-only and again for every
//! request (so a change applies at once): `[actions]`, the switch `features.actions`, the global `language` (the default answer
//! language), `palette.enabled` and `palette.model` (the palette's sources `clipboard` and `question` of `act_grab`),
//! and `[ai]` through [`dictate_ai::ai_from_value`], the reader that `dictate-text` uses too.
//!
//! The types are this program's own, so it does not link the configuration of dictation (plan block 9, proposal 2).
//! Defaults, bounds and messages are those of `dictate-config`; a test of the root package
//! (`tests/actions_config_agreement.rs`) reads sample files with both and compares the result. The other sections and
//! keys of the file are not read. Errors name the field; they never quote a key, an endpoint or a value of the wrong
//! type.

use dictate_ai::actions::{ACTIONS_MAX_CHARS, ACTIONS_MAX_TIMEOUT_MS, ACTION_PROMPTS};
use dictate_ai::AiCfg;
use dictate_config_files::{ConfigSet, File, Reader};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// What the text actions read of the configuration file.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// The language of dictation, the answer language when `actions.language` is empty
    pub language: String,
    pub features: FeaturesCfg,
    pub actions: ActionsCfg,
    pub palette: PaletteCfg,
    pub ai: AiCfg,
}

impl Default for Config {
    fn default() -> Self {
        Config { language: "de".into(), features: FeaturesCfg::default(), actions: ActionsCfg::default(), palette: PaletteCfg::default(), ai: AiCfg::default() }
    }
}

/// The one switch of `[features]` that the text actions read; the switches of dictation are not read.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct FeaturesCfg {
    /// Text actions on the selection (Mod+i); off by default
    pub actions: bool,
}

/// The two keys of `[palette]` that the sources `clipboard` and `question` of `act_grab` need; the palette reads the
/// rest itself.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct PaletteCfg {
    /// The command palette is on (its sources of `act_grab` answer only then)
    pub enabled: bool,
    /// Model of the palette's AI path; empty = the default model of the server
    pub model: String,
}

impl Default for PaletteCfg {
    fn default() -> Self {
        PaletteCfg { enabled: true, model: String::new() }
    }
}

impl PaletteCfg {
    /// Model of the palette's AI path: `palette.model`, empty = [`AiCfg::effective_model`].
    pub fn model_for<'a>(&'a self, ai: &'a AiCfg) -> &'a str {
        match self.model.trim() {
            "" => ai.effective_model(),
            m => m,
        }
    }
}

/// The section `[actions]`, as `ActionsCfg` of `dictate-config`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ActionsCfg {
    /// Empty = `ai.model`
    pub model: String,
    pub timeout_ms: u64,
    /// Longer selections are refused
    pub max_chars: usize,
    /// When secrets are found: `local_only` (cloud blocked, a local server allowed) | `block` (always blocked)
    pub secrets: String,
    /// Answer language of the answering actions; empty = the global `language`
    pub language: String,
    /// Offer `ai.modes` as actions 1..9
    pub include_ai_modes: bool,
    /// `app_id` (Wayland) or X11 class of terminals: a selection there is never replaced
    pub terminal_classes: Vec<String>,
    /// Action name → system prompt, always every built-in action (missing names get the default of [`ACTION_PROMPTS`])
    pub prompts: BTreeMap<String, String>,
}

impl Default for ActionsCfg {
    fn default() -> Self {
        ActionsCfg {
            model: String::new(),
            timeout_ms: 30_000,
            max_chars: 8000,
            secrets: "local_only".into(),
            language: String::new(),
            include_ai_modes: true,
            terminal_classes: [
                "Alacritty",
                "kitty",
                "XTerm",
                "URxvt",
                "st-256color",
                "org.wezfurlong.wezterm",
                "foot",
                "footclient",
                "com.mitchellh.ghostty",
                "org.gnome.Console",
                "org.gnome.Ptyxis",
                "org.gnome.Terminal",
                "org.kde.konsole",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            prompts: ACTION_PROMPTS.iter().map(|(name, prompt)| (name.to_string(), prompt.to_string())).collect(),
        }
    }
}

impl ActionsCfg {
    /// Model of an action; `mode` is the AI mode of an action `mode:<name>`, else `None`. The most specific wins: the
    /// model of the mode (`ai.mode_models`), then `actions.model`, then `ai.model` (empty: the default model).
    pub fn model_for<'a>(&'a self, mode: Option<&str>, ai: &'a AiCfg) -> &'a str {
        if let Some(m) = mode.and_then(|m| ai.mode_models.get(m)).map(|m| m.trim()).filter(|m| !m.is_empty()) {
            return m;
        }
        if self.model.trim().is_empty() {
            ai.effective_model()
        } else {
            self.model.trim()
        }
    }

    /// Is `app` (`app_id`) a terminal? Exact, ignoring case.
    pub fn is_terminal(&self, app: &str) -> bool {
        self.terminal_classes.iter().any(|c| c.eq_ignore_ascii_case(app))
    }
}

impl Config {
    /// Reads the set of files that `path` names (the new files, or the old one for what has no new file yet). Without any
    /// file the defaults apply, as in the daemon. Errors name the file and the field.
    pub fn load(path: &Path) -> Result<Config, String> {
        let set = ConfigSet::of(path);
        let composed = set.compose(Reader::Actions)?;
        let mut c = Config::from_table(&composed.doc).map_err(|e| format!("{}: {e}", set.home_of(&e).display()))?;
        if composed.has(File::Palette) {
            // the palette has a file of its own now: its two sources use the model of this program (decision D7)
            c.palette.model = c.actions.model.clone();
        }
        Ok(c)
    }

    /// [`Config::load`] on the text of a file.
    pub fn from_toml(text: &str) -> Result<Config, String> {
        // `message()` instead of `Display`: the latter quotes the line of the file
        let doc: toml::Table = toml::from_str(text).map_err(|e| format!("not a valid TOML file ({})", e.message().trim()))?;
        Config::from_table(&doc)
    }

    fn from_table(doc: &toml::Table) -> Result<Config, String> {
        let section = |key: &str| doc.get(key).map(serde_json::to_value).transpose().map_err(|e| format!("{key}: {e}"));
        let c = Config {
            language: match doc.get("language") {
                None => Config::default().language,
                Some(toml::Value::String(s)) => s.clone(),
                Some(_) => return Err("language: a value of the wrong type".into()),
            },
            features: typed("features", section("features")?)?,
            actions: typed("actions", section("actions")?.map(fill_action_prompts))?,
            palette: typed("palette", section("palette")?)?,
            ai: dictate_ai::ai_from_value(section("ai")?)?,
        };
        c.check()?;
        Ok(c)
    }

    /// The checks of `Config::validate` in `dictate-config` for the keys read here, with the same field paths and
    /// messages.
    pub fn check(&self) -> Result<(), String> {
        fn lang_ok(v: &str) -> bool {
            v == "auto" || ((2..=3).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_lowercase()))
        }
        fn range<T: PartialOrd + std::fmt::Display>(field: &str, v: T, lo: T, hi: T) -> Result<(), String> {
            if v < lo || v > hi {
                return Err(format!("{field}: must be between {lo} and {hi}, got {v}"));
            }
            Ok(())
        }
        if !lang_ok(&self.language) {
            return Err(format!("language: must be \"auto\" or a language code like \"de\", got \"{}\"", self.language));
        }
        let a = &self.actions;
        range("actions.timeout_ms", a.timeout_ms, 1000, ACTIONS_MAX_TIMEOUT_MS)?;
        range("actions.max_chars", a.max_chars, 100, ACTIONS_MAX_CHARS)?;
        if !["local_only", "block"].contains(&a.secrets.as_str()) {
            return Err(format!("actions.secrets: must be one of local_only, block, got \"{}\"", a.secrets));
        }
        if !a.language.is_empty() && !lang_ok(&a.language) {
            return Err(format!("actions.language: must be empty, \"auto\" or a language code, got \"{}\"", a.language));
        }
        for (i, c) in a.terminal_classes.iter().enumerate() {
            if c.trim().is_empty() {
                return Err(format!("actions.terminal_classes[{i}]: must not be empty"));
            }
        }
        for (name, text) in &a.prompts {
            if !ACTION_PROMPTS.iter().any(|(n, _)| n == name) {
                let known: Vec<&str> = ACTION_PROMPTS.iter().map(|(n, _)| *n).collect();
                return Err(format!("actions.prompts: unknown action \"{name}\" (known: {})", known.join(", ")));
            }
            if text.trim().is_empty() {
                return Err(format!("actions.prompts.{name}: must not be empty"));
            }
        }
        if self.palette.model.chars().any(char::is_control) {
            return Err("palette.model: must not contain control characters".into());
        }
        Ok(())
    }
}

/// As `fill_action_prompts` of `dictate-config`: every built-in action without an entry in `actions.prompts` gets its
/// default (the file holds only changed prompts).
fn fill_action_prompts(mut actions: Value) -> Value {
    if let Some(prompts) = actions.get_mut("prompts").and_then(Value::as_object_mut) {
        for (name, prompt) in ACTION_PROMPTS {
            prompts.entry(name).or_insert_with(|| Value::String(prompt.to_string()));
        }
    }
    actions
}

/// A section as type `T` (its defaults when the file has none). The error of serde quotes a value of the wrong type
/// (`invalid type: string "...", expected u64`): an unknown key keeps its name, any other error names only the section.
fn typed<T: DeserializeOwned + Default>(name: &str, v: Option<Value>) -> Result<T, String> {
    let Some(v) = v else { return Ok(T::default()) };
    if !v.is_object() {
        return Err(format!("{name}: must be a table"));
    }
    serde_json::from_value(v).map_err(|e| {
        let msg = e.to_string();
        match msg.strip_prefix("unknown field `").and_then(|rest| rest.split_once('`')) {
            Some((key, _)) if key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => format!("{name}: unknown field `{key}`"),
            _ => format!("{name}: a key has a value of the wrong type (see the settings window or the README for the keys of [{name}])"),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_and_missing_sections_give_the_defaults() {
        assert_eq!(Config::load(Path::new("/nonexistent/dictate/config.toml")).unwrap(), Config::default());
        assert_eq!(Config::from_toml("threads = 8\n[overlay]\nmax_width = 800\n").unwrap(), Config::default());
        assert_eq!(Config::default().actions.prompts.len(), ACTION_PROMPTS.len());
    }

    #[test]
    fn only_the_keys_of_the_actions_are_read() {
        let c = Config::from_toml(
            "language = \"en\"\n[features]\nactions = true\nai = true\n[palette]\nenabled = false\nmodel = \"m-pal\"\nfrecency = false\n\
             [actions]\nmax_chars = 100\n[actions.prompts]\nexplain = \"Short.\"\n[ai]\nmodel = \"m-ai\"\n",
        )
        .unwrap();
        assert_eq!((c.language.as_str(), c.features.actions, c.palette.enabled, c.palette.model.as_str()), ("en", true, false, "m-pal"));
        assert_eq!((c.actions.max_chars, c.actions.prompts["explain"].as_str()), (100, "Short."));
        assert_eq!(c.actions.prompts["translate"], ACTION_PROMPTS[1].1);
        assert_eq!(c.ai.model, "m-ai");
        assert_eq!(c.palette.model_for(&c.ai), "m-pal");
    }

    #[test]
    fn errors_name_the_field_and_quote_no_value_of_the_wrong_type() {
        let e = |s: &str| Config::from_toml(s).unwrap_err();
        assert_eq!(e("[actions]\ntimeout_ms = 500\n"), "actions.timeout_ms: must be between 1000 and 120000, got 500");
        assert_eq!(e("[actions]\nsecrets = \"allow\"\n"), "actions.secrets: must be one of local_only, block, got \"allow\"");
        assert_eq!(e("[actions]\nwhat = 1\n"), "actions: unknown field `what`");
        assert!(!e("[actions]\nmodel = 5\n").contains('5'));
        assert!(!e("[palette]\nmodel = [\"value_in_file\"]\n").contains("value_in_file"));
        assert_eq!(e("language = \"Deutsch\"\n"), "language: must be \"auto\" or a language code like \"de\", got \"Deutsch\"");
        assert_eq!(e("[actions.prompts]\nsummarize = \"x\"\n").split(" (known").next().unwrap(), "actions.prompts: unknown action \"summarize\"");
        assert!(e("[ai]\ntimeout_ms = 5\n").starts_with("ai.timeout_ms: "));
        assert!(!e("[ai\nkey = \"value_in_file\"").contains("value_in_file"));
    }
}
