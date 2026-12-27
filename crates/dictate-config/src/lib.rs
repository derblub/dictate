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

//! Konfiguration aus `~/.config/dictate/config.toml`. Alle Schlüssel sind optional.
//!
//! Since phase 1, block 12 the settings may also stand in the new files next to it (`dictate.toml`, `ai.toml`, one file per
//! tool): [`ConfigSet`] says which file holds which key. The path of `config.toml` keeps naming the configuration.
//!
//! Die TOML-Datei ist die einzige Quelle der Wahrheit. Gelesen wird über einen JSON-Wertebaum (so tragen
//! Fehlermeldungen den Feldpfad, z. B. `ai.timeout_ms`), geschrieben über `toml_edit` (Kommentare des Users bleiben
//! erhalten, es landen nur Schlüssel in der Datei, die vom Default abweichen oder schon dort stehen).

pub mod limits;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item, Table};
// the guard of the test directories, shared by the tests of every crate (only for tests, std only)
#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;

mod merge;
pub mod migrate;

pub use dictate_config_files::{ConfigSet, AI_OFF};
use dictate_config_files::{File, Lock, OldLock, SCHEMA_VERSION, SECTIONS};

/// Version des Konfigurationsschemas (`get_config` meldet sie).
pub const SCHEMA: u32 = 2;

/// Fehler beim Lesen oder Prüfen der Konfiguration, mit Feldpfad (`ai.timeout_ms`, `profiles[0].name`; leer = Datei).
/// Neither part repeats what the file says: an API key pasted in the wrong place would otherwise end up in a reply and in
/// the journal. A number may stand in the message, the name of a mode only as `shown_name` gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigError {
    pub field: String,
    pub msg: String,
}

/// A setting that a program saves has been changed in the file as well since the program read it, in another way
/// ([`Config::save_request`]). Nothing was written. What stands there is not told, as with [`ConfigError`].
#[derive(Debug, Clone, PartialEq)]
pub struct ChangedTwice {
    pub field: String,
    pub file: PathBuf,
}

impl fmt::Display for ChangedTwice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} holds another value by now, nothing saved", self.file.display())
    }
}

impl std::error::Error for ChangedTwice {}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.field.is_empty() {
            write!(f, "{}", self.msg)
        } else {
            write!(f, "{}: {}", self.field, self.msg)
        }
    }
}

impl std::error::Error for ConfigError {}

fn err<T>(field: impl Into<String>, msg: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError { field: field.into(), msg: msg.into() })
}

/// Hauptschalter je Feature.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FeaturesCfg {
    pub voice_commands: bool,
    /// Gesprochene Zahlen als Ziffern, Beträge, Uhrzeiten und Daten (`PLAN-german-commands.md` 4.3), auch ohne
    /// Sprachbefehle. An (Entscheidung Daniel, 18.12.2026), auch für bestehende Dateien ohne den Schlüssel.
    pub format_numbers: bool,
    pub vocabulary: bool,
    /// Datenschutz: aus, bis der User es einschaltet
    pub history: bool,
    pub profiles: bool,
    pub ai: bool,
    /// Textaktionen auf der Markierung (Mod+I, `dictate-ui`); aus, bis der User es einschaltet
    pub actions: bool,
    /// Medien pausieren, solange aufgenommen wird (MPRIS, `dictate-ui`): pausiert nur Player, die gerade spielen, und setzt
    /// nur diese danach fort. An (Entscheidung Daniel, 26.11.2026), auch für bestehende Dateien ohne den Schlüssel.
    pub pause_media: bool,
    /// Vorlauf-Puffer (F5 Schritt 3, `preroll.rs`): das Mikrofon ist dauerhaft offen, solange der Daemon läuft, und die
    /// letzten 500 ms (nur im Arbeitsspeicher, laufend überschrieben) gehen dem Diktat voran. Aus (Entscheidung Daniel,
    /// 03.12.2026): dann öffnet das Mikrofon erst beim Tastendruck.
    pub preroll: bool,
}

impl Default for FeaturesCfg {
    fn default() -> Self {
        FeaturesCfg {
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

// `OverlayCfg` is the payload of the `overlay` event; it lives in `dictate-protocol` since phase 1, block 7
pub use dictate_protocol::OverlayCfg;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TypingCfg {
    pub delay_ms: u64,
    /// Ersetzt den alten Top-Level-Schlüssel `trailing_space` (bleibt beim Lesen als Alias gültig)
    pub trailing_space: bool,
    /// Nur `dictate-ui` (Wayland): `paste` fügt außerhalb von Terminals über die Zwischenablage ein, wenn das Zielfeld
    /// keine Eingabemethode aktiviert; `type` tippt dann immer (PLAN-wayland.md, Entscheidung 11).
    pub output: String,
    /// Nur `dictate-ui`: Wayland-`app_id`s, die nie über die Eingabemethode (T3) schreiben, sondern wie Programme ohne
    /// sie behandelt werden (Ausnahmen zu Entscheidung 8; heute ist keins bekannt). Exakt, Groß/klein egal.
    pub keyboard_only_app_ids: Vec<String>,
}

impl Default for TypingCfg {
    fn default() -> Self {
        TypingCfg { delay_ms: 12, trailing_space: true, output: "paste".into(), keyboard_only_app_ids: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryCfg {
    /// Datei `~/.local/state/dictate/history.jsonl` (0600)
    pub max_entries: usize,
    /// Einträge, die älter sind, werden gelöscht (Vorgabe 7 Tage, 0 = nur `max_entries`)
    pub retention_days: u32,
}

impl Default for HistoryCfg {
    fn default() -> Self {
        HistoryCfg { max_entries: 200, retention_days: 7 }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VocabularyCfg {
    /// Gehen als Hinweis in den Whisper-Prompt
    pub terms: Vec<String>,
    /// Nach der Erkennung, ganze Wörter, Groß/klein-unabhängig
    pub replacements: BTreeMap<String, String>,
}

pub use dictate_finish::{ProfileCfg, Region};

// The AI configuration, the provider presets and the fixed prompts live in the leaf crate `dictate-ai-config` (phase 1,
// block 3c, split from `dictate-ai` in block 8: this crate must not link the provider client and its network crates); the
// old paths stay.
pub use dictate_ai_config::{
    ai_preset, builtin_mode, call_timeout_ms, field_label, formality_line, is_superseded_mode_prompt, length_budget_note, parse_endpoint, refine_max_chars,
    refine_target_chars, with_guard, with_length_budget, AiCfg, AiPreset, Endpoint, ADDRESS_AUTO, AI_PRESETS, ANTHROPIC_DEFAULT_MODEL, ASK_FRAME,
    BUDGET_STATED_PERCENT, BUILTIN_MODES, FORMALITY, INPUT_GUARD, OLLAMA_DEFAULT_MODEL, PROMPT_CLEAN, PROMPT_EMAIL, PROMPT_REFINE, PROMPT_TO_DE, PROMPT_TO_EN,
    REFINE_GROWTH, REFINE_HARD_PERCENT, REFINE_MODE,
};
use dictate_ai_config::{is_key_model, refused, unknown_key, LineOf, Step};

// The catalogue of the built-in text actions, the default prompts of `actions.prompts` and the bounds of `[actions]` live in
// `dictate-ai-config` (phase 1, block 9), so the program `dictate-actions` reads them without linking this crate; the old
// paths stay (`dictate_config::actions::BUILTIN`, `dictate_config::ACTION_PROMPTS`).
pub use dictate_ai_config::actions::{self, ACTIONS_MAX_CHARS, ACTIONS_MAX_TIMEOUT_MS, ACTION_PROMPTS};

/// Textaktionen auf der Markierung (Katalog in `dictate_ai_config::actions`, ausgeführt von `dictate-actions`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ActionsCfg {
    /// Leer = `ai.model`
    pub model: String,
    pub timeout_ms: u64,
    /// Längere Markierungen werden abgelehnt
    pub max_chars: usize,
    /// Bei erkannten Geheimnissen: `local_only` (Cloud gesperrt, lokale KI erlaubt) | `block` (immer gesperrt)
    pub secrets: String,
    /// Antwortsprache für Erklärungen; leer = globales `language`
    pub language: String,
    /// `ai.modes` als Aktionen 1..9 anbieten
    pub include_ai_modes: bool,
    /// `app_id` (Wayland) bzw. X11-Klasse (Programme unter XWayland) von Terminals: dort wird nie ersetzt (getippter Text
    /// würde ausgeführt), und `dictate-ui` schreibt Zeilenumbrüche dort als Return statt als Shift+Return (Event
    /// `terminals`, gilt auch für das Diktat) und fügt dort nie ein
    pub terminal_classes: Vec<String>,
    /// Aktionsname → System-Prompt, immer alle eingebauten Aktionen (fehlende Namen ergänzt [`Config::from_value`]
    /// mit der Vorgabe aus [`ACTION_PROMPTS`]). In der Datei stehen nur geänderte Prompts.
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
                // Wayland-`app_id`s (dictate-ui unter niri; XWayland-Programme melden dort ihre X11-Klasse)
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
    /// Modell für eine Aktion; `mode` ist der KI-Modus einer Aktion `mode:<name>`, sonst `None`. Vorrang hat das
    /// Speziellste: das Modell des Modus (`ai.mode_models`), dann `actions.model`, dann `ai.model` (leer: Vorgabemodell). Ein Modusmodell
    /// steht für den Prompt dieses Modus (etwa ein stärkeres Modell für `to_de`); dieselbe Bearbeitung soll beim
    /// Diktat und auf der Markierung gleich ausfallen.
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

    /// Ist `app` (`app_id`) ein Terminal? Exakt, Groß/klein egal.
    pub fn is_terminal(&self, app: &str) -> bool {
        self.terminal_classes.iter().any(|c| c.eq_ignore_ascii_case(app))
    }
}

/// Vorgaben für `palette.project_roots` und `palette.project_depth`. `config.rs` steht auch im Einstellungsfenster, das
/// `dictate_palette` nicht einbindet: die Quellen der Palette (`dictate_palette::sources::projects`) haben dieselben Werte, ein
/// Test dort (`dictate_palette::service`) prüft, dass sie übereinstimmen.
pub const PALETTE_DEFAULT_ROOT: &str = "~";
pub const PALETTE_DEFAULT_DEPTH: usize = 2;
/// Vorgabe für `palette.web_search_url`: DuckDuckGo
pub const PALETTE_DEFAULT_SEARCH_URL: &str = "https://duckduckgo.com/?q={query}";
/// Platzhalter in `palette.web_search_url`; der Aufrufer ersetzt ihn durch den prozentkodierten Suchbegriff
pub const PALETTE_QUERY_PLACEHOLDER: &str = "{query}";
/// Höchstzahl `palette.project_roots` (jede Wurzel kostet bei jeder Prüfung des Zwischenspeichers `stat`-Aufrufe)
pub const PALETTE_MAX_ROOTS: usize = 32;
/// Bereich von `palette.project_depth`: 1 = Repositories direkt unter der Wurzel, höchstens 4 Ebenen
pub const PALETTE_DEPTH_RANGE: (usize, usize) = limits::PALETTE_DEPTH;
/// Vorgabe für `palette.timeout_ms`: eine Absicht ist eine kurze Antwort (Haiku braucht etwa eine Sekunde), ein lokales
/// Modell kann beim ersten Laden aber mehrere Sekunden brauchen
pub const PALETTE_DEFAULT_TIMEOUT_MS: u64 = 8000;
/// Bereich von `palette.timeout_ms`; das CLI wartet höchstens die Obergrenze plus eine Reserve
pub const PALETTE_TIMEOUT_RANGE: (u64, u64) = limits::PALETTE_TIMEOUT_MS;
/// Höchstzahl der Einträge von `palette.terminal`, `palette.project_command`, `palette.clipboard_command` und
/// `palette.emoji_command`
pub const PALETTE_MAX_ARGV: usize = 32;
/// Höchstlänge eines Eintrags der argv-Felder von `[palette]` in Bytes
pub const PALETTE_MAX_ARG_BYTES: usize = 1024;

/// Befehlspalette (`dictate-palette`, `PLAN-palette.md`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PaletteCfg {
    /// Aus = alle `pal_*`-Befehle des Daemons melden einen Fehler; nichts wird gelesen oder gemerkt
    pub enabled: bool,
    /// Wurzeln, unter denen Git-Repositories als Projekte gesucht werden (absolut, ein führendes `~` steht für das
    /// Home-Verzeichnis); leer = keine Projekte
    pub project_roots: Vec<String>,
    /// Wie tief unter einer Wurzel gesucht wird (1 bis 4)
    pub project_depth: usize,
    /// Häufigkeit gewählter Ziele merken (`frecency.json` im Zustandsverzeichnis, nie Eingabetext)
    pub frecency: bool,
    /// Suchmaschine für `web_search`: https-Adresse mit genau einem `{query}` im Pfad, in der Abfrage oder im Fragment
    pub web_search_url: String,
    /// Modell für den KI-Pfad (freie Sprache → Absicht); leer = [`AiCfg::effective_model`] (Vorgabe des Servers, bei
    /// Claude Haiku 5.5). Server, Anbieter und Schlüssel kommen aus `[ai]`
    pub model: String,
    /// Zeitgrenze des KI-Pfads in Millisekunden ([`PALETTE_TIMEOUT_RANGE`])
    pub timeout_ms: u64,
    /// Terminal für Programme mit `Terminal=true` und für Projekte: argv bis vor den Befehl, der darin laufen soll
    /// (`["alacritty", "-e"]`, `["kitty"]`, `["wezterm", "start", "--"]`); leer = automatisch (`dictate-ui` nimmt
    /// `xdg-terminal-exec` oder das erste installierte aus `ui::pal_exec::TERMINALS`). `argv[0]` ist ein Programmname
    /// oder ein absoluter Pfad; nie über eine Shell ([`PaletteCfg::check_argv`])
    pub terminal: Vec<String>,
    /// Befehl, den „Projekt öffnen“ im Terminal im Projektordner startet (argv, etwa `["claude"]`); leer = die Shell
    /// des Users
    pub project_command: Vec<String>,
    /// Verlauf der Zwischenablage (`show_widget clipboard_history`, argv, gestartet über niri wie ein Programm, etwa
    /// `["copyq", "toggle"]`); leer = automatisch Noctalia (`noctalia msg panel-toggle clipboard`). Wird das Programm
    /// nicht gefunden, bietet die Palette die Anzeige nicht an (`dictate_palette::widgets`, `PLAN-lizenz.md` O6)
    pub clipboard_command: Vec<String>,
    /// Emoji-Wähler (`show_widget emoji`, argv wie [`PaletteCfg::clipboard_command`], etwa `["bemoji"]`); leer =
    /// automatisch rofi mit dem Plugin rofi-emoji (`rofi -modi emoji -show emoji`)
    pub emoji_command: Vec<String>,
}

impl Default for PaletteCfg {
    fn default() -> Self {
        PaletteCfg {
            enabled: true,
            project_roots: vec![PALETTE_DEFAULT_ROOT.to_string()],
            project_depth: PALETTE_DEFAULT_DEPTH,
            frecency: true,
            web_search_url: PALETTE_DEFAULT_SEARCH_URL.to_string(),
            model: String::new(),
            timeout_ms: PALETTE_DEFAULT_TIMEOUT_MS,
            terminal: Vec::new(),
            project_command: Vec::new(),
            clipboard_command: Vec::new(),
            emoji_command: Vec::new(),
        }
    }
}

impl PaletteCfg {
    /// Prüft die argv-Felder (`palette.terminal`, `project_command`, `clipboard_command`, `emoji_command`): leer oder
    /// höchstens [`PALETTE_MAX_ARGV`] Einträge, jeder nicht leer, ohne Steuerzeichen, höchstens
    /// [`PALETTE_MAX_ARG_BYTES`]; `argv[0]` ist ein Programmname (ohne `/`) oder ein absoluter Pfad und beginnt nicht
    /// mit `-`. `Err` ist der Index des Eintrags (`None`: die Liste) und die
    /// Meldung ohne Feldnamen. Ausgeführt wird nur per argv, nie über eine Shell.
    pub fn check_argv(argv: &[String]) -> Result<(), (Option<usize>, String)> {
        if argv.len() > PALETTE_MAX_ARGV {
            return Err((None, format!("at most {PALETTE_MAX_ARGV} entries, got {}", argv.len())));
        }
        for (i, a) in argv.iter().enumerate() {
            if a.is_empty() {
                return Err((Some(i), "must not be empty".into()));
            }
            if a.chars().any(char::is_control) {
                return Err((Some(i), "must not contain control characters".into()));
            }
            if a.len() > PALETTE_MAX_ARG_BYTES {
                return Err((Some(i), format!("at most {PALETTE_MAX_ARG_BYTES} bytes")));
            }
        }
        if let Some(first) = argv.first() {
            if first.starts_with('-') {
                return Err((Some(0), "must be a program, not an option".into()));
            }
            if first.contains('/') && !first.starts_with('/') {
                return Err((Some(0), "must be a program name or an absolute path".into()));
            }
            // „kitty -e“ in einem Eintrag: ein Programmname hat keinen Leerraum, jedes Argument steht für sich
            if !first.contains('/') && first.contains(char::is_whitespace) {
                return Err((Some(0), "must be one program name; put each argument in its own entry".into()));
            }
            if first.trim() != first {
                return Err((Some(0), "must not start or end with a space".into()));
            }
        }
        Ok(())
    }

    /// Modell des KI-Pfads: `palette.model`, leer = [`AiCfg::effective_model`].
    pub fn model_for<'a>(&'a self, ai: &'a AiCfg) -> &'a str {
        match self.model.trim() {
            "" => ai.effective_model(),
            m => m,
        }
    }

    /// Projektwurzeln als Pfade (`~` aufgelöst).
    pub fn root_paths(&self) -> Vec<PathBuf> {
        self.project_roots.iter().map(|r| expand_tilde(r)).collect()
    }

    /// Prüft eine Projektwurzel: nicht leer, ohne Steuerzeichen, absolut oder mit `~` am Anfang. Fehlertext ohne
    /// Feldnamen (das Einstellungsfenster zeigt ihn schon beim Tippen, [`Config::validate`] beim Speichern).
    pub fn check_root(root: &str) -> Result<(), String> {
        if root.trim().is_empty() {
            return Err("must not be empty".into());
        }
        if root.chars().any(char::is_control) {
            return Err("must not contain control characters".into());
        }
        if !(root.starts_with('/') || root == "~" || root.starts_with("~/")) {
            return Err("must be an absolute path or start with ~/".into());
        }
        Ok(())
    }

    /// Prüft `web_search_url`: https, genau ein `{query}`, und der Platzhalter steht weder in Schema, Zugangsdaten,
    /// Host noch Port (ein Suchbegriff darf nie bestimmen, wohin die Anfrage geht). Fehlertext ohne Feldnamen.
    pub fn check_search_url(url: &str) -> Result<(), String> {
        if !url.starts_with("https://") {
            return Err("must start with https://".into());
        }
        let count = url.matches(PALETTE_QUERY_PLACEHOLDER).count();
        if count != 1 {
            return Err(format!("must contain {PALETTE_QUERY_PLACEHOLDER} exactly once, found {count}"));
        }
        // Zwei verschiedene Einsetzungen: ändert sich dabei etwas vor dem Pfad, steht der Platzhalter dort
        let with = |s: &str| url::Url::parse(&url.replace(PALETTE_QUERY_PLACEHOLDER, s)).map_err(|e| format!("is not a valid address: {e}"));
        let (a, b) = (with("a")?, with("bb")?);
        let authority =
            |u: &url::Url| (u.scheme().to_string(), u.username().to_string(), u.password().map(str::to_string), u.host_str().map(str::to_string), u.port());
        if authority(&a) != authority(&b) {
            return Err(format!("{PALETTE_QUERY_PLACEHOLDER} must be in the path, the query or the fragment, not in the host"));
        }
        if a.host_str().is_none_or(str::is_empty) {
            return Err("needs a host name".into());
        }
        if !a.username().is_empty() || a.password().is_some() {
            return Err("must not contain a user name or password".into());
        }
        Ok(())
    }
}

/// Vorgabe für `diagnose.temp_log_dir`: leer, also kein Temperaturprotokoll (die Probe `temps_tail` meldet „nicht
/// eingerichtet“). Ein Logger ist kein Teil von dictate; wer einen hat, trägt dessen Ordner ein. `config.rs` steht auch
/// im Einstellungsfenster und in den schlanken Clients, die `crate::diagnose` nicht einbinden; `diagnose::probes::fs`
/// übernimmt den Wert (`diagnose::probes::DEFAULT_TEMP_LOG_DIR` of the root package).
pub const DIAGNOSE_DEFAULT_TEMP_LOG_DIR: &str = "";
/// Vorgabemodell der Diagnose bei einem Claude-Server (`PLAN-diagnose.md`, Antwort 3): ein Bericht von bis zu 192 KiB
/// mit Ursachen und Belegen braucht mehr als das Vorgabemodell des Diktats
pub const DIAGNOSE_ANTHROPIC_DEFAULT_MODEL: &str = "claude-sonnet-5-5";
/// Vorgabe und Bereich von `diagnose.timeout_ms`: ein großer Bericht und eine strukturierte Antwort brauchen länger als
/// eine Textaktion
pub const DIAGNOSE_DEFAULT_TIMEOUT_MS: u64 = 90_000;
pub const DIAGNOSE_TIMEOUT_RANGE: (u64, u64) = limits::DIAGNOSE_TIMEOUT_MS;
/// Vorgabe und Bereich von `diagnose.report_kib` (dieselben Werte wie `diagnose::report::ReportBudget`, ein Test dort
/// prüft es)
pub const DIAGNOSE_DEFAULT_REPORT_KIB: usize = 48;
pub const DIAGNOSE_REPORT_KIB_RANGE: (usize, usize) = limits::DIAGNOSE_REPORT_KIB;
/// Vorgabe und Bereich von `diagnose.rounds` (Runden mit dem Modell je Sitzung: die erste und je eine nach bestätigten
/// Prüfbefehlen)
pub const DIAGNOSE_DEFAULT_ROUNDS: u32 = 3;
pub const DIAGNOSE_ROUNDS_RANGE: (u32, u32) = limits::DIAGNOSE_ROUNDS;
/// Höchstzahl `diagnose.ping_targets`
pub const DIAGNOSE_MAX_PING_TARGETS: usize = 16;
/// Längster Name eines Ping-Ziels (wie der Suchbegriff `PingTarget` der Probe `net_reach`)
pub const DIAGNOSE_PING_NAME_MAX: usize = 64;

/// Ein Profil der Diagnose, wie Einstellungsfenster, Panel und Prompt es nennen: Name auf dem Draht, Überschrift und
/// Erklärung (Englisch). Die Tabelle steht hier, weil `config.rs` auch im Einstellungsfenster steht, das
/// `crate::diagnose` nicht einbindet; `diagnose::Profile::{label, description}` lesen dieselbe Tabelle (eine Quelle),
/// ein Test dort hält Namen und Reihenfolge gleich.
pub struct DiagnoseProfileInfo {
    pub name: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

/// Die Profile der Diagnose in der Reihenfolge von `diagnose::Profile::ALL`.
pub const DIAGNOSE_PROFILES: [DiagnoseProfileInfo; 6] = [
    DiagnoseProfileInfo {
        name: "last_crash",
        label: "Last crash",
        description: "What the previous boot left behind: end of its journal, kernel errors, crash dump, temperature log, package changes",
    },
    DiagnoseProfileInfo { name: "now", label: "Now", description: "Failed units, kernel warnings, memory, load, disks and temperatures right now" },
    DiagnoseProfileInfo { name: "unit", label: "Unit", description: "State and journal of one unit" },
    DiagnoseProfileInfo { name: "docker", label: "Docker", description: "Containers and why the ones that are not running stopped" },
    DiagnoseProfileInfo { name: "network", label: "Network", description: "Interfaces, DNS, listening sockets, Tailscale and network mounts" },
    DiagnoseProfileInfo { name: "heat", label: "Heat", description: "Temperatures, GPU, load and the heaviest processes" },
];

/// Ein Ziel für die Probe `net_reach`: Name, unter dem das Modell und das Panel es nennen, und die Adresse, die gepingt
/// wird (IPv4, IPv6 oder Hostname). Nur Ziele aus dieser Liste werden je gepingt. **Der Name geht unverändert in den
/// System-Prompt der Diagnose** (die Adresse nie): er ist eine Bezeichnung, die der User eigens für diesen Zweck
/// vergibt, und das Modell muss ihn nennen können, damit `net_reach` vorgeschlagen werden kann. Ein Pseudonym brächte
/// keinen Schutz, den die Wahl des Namens nicht schon gibt, und das Modell könnte das Ziel nicht mehr zuordnen. Das
/// Einstellungsfenster vermerkt beim Feld „The name is sent to the AI; the address is not“.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PingTargetEntry {
    pub name: String,
    pub address: String,
}

impl PingTargetEntry {
    /// Prüft den Namen: wie der Suchbegriff der Probe (`diagnose::Term::Target`): erstes Zeichen Buchstabe oder Ziffer,
    /// danach Buchstaben, Ziffern und `_ . : -`, höchstens [`DIAGNOSE_PING_NAME_MAX`] Zeichen. Ein Test in
    /// `crate::diagnose` hält beide Regeln gleich.
    pub fn check_name(name: &str) -> Result<(), String> {
        let len = name.chars().count();
        if len == 0 {
            return Err("must not be empty".into());
        }
        if len > DIAGNOSE_PING_NAME_MAX {
            return Err(format!("must be at most {DIAGNOSE_PING_NAME_MAX} characters, got {len}"));
        }
        if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            return Err("must start with a letter or digit".into());
        }
        if let Some(c) = name.chars().find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))) {
            return Err(format!("may only contain letters, digits and _ . : -, found {c:?}"));
        }
        Ok(())
    }

    /// Prüft die Adresse: eine IPv4- oder IPv6-Adresse oder ein Hostname nach RFC 1123 (Labels aus Buchstaben, Ziffern
    /// und `-`, je 1 bis 63 Zeichen, nicht mit `-` am Rand, zusammen höchstens 253). Nichts davon kann mit `-` beginnen,
    /// also nie als Option von `ping` gelesen werden.
    pub fn check_address(address: &str) -> Result<(), String> {
        if address.parse::<std::net::IpAddr>().is_ok() {
            return Ok(());
        }
        let host = address.strip_suffix('.').unwrap_or(address);
        if host.is_empty() {
            return Err("must not be empty".into());
        }
        if host.len() > 253 {
            return Err(format!("must be at most 253 characters, got {}", host.len()));
        }
        for label in host.split('.') {
            let ok = (1..=63).contains(&label.len())
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-');
            if !ok {
                return Err("must be an IP address or a host name (letters, digits and -, dot-separated)".into());
            }
        }
        Ok(())
    }
}

/// Linux-Diagnose (`crate::diagnose`, `PLAN-diagnose.md`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiagnoseCfg {
    /// Aus = alle `diag_*`-Befehle des Daemons melden einen Fehler; nichts wird gesammelt
    pub enabled: bool,
    /// Modell für den Bericht; leer = [`DiagnoseCfg::model_for`]: bei einem Claude-Server
    /// [`DIAGNOSE_ANTHROPIC_DEFAULT_MODEL`], sonst `ai.model` bzw. die Vorgabe des Servers. Server, Anbieter und Schlüssel
    /// kommen aus `[ai]`
    pub model: String,
    /// Zeitgrenze einer Runde mit dem Modell in Millisekunden ([`DIAGNOSE_TIMEOUT_RANGE`])
    pub timeout_ms: u64,
    /// Größe des Berichts an das Modell in KiB ([`DIAGNOSE_REPORT_KIB_RANGE`])
    pub report_kib: usize,
    /// Runden mit dem Modell je Sitzung ([`DIAGNOSE_ROUNDS_RANGE`])
    pub rounds: u32,
    /// Ordner der CSV-Dateien eines Temperaturloggers (`temps-JJJJ-MM-TT.csv`; absolut oder mit `~/`, ohne `..`);
    /// leer = keiner
    pub temp_log_dir: String,
    /// Erlaubte Ziele von `net_reach`; leer = keines (die Probe meldet das)
    pub ping_targets: Vec<PingTargetEntry>,
    /// Persönliche Daten (Benutzer, Rechner, Adressen, SSIDs, Pfade) im Bericht durch Platzhalter ersetzen
    pub pseudonymize: bool,
    /// Nach einem unsauberen Ende des vorigen Boots einmal einen Hinweis zeigen
    pub boot_hint: bool,
}

impl Default for DiagnoseCfg {
    fn default() -> Self {
        DiagnoseCfg {
            enabled: false,
            model: String::new(),
            timeout_ms: DIAGNOSE_DEFAULT_TIMEOUT_MS,
            report_kib: DIAGNOSE_DEFAULT_REPORT_KIB,
            rounds: DIAGNOSE_DEFAULT_ROUNDS,
            temp_log_dir: DIAGNOSE_DEFAULT_TEMP_LOG_DIR.to_string(),
            ping_targets: Vec::new(),
            pseudonymize: true,
            boot_hint: true,
        }
    }
}

impl DiagnoseCfg {
    /// Modell der Diagnose: `diagnose.model`; leer = bei einem Server, dessen Vorgabe das Claude-Modell des Diktats ist
    /// (Anthropic-Preset oder -Protokoll), [`DIAGNOSE_ANTHROPIC_DEFAULT_MODEL`], sonst [`AiCfg::effective_model`]. Leer
    /// heißt wie bei `palette.model` „Vorgabe“ und folgt einem Wechsel des Servers: ein fest eingetragenes Claude-Modell
    /// ginge nach einem Wechsel zu Ollama an den falschen Server.
    pub fn model_for<'a>(&'a self, ai: &'a AiCfg) -> &'a str {
        match self.model.trim() {
            "" if ai.default_model() == ANTHROPIC_DEFAULT_MODEL => DIAGNOSE_ANTHROPIC_DEFAULT_MODEL,
            "" => ai.effective_model(),
            m => m,
        }
    }

    /// Prüft den Namen des Ziels `i` von `ping_targets`: Form ([`PingTargetEntry::check_name`]) und doppelter Name (ohne
    /// Rücksicht auf Groß-/Kleinschreibung, gegen die Ziele davor). Fehlertext ohne Feldnamen.
    pub fn check_ping_target_name(&self, i: usize) -> Result<(), String> {
        let name = &self.ping_targets[i].name;
        PingTargetEntry::check_name(name)?;
        if self.ping_targets[..i].iter().any(|o| o.name.eq_ignore_ascii_case(name)) {
            return Err("duplicate target name".into());
        }
        Ok(())
    }

    /// Prüft das Ziel `i`: erst den Namen, dann die Adresse. `Err` ist das Feld (`name` oder `address`) und die Meldung
    /// ohne Feldnamen. Eine Quelle für `Config::validate` und das Einstellungsfenster, das dieselben Meldungen schon
    /// beim Tippen zeigt (Feld für Feld über [`DiagnoseCfg::check_ping_target_name`] und
    /// [`PingTargetEntry::check_address`]).
    pub fn check_ping_target(&self, i: usize) -> Result<(), (&'static str, String)> {
        self.check_ping_target_name(i).map_err(|m| ("name", m))?;
        PingTargetEntry::check_address(&self.ping_targets[i].address).map_err(|m| ("address", m))
    }

    /// Ordner des Temperaturloggers als Pfad (`~` aufgelöst); `None`, wenn keiner eingetragen ist.
    pub fn temp_log_path(&self) -> Option<PathBuf> {
        let dir = self.temp_log_dir.trim();
        (!dir.is_empty()).then(|| expand_tilde(dir))
    }

    /// Prüft `temp_log_dir`: leer (kein Logger) oder ohne Steuerzeichen, absolut oder mit `~/`, ohne `..` (die Proben
    /// lesen nur unter einem festen Ordner). Fehlertext ohne Feldnamen.
    pub fn check_temp_log_dir(dir: &str) -> Result<(), String> {
        if dir.trim().is_empty() {
            return Ok(());
        }
        PaletteCfg::check_root(dir)?;
        if Path::new(dir).components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            return Err("must not contain ..".into());
        }
        Ok(())
    }
}

/// The value of `region` that follows the system locale (the default).
pub const REGION_AUTO: &str = "auto";
/// The values of `region`.
pub const REGIONS: [&str; 4] = [REGION_AUTO, "DE", "AT", "CH"];

/// The locale variables `region = "auto"` reads, strongest first. The region is about formats (numbers, currency, time,
/// quotes, spelling), so the category of the formats counts, not the language of the messages (`LC_MESSAGES`): a
/// system with English messages and Swiss formats is Swiss. `LC_MONETARY` is the one that carries the region of a
/// "Formats" setting of a desktop; `LANG` is the fallback.
pub const LOCALE_VARIABLES: [&str; 3] = ["LC_ALL", "LC_MONETARY", "LANG"];

/// The first of [`LOCALE_VARIABLES`] that `get` knows and that is not empty, empty without any. A pure function so the
/// order can be tested without touching the environment.
pub fn locale_from(get: impl Fn(&str) -> Option<String>) -> String {
    LOCALE_VARIABLES.iter().filter_map(|k| get(k)).find(|v| !v.trim().is_empty()).unwrap_or_default()
}

/// The locale this process runs in ([`locale_from`] on the environment). Only the locale names are read.
pub fn system_locale() -> String {
    locale_from(|k| std::env::var(k).ok())
}

/// The region of the system locale (`de_AT.UTF-8` → AT, `de_CH` → CH, anything else → DE).
pub fn system_region() -> Region {
    Region::from_locale(&system_locale())
}

/// Whether `auto` falls back to the time zone when no German locale is set. **On** (decision of 19.12.2026): a system
/// in `Europe/Vienna` with an English locale writes Austrian forms, one in `Europe/Zurich` or `Europe/Vaduz` Swiss
/// ones (see [`auto_region`]). A German locale always decides first.
pub const TIMEZONE_FALLBACK: bool = true;

/// The region of a time zone name: `Europe/Vienna` is Austria, `Europe/Zurich` and `Europe/Vaduz` are Switzerland
/// (Liechtenstein writes without `ß` and pays in francs); every other zone says nothing.
pub fn region_from_timezone(zone: &str) -> Option<Region> {
    match zone.trim() {
        "Europe/Vienna" => Some(Region::At),
        "Europe/Zurich" | "Europe/Vaduz" => Some(Region::Ch),
        _ => None,
    }
}

/// The time zone of this system: `TZ` (a zone name, with or without a leading `:`), else the target of
/// `/etc/localtime` below `zoneinfo/`. `None` when neither gives a name.
pub fn system_timezone() -> Option<String> {
    let from_env = std::env::var("TZ").ok().map(|v| v.trim().trim_start_matches(':').to_string()).filter(|v| !v.is_empty());
    from_env.or_else(|| {
        let target = std::fs::read_link("/etc/localtime").ok()?;
        let target = target.to_string_lossy().into_owned();
        target.split_once("zoneinfo/").map(|(_, zone)| zone.to_string())
    })
}

/// The region `auto` stands for on this system: the locale, then the time zone ([`TIMEZONE_FALLBACK`]).
pub fn system_auto_region() -> Region {
    auto_region(&system_locale(), system_timezone().as_deref(), TIMEZONE_FALLBACK)
}

/// The region `auto` stands for. A German locale decides (`de_AT`, `de_CH`, `de_DE`); without one, with `fallback` on
/// and a time zone that names a region, the zone decides; otherwise Germany. [`Config::region`] passes
/// [`TIMEZONE_FALLBACK`] (on).
pub fn auto_region(locale: &str, timezone: Option<&str>, fallback: bool) -> Region {
    if fallback && !Region::is_german_locale(locale) {
        if let Some(region) = timezone.and_then(region_from_timezone) {
            return region;
        }
    }
    Region::from_locale(locale)
}

/// Standard und Obergrenze für `max_gain_db` (Verstärkung leiser Eingänge, `gain.rs`)
pub const DEFAULT_MAX_GAIN_DB: u32 = 30;
pub const MAX_GAIN_DB_LIMIT: u32 = limits::MAX_GAIN_DB.1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub model: String,
    pub vad_model: String,
    pub language: String,
    /// Region of the German voice commands and spelling (decision D5): `DE`, `AT`, `CH`, or `auto` (the default) for
    /// the region of the system locale (`de_AT`, `de_CH`; without a German locale the time zone: `Europe/Vienna` is AT, `Europe/Zurich` and `Europe/Vaduz` CH; otherwise DE). `CH` writes `ss` for `ß`, Swiss quotes and
    /// numbers; `AT` and `CH` add their own command words. Read it with [`Config::region`].
    pub region: String,
    /// Pulse-Quelle, leer = Default
    pub source: String,
    /// Höchste automatische Verstärkung leiser Eingänge vor VAD und Whisper in dB, 0 = aus (`gain.rs`)
    pub max_gain_db: u32,
    pub threads: usize,
    /// Mindestabstand zwischen Zwischen-Durchläufen
    pub step_ms: u64,
    /// Pause, nach der eine Phrase festgeschrieben wird
    pub commit_silence_ms: u64,
    pub max_phrase_ms: u64,
    /// Modell nach so viel Leerlauf entladen, 0 = nie
    pub idle_unload_s: u64,
    pub final_beam_size: usize,
    /// Längste Aufnahme in Sekunden, danach wie `stop`; 0 = unbegrenzt
    pub max_listen_s: u64,
    pub initial_prompt: String,
    /// Whisper only: put the neutral example sentence of the German command words (`dictate_finish::vocabulary::COMMAND_PROMPT`,
    /// P3 of `PLAN-german-commands.md`, decision D12) in front of the prompt, for German dictation. Off (decision Daniel,
    /// 19.12.2026), also for existing files without the key: it lifts the commands Whisper writes as marks but makes
    /// read-aloud text slightly worse. Parakeet takes no prompt and ignores it.
    pub command_prompt: bool,
    pub blocklist: Vec<String>,
    /// Spendenlink für die Support-Seite
    pub support_url: String,
    pub features: FeaturesCfg,
    pub overlay: OverlayCfg,
    pub typing: TypingCfg,
    pub history: HistoryCfg,
    pub vocabulary: VocabularyCfg,
    pub profiles: Vec<ProfileCfg>,
    pub ai: AiCfg,
    pub actions: ActionsCfg,
    pub palette: PaletteCfg,
    pub diagnose: DiagnoseCfg,
}

// The model constants and path helpers stay reachable under the old path.
pub use dictate_models::{
    default_model_id, expand_tilde, is_parakeet_path, models_dir, no_onnx_message, onnx_available, parakeet_int8_path, NO_ONNX, PARAKEET_INT8_ID,
    SILERO_VAD_FILE, SILERO_VAD_ID, WHISPER_DEFAULT_ID,
};

fn default_model_entry_path(name: &str) -> String {
    if dirs::data_dir().is_some_and(|dir| dirs::home_dir().is_some_and(|home| dir == home.join(".local/share"))) {
        format!("~/.local/share/dictate/models/{name}")
    } else {
        models_dir().join(name).display().to_string()
    }
}

/// Standardmodell der gebauten Fassung. Explizite Pfade in der Konfiguration gehen vor.
pub fn default_model() -> String {
    if default_model_id() == PARAKEET_INT8_ID {
        parakeet_int8_path().display().to_string()
    } else {
        default_model_entry_path("ggml-large-v3-turbo-q5_0.bin")
    }
}

/// Lege das für Parakeet ebenfalls benötigte VAD-Modell zum Katalogordner.
pub fn default_vad_model() -> String {
    if default_model_id() == PARAKEET_INT8_ID {
        models_dir().join(SILERO_VAD_FILE).display().to_string()
    } else {
        default_model_entry_path(SILERO_VAD_FILE)
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            model: default_model(),
            vad_model: default_vad_model(),
            language: "de".into(),
            region: REGION_AUTO.into(),
            source: String::new(),
            max_gain_db: DEFAULT_MAX_GAIN_DB,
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
            features: FeaturesCfg::default(),
            overlay: OverlayCfg::default(),
            typing: TypingCfg::default(),
            history: HistoryCfg::default(),
            vocabulary: VocabularyCfg::default(),
            profiles: Vec::new(),
            ai: AiCfg::default(),
            actions: ActionsCfg::default(),
            palette: PaletteCfg::default(),
            diagnose: DiagnoseCfg::default(),
        }
    }
}

/// Wie sich eine Konfigurationsänderung im laufenden Daemon auswirkt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReloadKind {
    /// Sofort wirksam
    Live,
    /// Modell wird im Hintergrund neu geladen (Zustand `loading`)
    Model,
}

impl ReloadKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ReloadKind::Live => "live",
            ReloadKind::Model => "model",
        }
    }
}

/// Modell-, VAD-, Sprach- und Thread-Änderungen erfordern ein neues Laden des Modells, alles andere gilt sofort.
/// `region` is written the way it is spoken: `ch`, ` At ` and `AUTO` are the values `CH`, `AT` and `auto`. Anything
/// else is left for [`Config::validate`] to reject.
fn normalize_region(v: &mut Value) {
    let Some(Value::String(region)) = v.get_mut("region") else { return };
    let trimmed = region.trim();
    if trimmed.eq_ignore_ascii_case(REGION_AUTO) {
        *region = REGION_AUTO.to_string();
    } else if let Some(r) = Region::from_code(trimmed) {
        *region = r.code().to_string();
    }
}

pub fn reload_kind(old: &Config, new: &Config) -> ReloadKind {
    if old.model != new.model || old.vad_model != new.vad_model || old.language != new.language || old.threads != new.threads {
        ReloadKind::Model
    } else {
        ReloadKind::Live
    }
}

/// Held while the settings of dictation are saved
enum SaveLock {
    /// `dictate.toml` is the file to write
    Own(Lock),
    /// The old file is, as long as there is no `dictate.toml`. `None`: it cannot be locked ([`ConfigSet::lock_old`])
    Old(#[allow(dead_code)] Option<OldLock>),
}

impl Config {
    /// Standardpfad der Konfigurationsdatei.
    pub fn default_path() -> PathBuf {
        dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("dictate/config.toml")
    }

    /// Lädt die Datei; fehlt sie, gelten die Defaults. `path = None` nimmt den Standardpfad. The new files next to it take
    /// the place of their sections ([`ConfigSet`]); the file of a tool is not read here, its section has the defaults then. A
    /// `dictate.toml` that a program has written and that is gone is an error: the old file holds what the user has replaced.
    pub fn load(path: Option<&Path>) -> Result<Config> {
        let p = path.map(Path::to_path_buf).unwrap_or_else(Config::default_path);
        // Fehlt eine ausdrücklich angegebene Datei, ist das ein Fehler
        if path.is_some() && !ConfigSet::of(&p).has(File::Dictate) && !ConfigSet::of(&p).lost(File::Dictate) {
            std::fs::metadata(&p).with_context(|| format!("reading {}", p.display()))?;
        }
        Config::load_or_default(&p)
    }

    /// [`Config::load`] for a file that may be missing: then the defaults apply.
    pub fn load_or_default(path: &Path) -> Result<Config> {
        Config::from_set(&ConfigSet::of(path), None)
    }

    /// The configuration of `set`, with `text` in the place of the file of dictation if there is one.
    fn from_set(set: &ConfigSet, text: Option<&str>) -> Result<Config> {
        let own_files = [File::Dictate].into_iter().chain(SECTIONS);
        if text.is_none() && !own_files.into_iter().any(|f| set.has(f) || set.lost(f)) {
            // nobody has new files: read the old one as ever, with the same messages
            return match std::fs::read_to_string(set.base()) {
                Ok(s) => Config::from_toml(&s).with_context(|| format!("parsing {}", set.base().display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
                Err(e) => Err(e).with_context(|| format!("reading {}", set.base().display())),
            };
        }
        let own = set.has(File::Dictate).then_some(File::Dictate);
        let mut composed = set.for_dictation(text.map(|t| (own, t))).map_err(anyhow::Error::msg)?;
        // the window of a tool may remove a mode that a profile still names: dictation goes on, and an AI call with that mode
        // answers that it is unknown
        let elsewhere = composed.has(File::Ai) || composed.ai_off.is_some();
        if let Some(section) = composed.doc.get("ai").filter(|_| composed.has(File::Ai)) {
            // Check the separate section in isolation. A bad dictation setting must still stop the load.
            let ai = serde_json::to_value(section)?;
            if dictate_ai_config::ai_section(Some(ai), &|key| composed.line_of(key)).is_err() {
                composed.doc.remove("ai");
                composed.ai_off = Some("AI is off because ai.toml contains invalid settings. Correct the file".into());
            }
        }
        let mut config = Config::from_table(std::mem::take(&mut composed.doc), &|_| elsewhere, &|key| composed.line_of(key)).map_err(|e| {
            let home = e.downcast_ref::<ConfigError>().map_or_else(|| set.dictation_file(), |c| set.home_of(&c.field));
            e.context(format!("parsing {}", home.display()))
        })?;
        // the default mode is lost as well, so a dictation would not even ask for a correction: the daemon says it instead
        config.ai.off = composed.ai_off.take().map(|why| format!("{why}, then restart dictation"));
        Ok(config)
    }

    /// TOML lesen und prüfen. Fehler tragen den Feldpfad (`ConfigError` im anyhow-Fehler).
    ///
    /// Die Datei speichert KI-Modi und Aktions-Prompts als Abweichungen von den eingebauten Vorgaben: `[ai.modes]`
    /// ergänzt bzw. überschreibt [`BUILTIN_MODES`] je Modus, `ai.removed_modes` entfernt eingebaute Modi,
    /// `[actions.prompts]` überschreibt einzelne Aktionen. Eine ältere Datei, deren `[ai.modes]` alle Modi enthält
    /// (so schrieb sie das Einstellungsfenster bis Oktober 2026), liest sich daher gleich; Einträge, die wortgleich
    /// der heutigen Vorgabe sind, entfallen beim nächsten Speichern.
    pub fn from_toml(s: &str) -> Result<Config> {
        Config::from_table(dictate_config_files::parse(s).map_err(anyhow::Error::msg)?, &|_| false, &|key| dictate_config_files::line_of(s, key))
    }

    /// `unknown_mode_ok`: whether this profile may name a mode that `[ai.modes]` does not have. `line_of`: the line of a key in
    /// the file that `v` comes from.
    fn from_table(v: toml::Table, unknown_mode_ok: &dyn Fn(&ProfileCfg) -> bool, line_of: LineOf) -> Result<Config> {
        let mut json = serde_json::to_value(v).context("converting TOML")?;
        expand_modes(&mut json)?;
        Ok(Config::from_value_in(json, unknown_mode_ok, line_of)?)
    }

    /// Aus einem JSON-Wertebaum (`get_config`/`set_config`, TOML-Zwischenform nach [`expand_modes`]); fehlende
    /// Schlüssel gelten als Default, der alte Top-Level-Schlüssel `trailing_space` als Alias für
    /// `typing.trailing_space`. `ai.modes` ist hier die vollständige Liste der Modi; fehlende eingebaute Aktions-
    /// Prompts werden mit der Vorgabe ergänzt (Aktionen lassen sich nicht entfernen).
    pub fn from_value(v: Value) -> Result<Config, ConfigError> {
        Config::from_value_in(v, &|_| false, &|_| None)
    }

    fn from_value_in(mut v: Value, unknown_mode_ok: &dyn Fn(&ProfileCfg) -> bool, line_of: LineOf) -> Result<Config, ConfigError> {
        migrate_alias(&mut v);
        normalize_region(&mut v);
        fill_action_prompts(&mut v);
        let c: Config = serde_path_to_error::deserialize(v).map_err(|e| {
            use serde_path_to_error::Segment;
            let steps = e.path().iter().map(|s| match s {
                Segment::Seq { index } => Step::Index(*index),
                Segment::Map { key } | Segment::Enum { variant: key } => Step::Name(key),
                Segment::Unknown => Step::Unknown,
            });
            let e = refused(&steps.collect::<Vec<_>>(), &e.inner().to_string(), line_of);
            ConfigError { field: e.field, msg: e.msg }
        })?;
        c.validate_in(unknown_mode_ok, line_of)?;
        Ok(c)
    }

    /// Vollständige Konfiguration als JSON (alle Defaults enthalten), für `get_config`.
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).expect("Config serialisierbar")
    }

    /// Prüft Wertebereiche und Querverweise; der Fehler nennt den Feldpfad.
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.validate_in(&|_| false, &|_| None)
    }

    fn validate_in(&self, unknown_mode_ok: &dyn Fn(&ProfileCfg) -> bool, line_of: LineOf) -> Result<(), ConfigError> {
        fn range<T: PartialOrd + fmt::Display>(field: &str, v: T, (lo, hi): (T, T)) -> Result<(), ConfigError> {
            if v < lo || v > hi {
                return err(field, format!("must be between {lo} and {hi}, got {v}"));
            }
            Ok(())
        }
        fn one_of(field: &str, v: &str, allowed: &[&str]) -> Result<(), ConfigError> {
            if !allowed.contains(&v) {
                return err(field, format!("must be one of {}", allowed.join(", ")));
            }
            Ok(())
        }
        fn lang_ok(v: &str) -> bool {
            v == "auto" || ((2..=3).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_lowercase()))
        }
        fn http_url(field: &str, v: &str) -> Result<(), ConfigError> {
            if !(v.starts_with("http://") || v.starts_with("https://")) {
                return err(field, "must start with http:// or https://");
            }
            Ok(())
        }

        if self.model.trim().is_empty() {
            return err("model", "must not be empty");
        }
        if self.vad_model.trim().is_empty() {
            return err("vad_model", "must not be empty");
        }
        if !lang_ok(&self.language) {
            return err("language", "must be \"auto\" or a language code like \"de\"");
        }
        one_of("region", &self.region, &REGIONS)?;
        range("threads", self.threads, limits::THREADS)?;
        range("max_gain_db", self.max_gain_db, limits::MAX_GAIN_DB)?;
        range("step_ms", self.step_ms, limits::STEP_MS)?;
        range("commit_silence_ms", self.commit_silence_ms, limits::COMMIT_SILENCE_MS)?;
        range("max_phrase_ms", self.max_phrase_ms, limits::MAX_PHRASE_MS)?;
        range("idle_unload_s", self.idle_unload_s, limits::IDLE_UNLOAD_S)?;
        range("final_beam_size", self.final_beam_size, limits::FINAL_BEAM_SIZE)?;
        range("max_listen_s", self.max_listen_s, limits::MAX_LISTEN_S)?;
        if self.initial_prompt.chars().count() > 4000 {
            return err("initial_prompt", "must not be longer than 4000 characters");
        }
        for (i, b) in self.blocklist.iter().enumerate() {
            if b.trim().is_empty() {
                return err(format!("blocklist[{i}]"), "must not be empty");
            }
        }
        if !self.support_url.is_empty() {
            http_url("support_url", &self.support_url)?;
        }

        one_of("overlay.position", &self.overlay.position, &["bottom", "top"])?;
        range("overlay.max_width", self.overlay.max_width, limits::OVERLAY_MAX_WIDTH)?;
        if !self.overlay.opacity.is_finite() {
            return err("overlay.opacity", "must be a number between 0 and 1");
        }
        range("overlay.opacity", self.overlay.opacity, limits::OVERLAY_OPACITY)?;
        range("overlay.bottom_margin", self.overlay.bottom_margin, limits::OVERLAY_BOTTOM_MARGIN)?;
        range("typing.delay_ms", self.typing.delay_ms, limits::TYPING_DELAY_MS)?;
        one_of("typing.output", &self.typing.output, &["paste", "type"])?;
        for (i, c) in self.typing.keyboard_only_app_ids.iter().enumerate() {
            if c.trim().is_empty() {
                return err(format!("typing.keyboard_only_app_ids[{i}]"), "must not be empty");
            }
        }
        range("history.max_entries", self.history.max_entries, limits::HISTORY_MAX_ENTRIES)?;
        range("history.retention_days", self.history.retention_days, limits::HISTORY_RETENTION_DAYS)?;

        for (i, t) in self.vocabulary.terms.iter().enumerate() {
            if t.trim().is_empty() {
                return err(format!("vocabulary.terms[{i}]"), "must not be empty");
            }
        }
        for k in self.vocabulary.replacements.keys() {
            if k.trim().is_empty() {
                return err("vocabulary.replacements", "a replacement needs a non-empty source phrase");
            }
        }

        // the checks of the section itself live with its type, so that dictate-text applies the same ones (block 8)
        self.ai.check().map_err(|e| ConfigError { field: e.field, msg: e.msg })?;

        let a = &self.actions;
        range("actions.timeout_ms", a.timeout_ms, limits::ACTIONS_TIMEOUT_MS)?;
        range("actions.max_chars", a.max_chars, limits::ACTIONS_CHARS)?;
        one_of("actions.secrets", &a.secrets, &["local_only", "block"])?;
        if !a.language.is_empty() && !lang_ok(&a.language) {
            return err("actions.language", "must be empty, \"auto\" or a language code");
        }
        for (i, c) in a.terminal_classes.iter().enumerate() {
            if c.trim().is_empty() {
                return err(format!("actions.terminal_classes[{i}]"), "must not be empty");
            }
        }
        for (name, text) in &a.prompts {
            if !ACTION_PROMPTS.iter().any(|(n, _)| n == name) {
                let known: Vec<&str> = ACTION_PROMPTS.iter().map(|(n, _)| *n).collect();
                return err("actions.prompts", unknown_key("action", name, &known, line_of(&["actions", "prompts", name])));
            }
            if text.trim().is_empty() {
                return err(format!("actions.prompts.{name}"), "must not be empty");
            }
        }

        let pal = &self.palette;
        range("palette.project_depth", pal.project_depth, PALETTE_DEPTH_RANGE)?;
        if pal.project_roots.len() > PALETTE_MAX_ROOTS {
            return err("palette.project_roots", format!("at most {PALETTE_MAX_ROOTS} roots, got {}", pal.project_roots.len()));
        }
        for (i, r) in pal.project_roots.iter().enumerate() {
            if let Err(m) = PaletteCfg::check_root(r) {
                return err(format!("palette.project_roots[{i}]"), m);
            }
        }
        if let Err(m) = PaletteCfg::check_search_url(&pal.web_search_url) {
            return err("palette.web_search_url", m);
        }
        range("palette.timeout_ms", pal.timeout_ms, PALETTE_TIMEOUT_RANGE)?;
        if pal.model.chars().any(char::is_control) {
            return err("palette.model", "must not contain control characters");
        }
        for (name, argv) in [
            ("terminal", &pal.terminal),
            ("project_command", &pal.project_command),
            ("clipboard_command", &pal.clipboard_command),
            ("emoji_command", &pal.emoji_command),
        ] {
            match PaletteCfg::check_argv(argv) {
                Ok(()) => {}
                Err((Some(i), m)) => return err(format!("palette.{name}[{i}]"), m),
                Err((None, m)) => return err(format!("palette.{name}"), m),
            }
        }

        let d = &self.diagnose;
        if d.model.chars().any(char::is_control) {
            return err("diagnose.model", "must not contain control characters");
        }
        range("diagnose.timeout_ms", d.timeout_ms, DIAGNOSE_TIMEOUT_RANGE)?;
        range("diagnose.report_kib", d.report_kib, DIAGNOSE_REPORT_KIB_RANGE)?;
        range("diagnose.rounds", d.rounds, DIAGNOSE_ROUNDS_RANGE)?;
        if let Err(m) = DiagnoseCfg::check_temp_log_dir(&d.temp_log_dir) {
            return err("diagnose.temp_log_dir", m);
        }
        if d.ping_targets.len() > DIAGNOSE_MAX_PING_TARGETS {
            return err("diagnose.ping_targets", format!("at most {DIAGNOSE_MAX_PING_TARGETS} targets, got {}", d.ping_targets.len()));
        }
        for i in 0..d.ping_targets.len() {
            if let Err((field, m)) = d.check_ping_target(i) {
                return err(format!("diagnose.ping_targets[{i}].{field}"), m);
            }
        }

        for (i, p) in self.profiles.iter().enumerate() {
            let at = |f: &str| format!("profiles[{i}].{f}");
            if p.name.trim().is_empty() {
                return err(at("name"), "must not be empty");
            }
            if self.profiles[..i].iter().any(|q| q.name.eq_ignore_ascii_case(&p.name)) {
                return err(at("name"), "duplicate profile name");
            }
            for (j, c) in p.match_class.iter().enumerate() {
                if c.trim().is_empty() {
                    return err(format!("profiles[{i}].match_class[{j}]"), "must not be empty");
                }
            }
            one_of(&at("punctuation"), &p.punctuation, &["keep", "strip"])?;
            if !p.language.is_empty() && !lang_ok(&p.language) {
                return err(at("language"), "must be empty, \"auto\" or a language code");
            }
            if !p.ai_mode.is_empty() && !self.ai.modes.contains_key(&p.ai_mode) && !unknown_mode_ok(p) {
                return err(at("ai_mode"), "unknown mode (see [ai.modes])");
            }
            if p.model.chars().any(char::is_control) {
                return err(at("model"), "must not contain control characters");
            }
            if !p.model.is_empty() && p.model.trim().is_empty() {
                return err(at("model"), "must be empty or a model path");
            }
        }
        Ok(())
    }

    /// Strengere Prüfung für Einstellungen, die gespeichert werden sollen (`set_config`, Einstellungsfenster ohne
    /// Daemon), zusätzlich zu [`Config::validate`]: Ist die KI eingeschaltet (Diktat oder Textaktionen), braucht sie ein
    /// Modell, und jedes Modell (`ai.model`, `ai.mode_models`, `actions.model`) muss zum Server passen
    /// ([`AiCfg::check_model`]). Beim Laden gilt das nicht: eine ältere Datei soll das Diktat nicht blockieren, die KI
    /// meldet denselben Fehler dann beim Aufruf (`pipeline::ai`). Ein gesetztes `palette.model` muss bei
    /// eingeschalteter Palette ebenso zum Server passen (leer folgt `ai.model`; ohne Modell meldet der KI-Pfad der
    /// Palette den Fehler beim Aufruf, die lokale Palette braucht keins). Ebenso `diagnose.model` bei eingeschalteter
    /// Diagnose.
    ///
    /// Das Speichern prüft [`Config::validate_save`], das zusätzlich die Wahl eines Modells ablehnt, das diese Fassung
    /// nicht ausführen kann.
    pub fn validate_new(&self) -> Result<(), ConfigError> {
        self.validate_ai(None)
    }

    /// [`Config::validate_new`] next to `current`, the settings in effect: an address of an older version that is refused today
    /// ([`AiCfg::check_address`]) stops only a change of itself, and so do a key in the place of a model and a missing model. AI does
    /// not work with it and says why.
    fn validate_ai(&self, current: Option<&Config>) -> Result<(), ConfigError> {
        let check_model = |model: &str, old: &dyn Fn(&Config) -> &str| match self.ai.check_model(model) {
            Err(_) if is_key_model(model) && current.is_some_and(|c| old(c).trim() == model.trim()) => Ok(None),
            checked => checked,
        };
        if self.palette.enabled {
            if let Err(m) = check_model(&self.palette.model, &|c| &c.palette.model) {
                return err("palette.model", m);
            }
        }
        if self.diagnose.enabled {
            if let Err(m) = check_model(&self.diagnose.model, &|c| &c.diagnose.model) {
                return err("diagnose.model", m);
            }
        }
        if !(self.features.ai || self.features.actions) {
            return Ok(());
        }
        let ai = &self.ai;
        if current.is_none_or(|c| c.ai.endpoint.trim() != ai.endpoint.trim()) {
            ai.check_address().or_else(|m| err("ai.endpoint", m))?;
        }
        // a file without the model of a server that has no default loads, and its AI answers with that reason
        let missing_before = |c: &Config| c.ai == *ai && (c.features.ai, c.features.actions) == (self.features.ai, self.features.actions);
        if ai.effective_model().is_empty() && !current.is_some_and(missing_before) {
            return err("ai.model", format!("is required: {} has no default model, enter the name of one of its models", ai.server_name()));
        }
        if let Err(m) = check_model(ai.effective_model(), &|c| c.ai.effective_model()) {
            return err("ai.model", m);
        }
        for (name, model) in &ai.mode_models {
            if let Err(m) = check_model(model, &|c| c.ai.mode_models.get(name).map_or("", String::as_str)) {
                return err(ai.mode_model_field(name), m);
            }
        }
        if let Err(m) = check_model(&self.actions.model, &|c| &c.actions.model) {
            return err("actions.model", m);
        }
        Ok(())
    }

    /// [`Config::validate_new`] für Einstellungen, die gespeichert werden sollen, gegenüber der bisher gespeicherten
    /// Konfiguration `current` (`None` = unbekannt, etwa eine unlesbare Datei). Ein Modell, das diese Fassung nicht
    /// ausführen kann (Parakeet ohne ONNX), scheitert am Feld, wenn die Einstellungen es erst wählen, nicht erst beim Start.
    /// Steht es schon so in `current`, bleibt es, wie es ist: sonst ließe sich nichts Übriges mehr speichern, bis ein
    /// anderes Modell gewählt ist. Den Grund zeigt das Einstellungsfenster am Modell und der Start meldet ihn.
    /// `validate` prüft das nicht, weil es auch beim Laden läuft und eine ältere Datei weiter laden muss.
    pub fn validate_save(&self, current: Option<&Config>) -> Result<(), ConfigError> {
        self.validate_ai(current)?;
        self.validate_speech_models(current)
    }

    fn validate_speech_models(&self, current: Option<&Config>) -> Result<(), ConfigError> {
        let chosen = self.model_path();
        if !onnx_available() && is_parakeet_path(&chosen) && current.is_none_or(|c| c.model_path() != chosen) {
            return err("model", no_onnx_message());
        }
        for (i, p) in self.profiles.iter().enumerate() {
            let raw = p.model.trim();
            if raw.is_empty() {
                continue;
            }
            let chosen = expand_tilde(raw);
            let unchanged = current.is_some_and(|c| {
                c.profiles
                    .iter()
                    .find(|old| old.name.eq_ignore_ascii_case(&p.name))
                    .is_some_and(|old| !old.model.trim().is_empty() && expand_tilde(old.model.trim()) == chosen)
            });
            if !onnx_available() && is_parakeet_path(&chosen) && !unchanged {
                return err(format!("profiles[{i}].model"), no_onnx_message());
            }
        }
        Ok(())
    }

    /// The settings `v` that a user wants to save to the configuration at `path` (`None`: nowhere), checked against the ones in
    /// effect, `current` (`None`: unknown). Once `ai.toml` exists, the window of a tool changes it without dictation: a mode
    /// that a profile names and a model that a tool uses may be missing there. That blocks only a change of these settings.
    /// Switching AI off is never blocked.
    pub fn from_request(v: Value, current: Option<&Config>, path: Option<&Path>) -> Result<Config, ConfigError> {
        let ai_elsewhere = |p: &Path| ConfigSet::of(p).has(File::Ai) || ConfigSet::of(p).lost(File::Ai);
        let known = current.filter(|_| path.is_some_and(ai_elsewhere));
        let mut c =
            Config::from_value_in(v, &|p| known.is_some_and(|k| k.profiles.iter().any(|old| old.name == p.name && old.ai_mode == p.ai_mode)), &|_| None)?;
        // in no request, and no change of the settings
        c.ai.off = current.and_then(|k| k.ai.off.clone());
        if known.is_some_and(|k| k.ai_choices() == c.ai_choices()) || current.is_some_and(|k| c.only_switches_ai_off(k)) {
            c.validate_speech_models(current)?;
        } else {
            c.validate_save(current)?;
        }
        if let (Some(current), Some(path)) = (current, path) {
            c.check_ours(current, path)?;
        }
        Ok(c)
    }

    /// Everything that [`Config::validate_new`] looks at.
    fn ai_choices(&self) -> impl PartialEq + '_ {
        (self.ai_switches(), &self.ai, &self.actions.model, &self.palette.model, &self.diagnose.model)
    }

    /// Everything that uses AI.
    fn ai_switches(&self) -> [bool; 4] {
        [self.features.ai, self.features.actions, self.palette.enabled, self.diagnose.enabled]
    }

    /// Whether `self` differs from `before` in what [`Config::validate_new`] looks at only by switches that are off now.
    fn only_switches_ai_off(&self, before: &Config) -> bool {
        let (now, then) = (self.ai_switches(), before.ai_switches());
        let mut same = self.clone();
        (same.features.ai, same.features.actions, same.palette.enabled, same.diagnose.enabled) = then.into();
        now != then && now.iter().zip(then).all(|(now, then)| *now <= then) && same.ai_choices() == before.ai_choices()
    }

    /// Profil für die `app_id` `app`: das erste mit passender `match_class`, sonst das Profil `default`, sonst keins.
    /// Ignoriert `features.profiles`; das prüft der Aufrufer.
    pub fn profile_for(&self, app: Option<&str>) -> Option<&ProfileCfg> {
        dictate_finish::profile::find(&self.profiles, app)
    }

    pub fn model_path(&self) -> PathBuf {
        expand_tilde(&self.model)
    }

    /// The region of the voice commands and spelling for the locale `locale`: the key `region`, or with `auto` the
    /// region of the locale (decision D5). A value that is none of the four cannot pass [`Config::validate`] and counts
    /// as `auto`.
    pub fn region_in(&self, locale: &str) -> Region {
        Region::from_code(&self.region).unwrap_or_else(|| auto_region(locale, None, false))
    }

    /// [`Config::region_in`] for the locale of this process; `auto` uses the locale, then the time zone ([`TIMEZONE_FALLBACK`]).
    pub fn region(&self) -> Region {
        match Region::from_code(&self.region) {
            Some(region) => region,
            None => system_auto_region(),
        }
    }

    /// Clone of this config pointing at `model` (used for per-profile model loading and checks).
    pub fn with_model(&self, model: &str) -> Config {
        Config { model: model.trim().to_string(), ..self.clone() }
    }

    pub fn vad_model_path(&self) -> PathBuf {
        expand_tilde(&self.vad_model)
    }

    /// TOML-Text dieser Konfiguration auf Basis des bisherigen Dateiinhalts `existing` (leer = neue Datei):
    /// Kommentare und Reihenfolge bleiben, geschrieben werden nur Schlüssel, die vom Default abweichen oder
    /// schon in `existing` stehen.
    pub fn render_toml(&self, existing: &str) -> Result<String> {
        self.render(existing, false, &[])
    }

    /// [`Config::render_toml`] in the shape of `dictate.toml` (`own_file`) or of the old file. The old file keeps the sections
    /// of `moved` as they are: their settings stand in files of their own.
    fn render(&self, existing: &str, own_file: bool, moved: &[File]) -> Result<String> {
        // the reader names the line; the message of `toml_edit` would quote it
        dictate_config_files::parse(existing).map_err(anyhow::Error::msg).context("parsing existing config")?;
        let mut doc: DocumentMut = existing.parse().map_err(|_| anyhow::anyhow!("parsing existing config: not a valid TOML file"))?;
        let mut new = toml_edit::ser::to_document(self).context("serializing config")?;
        normalize(new.as_table_mut());
        if self.profiles.is_empty() {
            new.insert("profiles", Item::ArrayOfTables(toml_edit::ArrayOfTables::new()));
        }
        self.keep_only_overrides(&mut new);
        // Vorgaben in Dateiform: Modi und Aktions-Prompts stehen dort nur als Abweichungen, ihre Vorgabe ist „nichts“
        let mut dflt = Config::default().to_json();
        for (section, key) in [("ai", "modes"), ("actions", "prompts")] {
            if let Some(t) = dflt.get_mut(section).and_then(Value::as_object_mut) {
                t.remove(key);
            }
        }

        if own_file {
            self.shape_of_dictate_toml(&mut new, &mut dflt);
        } else {
            self.keep_moved_sections(&doc, &mut new, moved);
        }

        // Alter Modus als Text in `overlay.transparency` (X11, bis W7): entfernen, damit die Datei danach nur eine
        // Abweichung als Wahrheitswert trägt (sonst bliebe `transparency = true` stehen, obwohl das die Vorgabe ist)
        if let Some(Item::Table(o)) = doc.get_mut("overlay") {
            if o.get("transparency").and_then(Item::as_str).is_some() {
                o.remove("transparency");
            }
        }

        // Alter Schlüssel `trailing_space` ohne `typing.trailing_space`: an Ort und Stelle aktualisieren statt
        // die Datei stillschweigend umzubauen
        let legacy = doc.get("trailing_space").is_some() && doc.get("typing").and_then(|t| t.get("trailing_space")).is_none();
        if legacy {
            if let Some(Item::Value(old)) = doc.get_mut("trailing_space") {
                if old.as_bool() != Some(self.typing.trailing_space) {
                    let decor = old.decor().clone();
                    *old = toml_edit::Value::from(self.typing.trailing_space);
                    *old.decor_mut() = decor;
                }
            }
            if let Some(Item::Table(t)) = new.get_mut("typing") {
                t.remove("trailing_space");
            }
        }
        merge_table(doc.as_table_mut(), new.as_table(), Some(&dflt), "", legacy);
        Ok(doc.to_string())
    }

    /// The settings `new` and the defaults `dflt` in the shape of `dictate.toml`: no section of a tool, the list of terminals
    /// under `typing`, and the version.
    fn shape_of_dictate_toml(&self, new: &mut DocumentMut, dflt: &mut Value) {
        let default_terminals = dflt["actions"]["terminal_classes"].take();
        for section in SECTIONS.iter().filter_map(|f| f.section()) {
            new.remove(section);
            dflt.as_object_mut().map(|d| d.remove(section));
        }
        if let Some(Item::Table(features)) = new.get_mut("features") {
            features.remove("actions");
        }
        if let Some(Item::Table(typing)) = new.get_mut("typing") {
            typing.insert("terminal_classes", self.terminals_item());
        }
        dflt["typing"]["terminal_classes"] = default_terminals;
        new.insert("schema_version", toml_edit::value(SCHEMA_VERSION));
    }

    /// Puts the sections of `moved` into `new` as they stand in the old file `doc`, so that writing leaves them alone. The
    /// list of terminals belongs to dictation and stays a setting of the old file.
    fn keep_moved_sections(&self, doc: &DocumentMut, new: &mut DocumentMut, moved: &[File]) {
        for f in moved {
            let Some(section) = f.section() else { continue };
            match doc.get(section) {
                Some(old) => new.insert(section, old.clone()),
                None => new.remove(section),
            };
            if *f == File::Actions {
                let old_switch = doc.get("features").and_then(|t| t.get("actions")).cloned();
                if let Some(Item::Table(features)) = new.get_mut("features") {
                    features.insert("actions", old_switch.unwrap_or_else(|| toml_edit::value(FeaturesCfg::default().actions)));
                }
                if let Item::Table(actions) = new.entry(section).or_insert_with(toml_edit::table) {
                    actions.insert("terminal_classes", self.terminals_item());
                }
            }
        }
    }

    fn terminals_item(&self) -> Item {
        toml_edit::value(self.actions.terminal_classes.iter().collect::<toml_edit::Array>())
    }

    /// The tools whose settings dictation does not write: those with a file of their own, and all of them once dictation
    /// has `dictate.toml` (the old file is not written any more). A lost file still owns its settings.
    fn not_ours(set: &ConfigSet) -> Vec<File> {
        SECTIONS.into_iter().filter(|f| set.has(File::Dictate) || set.has(*f) || set.lost(*f)).collect()
    }

    /// `self` with the settings of `files` taken from `from`; the list of terminals always stays that of `self`.
    fn with_tools_of(mut self, from: &Config, files: &[File]) -> Config {
        for f in files {
            match f {
                File::Ai => self.ai = from.ai.clone(),
                File::Palette => self.palette = from.palette.clone(),
                File::Diagnose => self.diagnose = from.diagnose.clone(),
                File::Actions => {
                    self.actions = ActionsCfg { terminal_classes: self.actions.terminal_classes, ..from.actions.clone() };
                    self.features.actions = from.features.actions;
                }
                File::Dictate | File::Text => {}
            }
        }
        self
    }

    /// Refuses a change of settings that dictation does not write to the configuration at `path`, naming the file that
    /// holds them, so no change is lost without a word. `current` is the configuration in effect.
    pub fn check_ours(&self, current: &Config, path: &Path) -> Result<(), ConfigError> {
        let set = ConfigSet::of(path);
        for f in Config::not_ours(&set) {
            if self.clone().with_tools_of(current, &[f]) != *self {
                let section = f.section().unwrap_or_default();
                let home = set.path(f).unwrap_or_default();
                return match set.has(f) {
                    true => err(section, format!("these settings are in {}, change them there", home.display())),
                    false if set.lost(f) => err(section, set.why_lost(f)),
                    // not the old file: dictation does not write it any more
                    false => err(section, format!("these settings belong in {}, which does not exist yet", home.display())),
                };
            }
        }
        Ok(())
    }

    /// Dateiform von `[ai.modes]` und `[actions.prompts]` in der serialisierten Konfiguration `doc`: nur Einträge,
    /// die von der eingebauten Vorgabe abweichen (wortgleich zählt als Vorgabe), dazu `ai.removed_modes` mit den
    /// entfernten eingebauten Modi. Leere Tabellen entfallen.
    fn keep_only_overrides(&self, doc: &mut DocumentMut) {
        if let Some(Item::Table(ai)) = doc.get_mut("ai") {
            if let Some(Item::Table(modes)) = ai.get_mut("modes") {
                modes.retain(|name, _| self.ai.modes.get(name).map(String::as_str) != builtin_mode(name));
                if modes.is_empty() {
                    ai.remove("modes");
                }
            }
            let removed: toml_edit::Array = BUILTIN_MODES.iter().map(|(n, _)| *n).filter(|n| !self.ai.modes.contains_key(*n)).collect();
            if !removed.is_empty() {
                ai.insert("removed_modes", toml_edit::value(removed));
            }
        }
        if let Some(Item::Table(actions)) = doc.get_mut("actions") {
            if let Some(Item::Table(prompts)) = actions.get_mut("prompts") {
                let builtin = |name: &str| ACTION_PROMPTS.iter().find(|(n, _)| *n == name).map(|(_, prompt)| *prompt);
                prompts.retain(|name, _| self.actions.prompts.get(name).map(String::as_str) != builtin(name));
                if prompts.is_empty() {
                    actions.remove("prompts");
                }
            }
        }
    }

    /// Saves `self`, made from `before`, the settings that the program had in effect, and returns what holds from then on: see
    /// [`Config::save_request`]. Without any file `self` is written as a whole.
    pub fn save_changes(self, before: &Config, path: &Path) -> Result<Config> {
        let wanted = self.to_json();
        Config::save_merged(&before.to_json(), &wanted, path, || Ok(self))
    }

    /// Saves the changes from `before` to `wanted`, both as [`Config::to_json`] writes them; a key that neither has stays as it
    /// is. The file of dictation is read under its lock, and only the fields that differ between the two change: what somebody
    /// has edited by hand meanwhile stays and takes effect with it, also the entries of a list such as the vocabulary
    /// ([`merge`]). A field that both have changed, each in its own way, is a [`ChangedTwice`] and nothing is written. A file
    /// with a mistake stays as it is. Without any file `wanted` is written as a whole.
    pub fn save_request(before: &Value, wanted: &Value, path: &Path) -> Result<Config> {
        Config::save_merged(before, wanted, path, || Config::from_request(wanted.clone(), Some(&Config::default()), Some(path)))
    }

    /// `whole`: what is written if there is no file.
    fn save_merged(before: &Value, wanted: &Value, path: &Path, whole: impl FnOnce() -> Result<Config, ConfigError>) -> Result<Config> {
        let set = ConfigSet::of(path);
        let lock = Config::lock(&set)?;
        let new = if matches!(lock, SaveLock::Old(_)) && std::fs::metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            whole()?
        } else {
            // without the field of a `ConfigError`: the mistake is in the file, not in what the user has just changed
            let now = Config::from_set(&set, None).map_err(|e| anyhow::anyhow!("{e:#}. Nothing saved, correct the file first"))?;
            let merged = merge::into_file(before, wanted, &now.to_json()).map_err(|field| ChangedTwice { file: set.home_of(&field), field })?;
            Config::from_request(merged, Some(&now), Some(path))?
        };
        new.save_locked(path, &set, lock)?;
        Ok(new)
    }

    /// Schreibt die Konfiguration atomar (temp + rename, Modus 0600) und erhält Kommentare der bestehenden Datei. Once
    /// `dictate.toml` exists, only that file is written; the settings of the tools are never written to it.
    pub fn save(&self, path: &Path) -> Result<()> {
        let set = ConfigSet::of(path);
        let lock = Config::lock(&set)?;
        self.save_locked(path, &set, lock)
    }

    /// The lock of the file that is to be written, taken before its content is read, so that no two writers mix their files. If
    /// the old file is split while this waits, it is the one of `dictate.toml`.
    fn lock(set: &ConfigSet) -> Result<SaveLock> {
        if !set.has(File::Dictate) {
            // whether it is lost shows only under the lock: a split marks the file before it writes it
            let old = set.lock_old().map_err(anyhow::Error::msg)?;
            if !set.has(File::Dictate) {
                Config::not_lost(set)?;
                return Ok(SaveLock::Old(old));
            }
        }
        let own = set.lock(File::Dictate).map_err(anyhow::Error::msg)?;
        Config::not_lost(set)?;
        if !set.has(File::Dictate) {
            anyhow::bail!("{} was removed meanwhile, nothing written", set.base().with_file_name(File::Dictate.name()).display());
        }
        Ok(SaveLock::Own(own))
    }

    /// A lost `dictate.toml` is no reason to write the old file again.
    fn not_lost(set: &ConfigSet) -> Result<()> {
        match set.lost(File::Dictate) {
            true => Err(anyhow::anyhow!("{}. Nothing saved", set.why_lost(File::Dictate))),
            false => Ok(()),
        }
    }

    fn save_locked(&self, path: &Path, set: &ConfigSet, lock: SaveLock) -> Result<()> {
        let own_file = matches!(lock, SaveLock::Own(_));
        let existing = if own_file {
            set.read(File::Dictate).map_err(anyhow::Error::msg)?.unwrap_or_default()
        } else {
            match std::fs::read_to_string(path) {
                Ok(s) => s,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
            }
        };
        let not_ours = Config::not_ours(set);
        let text = self.render(&existing, own_file, &not_ours)?;
        // Rundlauf: was wir schreiben, muss sich wieder zur selben Konfiguration lesen lassen
        let mut back = Config::from_set(set, Some(&text)).context("the rendered config does not parse back, nothing written")?;
        back.ai.off = self.ai.off.clone();
        if &back.with_tools_of(self, &not_ours) != self {
            anyhow::bail!("the rendered config differs from the settings after parsing, nothing written");
        }
        match lock {
            SaveLock::Own(lock) => set.write(File::Dictate, &text, &lock).map_err(anyhow::Error::msg),
            SaveLock::Old(_old) => write_atomic(path, text.as_bytes()),
        }
    }
}

/// `toml_edit::ser` erzeugt Inline-Tabellen; für lesbare Dateien daraus echte Tabellen (`[ai]`) und
/// `[[profiles]]` machen.
fn normalize(t: &mut Table) {
    for (_, item) in t.iter_mut() {
        let owned = std::mem::take(item);
        *item = match owned {
            Item::Value(toml_edit::Value::InlineTable(it)) => Item::Table(it.into_table()),
            Item::Value(toml_edit::Value::Array(a)) if !a.is_empty() && a.iter().all(|v| v.is_inline_table()) => {
                match Item::Value(toml_edit::Value::Array(a)).into_array_of_tables() {
                    Ok(aot) => Item::ArrayOfTables(aot),
                    Err(i) => i,
                }
            }
            other => other,
        };
        match item {
            Item::Table(st) => normalize(st),
            Item::ArrayOfTables(a) => a.iter_mut().for_each(normalize),
            _ => {}
        }
    }
}

/// The changes that a client asks for, from `before` (the sections as it had read them) to `wanted`, worked into `now`, the settings
/// in effect: the same rule as for a file changed by hand ([`Config::save_request`]). The error names the field that both have
/// changed, each in its own way.
pub fn merge_changes(before: &Value, wanted: &Value, now: &Value) -> Result<Value, String> {
    merge::into_file(before, wanted, now)
}

/// Alter Schlüssel `trailing_space` → `typing.trailing_space` (der neue Schlüssel gewinnt, wenn beide dastehen).
fn migrate_alias(v: &mut Value) {
    let Some(obj) = v.as_object_mut() else { return };
    let Some(old) = obj.remove("trailing_space") else { return };
    let typing = obj.entry("typing").or_insert_with(|| Value::Object(Default::default()));
    if let Some(t) = typing.as_object_mut() {
        t.entry("trailing_space").or_insert(old);
    }
}

/// Datei → Wertebaum für [`Config::from_value`]: `[ai.modes]` (Abweichungen) und `ai.removed_modes` werden mit
/// [`BUILTIN_MODES`] zur vollständigen Liste der Modi. Falsche Typen meldet danach serde mit dem Feldpfad.
fn expand_modes(v: &mut Value) -> Result<(), ConfigError> {
    let Some(ai) = v.get_mut("ai").and_then(Value::as_object_mut) else { return Ok(()) };
    // one implementation for dictation and dictate-text, which reads the same section (dictate-ai-config, block 8)
    dictate_ai_config::expand_modes(ai).map_err(|e| ConfigError { field: e.field, msg: e.msg })
}

/// Ergänzt in `actions.prompts` jede eingebaute Aktion ohne Eintrag mit ihrer Vorgabe.
fn fill_action_prompts(v: &mut Value) {
    let Some(prompts) = v.get_mut("actions").and_then(|a| a.get_mut("prompts")).and_then(Value::as_object_mut) else { return };
    for (name, prompt) in ACTION_PROMPTS {
        prompts.entry(name).or_insert_with(|| Value::String(prompt.to_string()));
    }
}

/// Tabellen, deren Schlüssel frei wählbar sind: sie werden nie schlüsselweise gegen einen Default gekürzt. Leer
/// bedeuten sie dasselbe wie fehlend (bei `ai.modes` und `actions.prompts` stehen in der Datei ohnehin nur
/// Abweichungen, siehe [`Config::keep_only_overrides`]) und entfallen.
fn is_map_path(path: &str) -> bool {
    dictate_ai_config::names_are_free(path)
}

/// TOML-Teilbaum als JSON, für den semantischen Vergleich (unabhängig von Formatierung und Kommentaren).
fn item_json(item: &Item) -> Value {
    match item {
        Item::None => Value::Null,
        Item::Value(v) => value_json(v),
        Item::Table(t) => table_json(t),
        Item::ArrayOfTables(a) => Value::Array(a.iter().map(table_json).collect()),
    }
}

fn table_json(t: &Table) -> Value {
    Value::Object(t.iter().map(|(k, v)| (k.to_string(), item_json(v))).collect())
}

fn value_json(v: &toml_edit::Value) -> Value {
    use toml_edit::Value as V;
    match v {
        V::String(s) => Value::String(s.value().clone()),
        V::Integer(i) => Value::from(*i.value()),
        V::Float(f) => serde_json::Number::from_f64(*f.value()).map(Value::Number).unwrap_or(Value::Null),
        V::Boolean(b) => Value::Bool(*b.value()),
        V::Datetime(d) => Value::String(d.value().to_string()),
        V::Array(a) => Value::Array(a.iter().map(value_json).collect()),
        V::InlineTable(t) => Value::Object(t.iter().map(|(k, v)| (k.to_string(), value_json(v))).collect()),
    }
}

/// Entfernt aus einer neu einzufügenden Tabelle alle Schlüssel, die dem Default entsprechen (nicht in Map-Tabellen).
fn prune_defaults(t: &mut Table, dflt: Option<&Value>, path: &str) {
    if is_map_path(path) {
        return;
    }
    let keys: Vec<String> = t.iter().map(|(k, _)| k.to_string()).collect();
    for k in keys {
        let d = dflt.and_then(|d| d.get(&k));
        let sub = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
        let Some(item) = t.get_mut(&k) else { continue };
        if let Item::Table(st) = item {
            prune_defaults(st, d, &sub);
            if st.is_empty() {
                t.remove(&k);
            }
        } else if d == Some(&item_json(item)) {
            t.remove(&k);
        }
    }
}

/// Gleicht `existing` an `new` an: bestehende Elemente behalten Position und Kommentare (Wert wird nur bei
/// Abweichung ersetzt), fehlende werden nur bei Abweichung vom Default angelegt, überzählige entfernt.
fn merge_table(existing: &mut Table, new: &Table, dflt: Option<&Value>, path: &str, keep_legacy: bool) {
    let stale: Vec<String> =
        existing.iter().map(|(k, _)| k.to_string()).filter(|k| !(new.contains_key(k) || keep_legacy && path.is_empty() && k == "trailing_space")).collect();
    for k in stale {
        existing.remove(&k);
    }
    // In Map-Tabellen zählt „entspricht dem Default“ nicht je Schlüssel
    let dflt = if is_map_path(path) { None } else { dflt };
    for (k, nitem) in new.iter() {
        let d = dflt.and_then(|d| d.get(k));
        let sub = if path.is_empty() { k.to_string() } else { format!("{path}.{k}") };
        match nitem {
            Item::Table(nt) => match existing.get_mut(k) {
                Some(Item::Table(et)) => {
                    merge_table(et, nt, d, &sub, false);
                    // eine geleerte Map-Tabelle bedeutet dasselbe wie keine: auch die Kopfzeile entfällt
                    if is_map_path(&sub) && et.is_empty() {
                        existing.remove(k);
                    }
                }
                Some(other) => {
                    if item_json(other) != item_json(nitem) {
                        *other = nitem.clone();
                    }
                }
                None => {
                    if d != Some(&item_json(nitem)) {
                        let mut t = nt.clone();
                        prune_defaults(&mut t, d, &sub);
                        if !t.is_empty() {
                            existing.insert(k, Item::Table(t));
                        }
                    }
                }
            },
            // Profile haben eigene Vorgaben je Eintrag; andere Listen von Tabellen (`diagnose.ping_targets`) keine
            Item::ArrayOfTables(na) => match existing.get_mut(k) {
                Some(Item::ArrayOfTables(ea)) if sub == "profiles" => merge_profiles(ea, na),
                Some(Item::ArrayOfTables(ea)) => merge_aot(ea, na, &sub),
                Some(other) => {
                    if item_json(other) != item_json(nitem) {
                        *other = nitem.clone();
                    }
                }
                None => {
                    if !na.is_empty() {
                        let mut a = na.clone();
                        if sub == "profiles" {
                            prune_profiles(&mut a);
                        }
                        existing.insert(k, Item::ArrayOfTables(a));
                    }
                }
            },
            Item::Value(nv) => match existing.get_mut(k) {
                Some(Item::Value(ev)) => {
                    if value_json(ev) != value_json(nv) {
                        let decor = ev.decor().clone();
                        *ev = nv.clone();
                        *ev.decor_mut() = decor;
                    }
                }
                // eine Liste von Tabellen (`[[diagnose.ping_targets]]`), die jetzt leer und damit Vorgabe ist: der Schlüssel
                // entfällt, statt als `x = []` stehen zu bleiben
                Some(other) if matches!(other, Item::ArrayOfTables(_)) && d == Some(&value_json(nv)) => {
                    existing.remove(k);
                }
                Some(other) => *other = nitem.clone(),
                None => {
                    if d != Some(&value_json(nv)) {
                        existing.insert(k, nitem.clone());
                    }
                }
            },
            Item::None => {}
        }
    }
}

fn profile_default_json() -> Value {
    serde_json::to_value(ProfileCfg::default()).expect("ProfileCfg serialisierbar")
}

/// Entfernt Default-Werte aus neuen `[[profiles]]`-Einträgen (`name` bleibt immer stehen).
fn prune_profile(t: &mut Table) {
    let d = profile_default_json();
    let keys: Vec<String> = t.iter().map(|(k, _)| k.to_string()).filter(|k| k != "name").collect();
    for k in keys {
        if t.get(&k).map(item_json).as_ref() == d.get(&k) {
            t.remove(&k);
        }
    }
}

fn prune_profiles(a: &mut toml_edit::ArrayOfTables) {
    for t in a.iter_mut() {
        prune_profile(t);
    }
}

/// `[[profiles]]` elementweise angleichen (Kommentare je Eintrag bleiben), Überzähliges anhängen bzw. entfernen.
/// Liste von Tabellen ohne Vorgaben je Eintrag: Einträge an derselben Stelle werden zusammengeführt (Kommentare bleiben),
/// überzählige entfernt, neue angehängt.
fn merge_aot(ea: &mut toml_edit::ArrayOfTables, na: &toml_edit::ArrayOfTables, path: &str) {
    let common = ea.len().min(na.len());
    for i in 0..common {
        if let (Some(et), Some(nt)) = (ea.get_mut(i), na.get(i)) {
            merge_table(et, nt, None, &format!("{path}[]"), false);
        }
    }
    while ea.len() > na.len() {
        ea.remove(ea.len() - 1);
    }
    for t in na.iter().skip(common) {
        ea.push(t.clone());
    }
}

fn merge_profiles(ea: &mut toml_edit::ArrayOfTables, na: &toml_edit::ArrayOfTables) {
    let d = profile_default_json();
    let common = ea.len().min(na.len());
    for i in 0..common {
        if let (Some(et), Some(nt)) = (ea.get_mut(i), na.get(i)) {
            merge_table(et, nt, Some(&d), "profiles[]", false);
        }
    }
    while ea.len() > na.len() {
        ea.remove(ea.len() - 1);
    }
    for t in na.iter().skip(common) {
        let mut t = t.clone();
        prune_profile(&mut t);
        ea.push(t);
    }
}

/// Folgt Symlinks (z. B. von chezmoi) bis zur echten Datei, damit das Umbenennen den Link nicht ersetzt. Existiert
/// die Datei noch nicht, gilt der aufgelöste Elternordner.
fn resolve_target(path: &Path) -> PathBuf {
    if let Ok(p) = std::fs::canonicalize(path) {
        return p;
    }
    // Link ins Leere: dem Link einmal von Hand folgen, damit das Ziel angelegt wird und der Link bleibt
    if let Ok(t) = std::fs::read_link(path) {
        let t = if t.is_absolute() { t } else { path.parent().map(|d| d.join(&t)).unwrap_or(t) };
        return t;
    }
    match (path.parent().filter(|d| !d.as_os_str().is_empty()), path.file_name()) {
        (Some(d), Some(n)) => std::fs::canonicalize(d).map(|d| d.join(n)).unwrap_or_else(|_| path.to_path_buf()),
        _ => path.to_path_buf(),
    }
}

/// Schreibt `data` über eine temporäre Datei im selben Verzeichnis (Modus 0600) und benennt sie um. Ein Symlink als
/// `path` bleibt erhalten (geschrieben wird das Ziel); nach dem Umbenennen wird auch das Verzeichnis gesynct.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let path = resolve_target(path);
    let path = path.as_path();
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "config".into());
    let tmp = dir.join(format!(".{name}.tmp-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let res = (|| -> Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path).with_context(|| format!("renaming to {}", path.display()))?;
        // ohne fsync des Verzeichnisses kann das Umbenennen nach einem Absturz verloren gehen
        std::fs::File::open(dir).and_then(|d| d.sync_all()).with_context(|| format!("syncing {}", dir.display()))?;
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::{TestDir, TestPath};
    use std::os::unix::fs::PermissionsExt;

    /// AI can always be switched off, also while a model does not fit the server or none is chosen. Everything else is checked.
    #[test]
    fn switching_ai_off_is_never_refused() {
        let mut on = Config::default();
        (on.features.ai, on.features.actions, on.palette.enabled, on.diagnose.enabled) = (true, true, true, true);
        (on.ai.preset, on.ai.provider, on.ai.model) = ("anthropic".into(), "anthropic".into(), "claude-haiku-5-5".into());
        let wrong = "qwen2.5:7b-instruct";
        let set = |c: &mut Config, i: usize, on: bool| {
            *[&mut c.features.ai, &mut c.features.actions, &mut c.palette.enabled, &mut c.diagnose.enabled][i] = on;
        };
        for model in 0..4 {
            let mut current = on.clone();
            *[&mut current.ai.model, &mut current.actions.model, &mut current.palette.model, &mut current.diagnose.model][model] = wrong.into();
            let ask = |c: &Config| Config::from_request(c.to_json(), Some(&current), None);
            for switch in 0..4 {
                let mut c = current.clone();
                set(&mut c, switch, false);
                assert_eq!(ask(&c).unwrap(), c, "switch {switch} with the wrong model {model}");
                // together with another change of the AI it is a choice again
                c.diagnose.model = "gpt-5".into();
                assert!((switch, model) == (3, 3) || ask(&c).is_err(), "switch {switch}, model {model}");
                // switching on is one, too
                let mut off = on.clone();
                set(&mut off, switch, false);
                (off.ai, off.actions.model, off.palette.model, off.diagnose.model) =
                    (current.ai.clone(), current.actions.model.clone(), current.palette.model.clone(), current.diagnose.model.clone());
                assert!(Config::from_request(current.to_json(), Some(&off), None).is_err(), "switch {switch} on with the wrong model {model}");
            }
        }
    }

    /// An address with a query can hold a key. It is refused when somebody saves it, but a file that has one still loads: dictation
    /// goes on without AI, and every other setting can be changed.
    #[test]
    fn an_address_with_a_query_loads_and_is_not_saved() {
        let text = |ai: bool| format!("[features]\nai = {ai}\n[ai]\nprovider = \"openai\"\nmodel = \"m\"\nendpoint = \"https://llm.example/v1?key=PRIVATE\"\n");
        let e = Config::from_toml(&text(true)).unwrap().validate_new().unwrap_err();
        assert!(e.field == "ai.endpoint" && !e.msg.contains("PRIVATE"), "{e}");
        assert!(Config::from_toml(&text(false)).unwrap().validate_new().is_ok());
        let old = Config::from_toml(&text(true)).unwrap();
        let save = |change: &dyn Fn(&mut Config), current: Option<&Config>| {
            let mut c = old.clone();
            change(&mut c);
            Config::from_request(c.to_json(), current, None)
        };
        assert_eq!(save(&|c| c.threads = 3, Some(&old)).unwrap().threads, 3);
        assert_eq!(save(&|c| c.ai.timeout_ms = 9000, Some(&old)).unwrap().ai.timeout_ms, 9000);
        assert!(save(&|c| c.ai.endpoint = "https://llm.example/v1".into(), Some(&old)).is_ok());
        for (change, current) in
            [("https://llm.example/v2?key=PRIVATE", Some(&old)), ("https://llm.example/v1#PRIVATE", Some(&old)), (old.ai.endpoint.as_str(), None)]
        {
            let e = save(&|c| c.ai.endpoint = change.into(), current).unwrap_err();
            assert!(e.field == "ai.endpoint" && !e.msg.contains("PRIVATE"), "{e}");
        }
        // the other checks still hold
        assert_eq!(save(&|c| c.ai.model.clear(), Some(&old)).unwrap_err().field, "ai.model");
    }

    /// The path of a wrong value names every setting; only the names a user chooses may be hidden (`shown_name`). A new
    /// setting with a long name needs its exception there.
    #[test]
    fn every_setting_is_shown_by_its_name() {
        fn walk(v: &Value, seen: &mut usize) {
            match v {
                Value::Object(m) => m.iter().for_each(|(k, v)| {
                    assert_eq!(dictate_ai_config::shown_name(k), k);
                    *seen += 1;
                    walk(v, seen);
                }),
                Value::Array(a) => a.iter().for_each(|v| walk(v, seen)),
                _ => {}
            }
        }
        let mut c = Config::default();
        c.profiles.push(ProfileCfg::default());
        c.diagnose.ping_targets.push(PingTargetEntry { name: "nas".into(), address: "nas.lan".into() });
        let mut seen = 0;
        walk(&c.to_json(), &mut seen);
        assert!(seen > 80, "{seen}");
    }

    /// A table that takes a name nobody knows has free names. A new one belongs in `names_are_free`, or a message shows what the
    /// user has written there.
    #[test]
    fn every_table_with_free_names_is_known() {
        fn tables(v: &Value, at: &str, out: &mut Vec<String>) {
            if let Value::Object(m) = v {
                out.push(at.to_string());
                m.iter().for_each(|(k, v)| tables(v, &format!("{at}/{k}"), out));
            }
            if let Value::Array(a) = v {
                a.iter().enumerate().for_each(|(i, v)| tables(v, &format!("{at}/{i}"), out));
            }
        }
        let mut c = Config::default();
        c.profiles.push(ProfileCfg { name: "mail".into(), ..ProfileCfg::default() });
        c.diagnose.ping_targets.push(PingTargetEntry { name: "nas".into(), address: "nas.lan".into() });
        let (whole, mut all) = (c.to_json(), Vec::new());
        tables(&whole, "", &mut all);
        let mut free = Vec::new();
        for at in &all {
            let mut v = whole.clone();
            v.pointer_mut(at).unwrap()["zz-term"] = 5.into();
            let e = Config::from_value(v).unwrap_err().to_string();
            assert!(!e.contains("zz-term") || e.starts_with("ai.mode"), "{at}: {e}");
            if !e.contains("unknown setting") {
                free.push(at.trim_start_matches('/').replace('/', "."));
            }
        }
        assert!(all.len() > 12 && free.len() == 4 && free.iter().all(|t| dictate_ai_config::names_are_free(t)), "{free:?} of {all:?}");
    }

    #[test]
    fn default_paths_match_the_model_catalogue() {
        use dictate_models::{find, parakeet_int8_path};
        let c = Config::default();
        if default_model_id() == PARAKEET_INT8_ID {
            assert_eq!(c.model_path(), parakeet_int8_path());
        } else {
            assert!(c.model.ends_with(find("large-v3-turbo-q5_0").unwrap().files[0].name));
        }
        assert!(c.vad_model.ends_with(find("silero-v5.1.2").unwrap().files[0].name));
    }

    #[test]
    fn omitted_model_uses_build_default_and_explicit_model_wins() {
        let cfg = Config::from_toml("").unwrap();
        assert_eq!(cfg.model, default_model());
        assert_eq!(cfg.vad_model, default_vad_model());
        let rendered: toml::Value = toml::from_str(&cfg.render_toml("").unwrap()).unwrap();
        assert!(rendered.get("model").is_none());
        assert!(rendered.get("vad_model").is_none());
        assert_eq!(Config::from_toml("model = \"custom-model.bin\"").unwrap().model, "custom-model.bin");
        assert_eq!(Config::from_toml("model = \"custom-model-folder\"").unwrap().model, "custom-model-folder");
    }

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(Config::from_toml("").unwrap(), Config::default());
        Config::default().validate().unwrap();
    }

    #[test]
    fn partial_override() {
        let c = Config::from_toml("threads = 8\nlanguage = \"en\"\nblocklist = [\"x\"]\n").unwrap();
        assert_eq!(c.threads, 8);
        assert_eq!(c.language, "en");
        assert_eq!(c.blocklist, vec!["x".to_string()]);
        assert_eq!(c.step_ms, 250);
        assert_eq!(c.max_listen_s, 120);
        assert!(c.typing.trailing_space);
        assert_eq!(Config::from_toml("max_listen_s = 0").unwrap().max_listen_s, 0);
    }

    #[test]
    fn max_gain_db_is_validated() {
        assert_eq!(Config::default().max_gain_db, 30);
        let c = Config::from_toml("max_gain_db = 0").unwrap();
        assert_eq!(c.max_gain_db, 0);
        c.validate().unwrap();
        Config::from_toml("max_gain_db = 40").unwrap().validate().unwrap();
        let e = format!("{:#}", Config::from_toml("max_gain_db = 41").unwrap_err());
        assert!(e.contains("max_gain_db"), "{e}");
        assert!(Config::from_toml("max_gain_db = -3").is_err());
    }

    #[test]
    fn unknown_key_is_rejected_with_its_section_and_line() {
        let e = |t: &str| Config::from_toml(t).unwrap_err().downcast::<ConfigError>().unwrap();
        assert_eq!(e("thraeds = 8"), ConfigError { field: "".into(), msg: "unknown setting (line 1), did you mean `threads`?".into() });
        assert_eq!(e("[ai]\nmodell = \"x\""), ConfigError { field: "ai".into(), msg: "unknown setting (line 2), did you mean `model`?".into() });
        let e = e("[overlay]\nbogus = 1");
        assert!(e.field == "overlay" && e.msg.starts_with("unknown setting (line 2), expected one of `position`, "), "{e}");
    }

    #[test]
    fn tilde_is_expanded() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_tilde("~/a/b"), home.join("a/b"));
        assert_eq!(expand_tilde("/abs"), PathBuf::from("/abs"));
        let c = Config::default();
        assert!(c.model_path().starts_with(&home));
    }

    #[test]
    fn missing_default_file_is_ok_explicit_is_error() {
        assert!(Config::load(Some(Path::new("/nonexistent/x.toml"))).is_err());
    }

    #[test]
    fn full_schema_parses() {
        let c = Config::from_toml(
            r#"
support_url = "https://example.org/donate"
[features]
history = true
[overlay]
position = "top"
max_width = 900
transparency = "argb"
opacity = 0.5
bottom_margin = 10
[typing]
delay_ms = 20
trailing_space = false
[history]
max_entries = 50
[vocabulary]
terms = ["PostgreSQL"]
replacements = { "post gress" = "PostgreSQL" }
[[profiles]]
name = "terminal"
match_class = ["Alacritty", "kitty"]
punctuation = "strip"
trailing_space = false
ai_mode = "clean"
[ai]
provider = "openai"
default_mode = "email"
[ai.modes]
clean = "c"
email = "e"
"#,
        )
        .unwrap();
        assert!(c.features.history && c.features.voice_commands);
        assert_eq!(c.overlay.position, "top");
        assert_eq!(c.overlay.max_width, 900);
        assert_eq!(c.typing.delay_ms, 20);
        assert!(!c.typing.trailing_space);
        assert_eq!(c.history.max_entries, 50);
        assert_eq!(c.vocabulary.replacements["post gress"], "PostgreSQL");
        assert_eq!(c.profiles[0].name, "terminal");
        assert!(c.profiles[0].strips_punctuation());
        assert!(c.profiles[0].matches("ALACRITTY"));
        // [ai.modes] ändert einzelne Modi, die übrigen eingebauten bleiben
        assert_eq!(c.ai.modes.len(), BUILTIN_MODES.len());
        assert_eq!((c.ai.modes["clean"].as_str(), c.ai.modes["email"].as_str()), ("c", "e"));
        assert_eq!(c.ai.modes["to_de"], PROMPT_TO_DE);
        assert_eq!(c.ai.endpoint, "");
        assert_eq!(c.profile_for(Some("Kitty")).unwrap().name, "terminal");
        assert!(c.profile_for(Some("Firefox")).is_none());
        assert!(c.profile_for(None).is_none());
    }

    #[test]
    fn legacy_trailing_space_is_an_alias() {
        assert!(!Config::from_toml("trailing_space = false").unwrap().typing.trailing_space);
        // der neue Schlüssel gewinnt
        let c = Config::from_toml("trailing_space = false\n[typing]\ntrailing_space = true\n").unwrap();
        assert!(c.typing.trailing_space);
        // auch aus JSON (set_config)
        let c = Config::from_value(serde_json::json!({"trailing_space": false})).unwrap();
        assert!(!c.typing.trailing_space);
    }

    #[test]
    fn default_profile_is_the_fallback() {
        let c = Config::from_toml("[[profiles]]\nname = \"Default\"\npunctuation = \"strip\"\n[[profiles]]\nname=\"t\"\nmatch_class=[\"xterm\"]\n").unwrap();
        assert_eq!(c.profile_for(Some("xterm")).unwrap().name, "t");
        assert_eq!(c.profile_for(Some("other")).unwrap().name, "Default");
    }

    fn field_of(toml: &str) -> String {
        let e = Config::from_toml(toml).unwrap_err();
        e.downcast_ref::<ConfigError>().unwrap_or_else(|| panic!("no ConfigError: {e:#}")).field.clone()
    }

    #[test]
    fn validation_errors_carry_the_field_path() {
        assert_eq!(field_of("[ai]\ntimeout_ms = 5"), "ai.timeout_ms");
        assert_eq!(field_of("[ai]\ntimeout_ms = \"x\""), "ai.timeout_ms");
        assert_eq!(field_of("[ai]\nprovider = \"gpt\""), "ai.provider");
        assert_eq!(field_of("[ai]\nendpoint = \"ftp://x\""), "ai.endpoint");
        assert_eq!(field_of("[ai]\ndefault_mode = \"nope\""), "ai.default_mode");
        assert_eq!(field_of("[overlay]\nopacity = 1.5"), "overlay.opacity");
        assert_eq!(field_of("[overlay]\nposition = \"left\""), "overlay.position");
        assert_eq!(field_of("[overlay]\nmax_width = 10"), "overlay.max_width");
        assert_eq!(field_of("threads = 0"), "threads");
        assert_eq!(field_of("language = \"Deutsch\""), "language");
        assert_eq!(field_of("support_url = \"javascript:1\""), "support_url");
        assert_eq!(field_of("[[profiles]]\nname = \"\""), "profiles[0].name");
        assert_eq!(field_of("[[profiles]]\nname = \"a\"\n[[profiles]]\nname = \"A\""), "profiles[1].name");
        assert_eq!(field_of("[[profiles]]\nname = \"a\"\npunctuation = \"x\""), "profiles[0].punctuation");
        assert_eq!(field_of("[[profiles]]\nname = \"a\"\nai_mode = \"nope\""), "profiles[0].ai_mode");
        let msg = Config::from_toml("[ai]\ntimeout_ms = 5").unwrap_err().to_string();
        assert!(msg.contains("ai.timeout_ms"), "{msg}");
        // Syntaxfehler der TOML-Datei bleiben normale Parse-Fehler
        assert!(Config::from_toml("= =").is_err());
    }

    fn ai_toml(body: &str) -> Result<Config> {
        Config::from_toml(&format!("[ai]\n{body}"))
    }

    #[test]
    fn default_endpoint_is_empty_and_never_silently_redirected() {
        assert_eq!(Config::default().ai.endpoint, "");
        let (proto, base) = AiCfg::default().resolved();
        assert_eq!((proto.as_str(), base.as_str()), ("ollama", "http://127.0.0.1:11434"));
        assert!(!AiCfg::default().is_cloud());
        // leer + Protokoll openai/anthropic: bewusst die Basis des Anbieters (und als Cloud erkennbar)
        let c = ai_toml("provider = \"openai\"").unwrap();
        assert_eq!(c.ai.resolved().1, "https://api.openai.com/v1");
        assert!(c.ai.is_cloud());
        // ein ausdrücklicher Endpoint wird nie ersetzt
        let c = ai_toml("provider = \"openai\"\nendpoint = \"http://127.0.0.1:8080/v1\"").unwrap();
        assert_eq!(c.ai.resolved().1, "http://127.0.0.1:8080/v1");
        assert!(!c.ai.is_cloud());
        let c = ai_toml("provider = \"anthropic\"\nendpoint = \"https://proxy.example/x\"").unwrap();
        assert_eq!(c.ai.resolved().1, "https://proxy.example/x");
    }

    #[test]
    fn legacy_ollama_default_string() {
        // alte Config: Protokoll ollama (auch mit Preset ollama) funktioniert weiter
        let c = ai_toml("endpoint = \"http://127.0.0.1:11434\"").unwrap();
        assert_eq!(c.ai.resolved().1, "http://127.0.0.1:11434");
        assert!(ai_toml("preset = \"ollama\"\nendpoint = \"http://127.0.0.1:11434/\"").is_ok());
        // bei anderen Protokollen: klarer Fehler statt stiller Umleitung
        for body in [
            "provider = \"openai\"\nendpoint = \"http://127.0.0.1:11434\"",
            "provider = \"anthropic\"\nendpoint = \"http://127.0.0.1:11434\"",
            "preset = \"openai\"\nendpoint = \"http://127.0.0.1:11434\"",
            "preset = \"lmstudio\"\nendpoint = \"http://127.0.0.1:11434\"",
        ] {
            let e = ai_toml(body).unwrap_err();
            let ce = e.downcast_ref::<ConfigError>().unwrap();
            assert_eq!(ce.field, "ai.endpoint", "{body}");
            assert!(ce.msg.contains("Ollama address"), "{}", ce.msg);
        }
        // Ollamas OpenAI-Schnittstelle (mit Pfad) ist ein gewöhnlicher Endpoint
        assert!(ai_toml("provider = \"openai\"\nendpoint = \"http://127.0.0.1:11434/v1\"").is_ok());
        // leer bei Custom ist ebenfalls ein Fehler
        assert_eq!(field_of("[ai]\npreset = \"custom\"\nprovider = \"openai\""), "ai.endpoint");
    }

    #[test]
    fn key_needs_https_unless_loopback_and_no_userinfo() {
        let e = ai_toml("provider = \"openai\"\nendpoint = \"http://llm.example/v1\"\napi_key_file = \"/k\"").unwrap_err();
        let ce = e.downcast_ref::<ConfigError>().unwrap();
        assert_eq!(ce.field, "ai.endpoint");
        assert!(ce.msg.contains("https://"), "{}", ce.msg);
        // ohne Schlüssel ist http zu einem fremden Host erlaubt (z. B. LAN-Server)
        assert!(ai_toml("provider = \"openai\"\nendpoint = \"http://llm.example/v1\"").is_ok());
        // mit Schlüssel: https und Loopback gehen
        assert!(ai_toml("provider = \"openai\"\nendpoint = \"https://llm.example/v1\"\napi_key_file = \"/k\"").is_ok());
        assert!(ai_toml("provider = \"openai\"\nendpoint = \"http://[::1]:1/v1\"\napi_key_file = \"/k\"").is_ok());
        assert!(ai_toml("provider = \"anthropic\"\nendpoint = \"http://localhost:9\"\napi_key_file = \"/k\"").is_ok());
        // Ollama ignoriert Schlüssel
        assert!(ai_toml("endpoint = \"http://nas.lan:11434\"\napi_key_file = \"/k\"").is_ok());
        // Zugangsdaten in der URL nie
        for u in ["https://user:pw@llm.example/v1", "http://user@127.0.0.1:1/v1", "https://:pw@llm.example/v1"] {
            assert_eq!(field_of(&format!("[ai]\nprovider = \"openai\"\nendpoint = \"{u}\"")), "ai.endpoint", "{u}");
        }
    }

    #[test]
    fn write_atomic_keeps_symlinks_and_syncs() {
        let d = tmp("symlink");
        let dir = d.parent().unwrap().to_path_buf();
        let real = dir.join("real/config.toml");
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&real, "# alt\n").unwrap();
        let link = dir.join("config.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_atomic(&link, b"threads = 2\n").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "link must stay a link");
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "threads = 2\n");
        // relativer Link, Ziel in anderem Ordner
        let rel = dir.join("rel.toml");
        std::os::unix::fs::symlink("real/config.toml", &rel).unwrap();
        write_atomic(&rel, b"threads = 3\n").unwrap();
        assert!(std::fs::symlink_metadata(&rel).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "threads = 3\n");
        // Link ins Leere: das Ziel wird angelegt
        let dangling = dir.join("dangling.toml");
        std::os::unix::fs::symlink(dir.join("real/new.toml"), &dangling).unwrap();
        write_atomic(&dangling, b"threads = 4\n").unwrap();
        assert!(std::fs::symlink_metadata(&dangling).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(dir.join("real/new.toml")).unwrap(), "threads = 4\n");
        // keine Reste der temporären Dateien
        let left: Vec<_> = std::fs::read_dir(real.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp-"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
        assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn save_refuses_a_config_that_does_not_round_trip() {
        let p = tmp("roundtrip");
        // eine Konfiguration, die sich nicht wieder lesen lässt (hier: ungültiger Wert), wird nicht geschrieben
        std::fs::write(&p, "# alt\nthreads = 3\n").unwrap();
        let before = std::fs::read_to_string(&p).unwrap();
        let bad = Config { threads: 0, ..Config::default() };
        let e = bad.save(&p).unwrap_err();
        assert!(format!("{e:#}").contains("nothing written"), "{e:#}");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), before);
        // der Normalfall schreibt
        let q = tmp("roundtrip-ok");
        let c = Config { threads: 2, ..Config::default() };
        c.save(&q).unwrap();
        assert_eq!(Config::load(Some(&q)).unwrap(), c);
    }

    /// The configuration file in a directory of the test; the directory goes with everything in it when the guard
    /// drops, also when the test fails or panics (phase 1, block 9c)
    fn tmp(name: &str) -> TestPath {
        let dir = TestDir::new(&format!("cfg-{name}"));
        TestPath { path: dir.join("config.toml"), _dir: dir }
    }

    fn rich() -> Config {
        let mut c = Config { language: "en".into(), threads: 6, support_url: "https://example.org/d".into(), ..Default::default() };
        c.features.history = true;
        c.features.ai = true;
        c.overlay.position = "top".into();
        c.overlay.opacity = 0.55;
        c.typing.trailing_space = false;
        c.typing.delay_ms = 3;
        c.vocabulary.terms = vec!["PostgreSQL".into(), "chezmoi".into()];
        c.vocabulary.replacements.insert("post gress".into(), "PostgreSQL".into());
        c.profiles = vec![
            ProfileCfg {
                name: "terminal".into(),
                match_class: vec!["Alacritty".into()],
                punctuation: "strip".into(),
                trailing_space: false,
                ..Default::default()
            },
            ProfileCfg { name: "mail".into(), match_class: vec!["Thunderbird".into()], ai_mode: "email".into(), capitalize_first: true, ..Default::default() },
        ];
        c.ai.modes.remove("to_de");
        c.ai.modes.insert("mine".into(), "Do it.".into());
        c.ai.default_mode = "mine".into();
        c
    }

    #[test]
    fn roundtrip_through_toml_and_json() {
        let c = rich();
        let text = c.render_toml("").unwrap();
        assert_eq!(Config::from_toml(&text).unwrap(), c, "{text}");
        assert_eq!(Config::from_value(c.to_json()).unwrap(), c);
        // Defaults erzeugen eine leere Datei
        assert_eq!(Config::default().render_toml("").unwrap(), "");
        // nur Abweichungen stehen drin
        assert!(!text.contains("step_ms"), "{text}");
        assert!(text.contains("threads = 6"));
    }

    /// F2: `features.pause_media` ist ohne Schlüssel an (auch bei einer bestehenden Datei), wird als Abweichung gespeichert
    /// und steht nur dann in der Datei
    #[test]
    fn pause_media_defaults_on_and_only_a_deviation_is_saved() {
        assert!(FeaturesCfg::default().pause_media && Config::default().features.pause_media);
        assert!(Config::from_toml("").unwrap().features.pause_media);
        assert!(Config::from_toml("[features]\nhistory = true\n").unwrap().features.pause_media);
        assert!(!Config::from_toml("[features]\npause_media = false\n").unwrap().features.pause_media);
        assert_eq!(Config::default().to_json()["features"]["pause_media"], true);
        let mut c = Config::default();
        c.features.pause_media = false;
        let text = c.render_toml("").unwrap();
        assert!(text.contains("pause_media = false"), "{text}");
        assert_eq!(Config::from_toml(&text).unwrap(), c);
        // zurück auf die Vorgabe: die Datei ergibt wieder die Vorgabe (ein vorhandener Schlüssel darf stehen bleiben)
        c.features.pause_media = true;
        assert_eq!(Config::from_toml(&c.render_toml(&text).unwrap()).unwrap(), Config::default());
    }

    /// Review S9 von PR #81 (Entscheidung Daniel, 18.12.2026): `features.format_numbers` ist ohne Schlüssel an, auch in
    /// einer bestehenden Datei, und unabhängig von `voice_commands`; nur die Abweichung wird gespeichert
    #[test]
    fn format_numbers_defaults_on_and_only_a_deviation_is_saved() {
        assert!(FeaturesCfg::default().format_numbers && Config::default().features.format_numbers);
        assert!(Config::from_toml("").unwrap().features.format_numbers);
        let old = Config::from_toml(
            "[features]
voice_commands = false
history = true
",
        )
        .unwrap();
        assert!(old.features.format_numbers && !old.features.voice_commands);
        assert!(
            !Config::from_toml(
                "[features]
format_numbers = false
"
            )
            .unwrap()
            .features
            .format_numbers
        );
        assert!(Config::from_toml(
            "[features]
format_numbers = \"yes\"
"
        )
        .is_err());
        let mut c = Config::default();
        c.features.format_numbers = false;
        let text = c.render_toml("").unwrap();
        assert!(text.contains("format_numbers = false"), "{text}");
        assert_eq!(Config::from_toml(&text).unwrap(), c);
    }

    /// G4, decision D5: `region` is DE, AT or CH, and `auto` (the default) follows the system locale; an old file without
    /// the key still loads, only a deviation is saved, and a change takes effect at once (no model reload).
    #[test]
    fn region_key_defaults_to_the_locale_and_only_a_deviation_is_saved() {
        assert_eq!(Config::default().region, "auto");
        // an old file without the key
        let old = Config::from_toml("language = \"de\"\nthreads = 4\n").unwrap();
        assert_eq!(old.region, "auto");
        assert_eq!(old.region_in("de_AT.UTF-8"), Region::At);
        assert_eq!(old.region_in("de_CH.UTF-8"), Region::Ch);
        assert_eq!(old.region_in("de_DE.UTF-8"), Region::De);
        assert_eq!(old.region_in("en_US.UTF-8"), Region::De);
        assert_eq!(old.region_in(""), Region::De);
        // an explicit value wins over the locale, in every case
        for (value, want) in [("DE", Region::De), ("AT", Region::At), ("CH", Region::Ch)] {
            let c = Config::from_toml(&format!("region = \"{value}\"\n")).unwrap();
            assert_eq!(c.region_in("de_AT.UTF-8"), want);
            assert_eq!(c.region_in("de_CH.UTF-8"), want);
            assert_eq!(c.region_in(""), want);
        }
        // only the four values; the error names the key
        assert_eq!(field_of("region = \"FR\""), "region");
        assert_eq!(field_of("region = \"\""), "region");
        // written the way it is spoken: the value is normalised on load
        for (written, want) in [("ch", "CH"), (" At ", "AT"), ("de", "DE"), ("AUTO", "auto")] {
            assert_eq!(Config::from_toml(&format!("region = \"{written}\"\n")).unwrap().region, want, "{written:?}");
        }
        assert!(Config::from_toml("region = 3").is_err());
        // only a deviation is saved
        assert!(!Config::default().render_toml("").unwrap().contains("region"));
        let c = Config { region: "CH".into(), ..Config::default() };
        let text = c.render_toml("").unwrap();
        assert!(text.contains("region = \"CH\""), "{text}");
        assert_eq!(Config::from_toml(&text).unwrap(), c);
        // back to the default: the file gives the default again
        let back = Config { region: "auto".into(), ..c };
        assert_eq!(Config::from_toml(&back.render_toml(&text).unwrap()).unwrap().region, "auto");
        // a new region is live, no model reload
        assert_eq!(reload_kind(&Config::default(), &back), ReloadKind::Live);
        assert_eq!(reload_kind(&Config::default(), &Config { region: "AT".into(), ..Config::default() }), ReloadKind::Live);
    }

    /// S1 of the review of PR #87: the locale of `auto` is the first of `LC_ALL`, `LC_MONETARY`, `LANG`; the language of
    /// the messages (`LC_MESSAGES`) does not count.
    #[test]
    fn auto_reads_the_format_category_before_the_language() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        // English messages, Swiss formats: Switzerland
        let swiss = locale_from(env(&[("LANG", "en_US.UTF-8"), ("LC_MESSAGES", "en_US.UTF-8"), ("LC_MONETARY", "de_CH.UTF-8"), ("LC_NUMERIC", "de_CH.UTF-8")]));
        assert_eq!(swiss, "de_CH.UTF-8");
        assert_eq!(Region::from_locale(&swiss), Region::Ch);
        // An Austrian system with English messages: Austria
        let austrian = locale_from(env(&[("LANG", "de_AT.UTF-8"), ("LC_MESSAGES", "en_US.UTF-8")]));
        assert_eq!(Region::from_locale(&austrian), Region::At);
        // LC_ALL beats both, an empty variable is skipped, nothing set is empty
        assert_eq!(locale_from(env(&[("LC_ALL", "de_CH"), ("LC_MONETARY", "de_AT"), ("LANG", "de_DE")])), "de_CH");
        assert_eq!(locale_from(env(&[("LC_ALL", ""), ("LC_MONETARY", " "), ("LANG", "de_AT")])), "de_AT");
        assert_eq!(locale_from(env(&[("LC_MESSAGES", "de_AT")])), "");
        assert_eq!(Region::from_locale(&locale_from(env(&[]))), Region::De);
        assert_eq!(system_region(), Region::from_locale(&system_locale()));
    }

    /// The time zone fallback of `auto` is switched on ([`TIMEZONE_FALLBACK`], decision of 19.12.2026).
    #[test]
    fn timezone_fallback_is_on() {
        const { assert!(TIMEZONE_FALLBACK) };
        for (zone, want) in [
            ("Europe/Vienna", Some(Region::At)),
            ("Europe/Zurich", Some(Region::Ch)),
            ("Europe/Vaduz", Some(Region::Ch)),
            ("Europe/Berlin", None),
            ("America/New_York", None),
            ("", None),
        ] {
            assert_eq!(region_from_timezone(zone), want, "{zone:?}");
        }
        // Without the fallback the zone is ignored
        assert_eq!(auto_region("en_US.UTF-8", Some("Europe/Vienna"), false), Region::De);
        // With it: only without a German locale
        assert_eq!(auto_region("en_US.UTF-8", Some("Europe/Vienna"), true), Region::At);
        assert_eq!(auto_region("C", Some("Europe/Zurich"), true), Region::Ch);
        assert_eq!(auto_region("", Some("Europe/Vaduz"), true), Region::Ch);
        assert_eq!(auto_region("en_US.UTF-8", Some("Europe/Berlin"), true), Region::De);
        assert_eq!(auto_region("en_US.UTF-8", None, true), Region::De);
        // A German locale always decides
        assert_eq!(auto_region("de_DE.UTF-8", Some("Europe/Vienna"), true), Region::De);
        assert_eq!(auto_region("de_CH.UTF-8", Some("Europe/Vienna"), true), Region::Ch);
        // `Config::region_in` never reads the zone
        assert_eq!(Config::default().region_in("en_US.UTF-8"), Region::De);
    }

    /// F5 Schritt 3: der Vorlauf-Puffer (Mikrofon dauerhaft offen) ist aus, bis der User ihn einschaltet; ein Wechsel
    /// betrifft nur den Daemon-Betrieb (`Live`), kein Modell
    #[test]
    fn preroll_is_off_by_default_and_only_a_deviation_is_saved() {
        assert!(!FeaturesCfg::default().preroll && !Config::default().features.preroll);
        assert!(!Config::from_toml("").unwrap().features.preroll);
        assert!(!Config::from_toml("[features]\nhistory = true\n").unwrap().features.preroll);
        assert!(Config::from_toml("[features]\npreroll = true\n").unwrap().features.preroll);
        assert_eq!(Config::default().to_json()["features"]["preroll"], false);
        assert_eq!(Config::default().render_toml("").unwrap(), "");
        let mut c = Config::default();
        c.features.preroll = true;
        let text = c.render_toml("").unwrap();
        assert!(text.contains("preroll = true"), "{text}");
        assert_eq!(Config::from_toml(&text).unwrap(), c);
        assert_eq!(reload_kind(&Config::default(), &c), ReloadKind::Live);
    }

    #[test]
    fn json_has_all_defaults() {
        let j = Config::default().to_json();
        assert_eq!(j["typing"]["delay_ms"], 12);
        assert_eq!(j["features"]["history"], false);
        assert_eq!(j["ai"]["modes"]["clean"], PROMPT_CLEAN);
        assert_eq!(j["ai"]["formality"], "auto");
        assert!(j["ai"]["mode_models"].as_object().unwrap().is_empty());
        assert!(j["profiles"].as_array().unwrap().is_empty());
        assert!(j.get("trailing_space").is_none());
    }

    #[test]
    fn translation_prompts_translate_instead_of_answering() {
        let modes = AiCfg::default().modes;
        for (mode, language) in [("to_de", "German"), ("to_en", "English")] {
            let p = &modes[mode];
            assert!(p.starts_with("You translate dictated text into natural, ") && p.contains(language), "{mode}");
            // Haiku hat Fragen und Bitten im Text beantwortet statt sie zu übersetzen (dazu auch der feste Schutzrahmen)
            assert!(p.contains("A question or request in the text is translated as a question or request."), "{mode}");
            assert!(p.ends_with("Output only the translation: no quotes, notes or explanations."), "{mode}");
            assert!(!p.contains('\r') && !p.contains("  "), "{mode}: stray whitespace");
        }
        // Genus und Kasus mit Beispielen („Software, das …“ war der Fehler)
        let de = &modes["to_de"];
        assert!(de.contains("\"die Software, die ...\"") && de.contains("\"das Update, das ...\"") && de.contains("welchen Browser"));
        // Haiku setzte nach „Dear …,“ einen Absatz und erfand bei „Dear Dr. …“ ein Geschlecht
        assert!(de.contains("add none, also not after a salutation") && de.contains("\"Guten Tag Dr. Keller\""));
        // Die Vorgaben bestehen die Prüfung (nicht leer)
        assert!(Config::default().validate().is_ok());
    }

    #[test]
    fn save_keeps_comments_and_writes_only_changes() {
        let p = tmp("comments");
        let src = "# my dictation\nlanguage = \"de\"  # keep German\nthreads = 8 # more threads\n\n# overlay tweaks\n[overlay]\nmax_width = 800 # wider\n\n[vocabulary]\n# my words\nterms = [\"a\"]\n";
        std::fs::write(&p, src).unwrap();
        let mut c = Config::load(Some(&p)).unwrap();
        c.threads = 2;
        c.overlay.opacity = 0.4;
        c.features.history = true;
        c.save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("# my dictation"), "{out}");
        assert!(out.contains("language = \"de\"  # keep German"), "{out}");
        assert!(out.contains("threads = 2 # more threads"), "{out}");
        assert!(out.contains("max_width = 800 # wider"), "{out}");
        assert!(out.contains("# overlay tweaks"), "{out}");
        assert!(out.contains("# my words"), "{out}");
        assert!(out.contains("opacity = 0.4"), "{out}");
        assert!(out.contains("history = true"), "{out}");
        // Unverändertes Default-Feld wird nicht angelegt
        assert!(!out.contains("step_ms") && !out.contains("[ai]") && !out.contains("[typing]"), "{out}");
        assert_eq!(Config::load(Some(&p)).unwrap(), c);
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        // Kein temporärer Rest
        let left: Vec<_> = std::fs::read_dir(p.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }

    /// `overlay.transparency` bis W7 als X11-Modus: `none` heißt aus, `auto`/`argb`/`window` an, andere Texte sind ein
    /// Fehler. Beim Speichern verschwindet der alte Text; nur eine Abweichung steht danach als Wahrheitswert da.
    #[test]
    fn old_transparency_modes_load_as_on_or_off_and_save_as_a_flag() {
        for (old, on) in [("auto", true), ("argb", true), ("window", true), ("none", false)] {
            let c = Config::from_toml(&format!("[overlay]\ntransparency = \"{old}\"\n")).unwrap();
            assert_eq!(c.overlay.transparency, on, "{old}");
        }
        assert!(!Config::from_toml("[overlay]\ntransparency = false\n").unwrap().overlay.transparency);
        let e = Config::from_toml("[overlay]\ntransparency = \"glass\"\n").unwrap_err();
        assert!(format!("{e:#}").contains("must be true or false"), "{e:#}");
        let e = Config::from_toml("[overlay]\ntransparency = 1\n").unwrap_err();
        assert!(format!("{e:#}").contains("true or false"), "{e:#}");
        assert!(Config::default().overlay.transparency);

        // alter Wert gleich der Vorgabe: fällt weg, der Rest der Tabelle bleibt
        let p = tmp("transparency-auto");
        std::fs::write(&p, "[overlay]\ntransparency = \"argb\"\nmax_width = 800 # wider\n").unwrap();
        Config::load(Some(&p)).unwrap().save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(!out.contains("transparency"), "{out}");
        assert!(out.contains("max_width = 800 # wider"), "{out}");
        // alter Wert `none`: wird `transparency = false`
        let p = tmp("transparency-none");
        std::fs::write(&p, "[overlay]\ntransparency = \"none\"\n").unwrap();
        let c = Config::load(Some(&p)).unwrap();
        c.save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("transparency = false") && !out.contains("\"none\""), "{out}");
        assert_eq!(Config::load(Some(&p)).unwrap(), c);
        // neuer Wert gleich der Vorgabe bleibt, wie jeder Schlüssel, der schon in der Datei steht
        let p = tmp("transparency-flag");
        std::fs::write(&p, "[overlay]\ntransparency = true\n").unwrap();
        Config::load(Some(&p)).unwrap().save(&p).unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().contains("transparency = true"));
    }

    #[test]
    fn save_updates_the_legacy_alias_in_place() {
        let p = tmp("alias");
        std::fs::write(&p, "trailing_space = false # no space\nthreads = 3\n").unwrap();
        let mut c = Config::load(Some(&p)).unwrap();
        assert!(!c.typing.trailing_space);
        c.typing.trailing_space = true;
        c.save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("trailing_space = true # no space"), "{out}");
        assert!(!out.contains("[typing]"), "{out}");
        assert!(Config::load(Some(&p)).unwrap().typing.trailing_space);
    }

    #[test]
    fn save_removes_deleted_entries_and_profiles() {
        let p = tmp("remove");
        let c = rich();
        c.save(&p).unwrap();
        let mut c2 = Config::load(Some(&p)).unwrap();
        assert_eq!(c2, c);
        c2.vocabulary.replacements.clear();
        c2.profiles.remove(0);
        c2.ai.modes.remove("mine");
        c2.ai.default_mode.clear();
        c2.save(&p).unwrap();
        assert_eq!(Config::load(Some(&p)).unwrap(), c2);
        let c3 = Config { threads: 6, ..Default::default() };
        c3.save(&p).unwrap();
        assert_eq!(Config::load(Some(&p)).unwrap(), c3);
    }

    #[test]
    fn save_creates_missing_directories() {
        let base = tmp("newdir");
        let p = base.parent().unwrap().join("sub/dir/config.toml");
        Config::default().save(&p).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "");
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn reload_kinds() {
        let a = Config::default();
        let mut b = a.clone();
        b.overlay.opacity = 0.1;
        b.source = "x".into();
        b.step_ms = 100;
        assert_eq!(reload_kind(&a, &b), ReloadKind::Live);
        let changes: [fn(&mut Config); 4] = [|c| c.model = "x".into(), |c| c.vad_model = "x".into(), |c| c.language = "en".into(), |c| c.threads = 2];
        for f in changes {
            let mut m = a.clone();
            f(&mut m);
            assert_eq!(reload_kind(&a, &m), ReloadKind::Model);
        }
        assert_eq!(ReloadKind::Model.as_str(), "model");
    }

    #[test]
    fn actions_defaults() {
        let c = Config::default();
        assert!(!c.features.actions);
        let a = &c.actions;
        assert_eq!((a.timeout_ms, a.max_chars), (30_000, 8000));
        assert_eq!(a.secrets, "local_only");
        assert!(a.language.is_empty() && a.model.is_empty() && a.include_ai_modes);
        assert!(a.is_terminal("alacritty") && a.is_terminal("kitty") && !a.is_terminal("firefox"));
        assert_eq!(a.prompts.len(), ACTION_PROMPTS.len());
        // leeres ai.model = Vorgabemodell des Anbieters (ohne Preset: Ollama)
        assert_eq!(a.model_for(None, &c.ai), OLLAMA_DEFAULT_MODEL);
        assert_eq!(a.model_for(Some("to_de"), &c.ai), OLLAMA_DEFAULT_MODEL);
        let b = ActionsCfg { model: "small".into(), ..Default::default() };
        assert_eq!(b.model_for(None, &c.ai), "small");
        assert_eq!(b.model_for(Some("clean"), &c.ai), "small");
        // das Modell des Modus geht vor actions.model
        let mut ai = c.ai.clone();
        ai.mode_models.insert("to_de".into(), "big".into());
        assert_eq!(b.model_for(Some("to_de"), &ai), "big");
        assert_eq!(a.model_for(Some("to_de"), &ai), "big");
        assert_eq!(b.model_for(None, &ai), "small");
    }

    #[test]
    fn actions_validation_names_the_field() {
        let field_of = |src: &str| match Config::from_toml(src) {
            Ok(_) => String::new(),
            Err(e) => e.downcast_ref::<ConfigError>().map(|c| c.field.clone()).unwrap_or_default(),
        };
        assert_eq!(field_of("[actions]\ntimeout_ms = 500"), "actions.timeout_ms");
        assert_eq!(field_of("[actions]\nmax_chars = 50000"), "actions.max_chars");
        assert_eq!(field_of("[actions]\nsecrets = \"allow\""), "actions.secrets");
        assert_eq!(field_of("[actions]\nlanguage = \"German\""), "actions.language");
        assert_eq!(field_of("[actions]\nterminal_classes = [\"\"]"), "actions.terminal_classes[0]");
        assert_eq!(field_of("[actions.prompts]\nsummarize = \"x\""), "actions.prompts");
        assert_eq!(field_of("[actions.prompts]\nexplain = \" \""), "actions.prompts.explain");
        assert!(field_of("[actions]\nbogus = 1").contains("actions"));
        assert!(field_of("[features]\nactions = true\n[actions]\nlanguage = \"en\"\nsecrets = \"block\"").is_empty());
    }

    #[test]
    fn actions_prompts_override_single_actions() {
        // die Tabelle ändert einzelne Aktionen, die übrigen behalten die Vorgabe (auch über JSON)
        let c = Config::from_toml("[actions.prompts]\nexplain = \"Short.\"\n").unwrap();
        assert_eq!(c.actions.prompts.len(), ACTION_PROMPTS.len());
        assert_eq!(c.actions.prompts["explain"], "Short.");
        assert_eq!(c.actions.prompts["translate"], ACTION_PROMPTS[1].1);
        let j = Config::from_value(serde_json::json!({"actions": {"prompts": {"explain": "Short."}}})).unwrap();
        assert_eq!(j, c);
    }

    #[test]
    fn actions_render_only_changes_and_round_trip() {
        let p = tmp("actions");
        std::fs::write(&p, "# mine\n[actions]\nmax_chars = 4000 # shorter\n").unwrap();
        let mut c = Config::load(Some(&p)).unwrap();
        c.features.actions = true;
        c.actions.language = "en".into();
        c.actions.prompts.insert("explain".into(), "Explain like I am five.".into());
        c.save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("# mine") && out.contains("max_chars = 4000 # shorter"), "{out}");
        assert!(out.contains("actions = true") && out.contains("language = \"en\""), "{out}");
        assert!(out.contains("Explain like I am five."), "{out}");
        assert!(!out.contains("timeout_ms") && !out.contains("terminal_classes"), "{out}");
        assert_eq!(Config::load(Some(&p)).unwrap(), c);
        // über JSON (set_config) ebenso
        assert_eq!(Config::from_value(c.to_json()).unwrap(), c);
        // nur Default-Werte: nichts zu [actions] in einer neuen Datei
        assert_eq!(Config { actions: ActionsCfg::default(), ..Config::default() }.render_toml("").unwrap(), "");
    }
    #[test]
    fn palette_defaults() {
        let p = &Config::default().palette;
        assert!(p.enabled && p.frecency);
        // Vorgabe ist das Home-Verzeichnis, kein Pfad eines bestimmten Rechners
        assert_eq!(p.project_roots, ["~"]);
        assert_eq!(p.project_depth, 2);
        assert_eq!(p.web_search_url, "https://duckduckgo.com/?q={query}");
        let home = dirs::home_dir().expect("home");
        assert!(home.is_absolute());
        assert_eq!(p.root_paths(), [home]);
        // Terminal automatisch, im Projekt die Shell: kein bestimmtes Programm als Vorgabe
        assert!(p.terminal.is_empty() && p.project_command.is_empty());
        // Zwischenablage und Emoji automatisch (Noctalia bzw. rofi-emoji, nur wenn vorhanden)
        assert!(p.clipboard_command.is_empty() && p.emoji_command.is_empty());
        // ohne [palette] in der Datei gelten dieselben Vorgaben
        assert_eq!(Config::from_toml("").unwrap().palette, *p);
    }

    #[test]
    fn palette_validation_names_the_field() {
        let field_of = |src: &str| match Config::from_toml(src) {
            Ok(_) => String::new(),
            Err(e) => e.downcast_ref::<ConfigError>().map(|c| c.field.clone()).unwrap_or_default(),
        };
        assert_eq!(field_of("[palette]\nproject_depth = 0"), "palette.project_depth");
        assert_eq!(field_of("[palette]\nproject_depth = 5"), "palette.project_depth");
        assert!(field_of("[palette]\nproject_depth = 1").is_empty() && field_of("[palette]\nproject_depth = 4").is_empty());
        assert_eq!(field_of("[palette]\nproject_roots = [\"/a\", \"\"]"), "palette.project_roots[1]");
        assert_eq!(field_of("[palette]\nproject_roots = [\"relative/dir\"]"), "palette.project_roots[0]");
        assert_eq!(field_of("[palette]\nproject_roots = [\"/a\\nb\"]"), "palette.project_roots[0]");
        let many = (0..=PALETTE_MAX_ROOTS).map(|i| format!("\"/r{i}\"")).collect::<Vec<_>>().join(", ");
        assert_eq!(field_of(&format!("[palette]\nproject_roots = [{many}]")), "palette.project_roots");
        assert!(field_of("[palette]\nproject_roots = [\"~\", \"~/src\", \"/srv/git\"]").is_empty());
        assert!(field_of("[palette]\nproject_roots = []").is_empty(), "keine Wurzel = keine Projekte");
        assert_eq!(field_of("[palette]\nenabled = \"yes\""), "palette.enabled");
        assert_eq!(field_of("[palette]\nfrecency = 1"), "palette.frecency");
        assert!(field_of("[palette]\nbogus = 1").contains("palette"));
        // Terminal und Befehl im Projekt: argv, nie eine Shell-Zeile
        for (toml, field) in [
            ("terminal = [\"\"]", "palette.terminal[0]"),
            ("terminal = [\"alacritty\", \"\"]", "palette.terminal[1]"),
            ("terminal = [\"-e\"]", "palette.terminal[0]"),
            ("terminal = [\"bin/term\"]", "palette.terminal[0]"),
            ("terminal = [\" alacritty\"]", "palette.terminal[0]"),
            ("terminal = [\"kitty -e\"]", "palette.terminal[0]"),
            ("terminal = [\"/opt/my term/bin/term \"]", "palette.terminal[0]"),
            ("terminal = [\"alacritty\", \"-e\\n\"]", "palette.terminal[1]"),
            ("project_command = [\"./run\"]", "palette.project_command[0]"),
            ("project_command = [\"claude\", \"a\\u0000b\"]", "palette.project_command[1]"),
            ("terminal = \"alacritty -e\"", "palette.terminal"),
            ("clipboard_command = [\"-x\"]", "palette.clipboard_command[0]"),
            ("clipboard_command = [\"copyq\", \"\"]", "palette.clipboard_command[1]"),
            ("emoji_command = [\"bin/bemoji\"]", "palette.emoji_command[0]"),
            ("emoji_command = [\"rofi -modi emoji\"]", "palette.emoji_command[0]"),
            ("emoji_command = \"bemoji\"", "palette.emoji_command"),
        ] {
            assert_eq!(field_of(&format!("[palette]\n{toml}")), field, "{toml}");
        }
        let many = (0..=PALETTE_MAX_ARGV).map(|i| format!("\"a{i}\"")).collect::<Vec<_>>().join(", ");
        assert_eq!(field_of(&format!("[palette]\nterminal = [{many}]")), "palette.terminal");
        let long = "x".repeat(PALETTE_MAX_ARG_BYTES + 1);
        assert_eq!(field_of(&format!("[palette]\nproject_command = [\"claude\", \"{long}\"]")), "palette.project_command[1]");
        let ok =
            Config::from_toml("[palette]\nterminal = [\"/usr/bin/wezterm\", \"start\", \"--\"]\nproject_command = [\"claude\", \"--model\", \"a b\"]").unwrap();
        assert_eq!(ok.palette.terminal, ["/usr/bin/wezterm", "start", "--"]);
        assert_eq!(ok.palette.project_command, ["claude", "--model", "a b"]);
        let ok =
            Config::from_toml("[palette]\nclipboard_command = [\"copyq\", \"toggle\"]\nemoji_command = [\"/usr/bin/rofi\", \"-show\", \"emoji\"]").unwrap();
        assert_eq!(ok.palette.clipboard_command, ["copyq", "toggle"]);
        assert_eq!(ok.palette.emoji_command, ["/usr/bin/rofi", "-show", "emoji"]);
        // gesetzte Wurzeln mit ~ werden aufgelöst
        let c = Config::from_toml("[palette]\nproject_roots = [\"~/src\"]").unwrap();
        assert_eq!(c.palette.root_paths(), [expand_tilde("~/src")]);
    }

    #[test]
    fn palette_check_root_is_the_rule_of_validate() {
        // das Einstellungsfenster prüft Wurzeln beim Tippen mit derselben Funktion wie `validate` beim Speichern
        for (root, ok) in [("/home/git", true), ("~", true), ("~/src", true), ("", false), ("  ", false), ("src", false), ("~user/x", false), ("/a\nb", false)]
        {
            assert_eq!(PaletteCfg::check_root(root).is_ok(), ok, "{root:?}");
            let mut c = Config::default();
            c.palette.project_roots = vec!["/ok".into(), root.into()];
            let e = c.validate().err();
            assert_eq!(e.is_none(), ok, "{root:?}");
            if let Some(e) = e {
                assert_eq!((e.field.as_str(), Some(e.msg.clone())), ("palette.project_roots[1]", PaletteCfg::check_root(root).err()), "{root:?}");
            }
        }
        assert_eq!(PaletteCfg::check_root("rel").unwrap_err(), "must be an absolute path or start with ~/");
    }

    #[test]
    fn palette_search_url_needs_https_and_one_placeholder_outside_the_host() {
        let bad = |url: &str| Config::from_toml(&format!("[palette]\nweb_search_url = \"{url}\"")).unwrap_err().downcast_ref::<ConfigError>().cloned();
        for url in [
            "http://duckduckgo.com/?q={query}",
            "duckduckgo.com/?q={query}",
            "https://duckduckgo.com/?q=",
            "https://duckduckgo.com/?q={query}&r={query}",
            "https://{query}.example.com/",
            "https://example.{query}/",
            "https://example.com:{query}/",
            "https://user:{query}@example.com/",
            "https://user:secret@example.com/?q={query}",
            "https:///?q={query}",
            "",
        ] {
            let e = bad(url).unwrap_or_else(|| panic!("{url} muss abgelehnt werden"));
            assert_eq!(e.field, "palette.web_search_url", "{url}: {}", e.msg);
        }
        for url in [
            "https://duckduckgo.com/?q={query}",
            "https://www.startpage.com/do/search?query={query}&language=english",
            "https://example.org/search/{query}",
            "https://example.org/#{query}",
            "https://localhost:8443/s?q={query}",
        ] {
            assert!(PaletteCfg::check_search_url(url).is_ok(), "{url}");
        }
        assert!(bad("https://duckduckgo.com/?q={query}&r={query}").unwrap().msg.contains("exactly once"));
        assert!(bad("https://{query}.example.com/").unwrap().msg.contains("not in the host"));
    }

    #[test]
    fn palette_render_only_changes_and_round_trip() {
        let p = tmp("palette");
        std::fs::write(&p, "# mine\n[palette]\nproject_depth = 3 # deeper\n").unwrap();
        let mut c = Config::load(Some(&p)).unwrap();
        assert_eq!(c.palette.project_depth, 3);
        c.palette.frecency = false;
        c.palette.project_roots = vec!["/home/git".into(), "~/work".into()];
        c.palette.terminal = vec!["alacritty".into(), "-e".into()];
        c.palette.project_command = vec!["claude".into()];
        c.save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("# mine") && out.contains("project_depth = 3 # deeper"), "{out}");
        assert!(out.contains("frecency = false") && out.contains("~/work"), "{out}");
        assert!(out.contains("terminal = [\"alacritty\", \"-e\"]") && out.contains("project_command = [\"claude\"]"), "{out}");
        assert!(!out.contains("enabled") && !out.contains("web_search_url"), "{out}");
        assert_eq!(Config::load(Some(&p)).unwrap(), c);
        assert_eq!(Config::from_value(c.to_json()).unwrap(), c);
        // nur Vorgaben: nichts zu [palette] in einer neuen Datei; und eine zurückgesetzte Wurzelliste verschwindet wieder
        assert_eq!(Config { palette: PaletteCfg::default(), ..Config::default() }.render_toml("").unwrap(), "");
        let q = tmp("palette-new");
        let custom = Config {
            palette: PaletteCfg { enabled: false, web_search_url: "https://example.org/?s={query}".into(), ..Default::default() },
            ..Config::default()
        };
        custom.save(&q).unwrap();
        let out = std::fs::read_to_string(&q).unwrap();
        assert_eq!(out.trim(), "[palette]\nenabled = false\nweb_search_url = \"https://example.org/?s={query}\"");
        assert_eq!(Config::load(Some(&q)).unwrap(), custom);
        for f in [p, q] {
            let _ = std::fs::remove_dir_all(f.parent().unwrap());
        }
    }

    #[test]
    fn diagnose_defaults_and_validation() {
        let d = &Config::default().diagnose;
        assert!(!d.enabled && d.pseudonymize && d.boot_hint && d.ping_targets.is_empty() && d.model.is_empty());
        assert_eq!((d.report_kib, d.rounds, d.timeout_ms), (48, 3, DIAGNOSE_DEFAULT_TIMEOUT_MS));
        // kein Temperaturlogger als Vorgabe: leer, und leer ist gültig (auch nur Leerzeichen)
        assert_eq!(d.temp_log_dir, "");
        assert_eq!(d.temp_log_path(), None);
        assert_eq!(Config::from_toml("").unwrap().diagnose, *d);
        for empty in ["", "  "] {
            assert_eq!(DiagnoseCfg::check_temp_log_dir(empty), Ok(()), "{empty:?}");
            assert!(Config::from_toml(&format!("[diagnose]\ntemp_log_dir = \"{empty}\"")).is_ok(), "{empty:?}");
        }
        for (toml, field) in [
            ("report_kib = 7", "diagnose.report_kib"),
            ("report_kib = 193", "diagnose.report_kib"),
            ("rounds = 0", "diagnose.rounds"),
            ("rounds = 6", "diagnose.rounds"),
            ("timeout_ms = 4999", "diagnose.timeout_ms"),
            ("temp_log_dir = \"relative\"", "diagnose.temp_log_dir"),
            ("temp_log_dir = \"/home/blub/../etc\"", "diagnose.temp_log_dir"),
            ("temp_log_dir = \"a\\nb\"", "diagnose.temp_log_dir"),
            ("model = \"a\\nb\"", "diagnose.model"),
            ("bogus = 1", "diagnose"),
            ("ping_targets = [{name = \"-x\", address = \"1.1.1.1\"}]", "diagnose.ping_targets[0].name"),
            ("ping_targets = [{name = \"nas\", address = \"-c1\"}]", "diagnose.ping_targets[0].address"),
            ("ping_targets = [{name = \"nas\", address = \"a b\"}]", "diagnose.ping_targets[0].address"),
            ("ping_targets = [{name = \"nas\", address = \"1.1.1.1\"}, {name = \"NAS\", address = \"1.0.0.1\"}]", "diagnose.ping_targets[1].name"),
            ("ping_targets = [{name = \"nas\", address = \"x\", port = 1}]", "diagnose.ping_targets[0]"),
        ] {
            assert!(field_of(&format!("[diagnose]\n{toml}")).starts_with(field), "{toml}: {}", field_of(&format!("[diagnose]\n{toml}")));
        }
        let many = (0..=DIAGNOSE_MAX_PING_TARGETS).map(|i| format!("{{name = \"t{i}\", address = \"10.0.0.{i}\"}}")).collect::<Vec<_>>().join(", ");
        assert_eq!(field_of(&format!("[diagnose]\nping_targets = [{many}]")), "diagnose.ping_targets");
        let ok = Config::from_toml(
            "[diagnose]\nreport_kib = 8\nrounds = 5\ntemp_log_dir = \"~/temps\"\nping_targets = [{name = \"gateway\", address = \"192.0.2.1\"}, {name = \"nas\", address = \"nas.example.org\"}, {name = \"v6\", address = \"2001:db8::1\"}, {name = \"1.1.1.1\", address = \"1.1.1.1\"}]",
        )
        .unwrap();
        assert_eq!(ok.diagnose.ping_targets.len(), 4);
        assert_eq!(ok.diagnose.temp_log_path(), Some(expand_tilde("~/temps")));
        for a in ["192.0.2.1", "::1", "nas", "nas.example.org.", "a-b.c"] {
            assert!(PingTargetEntry::check_address(a).is_ok(), "{a}");
        }
        for a in ["", "-c", "a..b", "a_b", "x-.y", &"a".repeat(64), "a b", "1.2.3.4 -f"] {
            assert!(PingTargetEntry::check_address(a).is_err(), "{a}");
        }
    }

    #[test]
    fn diagnose_model_defaults_to_sonnet_on_claude_and_follows_the_server_otherwise() {
        let mut c = Config::default();
        c.ai.preset = "anthropic".into();
        assert_eq!(c.diagnose.model_for(&c.ai), DIAGNOSE_ANTHROPIC_DEFAULT_MODEL);
        assert_eq!(DIAGNOSE_ANTHROPIC_DEFAULT_MODEL, "claude-sonnet-5-5");
        // auch wenn ai.model gesetzt ist: die Diagnose hat ihre eigene Vorgabe (Antwort 3)
        c.ai.model = "claude-haiku-5-5".into();
        assert_eq!(c.diagnose.model_for(&c.ai), DIAGNOSE_ANTHROPIC_DEFAULT_MODEL);
        c.diagnose.model = " claude-opus-5-5 ".into();
        assert_eq!(c.diagnose.model_for(&c.ai), "claude-opus-5-5");
        // anderer Server: leer folgt ai.model bzw. dessen Vorgabe, nie ein Claude-Modell an Ollama
        let mut o = Config::default();
        o.ai.preset = "ollama".into();
        assert_eq!(o.diagnose.model_for(&o.ai), OLLAMA_DEFAULT_MODEL);
        o.ai.model = "llama3".into();
        assert_eq!(o.diagnose.model_for(&o.ai), "llama3");
        // Speichern: ein gesetztes Modell muss bei eingeschalteter Diagnose zum Server passen
        o.diagnose.model = "claude-sonnet-5-5".into();
        assert!(o.validate_new().is_ok(), "aus: keine Prüfung");
        o.diagnose.enabled = true;
        o.ai.preset = "openai".into();
        assert_eq!(o.validate_new().unwrap_err().field, "diagnose.model");
    }

    #[test]
    fn diagnose_render_only_changes_and_round_trip() {
        let p = tmp("diagnose");
        std::fs::write(&p, "# mine\n[diagnose]\nrounds = 2 # fewer\n").unwrap();
        let mut c = Config::load(Some(&p)).unwrap();
        assert_eq!(c.diagnose.rounds, 2);
        c.diagnose.enabled = true;
        c.diagnose.ping_targets = vec![
            PingTargetEntry { name: "gateway".into(), address: "192.0.2.1".into() },
            PingTargetEntry { name: "nas".into(), address: "nas.example.org".into() },
        ];
        c.save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("# mine") && out.contains("rounds = 2 # fewer") && out.contains("enabled = true"), "{out}");
        assert!(out.contains("nas.example.org") && !out.contains("report_kib") && !out.contains("temp_log_dir"), "{out}");
        assert_eq!(Config::load(Some(&p)).unwrap(), c);
        assert_eq!(Config::from_value(c.to_json()).unwrap(), c);
        // Ziele wieder entfernt: sie verschwinden aus der Datei
        c.diagnose.ping_targets.clear();
        c.save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(!out.contains("ping_targets") && !out.contains("nas.example.org"), "{out}");
        assert_eq!(Config::load(Some(&p)).unwrap(), c);
        assert_eq!(Config::default().render_toml("").unwrap(), "");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn palette_model_and_timeout() {
        let c = Config::default();
        assert_eq!((c.palette.model.as_str(), c.palette.timeout_ms), ("", PALETTE_DEFAULT_TIMEOUT_MS));
        // leer folgt ai.model bzw. der Vorgabe des Servers: Claude Haiku 5.5 beim Preset Anthropic
        let mut a = Config::default();
        a.ai.preset = "anthropic".into();
        a.ai.provider = "anthropic".into();
        a.ai.model.clear();
        assert_eq!(a.palette.model_for(&a.ai), ANTHROPIC_DEFAULT_MODEL);
        assert_eq!(ANTHROPIC_DEFAULT_MODEL, "claude-haiku-5-5");
        a.ai.model = "claude-sonnet-5-5".into();
        assert_eq!(a.palette.model_for(&a.ai), "claude-sonnet-5-5");
        a.palette.model = " claude-opus-5-5 ".into();
        assert_eq!(a.palette.model_for(&a.ai), "claude-opus-5-5");
        // Bereich der Zeitgrenze, Feldname in der Meldung
        let field_of = |src: &str| match Config::from_toml(src) {
            Ok(_) => String::new(),
            Err(e) => e.downcast_ref::<ConfigError>().map(|c| c.field.clone()).unwrap_or_default(),
        };
        assert_eq!(field_of("[palette]\ntimeout_ms = 999"), "palette.timeout_ms");
        assert_eq!(field_of("[palette]\ntimeout_ms = 60001"), "palette.timeout_ms");
        assert!(field_of("[palette]\ntimeout_ms = 1000").is_empty() && field_of("[palette]\ntimeout_ms = 60000").is_empty());
        assert_eq!(field_of("[palette]\nmodel = \"a\\nb\""), "palette.model");
        // Laden prüft das Modell nicht gegen den Server (ein falsches Modell blockiert nichts), Speichern schon
        let src = "[ai]\npreset = \"anthropic\"\nprovider = \"anthropic\"\n[palette]\nmodel = \"llama3\"\n";
        let loaded = Config::from_toml(src).unwrap();
        assert_eq!(loaded.validate_new().unwrap_err().field, "palette.model");
        let mut off = loaded.clone();
        off.palette.enabled = false;
        assert!(off.validate_new().is_ok(), "ausgeschaltete Palette prüft ihr Modell nicht");
        let mut ok = loaded;
        ok.palette.model = "claude-haiku-5-5".into();
        assert!(ok.validate_new().is_ok());
        // nur Abweichungen in der Datei
        let p = tmp("palette-ai");
        let mut c = Config::default();
        c.save(&p).unwrap();
        assert!(!std::fs::read_to_string(&p).unwrap().contains("timeout_ms"));
        c.palette.timeout_ms = 12_000;
        c.save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("[palette]\ntimeout_ms = 12000") && !out.contains("model = \"\""), "{out}");
        assert_eq!(Config::load(Some(&p)).unwrap(), c);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn palette_changes_apply_live() {
        let (a, mut b) = (Config::default(), Config::default());
        b.palette.enabled = false;
        b.palette.project_roots.clear();
        assert_eq!(reload_kind(&a, &b), ReloadKind::Live);
    }

    #[test]
    fn mode_models_pick_the_model_and_are_validated() {
        let mut ai = AiCfg::default();
        assert_eq!(ai.model_for("to_de"), OLLAMA_DEFAULT_MODEL);
        ai.mode_models.insert("to_de".into(), "claude-sonnet-5-5".into());
        assert_eq!(ai.model_for("to_de"), "claude-sonnet-5-5");
        assert_eq!(ai.model_for("clean"), OLLAMA_DEFAULT_MODEL);
        let field_of = |src: &str| match Config::from_toml(src) {
            Ok(_) => String::new(),
            Err(e) => e.downcast_ref::<ConfigError>().map(|c| c.field.clone()).unwrap_or_default(),
        };
        assert_eq!(field_of("[ai.mode_models]\nsummary = \"x\""), "ai.mode_models");
        assert_eq!(field_of("[ai.mode_models]\nclean = \" \""), "ai.mode_models.clean");
        assert_eq!(field_of("[ai]\nformality = \"du\""), "ai.formality");
        assert!(field_of("[ai]\nformality = \"formal\"\n[ai.mode_models]\nto_de = \"big\"").is_empty());
        // ein Modus, der mit seinem Modell verschwindet, ist kein Fehler; einer, der allein verschwindet, schon
        assert_eq!(field_of("[ai]\nremoved_modes = [\"to_de\"]\n[ai.modes]\nclean = \"x\"\n[ai.mode_models]\nto_de = \"big\""), "ai.mode_models");
    }

    #[test]
    fn formality_and_mode_models_round_trip() {
        let p = tmp("mode_models");
        std::fs::write(&p, "# mine\n[ai]\nmodel = \"claude-haiku-5-5\" # fast\n").unwrap();
        let mut c = Config::load(Some(&p)).unwrap();
        c.ai.formality = "informal".into();
        c.ai.mode_models.insert("to_de".into(), "claude-sonnet-5-5".into());
        c.save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("# mine") && out.contains("# fast"), "{out}");
        assert!(out.contains("formality = \"informal\"") && out.contains("[ai.mode_models]") && out.contains("to_de = \"claude-sonnet-5-5\""), "{out}");
        assert!(!out.contains("[ai.modes]"), "{out}");
        assert_eq!(Config::load(Some(&p)).unwrap(), c);
        assert_eq!(Config::from_value(c.to_json()).unwrap(), c);
        // Eintrag entfernt, Anrede zurück auf auto: der Eintrag verschwindet, vorhandene Schlüssel bleiben stehen
        c.ai.mode_models.clear();
        c.ai.formality = "auto".into();
        c.save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(!out.contains("to_de =") && !out.contains("[ai.mode_models]") && out.contains("formality = \"auto\""), "{out}");
        assert_eq!(Config::load(Some(&p)).unwrap(), c);
        // nur Defaults: nichts davon in einer neuen Datei
        assert_eq!(Config::default().render_toml("").unwrap(), "");
    }

    /// Die Datei des Users nach dem Live-Test (Oktober 2026): das Fenster hatte beim ersten Apply mit dem Preset
    /// Anthropic die eingebauten Modi wortgleich in `[ai.modes]` geschrieben und kein `model`.
    fn frozen_user_file() -> String {
        let mut f = String::from("# my config\nsource = \"alsa_input.usb-046d_Logitech_BRIO_DF92068A-03.analog-stereo\"\n\n[ai]\npreset = \"anthropic\"\nprovider = \"anthropic\"\nendpoint = \"https://api.anthropic.com\"\napi_key_file = \"~/.config/anthropic/api-key\" # 0600\n\n[ai.modes]\n");
        for (name, prompt) in [("clean", PROMPT_CLEAN), ("email", PROMPT_EMAIL), ("to_de", PROMPT_TO_DE), ("to_en", PROMPT_TO_EN)] {
            f.push_str(&format!("{name} = \"\"\"\n{prompt}\"\"\"\n"));
        }
        f.push_str("\n[features]\nactions = true\n");
        f
    }

    #[test]
    fn frozen_default_modes_are_recognised_and_dropped_on_save() {
        let src = frozen_user_file();
        let c = Config::from_toml(&src).unwrap();
        assert_eq!(c.ai.modes, AiCfg::default().modes, "wortgleiche Einträge sind die Vorgabe");
        // ohne `model` gilt das Vorgabemodell von Claude, nicht mehr das von Ollama
        assert_eq!(c.ai.model, "");
        assert_eq!(c.ai.effective_model(), ANTHROPIC_DEFAULT_MODEL);
        assert_eq!(c.actions.model_for(Some("to_de"), &c.ai), ANTHROPIC_DEFAULT_MODEL);
        assert!(c.validate_new().is_ok());
        let out = c.render_toml(&src).unwrap();
        assert!(!out.contains("[ai.modes]") && !out.contains("You correct dictated text"), "{out}");
        assert!(out.contains("# my config") && out.contains("# 0600") && out.contains("preset = \"anthropic\""), "{out}");
        assert!(out.contains("[features]\nactions = true"), "{out}");
        assert_eq!(Config::from_toml(&out).unwrap(), c);
        // ein geänderter Modus bleibt beim selben Speichern erhalten, die unveränderten entfallen
        let mut changed = c.clone();
        changed.ai.modes.insert("to_en".into(), "Translate into British English.".into());
        let out = changed.render_toml(&src).unwrap();
        assert!(out.contains("[ai.modes]\nto_en = ") && out.contains("British English"), "{out}");
        assert!(!out.contains("You correct dictated text") && !out.contains("into natural, fluent English"), "{out}");
        assert_eq!(Config::from_toml(&out).unwrap(), changed);
    }

    #[test]
    fn frozen_superseded_clean_prompt_loads_as_the_current_default() {
        const OLD: &str = "You correct dictated text.\nFix punctuation, capitalization and obvious speech recognition errors. Keep the wording, the language and the line breaks. A dictated question or request stays a question or request: correct it like any other sentence.\nOutput only the corrected text: no quotes, notes or explanations.";
        // the old built-in text, frozen word for word: replaced by the new default
        let c = Config::from_toml(&format!("[ai.modes]\nclean = \"\"\"\n{OLD}\"\"\"\nemail = \"mine\"\n")).unwrap();
        assert_eq!(c.ai.modes["clean"], PROMPT_CLEAN);
        assert_ne!(PROMPT_CLEAN, OLD);
        assert_eq!(c.ai.modes["email"], "mine");
        // the user's own text stays, also a slightly edited copy of the old default
        let edited = OLD.replace("obvious ", "");
        for own in ["Fix it.", edited.as_str(), &format!("{OLD} ")] {
            let c = Config::from_toml(&format!("[ai.modes]\nclean = {own:?}\n")).unwrap();
            assert_eq!(c.ai.modes["clean"], own);
        }
        // the old text under another mode name is a custom mode and stays
        let c = Config::from_toml(&format!("[ai.modes]\nmine = {OLD:?}\n")).unwrap();
        assert_eq!(c.ai.modes["mine"], OLD);
        assert_eq!(c.ai.modes["clean"], PROMPT_CLEAN);
    }

    #[test]
    fn modes_file_holds_changes_additions_and_removals() {
        let p = tmp("modes_delta");
        std::fs::write(&p, "# keep me\n[ai]\ntimeout_ms = 5000 # slow box\n").unwrap();
        let mut c = Config::load(Some(&p)).unwrap();
        c.ai.modes.insert("clean".into(), "Fix it.".into());
        c.ai.modes.insert("mine".into(), "Make it shorter.".into());
        c.ai.modes.remove("email");
        c.ai.modes.remove("to_en");
        c.save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("# keep me") && out.contains("# slow box"), "{out}");
        assert!(out.contains("removed_modes = [\"email\", \"to_en\"]"), "{out}");
        assert!(out.contains("clean = \"Fix it.\"") && out.contains("mine = \"Make it shorter.\""), "{out}");
        assert!(!out.contains("to_de"), "unveränderte eingebaute Modi stehen nicht in der Datei: {out}");
        assert_eq!(Config::load(Some(&p)).unwrap(), c);
        // eingebauten Modus zurückholen und Änderung zurücknehmen: die Einträge verschwinden wieder
        c.ai.modes.insert("email".into(), PROMPT_EMAIL.into());
        c.ai.modes.insert("clean".into(), PROMPT_CLEAN.into());
        c.save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("removed_modes = [\"to_en\"]") && !out.contains("clean ="), "{out}");
        assert_eq!(Config::load(Some(&p)).unwrap(), c);
        c.ai.modes = AiCfg::default().modes;
        c.save(&p).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(!out.contains("removed_modes") && !out.contains("[ai.modes]") && out.contains("# slow box"), "{out}");
    }

    #[test]
    fn modes_merge_over_the_builtins() {
        // auch eine ältere Datei mit nur einem Teil der Modi: die übrigen eingebauten gelten weiter
        let c = Config::from_toml("[ai.modes]\nmine = \"Shorter.\"\nclean = \"Fix.\"\n").unwrap();
        let names: Vec<&str> = c.ai.modes.keys().map(String::as_str).collect();
        assert_eq!(names, ["clean", "email", "mine", "prompt", "to_de", "to_en"]);
        assert_eq!((c.ai.modes["clean"].as_str(), c.ai.modes["to_de"].as_str()), ("Fix.", PROMPT_TO_DE));
        let c = Config::from_toml("[ai]\nremoved_modes = [\"email\", \"to_de\"]\ndefault_mode = \"clean\"\n").unwrap();
        assert_eq!(c.ai.modes.keys().collect::<Vec<_>>(), ["clean", "prompt", "to_en"]);
        // JSON (get_config/set_config) trägt die vollständige Liste: ein fehlender Modus ist entfernt
        let j = Config::from_value(serde_json::json!({"ai": {"modes": {"clean": "x"}}})).unwrap();
        assert_eq!(j.ai.modes.len(), 1);
        assert!(j.to_json()["ai"].get("removed_modes").is_none());
    }

    #[test]
    fn removed_modes_are_validated() {
        assert_eq!(field_of("[ai]\nremoved_modes = [\"clean\", \"mine\"]"), "ai.removed_modes[1]");
        assert_eq!(field_of("[ai]\nremoved_modes = [1]"), "ai.removed_modes[0]");
        assert_eq!(field_of("[ai]\nremoved_modes = \"email\""), "ai.removed_modes");
        assert_eq!(field_of("[ai]\nremoved_modes = [\"email\"]\n[ai.modes]\nemail = \"x\""), "ai.removed_modes[0]");
        // Verweise auf entfernte Modi sind unbekannte Modi
        assert_eq!(field_of("[ai]\nremoved_modes = [\"email\"]\ndefault_mode = \"email\""), "ai.default_mode");
        assert_eq!(field_of("[ai]\nremoved_modes = [\"to_de\"]\n[ai.mode_models]\nto_de = \"big\""), "ai.mode_models");
        assert_eq!(field_of("[ai.modes]\nclean = 3"), "ai.modes.clean");
    }

    #[test]
    fn action_prompts_file_holds_only_changes() {
        let mut c = Config::default();
        c.features.actions = true;
        let out = c.render_toml("").unwrap();
        assert!(!out.contains("prompts"), "{out}");
        c.actions.prompts.insert("explain".into(), "Explain briefly.".into());
        let src = "[actions.prompts]\nexplain = \"Old.\"\ntranslate = \"\"\"\n".to_string() + ACTION_PROMPTS[1].1 + "\"\"\"\n";
        let out = c.render_toml(&src).unwrap();
        assert!(out.contains("explain = \"Explain briefly.\"") && !out.contains("translate"), "{out}");
        assert_eq!(Config::from_toml(&out).unwrap(), c);
    }

    #[test]
    fn model_follows_the_provider_when_empty() {
        let ai = |preset: &str, provider: &str| AiCfg { preset: preset.into(), provider: provider.into(), ..AiCfg::default() };
        assert_eq!(AiCfg::default().effective_model(), OLLAMA_DEFAULT_MODEL);
        assert_eq!(ai("anthropic", "anthropic").effective_model(), ANTHROPIC_DEFAULT_MODEL);
        assert_eq!(ai("", "anthropic").effective_model(), ANTHROPIC_DEFAULT_MODEL);
        assert_eq!(ai("ollama", "ollama").effective_model(), OLLAMA_DEFAULT_MODEL);
        for p in ["openai", "lmstudio", "openrouter"] {
            assert_eq!(ai(p, "openai").effective_model(), "", "{p} hat kein Vorgabemodell");
        }
        // Custom nimmt die Vorgabe des Protokolls
        assert_eq!(ai("custom", "anthropic").effective_model(), ANTHROPIC_DEFAULT_MODEL);
        // ein gesetztes Modell gilt immer
        let set = AiCfg { model: " claude-sonnet-5-5 ".into(), ..ai("anthropic", "anthropic") };
        assert_eq!(set.effective_model(), "claude-sonnet-5-5");
        // alte Datei mit festem Vorgabewert: unverändert lesbar
        let c = Config::from_toml("[ai]\nprovider = \"openai\"\nendpoint = \"http://127.0.0.1:8080/v1\"\n").unwrap();
        assert_eq!(c.ai.effective_model(), "");
    }

    #[test]
    fn models_must_fit_the_server_when_saving() {
        let new_err = |src: &str| match Config::from_toml(src).unwrap().validate_new() {
            Ok(()) => String::new(),
            Err(e) => e.field,
        };
        let anth = "[features]\nai = true\n[ai]\npreset = \"anthropic\"\nprovider = \"anthropic\"\n";
        assert_eq!(new_err(anth), "");
        assert_eq!(new_err(&format!("{anth}model = \"qwen2.5:7b-instruct\"")), "ai.model");
        assert_eq!(new_err(&format!("{anth}[ai.mode_models]\nto_de = \"gpt-4o\"")), "ai.mode_models.to_de");
        assert_eq!(new_err(&format!("{anth}[actions]\nmodel = \"llama3\"")), "actions.model");
        assert_eq!(new_err(&format!("{anth}[ai.mode_models]\nto_de = \"claude-sonnet-5-5\"")), "");
        // ohne Vorgabemodell ist das Modell Pflicht, sobald die KI an ist (Diktat oder Textaktionen)
        let lms = "[ai]\npreset = \"lmstudio\"\nprovider = \"openai\"\n";
        assert_eq!(new_err(lms), "");
        assert_eq!(new_err(&format!("[features]\nactions = true\n{lms}")), "ai.model");
        assert_eq!(new_err(&format!("[features]\nactions = true\n{lms}model = \"qwen2.5-7b-instruct\"")), "");
        // Claude bei einem anderen Cloud-Anbieter: Fehler; bei eigenen Servern nur eine Warnung
        let c = |preset: &str, provider: &str, endpoint: &str| AiCfg {
            preset: preset.into(),
            provider: provider.into(),
            endpoint: endpoint.into(),
            ..AiCfg::default()
        };
        assert!(c("openai", "openai", "").check_model("claude-haiku-5-5").is_err());
        assert!(c("openrouter", "openai", "").check_model("anthropic/claude-haiku-5-5") == Ok(None));
        assert!(matches!(c("ollama", "ollama", "").check_model("claude-haiku-5-5"), Ok(Some(_))));
        assert!(matches!(c("custom", "anthropic", "http://127.0.0.1:4000").check_model("gpt-4o"), Ok(Some(_))));
        assert_eq!(c("custom", "anthropic", "http://127.0.0.1:4000").check_model("anthropic.claude-sonnet-4-6-v1:0"), Ok(None));
        assert!(c("anthropic", "anthropic", "").check_model("Claude-Haiku-5-5") == Ok(None));
        assert!(c("anthropic", "anthropic", "").serves_model("claude-opus-5-5"));
        assert!(!c("ollama", "ollama", "").serves_model("qwen2.5:7b-instruct"));
        // beim Laden kein Fehler: eine ältere Datei blockiert das Diktat nicht
        assert!(Config::from_toml(&format!("{anth}model = \"qwen2.5:7b-instruct\"")).is_ok());
    }

    #[test]
    fn saving_rejects_choosing_a_parakeet_model_in_a_build_without_onnx() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-config-onnx-{}", std::process::id())));
        let (parakeet, other) = (dir.join("parakeet"), dir.join("other"));
        std::fs::create_dir_all(&parakeet).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let whisper = Config { model: dir.join("model.bin").display().to_string(), ..Config::default() };
        let stored_parakeet = Config { model: parakeet.display().to_string(), ..Config::default() };

        // Das Laden bleibt unberührt (eine ältere Datei lädt weiter), nur das Speichern prüft die Engine
        assert!(stored_parakeet.validate().is_ok() && stored_parakeet.validate_new().is_ok());
        // Die Wahl eines solchen Modells scheitert am Feld, von Whisper aus, von einem anderen Ordner aus und ohne bekannte Datei
        for current in [Some(&whisper), Some(&Config { model: other.display().to_string(), ..Config::default() }), None] {
            let verdict = stored_parakeet.validate_save(current);
            assert_eq!(verdict.is_ok(), onnx_available());
            if let Err(e) = verdict {
                assert_eq!(e.field, "model");
                assert!(e.to_string().contains("no ONNX support"), "{e}");
            }
        }
        // Steht es schon so in der Datei, geht jede andere Änderung durch (auch der Pfad mit `~` oder anders geschrieben)
        let changed = Config { threads: 2, ..stored_parakeet.clone() };
        changed.validate_save(Some(&stored_parakeet)).unwrap();
        // Die übrigen Prüfungen von `validate_new` gelten weiter, auch neben einem nicht ausführbaren Modell
        let mut ai = stored_parakeet.clone();
        ai.features.ai = true;
        ai.ai.preset = "anthropic".into();
        ai.ai.provider = "anthropic".into();
        ai.ai.model = "qwen2.5:7b-instruct".into();
        assert_eq!(ai.validate_save(Some(&stored_parakeet)).unwrap_err().field, "ai.model");
        // Whisper geht in jeder Fassung, auch von einem nicht ausführbaren Modell weg
        whisper.validate_save(Some(&stored_parakeet)).unwrap();
    }

    #[test]
    fn profile_model_defaults_validation_and_overrides_only_toml() {
        // Default profile model is empty and omitted when saving TOML.
        let cfg = Config {
            profiles: vec![
                ProfileCfg { name: "plain".into(), match_class: vec!["kitty".into()], ..ProfileCfg::default() },
                ProfileCfg { name: "custom".into(), match_class: vec!["firefox".into()], model: "~/models/ggml-small.bin".into(), ..ProfileCfg::default() },
            ],
            ..Config::default()
        };
        assert!(cfg.profiles[0].model.is_empty());
        let toml = cfg.render_toml("").unwrap();
        let blocks: Vec<&str> = toml.split("[[profiles]]").skip(1).collect();
        assert_eq!(blocks.len(), 2, "{toml}");
        assert!(!blocks[0].contains("model"), "default empty model must not be written: {}", blocks[0]);
        assert!(blocks[1].contains("model = \"~/models/ggml-small.bin\""), "override must be written: {}", blocks[1]);
        let roundtrip = Config::from_toml(&toml).unwrap();
        assert_eq!(roundtrip.profiles, cfg.profiles);

        // Control characters and whitespace-only paths are rejected at profiles[i].model.
        let mut bad = Config { profiles: vec![ProfileCfg { name: "a".into(), model: "   ".into(), ..ProfileCfg::default() }], ..Config::default() };
        assert_eq!(bad.validate().unwrap_err().field, "profiles[0].model");
        bad.profiles[0].model = "bad\npath".into();
        assert_eq!(bad.validate().unwrap_err().field, "profiles[0].model");
    }

    #[test]
    fn saving_rejects_choosing_a_parakeet_profile_model_without_onnx() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-config-prof-onnx-{}", std::process::id())));
        let (parakeet, other) = (dir.join("parakeet"), dir.join("other"));
        std::fs::create_dir_all(&parakeet).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let plain = Config {
            profiles: vec![ProfileCfg { name: "mail".into(), match_class: vec!["thunderbird".into()], ..ProfileCfg::default() }],
            ..Config::default()
        };
        let with_parakeet = Config {
            profiles: vec![ProfileCfg {
                name: "mail".into(),
                match_class: vec!["thunderbird".into()],
                model: parakeet.display().to_string(),
                ..ProfileCfg::default()
            }],
            ..Config::default()
        };

        // Loading an existing config stays permissive; saving checks engine availability.
        assert!(with_parakeet.validate().is_ok());
        for current in [Some(&plain), None] {
            let verdict = with_parakeet.validate_save(current);
            assert_eq!(verdict.is_ok(), onnx_available());
            if let Err(e) = verdict {
                assert_eq!(e.field, "profiles[0].model");
                assert!(e.to_string().contains("no ONNX support"), "{e}");
            }
        }
        // Unchanged existing profile model does not block saving other settings.
        let other_change = Config { threads: 2, ..with_parakeet.clone() };
        other_change.validate_save(Some(&with_parakeet)).unwrap();
        // Changing to a different Parakeet folder is rejected without ONNX.
        let mut switched = with_parakeet.clone();
        switched.profiles[0].model = other.display().to_string();
        assert_eq!(switched.validate_save(Some(&with_parakeet)).is_ok(), onnx_available());
        // Clearing back to the global model is always accepted.
        plain.validate_save(Some(&with_parakeet)).unwrap();
    }

    /// Dictation does not start with the old values, and no save puts them in the place of the new ones.
    #[test]
    fn a_lost_dictate_file_stops_dictation() {
        let dir = TestDir::new("config-lost-dictate");
        let path = dir.join("config.toml");
        std::fs::write(&path, "threads = 3\n[features]\nhistory = true\n").unwrap();
        ConfigSet::of(&path).update(File::Dictate, |_| Ok(()), |_| Ok(())).unwrap();
        let c = Config::load(Some(&path)).unwrap();
        std::fs::remove_file(dir.join("dictate.toml")).unwrap();
        let names = || std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect::<std::collections::BTreeSet<_>>();
        for old_there in [true, false] {
            if !old_there {
                std::fs::remove_file(&path).unwrap();
            }
            let before = names();
            for e in [Config::load(Some(&path)).unwrap_err(), c.save(&path).unwrap_err(), c.clone().save_changes(&c, &path).unwrap_err()] {
                assert!(format!("{e:#}").contains("dictate.toml is missing. Put it back, or delete"), "{e:#}");
            }
            assert_eq!(names(), before, "nothing is written");
        }
    }
}
