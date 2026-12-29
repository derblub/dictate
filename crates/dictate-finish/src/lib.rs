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
//! 1. Sprachbefehle ([`commands`]); in German dictation the number stage ([`numbers`]) runs first
//! 2. Regional spelling and the built-in lists ([`spelling`]): `ß` → `ss` in Switzerland, `Sankt` → `St.` before a
//!    listed place, the Denglisch spellings; always with the region of the configuration
//! 3. Vokabular-Ersetzungen ([`vocabulary`]; die Begriffe gehen schon vorher in den Whisper-Prompt); the user's own
//!    replacements come after step 2 and win
//! 4. Profil ([`profile`]): Satzzeichen, Anfangsbuchstabe
//! 5. KI: der Aufrufer reicht den Schritt als `rewrite` an [`process`]
//! 6. Leerzeichen am Ende (Profil vor `typing.trailing_space`)
//!
//! Der Verlauf (`history`, im Hauptpaket) wird erst im Kern geschrieben, wenn das `final`-Event wirklich mit Text rausgeht
//! (ein `cancel` während `finalizing` verwirft das Ergebnis noch).

pub mod commands;
pub mod lang;
pub mod numbers;
pub mod profile;
pub mod rules;
pub mod spelling;
pub mod vocabulary;

pub use lang::{Lang, Language, Region};

pub use profile::ProfileCfg;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// „rückgängig“ gilt nur so lange nach dem letzten Diktat
pub const UNDO_WINDOW: Duration = Duration::from_secs(30);
/// Mehr BackSpace-Tasten schickt ein „rückgängig“ nie
pub const UNDO_MAX_KEYS: usize = 2000;

/// Das zuletzt getippte Diktat, soweit seitdem nichts anderes getippt wurde (für „rückgängig“).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typed {
    /// Extended grapheme clusters in the text sent to the editor.
    pub count: usize,
    /// `app_id` der Sitzung
    pub app: Option<String>,
    pub at: Instant,
}

impl Typed {
    pub fn new(text: &str, app: Option<&str>) -> Typed {
        Typed { count: grapheme_count(text), app: app.map(str::to_string), at: Instant::now() }
    }

    /// Darf ein „rückgängig“ in `app` jetzt darauf wirken? Gleiche App und höchstens [`UNDO_WINDOW`] her.
    fn undoable(&self, app: Option<&str>) -> bool {
        self.app.as_deref() == app && self.at.elapsed() <= UNDO_WINDOW
    }
}

/// Estimate Backspace presses for editors that delete one extended grapheme at a time.
/// Mirror dictate-ui's output::sanitize before segmentation so discarded controls
/// cannot add keystrokes or split a cluster.
pub fn grapheme_count(s: &str) -> usize {
    use unicode_segmentation::UnicodeSegmentation;

    if !s.chars().any(char::is_control) {
        return s.graphemes(true).count();
    }
    let typed: String = s
        .chars()
        .filter_map(|c| match c {
            '\t' => Some(' '),
            '\n' => Some('\n'),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect();
    typed.graphemes(true).count()
}

/// Markiert das folgende Zeichen als Ergebnis eines Sprachbefehls (Unicode Private Use Area). Lebt nur innerhalb
/// der Pipeline; Rohtext wird vorher davon bereinigt, das Ergebnis danach.
pub const KEEP: char = '\u{E000}';

/// Ergebnis der Pipeline für ein Diktat.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Output {
    /// Zu tippender Text, inklusive Leerzeichen am Ende
    pub text: String,
    /// Tastennamen (X-Keysym-Namen), die danach gedrückt werden
    pub keys: Vec<String>,
    /// Name des gewählten Profils
    pub profile: Option<String>,
    /// KI-Modus für diese Sitzung (Profil, sonst `ai.default_mode`; leer = keiner), für Aufgabe E
    pub ai_mode: Option<String>,
    /// Fehlertext für das `error`-Event (KI-Fehler oder -Timeout); der Rohtext wurde dann getippt
    pub error: Option<String>,
}

/// What the local text finishing needs from the configuration (the caller builds it from `Config`; this crate reads no
/// configuration file and no environment).
#[derive(Debug, Clone, Copy)]
pub struct FinishOptions<'a> {
    /// Voice commands for text input (`features.voice_commands`)
    pub voice_commands: bool,
    /// Spoken numbers as digits, amounts, times and dates (`features.format_numbers`), with or without voice commands
    pub format_numbers: bool,
    /// Vocabulary replacements (`features.vocabulary`)
    pub vocabulary: bool,
    /// Whole-word replacements (`vocabulary.replacements`)
    pub replacements: &'a BTreeMap<String, String>,
    /// Profile selection by app id (`features.profiles`)
    pub profiles_enabled: bool,
    pub profiles: &'a [ProfileCfg],
    /// Space after the text unless the profile says otherwise (`typing.trailing_space`)
    pub trailing_space: bool,
    /// AI mode when the profile has none (`ai.default_mode`; empty = none)
    pub default_ai_mode: &'a str,
    /// Dictation language (`language`; a profile's own `language` overrides it) and region of the voice commands
    pub lang: Lang,
}

/// Answer of the AI step the caller runs between the profile and the trailing space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rewrite {
    /// The rewritten text
    Text(String),
    /// Cancelled: the local text stays, no error
    Cancelled,
    /// The local text stays and the message goes to the `error` event
    Failed(String),
}

/// The AI step of the caller: AI mode and local text in, the answer out.
pub type RewriteStep<'a> = &'a mut dyn FnMut(&str, &str) -> Rewrite;

/// Verarbeitet den Rohtext. `app` ist die `app_id` aus `start`, `last_typed` das zuletzt getippte Diktat (für
/// „rückgängig“). `rewrite` ist der KI-Schritt des Aufrufers (Modus, Text): er läuft nur mit einem KI-Modus und nicht
/// leerem Text; diese Crate kennt keinen KI-Aufruf. Kein Text kommt in ein Log, auch nicht mit `DICTATE_DEBUG`.
pub fn process(opts: &FinishOptions, raw: &str, app: Option<&str>, last_typed: Option<&Typed>, rewrite: Option<RewriteStep>) -> Output {
    let prof = profile::active(opts.profiles, opts.profiles_enabled, app);
    let mut out = Output {
        profile: prof.map(|p| p.name.clone()),
        ai_mode: prof
            .map(|p| p.ai_mode.as_str())
            .filter(|m| !m.is_empty())
            .or_else(|| Some(opts.default_ai_mode).filter(|m| !m.is_empty()))
            .map(str::to_string),
        ..Output::default()
    };
    let raw: String = raw.chars().filter(|&c| c != KEEP).collect();

    let lang = match prof.map(|p| p.language.trim()).filter(|l| !l.is_empty()) {
        Some(code) => opts.lang.with_language(Language::from_code(code)),
        None => opts.lang,
    };

    // 1. Sprachbefehle, mit der Zahlenstufe davor (Regeln 2, 4 und 7 lesen ihre Zahlen); ohne Befehle die Zahlenstufe allein
    let numbers = number_mode(opts, lang);
    let mut text = if opts.voice_commands {
        match commands::apply_numbers(&raw, lang, numbers) {
            commands::Outcome::Undo => match last_typed {
                Some(t) if t.undoable(app) => {
                    out.keys = vec!["BackSpace".to_string(); t.count.min(UNDO_MAX_KEYS)];
                    return out;
                }
                // Anderes Fenster oder zu lange her: ein gewöhnliches Wort, nichts wird gelöscht
                Some(_) => raw.trim().to_string(),
                None => {
                    out.error = Some("Nothing to undo".to_string());
                    return out;
                }
            },
            commands::Outcome::Text(t) => t,
        }
    } else if let Some(mode) = numbers {
        numbers::rewrite(raw.trim(), lang.region, mode, rules::Rules::default()).into_owned()
    } else {
        raw.trim().to_string()
    };
    // 2. Regional spelling and the built-in lists, before the vocabulary so that the user's replacements win
    if let std::borrow::Cow::Owned(spelled) = spelling::apply(&text, lang) {
        text = spelled;
    }
    // 3. Vokabular; ein Schlüssel mit Zahlwörtern, `ß` in der Schweiz oder einer Schreibweise der Listen passt auch in
    //    der Form, die die Stufen davor schreiben
    if opts.vocabulary && !opts.replacements.is_empty() {
        let added = stage_keys(opts.replacements, numbers, lang);
        text = vocabulary::replace(&text, opts.replacements.iter().chain(added.iter().map(|(k, v)| (k, *v))));
    }
    // 4. Profil
    if let Some(p) = prof {
        text = profile::apply(&text, p);
    }
    text.retain(|c| c != KEEP);
    // 5. KI: bei Fehler oder Timeout bleibt der Text wie er ist und `error` meldet es
    if let (Some(rewrite), Some(mode)) = (rewrite, out.ai_mode.as_deref()) {
        if !text.trim().is_empty() {
            match rewrite(mode, &text) {
                Rewrite::Text(t) => text = t,
                Rewrite::Cancelled => {}
                Rewrite::Failed(message) => out.error = Some(message),
            }
        }
    }

    // 6. Leerzeichen am Ende; nach einem Umbruch keins
    if profile::trailing_space(opts.trailing_space, prof) && !text.is_empty() && !text.ends_with('\n') {
        text.push(' ');
    }
    out.text = text;
    out
}

/// Whether the number stage runs, and how much of it: its own switch `features.format_numbers` (decision of
/// 18.12.2026, review S9), with or without voice commands, and the dictation language ([`numbers::mode`]).
fn number_mode(opts: &FinishOptions, lang: Lang) -> Option<numbers::Mode> {
    if opts.format_numbers {
        numbers::mode(lang.language)
    } else {
        None
    }
}

/// Add the written forms of spoken keys after explicit keys. Keep the originals:
/// some spellings depend on the recognizer's capitalization or the surrounding words.
fn stage_keys(replacements: &BTreeMap<String, String>, mode: Option<numbers::Mode>, lang: Lang) -> Vec<(String, &String)> {
    let mut added = Vec::new();
    for (k, v) in replacements {
        // The matcher treats every whitespace run as a single separator. Use the
        // same form for aliases, including when number formatting is disabled.
        let normalized = k.split_whitespace().collect::<Vec<_>>().join(" ");
        let numbered: String = match mode {
            Some(mode) => numbers::rewrite(&normalized, lang.region, mode, rules::Rules::default()).chars().filter(|&c| c != KEEP).collect(),
            None => normalized,
        };
        let written: String = spelling::vocabulary_form(&numbered, lang).chars().filter(|&c| c != KEEP).collect();
        if written != *k && !replacements.contains_key(&written) {
            added.push((written, v));
        }
    }
    added
}

/// Befehlstabelle für `{"cmd":"commands"}`.
pub fn commands_table() -> serde_json::Value {
    commands::table_json()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grapheme_approximation() {
        assert_eq!(grapheme_count("Hallo "), 6);
        // e + Kombinier-Akut zählt einmal, vorkomponiert ebenso
        assert_eq!(grapheme_count("e\u{301}"), 1);
        assert_eq!(grapheme_count("é"), 1);
        // Familien-Emoji mit ZWJ, Hautton, Flagge mit Variationsselektor
        assert_eq!(grapheme_count("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"), 1);
        assert_eq!(grapheme_count("\u{1F44D}\u{1F3FD}"), 1);
        assert_eq!(grapheme_count("\u{2764}\u{FE0F}"), 1);
        assert_eq!(grapheme_count(""), 0);
        assert_eq!(Typed::new("ab\n", None).count, 3);
    }

    #[test]
    fn undo_counts_only_displayed_clusters() {
        assert_eq!(Typed::new("Ö🇦🇹 ", None).count, 3);
        assert_eq!(Typed::new("a\r\nb\tc\u{7f}", None).count, 5);
        assert_eq!(Typed::new("u\u{1b}\u{308}", None).count, 1);
    }

    #[test]
    fn profile_language_selects_the_commands() {
        let replacements = BTreeMap::new();
        let english = ProfileCfg { name: "en".into(), match_class: vec!["editor".into()], language: "en".into(), ..ProfileCfg::default() };
        let profiles = [english];
        let opts = FinishOptions {
            voice_commands: true,
            format_numbers: true,
            vocabulary: false,
            replacements: &replacements,
            profiles_enabled: true,
            profiles: &profiles,
            trailing_space: false,
            default_ai_mode: "",
            lang: Lang::from_code("de"),
        };
        // German dictation: the English single word is a word (D1)
        assert_eq!(process(&opts, "Hallo comma Welt", Some("other"), None, None).text, "Hallo comma Welt");
        // The profile's own language wins (the profile's defaults lowercase the first letter and add a space)
        assert_eq!(process(&opts, "Hello comma world", Some("editor"), None, None).text, "hello, world ");
    }

    fn options<'a>(replacements: &'a BTreeMap<String, String>, voice_commands: bool, code: &str) -> FinishOptions<'a> {
        FinishOptions {
            voice_commands,
            format_numbers: true,
            vocabulary: true,
            replacements,
            profiles_enabled: false,
            profiles: &[],
            trailing_space: false,
            default_ai_mode: "",
            lang: Lang::from_code(code),
        }
    }

    /// Review of G3, S7: a key with number words from 13 on, or with digits, still matches after the number stage.
    #[test]
    fn vocabulary_keys_with_numbers_still_match() {
        let replacements: BTreeMap<String, String> = [("Ubuntu vierundzwanzig", "Ubuntu-LTS"), ("Paragraf 13", "§ 13"), ("Seite 130", "Anhang")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let opts = options(&replacements, true, "de");
        assert_eq!(process(&opts, "Ubuntu vierundzwanzig und Paragraf dreizehn", None, None, None).text, "Ubuntu-LTS und § 13");
        // Without voice commands the number stage runs on its own switch, and the keys still match
        let no_commands = options(&replacements, false, "de");
        assert_eq!(process(&no_commands, "Ubuntu vierundzwanzig und Paragraf dreizehn", None, None, None).text, "Ubuntu-LTS und § 13");
        // Without the number stage the key matches the words
        let words = FinishOptions { format_numbers: false, ..opts };
        assert_eq!(process(&words, "Ubuntu vierundzwanzig und Paragraf dreizehn", None, None, None).text, "Ubuntu-LTS und Paragraf dreizehn");
        // A digit key needs the whole number: `Paragraf 13` is no match in `Paragraf 130`
        assert_eq!(process(&opts, "Paragraf hundertdreißig", None, None, None).text, "Paragraf 130");
        assert_eq!(process(&opts, "Seite hundertdreißig", None, None, None).text, "Anhang");
    }

    fn region_options<'a>(replacements: &'a BTreeMap<String, String>, region: Region) -> FinishOptions<'a> {
        FinishOptions { lang: Lang { language: Language::German, region }, ..options(replacements, true, "de") }
    }

    /// G4: the region reaches the finish stage; `ß` becomes `ss` after the commands in Switzerland only, and the quotes,
    /// the currency and the time follow the region.
    #[test]
    fn region_selects_spelling_and_outputs() {
        let replacements = BTreeMap::new();
        let raw = "Liebe Grüße Komma sie sagte Anführungszeichen auf Das kostet vierundzwanzig Euro neunzig Anführungszeichen zu";
        let de = process(&region_options(&replacements, Region::De), raw, None, None, None).text;
        let at = process(&region_options(&replacements, Region::At), raw, None, None, None).text;
        let ch = process(&region_options(&replacements, Region::Ch), raw, None, None, None).text;
        assert_eq!(de, "Liebe Grüße, sie sagte „Das kostet 24,90 €“");
        assert_eq!(at, de);
        assert_eq!(ch, "Liebe Grüsse, sie sagte «Das kostet EUR 24.90»");
        // The Swiss spelling also applies with the voice commands off
        let off = FinishOptions { voice_commands: false, ..region_options(&replacements, Region::Ch) };
        assert_eq!(process(&off, "Liebe Grüße aus der Straße", None, None, None).text, "Liebe Grüsse aus der Strasse");
    }

    /// G4, D5 and the plan 4.4: the user's own replacements win over the Swiss spelling and over the Denglisch list, in
    /// both ways of writing the key (as spoken and as the stage writes it) and for their own value.
    #[test]
    fn user_vocabulary_wins_over_the_built_in_spelling() {
        let pairs = |p: &[(&str, &str)]| p.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<String, String>>();
        let ch = |r: &BTreeMap<String, String>, raw: &str| process(&region_options(r, Region::Ch), raw, None, None, None).text;
        let de = |r: &BTreeMap<String, String>, raw: &str| process(&region_options(r, Region::De), raw, None, None, None).text;
        // CH rule alone
        let none = BTreeMap::new();
        assert_eq!(ch(&none, "Die Straße ist groß"), "Die Strasse ist gross");
        // A key with `ß` still matches in Switzerland and its value keeps its `ß`
        let r = pairs(&[("Straße", "Straße (Gasse)")]);
        assert_eq!(ch(&r, "Die Straße ist groß"), "Die Straße (Gasse) ist gross");
        assert_eq!(de(&r, "Die Straße ist groß"), "Die Straße (Gasse) ist groß");
        // A key written the Swiss way matches too
        let r = pairs(&[("Strasse", "Straße")]);
        assert_eq!(ch(&r, "Die Straße ist groß"), "Die Straße ist gross");
        // Denglisch: the key as spoken, the key as written, and a value that undoes the list
        for key in ["E Mail", "E-Mail"] {
            let r = pairs(&[(key, "Email")]);
            assert_eq!(de(&r, "Ich schicke dir eine E Mail"), "Ich schicke dir eine Email", "key {key:?}");
        }
        let r = pairs(&[("Merge Request", "Merge Request")]);
        assert_eq!(de(&r, "Der Merge Request ist offen"), "Der Merge Request ist offen");
        assert_eq!(de(&none, "Der Merge Request ist offen"), "Der Merge-Request ist offen");
        // Two keys of the same form in Switzerland: the one written the way the text is written wins, and the `ß` key is
        // replaced, not doubled
        let r = pairs(&[("Straße", "A"), ("Strasse", "B")]);
        assert_eq!(ch(&r, "Die Straße ist hier"), "Die B ist hier");
        assert_eq!(de(&r, "Die Straße ist hier"), "Die A ist hier");
        // The list of places
        let r = pairs(&[("Sankt Gallen", "Sankt Gallen (SG)")]);
        assert_eq!(de(&r, "Wir fahren nach Sankt Gallen"), "Wir fahren nach Sankt Gallen (SG)");
    }

    /// G4: the dot of `St.` carries the command marker, so the profile `strip` of terminals keeps it.
    #[test]
    fn saint_dot_survives_the_strip_profile() {
        let replacements = BTreeMap::new();
        let terminal = ProfileCfg { name: "term".into(), match_class: vec!["kitty".into()], punctuation: "strip".into(), ..ProfileCfg::default() };
        let profiles = [terminal];
        let opts = FinishOptions { profiles_enabled: true, profiles: &profiles, ..region_options(&replacements, Region::De) };
        assert_eq!(process(&opts, "Wir fahren nach Sankt Gallen.", Some("kitty"), None, None).text.trim_end(), "wir fahren nach St. Gallen");
    }

    /// Review of G3, S8: in `auto` only spoken German number words change.
    #[test]
    fn auto_keeps_the_recognizers_digits() {
        let replacements = BTreeMap::new();
        let opts = options(&replacements, true, "auto");
        assert_eq!(process(&opts, "It costs 1200 Euro and is 50% more", None, None, None).text, "It costs 1200 Euro and is 50% more");
        assert_eq!(process(&opts, "Es kommen dreizehn Gäste", None, None, None).text, "Es kommen 13 Gäste");
    }

    /// Decision of 18.12.2026 (review S9): numbers have their own switch, independent of voice commands. Rows: voice
    /// commands, number formatting, raw text, text.
    #[test]
    fn repeated_spaces_in_compound_keys_match_the_written_form() {
        let single = BTreeMap::from([("E Mail".to_owned(), "inbox".to_owned())]);
        let spaced = BTreeMap::from([("E  Mail".to_owned(), "inbox".to_owned())]);
        for format_numbers in [false, true] {
            let one = FinishOptions { format_numbers, ..options(&single, false, "de") };
            let two = FinishOptions { format_numbers, ..options(&spaced, false, "de") };
            assert_eq!(process(&two, "E-Mail", None, None, None).text, "inbox");
            for raw in ["E Mail", "E  Mail", "E-Mails", "E Mail Adresse", "Meine E-Mail", "St Gallen", "dreizehn"] {
                assert_eq!(process(&two, raw, None, None, None).text, process(&one, raw, None, None, None).text, "{raw}");
            }
        }
        let explicit = BTreeMap::from([("E  Mail".to_owned(), "alias".to_owned()), ("E-Mail".to_owned(), "explicit".to_owned())]);
        let opts = options(&explicit, false, "de");
        assert_eq!(process(&opts, "E-Mail", None, None, None).text, "explicit");
        assert_eq!(process(&opts, "E-Mails", None, None, None).text, "E-Mails");
    }

    #[test]
    fn numbers_and_commands_switch_apart() {
        let replacements = BTreeMap::new();
        let raw = "Es kommen dreizehn Gäste um acht Uhr fünfzehn Komma sagt er";
        for (voice_commands, format_numbers, want) in [
            (true, true, "Es kommen 13 Gäste um 8:15, sagt er"),
            (false, true, "Es kommen 13 Gäste um 8:15 Komma sagt er"),
            (true, false, "Es kommen dreizehn Gäste um acht Uhr fünfzehn, sagt er"),
            (false, false, "Es kommen dreizehn Gäste um acht Uhr fünfzehn Komma sagt er"),
        ] {
            let opts = FinishOptions { format_numbers, ..options(&replacements, voice_commands, "de") };
            let got = process(&opts, raw, None, None, None).text;
            assert_eq!(got, want, "voice_commands {voice_commands}, format_numbers {format_numbers}");
        }
        // Rule 4 of `Punkt` still sees the numbers when both are on; without numbers `acht` is a word
        let both = options(&replacements, true, "de");
        assert_eq!(process(&both, "Wir treffen uns Punkt acht Uhr", None, None, None).text, "Wir treffen uns Punkt 8 Uhr");
        let commands_only = FinishOptions { format_numbers: false, ..both };
        assert_eq!(process(&commands_only, "Wir treffen uns Punkt acht Uhr", None, None, None).text, "Wir treffen uns Punkt acht Uhr");
        // Without commands a mark the stage wrote stays, nothing else is touched
        let numbers_only = options(&replacements, false, "de");
        assert_eq!(process(&numbers_only, "  am zweiten Mai  ", None, None, None).text, "am 2. Mai");
    }

    #[test]
    fn saint_alias_normalizes_whitespace_without_number_formatting() {
        for key in ["st  gallen", "st\tgallen", "st\u{00a0} gallen"] {
            let replacements = BTreeMap::from([(key.to_owned(), "SG".to_owned())]);
            let mut opts = options(&replacements, false, "de");
            opts.format_numbers = false;
            assert_eq!(process(&opts, "St Gallen", None, None, None).text, "SG");
        }
    }

    #[test]
    fn regression_saint_abbreviation_keeps_user_priority() {
        for key in ["st gallen", "St Gallen"] {
            let replacements = BTreeMap::from([(key.to_owned(), "SG".to_owned())]);
            let opts = options(&replacements, false, "de");
            for raw in ["St Gallen", "st gallen"] {
                assert_eq!(process(&opts, raw, None, None, None).text, "SG");
            }
        }
    }
}
