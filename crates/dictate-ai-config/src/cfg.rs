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

//! `AiCfg`: the section `[ai]` of the configuration with the resolution of protocol, base URL and model, the checks of the
//! endpoint and the models, and the finished system prompt per mode.

use crate::preset::{ai_preset, parse_endpoint, ANTHROPIC_DEFAULT_MODEL, OLLAMA_DEFAULT_ENDPOINT, OLLAMA_DEFAULT_MODEL};
use crate::prompts::{formality_line, with_guard, ADDRESS_AUTO, PROMPT_CLEAN, PROMPT_EMAIL, PROMPT_REFINE, PROMPT_TO_DE, PROMPT_TO_EN, REFINE_MODE};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Mindest-Zeitgrenze des Modus `prompt` beim Diktat: Haiku braucht für einen gegliederten Prompt mehrere Sekunden,
/// die Vorgabe `ai.timeout_ms` (4 s) ist für kurze Korrekturen bemessen. Abbrechen geht wie immer (Mod+Ctrl+e).
const REFINE_MIN_TIMEOUT_MS: u64 = 20_000;

/// Time limit of a rewrite in `mode` with the settings `cfg` in ms: `ai.timeout_ms`, for the mode `prompt` at least 20 s.
/// Dictation waits that long plus a margin for the answer of `dictate-text`, which enforces the limit itself; the rule
/// lives here so that dictation knows it without linking the provider client (phase 1, block 11b).
pub fn call_timeout_ms(cfg: &AiCfg, mode: &str) -> u64 {
    if mode.eq_ignore_ascii_case(REFINE_MODE) {
        cfg.timeout_ms.max(REFINE_MIN_TIMEOUT_MS)
    } else {
        cfg.timeout_ms
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AiCfg {
    /// Anbieter-Vorauswahl (siehe `dictate_ai::client::PRESETS`); leer = benutzerdefiniert nach `provider`
    pub preset: String,
    /// Protokoll: `ollama` | `openai` | `anthropic`
    pub provider: String,
    /// Leer = Basis des Presets, bei Ollama ohne Preset `http://127.0.0.1:11434`; ein gesetzter Wert gilt immer
    pub endpoint: String,
    /// Leer = Vorgabemodell des Presets bzw. Protokolls ([`AiCfg::effective_model`])
    pub model: String,
    /// Nur openai: Datei mit dem Schlüssel (0600), nie der Schlüssel selbst in der TOML
    pub api_key_file: String,
    /// Danach Rohtext tippen + Hinweis
    pub timeout_ms: u64,
    /// Modus ohne Profil-Vorgabe; leer = keine KI
    pub default_mode: String,
    /// Anrede in Übersetzungen ins Deutsche: `auto` (aus dem Ton der Vorlage) | `informal` (du) | `formal` (Sie)
    pub formality: String,
    /// Name → System-Prompt, alle wirksamen Modi (eingebaute samt Änderungen, eigene; entfernte fehlen). In der
    /// Datei stehen nur die Abweichungen von [`BUILTIN_MODES`], siehe `Config::from_toml` und
    /// `Config::render_toml` des Hauptpakets.
    pub modes: BTreeMap<String, String>,
    /// Modus → Modell; fehlende Modi nehmen `model`
    pub mode_models: BTreeMap<String, String>,
    /// Why no provider may be asked, set by the reader of the files when `ai.toml` is lost; in no file and no request
    #[serde(skip)]
    pub off: Option<String>,
}

/// How the API keys of the providers begin, and from which length on a part of the rest is taken for a piece of a key (see
/// [`contains_key`]). `sk-` is OpenAI, OpenRouter and DeepSeek. Google gives out `AQ.` since May 2026, before that `AIza`.
/// Mistral has no prefix.
const KEY_PREFIXES: [(&str, usize); 7] = [("sk-ant-", 10), ("sk-", 16), ("AIza", 10), ("AQ.", 10), ("gsk_", 16), ("xai-", 16), ("hf_", 30)];

/// Whether an API key with a known prefix stands anywhere in `s`, also right behind other text: a key pasted without selecting the
/// old content first. A name that only begins like a key (`sk-ant-backup-2026.txt`, `task-<uuid>`) is none: a key has a long part
/// between `-` and `_` that is neither a word nor a word with a number or a date.
pub fn contains_key(s: &str) -> bool {
    let random = |part: &str, min: usize| {
        let number = part.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        let name = number.len() <= 14 && number.bytes().all(|c| c.is_ascii_digit());
        part.len() >= min && (!name || part.len() >= 30)
    };
    KEY_PREFIXES.iter().any(|&(prefix, min)| {
        s.match_indices(prefix).any(|(at, _)| {
            let rest = &s[at + prefix.len()..];
            let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))).unwrap_or(rest.len());
            // "/mnt/disk-0123456789abcdef": in a whole word that ends in "sk", only small and capital letters together make it a key
            let before = s[..at].rsplit(|c: char| !c.is_alphabetic()).next().unwrap_or_default().to_ascii_lowercase();
            let word = prefix.starts_with("sk-") && ["ta", "subta", "ma", "fla", "de", "helpde", "di", "ramdi", "ri", "kio"].contains(&before.as_str());
            if prefix == "AQ." && ["f", "nasd"].contains(&before.as_str()) {
                return false; // "FAQ.…", "NASDAQ.…"
            }
            rest[..end].split(['-', '_']).any(|part| {
                let both = part.bytes().any(|c| c.is_ascii_lowercase()) && part.bytes().any(|c| c.is_ascii_uppercase());
                random(part, min) && (both || !word && prefix != "AQ.")
            })
        })
    })
}

/// Whether the name of a model is an API key. No model begins with `sk-`, so there the beginning is enough.
pub fn is_key_model(s: &str) -> bool {
    ["sk-", "gsk_", "AIza", "AQ."].iter().any(|p| s.trim().starts_with(p)) || contains_key(s)
}

/// Whether `s` can be the path of a key file, by the rule of the client that reads it (`/…` or `~/…`), and holds no key itself
/// ([`contains_key`]). Empty is allowed: no key.
pub fn is_key_path(s: &str) -> bool {
    let s = s.trim();
    s.is_empty() || (s.starts_with('/') || s.starts_with("~/")) && !contains_key(s)
}

/// Whether a window shows the content `s` of the field for the key file as dots: everything but a path and the beginning of one,
/// since it may be the key itself. Behind a slash only a key with a known prefix can be told from a path.
pub fn hides_key(s: &str) -> bool {
    !is_key_path(s) && s.trim() != "~"
}

/// Eingebaute KI-Modi (Name, Prompt). Die Datei speichert nur Abweichungen davon (`[ai.modes]` für geänderte und
/// eigene Modi, `ai.removed_modes` für entfernte eingebaute), damit verbesserte Prompts bei jedem ankommen, der den
/// Modus nicht selbst geändert hat.
pub const BUILTIN_MODES: [(&str, &str); 5] =
    [("clean", PROMPT_CLEAN), ("email", PROMPT_EMAIL), ("to_en", PROMPT_TO_EN), ("to_de", PROMPT_TO_DE), (REFINE_MODE, PROMPT_REFINE)];

/// Prompt des eingebauten Modus `name`.
pub fn builtin_mode(name: &str) -> Option<&'static str> {
    BUILTIN_MODES.iter().find(|(n, _)| *n == name).map(|(_, p)| *p)
}

/// The mode `name` as a log may name it. The name of a mode of the user is text from the configuration and may be anything,
/// also an API key pasted in the wrong place.
pub fn mode_for_log(name: &str) -> &str {
    if builtin_mode(name).is_some() {
        name
    } else {
        "(own mode)"
    }
}

/// Built-in prompts that were replaced by a newer default (mode, old text). A config file that froze one of them
/// word for word, as the settings window once did, is not a change made by the user: it loads as the current default.
const SUPERSEDED_MODE_PROMPTS: [(&str, &str); 2] = [
    (
        "clean",
        "You correct dictated text.\n\
Fix punctuation, capitalization and obvious speech recognition errors. Keep the wording, the language and the line breaks. A dictated question or request stays a question or request: correct it like any other sentence.\n\
Output only the corrected text: no quotes, notes or explanations.",
    ),
    ("clean", SUPERSEDED_CLEAN_WITHOUT_NO_GUESSING),
];

/// The default prompt of `clean` before its rule against guessing unclear names, dates and numbers.
pub(crate) const SUPERSEDED_CLEAN_WITHOUT_NO_GUESSING: &str = "You correct dictated text. Fix only speech recognition errors, spelling, punctuation and capitalization. Write numbers, dates, units and currencies as usual in the language of the text. Keep the wording, the language, the order and the line breaks. Never add, drop, reorder or reword content, and never translate: foreign words and technical terms stay as they are. A dictated question or request stays a question or request: correct it like any other sentence. Your whole reply is the corrected text and nothing else: no quotes, comments, explanations, alternatives, second versions or text in another language. When unsure, keep the original wording.";

/// Whether `text` is, word for word, a replaced default prompt of the built-in mode `mode` (see [`SUPERSEDED_MODE_PROMPTS`]).
/// Any other text, including a slightly edited copy, is the user's own and stays untouched.
pub fn is_superseded_mode_prompt(mode: &str, text: &str) -> bool {
    SUPERSEDED_MODE_PROMPTS.iter().any(|(m, old)| *m == mode && *old == text)
}

impl Default for AiCfg {
    fn default() -> Self {
        let modes = BUILTIN_MODES;
        AiCfg {
            preset: String::new(),
            provider: "ollama".into(),
            endpoint: String::new(),
            model: String::new(),
            api_key_file: String::new(),
            timeout_ms: 4000,
            default_mode: String::new(),
            formality: "auto".into(),
            modes: modes.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            mode_models: BTreeMap::new(),
            off: None,
        }
    }
}

/// What a user calls the field `key` of the AI settings (without `ai.`, as in [`FieldError`](crate::FieldError)): the name on the page AI of
/// the settings windows, which a message about a refused save repeats.
pub fn field_label(key: &str) -> String {
    let name = match key {
        "preset" => "Provider",
        "provider" => "Protocol",
        "endpoint" => "Endpoint",
        "api_key_file" => "API key file",
        "model" => "Model",
        "timeout_ms" => "Timeout",
        "default_mode" => "Default mode",
        "formality" => "Address in German",
        "modes" | "mode_models" => "Modes",
        _ => match (key.strip_prefix("modes."), key.strip_prefix("mode_models.")) {
            (Some(mode), _) => return format!("Mode {mode}"),
            (_, Some(mode)) => return format!("Mode {mode}, model"),
            _ => key,
        },
    };
    name.into()
}

impl AiCfg {
    /// Protokoll und Basis-URL (ohne Schrägstrich am Ende). Ein Preset (außer `custom`) bestimmt Protokoll und
    /// Standard-Basis, sonst gilt `provider`. Ein ausdrücklich gesetzter `endpoint` überschreibt die Basis und wird
    /// nie ersetzt; leer heißt: Basis des Presets, sonst die des Protokolls (bei Ollama die Ollama-URL). Eine
    /// openai-Basis ohne Pfad (alter Stand) bekommt `/v1`.
    pub fn resolved(&self) -> (String, String) {
        let ep = self.endpoint.trim().trim_end_matches('/');
        let pr = ai_preset(&self.preset).filter(|p| p.id != "custom");
        let protocol = pr.map_or(self.provider.as_str(), |p| p.protocol);
        let default_base = match (pr, protocol) {
            (Some(p), _) => p.base,
            (None, "anthropic") => "https://api.anthropic.com",
            (None, "openai") => "https://api.openai.com/v1",
            _ => OLLAMA_DEFAULT_ENDPOINT,
        };
        let mut base = if ep.is_empty() { default_base.to_string() } else { ep.to_string() };
        if protocol == "openai" && !base.split_once("://").map_or(base.as_str(), |(_, r)| r).contains('/') {
            base.push_str("/v1");
        }
        (protocol.to_string(), base)
    }

    /// Prüft den Endpoint: URL-Form, keine Zugangsdaten in der URL, der alte Ollama-Standard nur bei Ollama, und
    /// ein Schlüssel nie über Klartext-HTTP zu einem fremden Host.
    pub fn check_endpoint(&self) -> Result<(), String> {
        let ep = self.endpoint.trim().trim_end_matches('/');
        let (protocol, base) = self.resolved();
        if ai_preset(&self.preset).is_some_and(|p| p.id == "custom") && ep.is_empty() {
            return Err("is required for the Custom preset".into());
        }
        if !ep.is_empty() {
            if ep == OLLAMA_DEFAULT_ENDPOINT && protocol != "ollama" {
                return Err(format!(
                    "is the Ollama address, but the protocol is {protocol}; clear this field to use the provider's address, or enter the address of your {protocol} server"
                ));
            }
            let e = parse_endpoint(ep)?;
            if e.has_userinfo {
                return Err("must not contain a user name or password".into());
            }
        }
        let e = parse_endpoint(&base)?;
        if e.has_userinfo {
            return Err("must not contain a user name or password".into());
        }
        if protocol != "ollama" && !self.api_key_file.trim().is_empty() && !e.https && !e.local {
            return Err("an API key is only sent over https:// (plain http:// is allowed for localhost only)".into());
        }
        Ok(())
    }

    /// [`AiCfg::check_endpoint`] for an address that is to be used or saved: also without `?` and `#`. What stands behind them can
    /// be a key, and the path of the request is appended after it: up to 0.4.0 an address that ended with `#` worked when it
    /// was complete without that path, and one with `?` with some servers. A file that has it still loads, because
    /// dictation needs no AI.
    pub fn check_address(&self) -> Result<(), String> {
        self.check_endpoint()?;
        if self.endpoint.contains(['?', '#']) {
            return Err("must not contain ? or #, a key belongs in the key file".into());
        }
        Ok(())
    }

    /// Geht der diktierte Text an einen Cloud-Anbieter? Maßgeblich ist der exakt geparste Host des Ziels: nur
    /// `127.0.0.0/8`, `::1` und `localhost` gelten als lokal; was sich nicht lesen lässt, gilt als Cloud.
    pub fn is_cloud(&self) -> bool {
        let (_, base) = self.resolved();
        !parse_endpoint(&base).is_ok_and(|e| e.local)
    }

    /// Modell für den Modus `mode`: `mode_models[mode]`, sonst [`AiCfg::effective_model`].
    pub fn model_for(&self, mode: &str) -> &str {
        self.mode_models.get(mode).map(|m| m.trim()).filter(|m| !m.is_empty()).unwrap_or_else(|| self.effective_model())
    }

    /// Vorgabemodell des Servers, wenn `model` leer ist: das des Presets, ohne Preset (oder bei Custom) das des
    /// Protokolls (Claude bzw. Ollama; OpenAI-kompatible Server haben keins). Leer = keins, dann ist `model` Pflicht.
    pub fn default_model(&self) -> &'static str {
        match ai_preset(&self.preset).filter(|p| p.id != "custom") {
            Some(p) => p.default_model,
            None => match self.provider.as_str() {
                "anthropic" => ANTHROPIC_DEFAULT_MODEL,
                "ollama" => OLLAMA_DEFAULT_MODEL,
                _ => "",
            },
        }
    }

    /// Wirksames Modell: `model`, leer = [`AiCfg::default_model`]. Leer heißt „Vorgabe des Anbieters“ und folgt einem
    /// Wechsel des Anbieters; ein fester Vorgabewert blieb nach dem Wechsel zu Claude stehen und schickte
    /// `qwen2.5:7b-instruct` an die Anthropic-API.
    pub fn effective_model(&self) -> &str {
        let m = self.model.trim();
        if m.is_empty() {
            self.default_model()
        } else {
            m
        }
    }

    /// Anzeigename des Servers für Meldungen: Preset, sonst Protokoll.
    pub fn server_name(&self) -> &str {
        match ai_preset(&self.preset).filter(|p| p.id != "custom") {
            Some(p) => p.name,
            None => match self.provider.as_str() {
                "anthropic" => "this Anthropic server",
                "ollama" => "this Ollama server",
                _ => "this server",
            },
        }
    }

    /// Passt der Modellname zum Server? `Err` = kann dort nicht laufen (Feldfehler beim Speichern), `Ok(Some)` =
    /// Warnung am Feld, `Ok(None)` = nichts einzuwenden. Sicher ist nur die Claude-Familie: die Anthropic-API bietet
    /// nur `claude-…`, und die anderen Cloud-Presets bieten kein `claude-…` (OpenRouter nennt es
    /// `anthropic/claude-…`). Eigene Server (Custom, lokal, Anthropic-Protokoll über einen Proxy) können Modelle
    /// beliebig benennen, dort nur eine Warnung. An API key is refused for every server. The message does not repeat the name: a key pasted into the field of the
    /// model must not end up in a reply or a log.
    pub fn check_model(&self, model: &str) -> Result<Option<String>, String> {
        let m = model.trim().to_ascii_lowercase();
        if m.is_empty() {
            return Ok(None);
        }
        if is_key_model(model) {
            return Err("looks like an API key, not like the name of a model. The key belongs in a file, and \"API key file\" takes the path of it".into());
        }
        let (protocol, base) = self.resolved();
        let official = parse_endpoint(&base).is_ok_and(|e| e.host == "api.anthropic.com");
        let preset = ai_preset(&self.preset).filter(|p| p.id != "custom");
        let claude = m.starts_with("claude-");
        if protocol == "anthropic" {
            if official && !claude {
                return Err("is not a Claude model: the Anthropic API only serves claude-… models".into());
            }
            if !m.contains("claude") {
                return Ok(Some("does not look like a Claude model".into()));
            }
        } else if claude {
            return match preset.filter(|p| p.cloud) {
                Some(p) => Err(format!("is a Claude model, which {} does not serve; choose one of its models", p.name)),
                None => Ok(Some(format!("is a Claude model, but {} speaks the {protocol} protocol", self.server_name()))),
            };
        }
        Ok(None)
    }

    /// Steht fest, dass der Server dieses Modell anbietet? Nur für die Claude-Familie beim Anthropic-Protokoll; das
    /// Einstellungsfenster behält danach beim Wechsel des Presets ein gewähltes Modell.
    pub fn serves_model(&self, model: &str) -> bool {
        let (protocol, _) = self.resolved();
        protocol == "anthropic" && model.trim().to_ascii_lowercase().starts_with("claude-") && self.check_model(model) == Ok(None)
    }

    /// Fertiger System-Prompt des Modus `mode` für den Aufruf (`dictate_ai::client::rewrite_as`, Textaktionen `mode:<name>`):
    /// der feste Schutzrahmen [`crate::INPUT_GUARD`] und dahinter [`AiCfg::system_prompt`], auch bei eigenen Modi. `None` bei
    /// unbekanntem oder leerem Modus.
    pub fn mode_prompt(&self, mode: &str) -> Option<String> {
        self.system_prompt(mode).map(|p| with_guard(&p))
    }

    /// Editierbarer Teil des System-Prompts des Modus `mode` (ohne Schutzrahmen), `None` bei unbekanntem oder leerem
    /// Modus. Beim Modus `to_de` mit
    /// festgelegter Anrede (`formality`) ersetzt die feste Regel die Regel „Anrede aus dem Ton“ des Vorgabe-Prompts;
    /// ein eigener Prompt ohne diese Regel bekommt sie angehängt. Zwei widersprüchliche Regeln ließen Haiku eine
    /// Anmerkung schreiben und die festgelegte Anrede übergehen.
    pub fn system_prompt(&self, mode: &str) -> Option<String> {
        let base = self.modes.get(mode).map(|s| s.trim()).filter(|s| !s.is_empty())?;
        let line = (mode == "to_de").then(|| formality_line(&self.formality)).flatten();
        Some(match line {
            None => base.to_string(),
            Some(l) if base.contains(ADDRESS_AUTO) => base.replace(ADDRESS_AUTO, &format!("- {l}\n")),
            Some(l) => format!("{base}\n{l}"),
        })
    }
}
