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

//! Nachbearbeitung zwischen `Streamer::finish` und dem `final`-Event.
//!
//! Reihenfolge (jeder Schritt nur bei eingeschaltetem Feature bzw. wenn das Profil ihn verlangt):
//! 1. Sprachbefehle ([`commands`])
//! 2. Vokabular-Ersetzungen ([`vocabulary`]; die Begriffe gehen schon vorher in den Whisper-Prompt)
//! 3. Profil ([`profile`]): Satzzeichen, Anfangsbuchstabe
//! 4. KI: das separate Programm `dictate-text` (Phase 1, Block 8) als letzter Textschritt, siehe [`process_with`]
//! 5. Leerzeichen am Ende (Profil vor `typing.trailing_space`)
//!
//! Der Verlauf ([`history`]) wird erst im Kern geschrieben, wenn das `final`-Event wirklich mit Text rausgeht
//! (ein `cancel` während `finalizing` verwirft das Ergebnis noch).

pub mod history;
pub mod profile;
pub mod vocabulary;

pub use dictate_finish::commands;
pub use dictate_finish::{grapheme_count, Output, Rewrite, Typed, KEEP, UNDO_MAX_KEYS, UNDO_WINDOW};

use crate::config::Config;
use crate::tool::CancelFlag;
#[cfg(test)]
use std::time::{Duration, Instant};

/// Verarbeitet den Rohtext (`dictate_finish::process`) und führt den KI-Schritt aus, falls ein Modus gilt. `app` ist die
/// `app_id` aus `start`, `last_typed` das zuletzt getippte Diktat (für „rückgängig“), `cancel` bricht einen laufenden
/// KI-Aufruf ab. Kein Text kommt in ein Log, auch nicht mit `DICTATE_DEBUG`. The AI step goes to
/// [`crate::text_tool::target`] without a configuration file: only to an instance named by `DICTATE_TEXT_SOCKET`, never
/// to the program of the session (review of block 8, N7); [`process_with`] takes another target.
pub fn process(cfg: &Config, raw: &str, app: Option<&str>, last_typed: Option<&Typed>, cancel: Option<&CancelFlag>) -> Output {
    process_with(cfg, raw, app, last_typed, cancel, &crate::text_tool::target(None))
}

/// [`process`] with the target of `dictate-text` (phase 1, block 8, decision D2): the final text of a session with an AI
/// mode goes there and the answer is typed; when the program is missing, refuses, does not answer in time or answers with
/// an error, the local text stays and the `error` event says why ([`crate::text_tool::event_message`]).
pub fn process_with(
    cfg: &Config,
    raw: &str,
    app: Option<&str>,
    last_typed: Option<&Typed>,
    cancel: Option<&CancelFlag>,
    text: &crate::text_tool::Target,
) -> Output {
    let opts = dictate_finish::FinishOptions {
        voice_commands: cfg.features.voice_commands,
        format_numbers: cfg.features.format_numbers,
        vocabulary: cfg.features.vocabulary,
        replacements: &cfg.vocabulary.replacements,
        profiles_enabled: cfg.features.profiles,
        profiles: &cfg.profiles,
        trailing_space: cfg.typing.trailing_space,
        default_ai_mode: &cfg.ai.default_mode,
        // Region (decision D5): the key `region`, or with `auto` the system locale; the commands, quotes, numbers and
        // spelling of Austria and Switzerland all hang on it
        lang: dictate_finish::Lang::from_code(&cfg.language).with_region(cfg.region()),
    };
    let mut rewrite = |mode: &str, input: &str| match text.rewrite(mode, input, crate::text_tool::rewrite_wait(&cfg.ai, mode), cancel) {
        Ok(t) => Rewrite::Text(t),
        Err(crate::text_tool::Failure::Cancelled) => Rewrite::Cancelled,
        Err(e) => Rewrite::Failed(crate::text_tool::event_message(&e)),
    };
    let rewrite: Option<dictate_finish::RewriteStep> = if cfg.features.ai && cfg.ai.off.is_none() { Some(&mut rewrite) } else { None };
    dictate_finish::process(&opts, raw, app, last_typed, rewrite)
}

/// Befehlstabelle für `{"cmd":"commands"}`.
pub fn commands_table() -> serde_json::Value {
    dictate_finish::commands_table()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProfileCfg;

    fn p(c: &Config, raw: &str, app: Option<&str>, last: Option<&Typed>) -> Output {
        process(c, raw, app, last, None)
    }

    fn typed(n: usize, app: Option<&str>) -> Typed {
        Typed { count: n, app: app.map(str::to_string), at: Instant::now() }
    }

    fn terminal() -> ProfileCfg {
        ProfileCfg {
            name: "terminal".into(),
            match_class: vec!["Alacritty".into(), "kitty".into(), "XTerm".into()],
            punctuation: "strip".into(),
            capitalize_first: false,
            trailing_space: false,
            ..ProfileCfg::default()
        }
    }

    #[test]
    fn acceptance_sentence_with_defaults() {
        let c = Config::default();
        let o = p(&c, "Hallo Komma wie geht's Fragezeichen neuer Absatz Gruß", None, None);
        assert_eq!(o.text, "Hallo, wie geht's?\n\nGruß ");
        assert!(o.keys.is_empty());
        let c = Config { typing: crate::config::TypingCfg { trailing_space: false, ..Default::default() }, ..Config::default() };
        assert_eq!(p(&c, "Hallo Komma wie geht's Fragezeichen neuer Absatz Gruß", None, None).text, "Hallo, wie geht's?\n\nGruß");
    }

    #[test]
    fn terminal_profile() {
        let mut c = Config { profiles: vec![terminal()], ..Config::default() };
        let o = p(&c, "Git status, dann Version v1.2 prüfen.", Some("Alacritty"), None);
        assert_eq!(o.text, "git status dann Version v1.2 prüfen");
        assert_eq!(o.profile.as_deref(), Some("terminal"));
        // gesprochene Satzzeichen bleiben auch im Terminal
        assert_eq!(p(&c, "Echo Hallo Doppelpunkt Welt.", Some("kitty"), None).text, "echo Hallo: Welt");
        // anderes Fenster: kein Profil, Text bleibt
        assert_eq!(p(&c, "Git status.", Some("firefox"), None).text, "Git status. ");
        c.features.profiles = false;
        assert_eq!(p(&c, "Git status.", Some("kitty"), None).text, "Git status. ");
    }

    #[test]
    fn undo_uses_last_length() {
        let c = Config::default();
        let o = p(&c, "Rückgängig.", None, Some(&typed(3, None)));
        assert_eq!((o.text.as_str(), o.keys.len()), ("", 3));
        assert!(o.keys.iter().all(|k| k == "BackSpace"));
        // ohne vorheriges Diktat: keine Tasten, kurzer Fehler
        let o = p(&c, "undo that", None, None);
        assert!(o.keys.is_empty() && o.text.is_empty());
        assert_eq!(o.error.as_deref(), Some("Nothing to undo"));
        // ohne Sprachbefehle ist es ein Wort
        let c = Config { features: crate::config::FeaturesCfg { voice_commands: false, ..Default::default() }, ..Config::default() };
        assert_eq!(p(&c, "Rückgängig.", None, Some(&typed(3, None))).text, "Rückgängig. ");
    }

    #[test]
    fn undo_only_in_same_app_and_within_30_s() {
        let c = Config::default();
        // andere App: kein Löschen, das Wort wird getippt
        let o = p(&c, "Rückgängig.", Some("firefox"), Some(&typed(5, Some("kitty"))));
        assert!(o.keys.is_empty(), "{o:?}");
        assert_eq!(o.text, "Rückgängig. ");
        let o = p(&c, "Rückgängig.", None, Some(&typed(5, Some("kitty"))));
        assert!(o.keys.is_empty());
        // gleiche App, frisch
        assert_eq!(p(&c, "Rückgängig.", Some("kitty"), Some(&typed(5, Some("kitty")))).keys.len(), 5);
        // zu alt
        let mut old = typed(5, Some("kitty"));
        old.at = Instant::now() - Duration::from_secs(31);
        let o = p(&c, "Rückgängig.", Some("kitty"), Some(&old));
        assert!(o.keys.is_empty());
        assert_eq!(o.text, "Rückgängig. ");
        let mut edge = typed(5, Some("kitty"));
        edge.at = Instant::now() - Duration::from_secs(29);
        assert_eq!(p(&c, "Rückgängig.", Some("kitty"), Some(&edge)).keys.len(), 5);
    }

    #[test]
    fn undo_is_capped_at_2000_keys() {
        let c = Config::default();
        assert_eq!(p(&c, "Rückgängig.", None, Some(&typed(50_000, None))).keys.len(), UNDO_MAX_KEYS);
        assert_eq!(p(&c, "Rückgängig.", None, Some(&typed(2000, None))).keys.len(), 2000);
    }

    #[test]
    fn vocabulary_after_commands() {
        let mut c = Config::default();
        c.vocabulary.replacements.insert("post gress".into(), "PostgreSQL".into());
        assert_eq!(p(&c, "Ich nutze Post Gress Punkt", None, None).text, "Ich nutze PostgreSQL. ");
        c.features.vocabulary = false;
        assert_eq!(p(&c, "Ich nutze Post Gress Punkt", None, None).text, "Ich nutze Post Gress. ");
    }

    /// G4, decision D5: the configuration key `region` reaches the finish stage. The same spoken text in DE, AT and CH
    /// (quotes, currency, spelling, the regional comma word), and `auto` follows the locale.
    #[test]
    fn region_reaches_the_finish_stage() {
        let raw = "Liebe Grüße Beistrich er sagte Anführungszeichen auf Das kostet vierundzwanzig Euro neunzig Anführungszeichen zu";
        let with = |region: &str| Config { region: region.into(), ..Config::default() };
        assert_eq!(p(&with("DE"), raw, None, None).text, "Liebe Grüße Beistrich er sagte „Das kostet 24,90 €“ ");
        assert_eq!(p(&with("AT"), raw, None, None).text, "Liebe Grüße, er sagte „Das kostet 24,90 €“ ");
        assert_eq!(p(&with("CH"), raw, None, None).text, "Liebe Grüsse Beistrich er sagte «Das kostet EUR 24.90» ");
        // `auto` is the region of the locale, the key stays out of the way of an explicit value
        let auto = with("auto");
        assert_eq!(auto.region_in("de_CH.UTF-8"), crate::config::Region::Ch);
        assert_eq!(with("AT").region_in("de_CH.UTF-8"), crate::config::Region::At);
    }

    #[test]
    fn a_profile_cannot_request_a_rewrite_while_ai_is_off() {
        let mut c = Config::default();
        c.features.ai = true;
        c.ai.off = Some("AI unavailable".into());
        c.profiles = vec![ProfileCfg { ai_mode: "email".into(), ..terminal() }];
        let target = crate::tool::Target::Off(crate::tool::Failure::Missing);
        let out = process_with(&c, "hello", Some("kitty"), None, None, &target);
        assert_eq!(out.ai_mode.as_deref(), Some("email"));
        assert_eq!(out.text, "hello");
        assert_eq!(out.error, None);
    }

    #[test]
    fn no_space_after_line_break_and_ai_mode() {
        let mut c = Config::default();
        assert_eq!(p(&c, "Hallo neue Zeile", None, None).text, "Hallo\n");
        assert_eq!(p(&c, "", None, None).text, "");
        assert_eq!(p(&c, &format!("a{KEEP}b"), None, None).text, "ab ");
        c.ai.default_mode = "clean".into();
        assert_eq!(p(&c, "x", None, None).ai_mode.as_deref(), Some("clean"));
        c.profiles = vec![ProfileCfg { ai_mode: "email".into(), ..terminal() }];
        assert_eq!(p(&c, "x", Some("kitty"), None).ai_mode.as_deref(), Some("email"));
    }
}
