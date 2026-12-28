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

//! Einstellungen als GUI-eigene Datenstrukturen (gegen die SPEC programmiert, serde aus dem JSON von `get_config`).
//! Unbekannte Schlüssel bleiben in `extra` erhalten und gehen unverändert zurück an den Daemon.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Geordnete Zuordnung (JSON-Objekt) als Liste von Paaren, damit die Zeilen im Editor ihre Reihenfolge behalten.
pub mod pairs {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    /// A pair without a name goes along: dictation refuses it, and the window marks the row.
    pub fn serialize<S: Serializer>(v: &[(String, String)], s: S) -> Result<S::Ok, S::Error> {
        v.iter().map(|(k, val)| (k, val)).collect::<BTreeMap<_, _>>().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<(String, String)>, D::Error> {
        let m = BTreeMap::<String, String>::deserialize(d)?;
        Ok(m.into_iter().collect())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Features {
    pub voice_commands: bool,
    pub format_numbers: bool,
    pub vocabulary: bool,
    pub history: bool,
    pub profiles: bool,
    pub ai: bool,
    /// Read only: the switch belongs to the window of the text actions
    pub actions: bool,
    pub pause_media: bool,
    pub preroll: bool,
}

impl Default for Features {
    fn default() -> Self {
        Features {
            voice_commands: true,
            format_numbers: true,
            vocabulary: true,
            history: false,
            profiles: true,
            ai: false,
            actions: false,
            pause_media: true,
            preroll: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overlay {
    pub position: String,
    pub max_width: u32,
    pub transparency: bool,
    pub opacity: f64,
    pub bottom_margin: u32,
}

impl Default for Overlay {
    fn default() -> Self {
        Overlay { position: "bottom".into(), max_width: 720, transparency: true, opacity: 0.8, bottom_margin: 48 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Typing {
    pub delay_ms: u32,
    pub trailing_space: bool,
    /// Nur `dictate-ui` (Wayland): `paste` oder `type` (`config::TypingCfg::output`)
    pub output: String,
    /// Nur `dictate-ui`: `app_id`s ohne Eingabemethode (`config::TypingCfg::keyboard_only_app_ids`)
    pub keyboard_only_app_ids: Vec<String>,
}

impl Default for Typing {
    fn default() -> Self {
        Typing { delay_ms: 12, trailing_space: true, output: "paste".into(), keyboard_only_app_ids: Vec::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryCfg {
    pub max_entries: u32,
    pub retention_days: u32,
}

impl Default for HistoryCfg {
    fn default() -> Self {
        HistoryCfg { max_entries: 200, retention_days: 7 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Vocabulary {
    pub terms: Vec<String>,
    #[serde(with = "pairs")]
    pub replacements: Vec<(String, String)>,
}

impl Vocabulary {
    /// Preserve both rows before converting the editable list to an object.
    pub fn duplicate_rows(&self) -> std::collections::BTreeSet<usize> {
        let mut first = std::collections::BTreeMap::new();
        let mut duplicates = std::collections::BTreeSet::new();
        for (i, (key, _)) in self.replacements.iter().enumerate() {
            if let Some(other) = first.insert(key.trim(), i) {
                duplicates.extend([other, i]);
            }
        }
        duplicates
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub match_class: Vec<String>,
    pub punctuation: String,
    pub capitalize_first: bool,
    pub trailing_space: bool,
    pub ai_mode: String,
    pub language: String,
    pub model: String,
}

impl Default for Profile {
    fn default() -> Self {
        Profile {
            name: String::new(),
            match_class: Vec::new(),
            punctuation: "keep".into(),
            capitalize_first: true,
            trailing_space: true,
            ai_mode: String::new(),
            language: String::new(),
            model: String::new(),
        }
    }
}

/// `[actions]` as dictation reads it. This window changes only the list of the terminals, which belongs to dictation; the rest is in
/// the window of `dictate-actions` and stays here as it was read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Terminals {
    pub terminal_classes: Vec<String>,
    #[serde(flatten)]
    others: Map<String, Value>,
}

impl Default for Terminals {
    fn default() -> Self {
        let mut others = crate::config::defaults().config["actions"].as_object().cloned().unwrap_or_default();
        others.remove("terminal_classes");
        Terminals { terminal_classes: dictate_protocol::default_terminals(), others }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub model: String,
    pub vad_model: String,
    pub parakeet_device: String,
    pub language: String,
    /// `auto` (system locale), `DE`, `AT` or `CH`: region of the voice commands, numbers and spelling (decision D5)
    pub region: String,
    pub source: String,
    pub max_gain_db: u32,
    pub threads: u32,
    pub step_ms: u32,
    pub commit_silence_ms: u32,
    pub max_phrase_ms: u32,
    pub idle_unload_s: u32,
    pub final_beam_size: u32,
    pub max_listen_s: u32,
    pub initial_prompt: String,
    /// Whisper only: the German command words as an example sentence in front of the prompt (default off)
    pub command_prompt: bool,
    pub blocklist: Vec<String>,
    pub support_url: String,
    pub features: Features,
    pub overlay: Overlay,
    pub typing: Typing,
    pub history: HistoryCfg,
    pub vocabulary: Vocabulary,
    pub profiles: Vec<Profile>,
    pub ai: Value,
    #[serde(skip)]
    pub server: dictate_protocol::window::Display,
    #[serde(skip)]
    pub ai_off: Option<String>,
    pub actions: Terminals,
    /// `[palette]` and `[diagnose]` as dictation reads them: changed in the windows of their programs, kept here as they were read
    pub palette: Value,
    pub diagnose: Value,
    /// Alter Top-Level-Schlüssel (Alias): wird nur gelesen, nie zurückgeschrieben.
    #[serde(skip_serializing)]
    trailing_space: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            model: crate::config::default_model(),
            vad_model: crate::config::default_vad_model(),
            language: "de".into(),
            region: "auto".into(),
            source: String::new(),
            max_gain_db: 30,
            parakeet_device: "auto".into(),
            threads: 4,
            step_ms: 250,
            commit_silence_ms: 700,
            max_phrase_ms: 15000,
            idle_unload_s: 600,
            final_beam_size: 1,
            max_listen_s: 120,
            initial_prompt: String::new(),
            command_prompt: false,
            blocklist: [
                "Vielen Dank.",
                "Vielen Dank fürs Zuschauen.",
                "Untertitel im Auftrag des ZDF",
                "Untertitelung",
                "Amara.org",
                "Thanks for watching!",
                "Für You in God.",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            support_url: String::new(),
            features: Features::default(),
            overlay: Overlay::default(),
            typing: Typing::default(),
            history: HistoryCfg::default(),
            vocabulary: Vocabulary::default(),
            profiles: Vec::new(),
            ai: crate::config::defaults().config["ai"].clone(),
            server: crate::config::defaults().server.clone(),
            ai_off: None,
            actions: Terminals::default(),
            palette: crate::config::defaults().config["palette"].clone(),
            diagnose: crate::config::defaults().config["diagnose"].clone(),
            trailing_space: None,
            extra: Map::new(),
        }
    }
}

impl Settings {
    /// Aus dem JSON von `get_config` bzw. aus der TOML (als JSON-Wert). Der alte Schlüssel `trailing_space`
    /// gilt als Alias für `typing.trailing_space`, wenn dort nichts steht.
    pub fn from_value(v: Value) -> Result<Settings, String> {
        let mut s = Self::decode(v)?;
        s.server = crate::config::display(&s.ai)?;
        Ok(s)
    }

    pub fn from_loaded(loaded: dictate_protocol::window::Loaded) -> Result<Self, String> {
        let mut s = Self::decode(loaded.config)?;
        s.server = loaded.server;
        s.ai_off = loaded.off;
        Ok(s)
    }

    fn decode(v: Value) -> Result<Self, String> {
        let has_typing_ts = v.get("typing").and_then(|t| t.get("trailing_space")).is_some();
        let mut s: Settings = serde_json::from_value(v).map_err(|e| e.to_string())?;
        if let Some(t) = s.trailing_space.take() {
            if !has_typing_ts {
                s.typing.trailing_space = t;
            }
        }
        Ok(s)
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("Settings serialisierbar")
    }

    /// The sections (top-level keys) that differ from `saved`. Only these are saved, so this window never puts back an older
    /// value of a section that something else has changed meanwhile (`ai.toml` by the window of a tool, phase 1, block 12).
    /// The settings of the tools belong to their windows: whatever this one holds, they stay as in `saved`.
    pub fn changes(&self, saved: &Settings) -> serde_json::Map<String, Value> {
        let mut mine = self.clone();
        mine.ai = saved.ai.clone();
        mine.palette = saved.palette.clone();
        mine.diagnose = saved.diagnose.clone();
        mine.features.actions = saved.features.actions;
        mine.actions.others = saved.actions.others.clone();
        let (Value::Object(mut now), old) = (mine.to_value(), saved.to_value()) else { unreachable!("Settings is an object") };
        now.retain(|k, v| old.get(k) != Some(v));
        now
    }

    /// The request that saves `self`: the changed sections, and the same ones as this window had read them (`base`), so that
    /// the daemon keeps what something else has changed in them since. Whole sections, because a daemon up to 0.4.0, which
    /// runs on after an update until it is restarted, does not know `base` and sets what is missing to its default.
    pub fn request(&self, saved: &Settings) -> Value {
        let config = self.changes(saved);
        let mut base = saved.to_value();
        base.as_object_mut().expect("Settings is an object").retain(|k, _| config.contains_key(k));
        serde_json::json!({"cmd": "set_config", "config": config, "base": base})
    }

    /// Takes over `now`, the settings as dictation or the files have them, section by section. A section that reads as before stays
    /// as it is, and so does one with changes that are not saved, together with the state that they started from: the form may
    /// hold what the settings cannot (a row without a name, two with the same one, the order of new rows), and the save
    /// carries the changes over to what stands there then ([`Settings::request`]).
    pub fn take_over(saved: &mut Settings, edited: &mut Settings, now: Settings) {
        fn same<T: Serialize>(a: &T, b: &T) -> bool {
            matches!((serde_json::to_value(a), serde_json::to_value(b)), (Ok(a), Ok(b)) if a == b)
        }
        // named one by one without `..`, so that a new section cannot be left out
        macro_rules! sections {
            ($($name:ident)*) => {{
                saved.server.clone_from(&now.server);
                edited.server.clone_from(&now.server);
                saved.ai_off.clone_from(&now.ai_off);
                edited.ai_off.clone_from(&now.ai_off);
                let Settings { $($name,)* trailing_space: _, server: _, ai_off: _ } = now;
                $(if edited.$name == saved.$name && !same(&$name, &saved.$name) {
                    edited.$name.clone_from(&$name);
                    saved.$name = $name;
                })*
            }};
        }
        sections! {
            model vad_model parakeet_device language region source max_gain_db threads step_ms commit_silence_ms max_phrase_ms idle_unload_s final_beam_size
            max_listen_s initial_prompt command_prompt blocklist support_url features overlay typing history vocabulary profiles ai actions
            palette diagnose extra
        }
    }

    /// Namen der KI-Modi in Anzeigereihenfolge.
    pub fn mode_names(&self) -> Vec<String> {
        let mut names: Vec<_> = self.ai["modes"].as_object().into_iter().flat_map(|m| m.keys()).filter(|k| !k.trim().is_empty()).cloned().collect();
        names.sort();
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn validated(v: Value) -> Result<Settings, String> {
        let config = crate::config::request(dictate_protocol::window::Request::Validate(v)).map_err(|e| e.msg)?;
        Settings::from_value(config)
    }

    #[test]
    fn roundtrip_keeps_unknown_keys() {
        let v = json!({"language":"en","future_key":{"a":1},"ai":{"modes":{"b":"x","a":"y"}}});
        let s = Settings::from_value(v).unwrap();
        assert_eq!(s.language, "en");
        assert_eq!(s.mode_names(), ["a", "b"]);
        let out = s.to_value();
        assert_eq!(out["future_key"]["a"], 1);
        assert_eq!(out["ai"]["modes"]["b"], "x");
        assert!(out.get("trailing_space").is_none());
    }

    #[test]
    fn a_request_carries_the_sections_as_they_were_read() {
        let saved = Settings::from_value(json!({"typing": {"delay_ms": 7}, "threads": 4})).unwrap();
        let mut s = saved.clone();
        (s.typing.delay_ms, s.threads) = (9, 5);
        let r = s.request(&saved);
        assert_eq!((&r["config"]["typing"]["delay_ms"], &r["base"]["typing"]["delay_ms"]), (&json!(9), &json!(7)));
        assert_eq!((&r["config"]["threads"], &r["base"]["threads"]), (&json!(5), &json!(4)));
        for part in ["config", "base"] {
            assert_eq!(r[part].as_object().unwrap().len(), 2, "{part}: only the changed sections");
        }
    }

    /// These settings belong to the windows of the tools: no request of this window names them.
    #[test]
    fn the_settings_of_the_ai_the_palette_and_the_diagnosis_are_never_sent() {
        let saved = Settings::default();
        let mut s = saved.clone();
        s.features.ai = true;
        s.ai["model"] = "other".into();
        s.palette["project_depth"] = 1.into();
        s.diagnose["rounds"] = 1.into();
        let r = s.request(&saved);
        for part in ["config", "base"] {
            assert_eq!(r[part].as_object().unwrap().keys().collect::<Vec<_>>(), ["features"], "{part}");
        }
    }

    /// The same for the text actions, whose switch stands among the ones of dictation, but not for the list of the terminals.
    /// Their other settings go along unchanged: a daemon that does not know `base` would set them to the defaults.
    #[test]
    fn of_the_text_actions_only_the_terminals_change() {
        let saved = Settings::from_value(json!({"features": {"actions": true}, "actions": {"max_chars": 500, "terminal_classes": ["foot"]}})).unwrap();
        let mut s = saved.clone();
        s.features.actions = false;
        s.actions.others.insert("max_chars".into(), 900.into());
        assert!(s.changes(&saved).is_empty());
        s.features.history = !saved.features.history;
        s.actions.terminal_classes.push("kitty".into());
        let r = s.request(&saved);
        for (part, terminals) in [("config", json!(["foot", "kitty"])), ("base", json!(["foot"]))] {
            assert_eq!(r[part]["actions"], json!({"max_chars": 500, "terminal_classes": terminals}), "{part}");
            assert_eq!(r[part]["features"]["actions"], true, "{part}");
        }
        assert_ne!(r["config"]["features"]["history"], r["base"]["features"]["history"]);
    }

    #[test]
    fn ai_defaults_mirror_the_daemon() {
        // Das Fenster zeigt vor dem ersten Speichern dieselben Vorgaben, die der Daemon anwendet (auch die Prompts).
        let from_daemon = Settings::from_value(crate::config::defaults().config.clone()).unwrap();
        assert_eq!(Settings::default().ai, from_daemon.ai);
        let modes = from_daemon.mode_names();
        assert!(modes.contains(&"to_de".to_string()) && modes.contains(&"to_en".to_string()));
    }

    #[test]
    fn input_gain_default_mirrors_the_daemon() {
        let from_daemon = Settings::from_value(crate::config::defaults().config.clone()).unwrap();
        assert_eq!(Settings::default().max_gain_db, from_daemon.max_gain_db);
        assert_eq!(from_daemon.max_gain_db, 30);
        let cfg = validated(Settings { max_gain_db: 0, ..Settings::default() }.to_value()).unwrap();
        assert_eq!(cfg.max_gain_db, 0);
    }

    /// Decision D12: the command prompt is off by default, also for a daemon or a file without the key, and survives
    /// the round trip.
    #[test]
    fn command_prompt_default_mirrors_the_daemon_and_roundtrips() {
        let from_daemon = Settings::from_value(crate::config::defaults().config.clone()).unwrap();
        assert!(!from_daemon.command_prompt && !Settings::default().command_prompt);
        assert!(!Settings::from_value(json!({"language": "de"})).unwrap().command_prompt);
        let on = Settings::from_value(json!({"command_prompt": true})).unwrap();
        assert!(on.command_prompt);
        assert_eq!(on.to_value()["command_prompt"], true);
        assert!(validated(on.to_value()).unwrap().command_prompt);
        assert_eq!(crate::config::defaults().config.clone()["command_prompt"], Settings::default().to_value()["command_prompt"]);
    }

    #[test]
    fn pause_media_default_mirrors_the_daemon() {
        let from_daemon = Settings::from_value(crate::config::defaults().config.clone()).unwrap();
        assert!(from_daemon.features.pause_media && Settings::default().features.pause_media);
        let off = Settings::from_value(json!({"features": {"pause_media": false}})).unwrap();
        assert!(!off.features.pause_media);
        assert_eq!(off.to_value()["features"]["pause_media"], false);
    }

    /// G4, decision D5: the region key defaults to `auto` for an older daemon without it, and survives the round trip.
    #[test]
    fn region_default_mirrors_the_daemon_and_roundtrips() {
        assert_eq!(Settings::default().region, "auto");
        assert_eq!(Settings::from_value(json!({"language": "de"})).unwrap().region, "auto");
        let s = Settings::from_value(json!({"region": "CH"})).unwrap();
        assert_eq!(s.region, "CH");
        assert_eq!(s.to_value()["region"], "CH");
        assert_eq!(crate::config::defaults().config.clone()["region"], Settings::default().to_value()["region"]);
    }

    #[test]
    fn format_numbers_default_mirrors_the_daemon() {
        let from_daemon = Settings::from_value(crate::config::defaults().config.clone()).unwrap();
        assert!(from_daemon.features.format_numbers && Settings::default().features.format_numbers);
        // A daemon without the key (older version) leaves it on
        assert!(Settings::from_value(json!({"features": {"voice_commands": false}})).unwrap().features.format_numbers);
        let off = Settings::from_value(json!({"features": {"format_numbers": false}})).unwrap();
        assert!(!off.features.format_numbers);
        assert_eq!(off.to_value()["features"]["format_numbers"], false);
        assert!(!validated(off.to_value()).unwrap().features.format_numbers);
    }

    #[test]
    fn preroll_default_mirrors_the_daemon() {
        let from_daemon = Settings::from_value(crate::config::defaults().config.clone()).unwrap();
        assert!(!from_daemon.features.preroll && !Settings::default().features.preroll);
        let on = Settings::from_value(json!({"features": {"preroll": true}})).unwrap();
        assert!(on.features.preroll);
        assert_eq!(on.to_value()["features"]["preroll"], true);
        assert!(validated(on.to_value()).unwrap().features.preroll);
    }

    #[test]
    fn actions_defaults_mirror_the_daemon() {
        let from_daemon = Settings::from_value(crate::config::defaults().config.clone()).unwrap();
        assert_eq!(Settings::default().actions, from_daemon.actions);
        assert!(!from_daemon.features.actions);
        let v = json!({"features": {"actions": true}, "actions": {"language": "en"}});
        let out = Settings::from_value(v).unwrap().to_value();
        assert_eq!(out["features"]["actions"], true);
        assert_eq!(out["actions"]["language"], "en");
        assert_eq!(out["actions"]["terminal_classes"][0], "Alacritty");
        assert!(out.get("extra").is_none());
    }

    #[test]
    fn server_host_and_cloud_follow_the_daemon_rules() {
        let summary = |ai| {
            let server = crate::config::display(&ai).unwrap();
            (server.host, server.cloud)
        };
        assert_eq!(summary(json!({"provider":"ollama"})), ("127.0.0.1".to_string(), false));
        assert_eq!(summary(json!({"preset":"anthropic","provider":"anthropic"})), ("api.anthropic.com".to_string(), true));
        let custom = |address| json!({"preset":"custom","provider":"openai","endpoint":address});
        assert_eq!(summary(custom("http://localhost:8080/v1")), ("localhost".to_string(), false));
        for wrong in ["sk-PRIVATE", "sk-PRIVATE/v1"] {
            assert_eq!(summary(custom(wrong)), ("not a valid address".to_string(), true));
        }
    }

    #[test]
    fn typing_defaults_mirror_the_daemon_and_the_wayland_keys_survive() {
        let from_daemon = Settings::from_value(crate::config::defaults().config.clone()).unwrap();
        assert_eq!(Settings::default().typing, from_daemon.typing);
        // Ein Speichern im Fenster verliert die Schlüssel von dictate-ui nicht (unbekannte Schlüssel in `typing`
        // fielen sonst still weg, `extra` hält nur die oberste Ebene)
        let v = json!({"typing": {"delay_ms": 5, "output": "type", "keyboard_only_app_ids": ["com.example.App"]}});
        let out = Settings::from_value(v).unwrap().to_value();
        assert_eq!(out["typing"]["output"], "type");
        assert_eq!(out["typing"]["keyboard_only_app_ids"], json!(["com.example.App"]));
        let cfg = validated(out).unwrap();
        assert_eq!(cfg.typing.output, "type");
        assert_eq!(cfg.typing.keyboard_only_app_ids, vec!["com.example.App".to_string()]);
    }

    /// This window writes lists and tables as dictation does. A profile in another form would look as if both sides had changed
    /// it, and every save of the profiles would be refused.
    #[test]
    fn profiles_lists_and_tables_look_as_dictation_has_them() {
        let text = r#"
            blocklist = ["one", "two"]
            [typing]
            keyboard_only_app_ids = ["com.example.App"]
            [vocabulary]
            terms = ["Alpha"]
            replacements = { "post gress" = "PostgreSQL" }
            [actions]
            terminal_classes = ["foot"]
            [palette]
            project_roots = ["~/a", "~/b"]
            [[profiles]]
            name = "only a name"
            [[profiles]]
            name = "all"
            match_class = ["foot", "kitty"]
            punctuation = "strip"
            capitalize_first = false
            trailing_space = false
            ai_mode = "clean"
            language = "en"
            model = "~/models/other.bin"
        "#;
        let dir = crate::test_dir::TestDir::new("settings-lists");
        let path = dir.join("config.toml");
        std::fs::write(&path, text).unwrap();
        let dictate_protocol::window::Loaded { config, .. } =
            crate::config::request(dictate_protocol::window::Request::Load { path: path.as_os_str().as_encoded_bytes().to_vec() }).unwrap();
        assert_eq!(Settings::from_value(config.clone()).unwrap().to_value(), config);
    }

    #[test]
    fn legacy_trailing_space_alias() {
        let s = Settings::from_value(json!({"trailing_space": false})).unwrap();
        assert!(!s.typing.trailing_space);
        let s = Settings::from_value(json!({"trailing_space": false, "typing": {"trailing_space": true}})).unwrap();
        assert!(s.typing.trailing_space);
    }
}
