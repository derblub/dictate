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

//! Profile je App: Auswahl per `app_id`, Satzzeichen entfernen, Anfangsbuchstabe, Leerzeichen am Ende, Sprache.

use super::KEEP;
use serde::{Deserialize, Serialize};

/// Regeln je App; die erste passende gewinnt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProfileCfg {
    pub name: String,
    /// `app_id` (Wayland) bzw. X11-Klasse (XWayland) des fokussierten Fensters (exakt, Groß/klein egal)
    pub match_class: Vec<String>,
    /// `keep` | `strip`
    pub punctuation: String,
    pub capitalize_first: bool,
    pub trailing_space: bool,
    /// Leer = keine KI; sonst Name aus `ai.modes`
    pub ai_mode: String,
    /// Empty = global language
    pub language: String,
    /// Empty = global model (`Config::model`); file = Whisper, folder = Parakeet
    pub model: String,
}

impl Default for ProfileCfg {
    fn default() -> Self {
        ProfileCfg {
            name: String::new(),
            match_class: Vec::new(),
            punctuation: "keep".into(),
            capitalize_first: false,
            trailing_space: true,
            ai_mode: String::new(),
            language: String::new(),
            model: String::new(),
        }
    }
}

impl ProfileCfg {
    pub fn strips_punctuation(&self) -> bool {
        self.punctuation == "strip"
    }

    /// Passt dieses Profil auf die `app_id` `app`? (exakt, Groß/klein egal)
    pub fn matches(&self, app: &str) -> bool {
        self.match_class.iter().any(|c| c.eq_ignore_ascii_case(app))
    }
}

/// Das erste Profil, dessen `match_class` auf `app` passt, sonst das Profil `default`.
pub fn find<'a>(profiles: &'a [ProfileCfg], app: Option<&str>) -> Option<&'a ProfileCfg> {
    app.filter(|a| !a.is_empty())
        .and_then(|a| profiles.iter().find(|p| p.matches(a)))
        .or_else(|| profiles.iter().find(|p| p.name.eq_ignore_ascii_case("default")))
}

/// Profil für diese Sitzung; `None`, wenn das Feature aus ist oder kein Profil passt (auch kein `default`).
pub fn active<'a>(profiles: &'a [ProfileCfg], enabled: bool, app: Option<&str>) -> Option<&'a ProfileCfg> {
    if enabled {
        find(profiles, app)
    } else {
        None
    }
}

/// Leerzeichen nach dem Diktat: das Profil hat Vorrang vor der globalen Einstellung `typing.trailing_space`.
pub fn trailing_space(global: bool, profile: Option<&ProfileCfg>) -> bool {
    profile.map(|p| p.trailing_space).unwrap_or(global)
}

/// Satzzeichen, die `punctuation = "strip"` entfernt.
fn is_strippable(c: char) -> bool {
    matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '…' | '"' | '\'' | '„' | '“' | '”' | '‚' | '‘' | '’' | '«' | '»' | '‹' | '›' | '¿' | '¡' | '–' | '—')
}

/// Entfernt Satzzeichen außer innerhalb von Wörtern („v1.2“, „geht's“, „E-Mail“ bleiben) und außer solchen aus
/// Sprachbefehlen (mit [`KEEP`] markiert). Leerraum wird dabei nicht zusammengezogen, nur Leerzeichen, die durch
/// ein entferntes alleinstehendes Zeichen (Gedankenstrich) doppelt würden.
pub fn strip_punctuation(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        if c == KEEP {
            out.push(c);
            continue;
        }
        if is_strippable(c) {
            let marked = i > 0 && chars[i - 1] == KEEP;
            let inner = i > 0 && chars[i - 1].is_alphanumeric() && chars.get(i + 1).is_some_and(|n| n.is_alphanumeric());
            if !(marked || inner) {
                continue;
            }
        }
        if c == ' ' && out.ends_with(' ') {
            continue;
        }
        out.push(c);
    }
    out.trim_matches(' ').to_string()
}

/// Anfangsbuchstabe: groß bei `on`, sonst klein – aber nur bei einem normal geschriebenen Wort („Hallo“ → „hallo“,
/// „PostgreSQL“ und „USB“ bleiben). Beginnt der Text mit einer Zahl, bleibt er wie er ist: das Wort danach ist nicht
/// das erste („13 Gäste“, „8:15 Treffen“, „50 % mehr“).
pub fn set_first_case(text: &str, on: bool) -> String {
    let Some(start) = text.find(|c: char| c.is_alphanumeric()) else {
        return text.to_string();
    };
    // A number, or a word the number stage wrote (`CHF 24.90`): marked characters keep their case
    if !text[start..].starts_with(char::is_alphabetic) || text[..start].ends_with(KEEP) {
        return text.to_string();
    }
    let word_end = text[start..].find(|c: char| !c.is_alphanumeric()).map(|i| start + i).unwrap_or(text.len());
    let word = &text[start..word_end];
    let mut cs = word.chars();
    let first = cs.next().expect("Wort nicht leer");
    let rest: String = cs.collect();
    let new_first: String = if on {
        first.to_uppercase().collect()
    } else if rest.chars().any(char::is_uppercase) {
        return text.to_string();
    } else {
        first.to_lowercase().collect()
    };
    format!("{}{}{}{}", &text[..start], new_first, rest, &text[word_end..])
}

/// Wendet Satzzeichen- und Anfangsbuchstaben-Regeln des Profils an.
pub fn apply(text: &str, p: &ProfileCfg) -> String {
    let t = if p.strips_punctuation() { strip_punctuation(text) } else { text.to_string() };
    set_first_case(&t, p.capitalize_first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal() -> ProfileCfg {
        ProfileCfg {
            name: "terminal".into(),
            match_class: vec!["Alacritty".into(), "kitty".into()],
            punctuation: "strip".into(),
            capitalize_first: false,
            trailing_space: false,
            ..ProfileCfg::default()
        }
    }

    #[test]
    fn terminal_profile_strips_and_lowercases() {
        let p = terminal();
        assert_eq!(apply("Git commit, minus m „Fix“.", &p), "git commit minus m Fix");
        assert_eq!(apply("Update auf v1.2 und geht's? E-Mail!", &p), "update auf v1.2 und geht's E-Mail");
        assert_eq!(apply("Ja – nein.", &p), "ja nein");
        assert_eq!(apply("PostgreSQL starten.", &p), "PostgreSQL starten");
        assert_eq!(apply("...", &p), "");
        // Satzzeichen aus Sprachbefehlen bleiben
        assert_eq!(apply(&format!("Pfad{KEEP}: /tmp."), &p).replace(KEEP, ""), "pfad: /tmp");
    }

    #[test]
    fn marks_of_the_glued_commands_survive_strip() {
        // Quotes, dash and ellipsis are strippable characters; the command marks them with KEEP
        let p = terminal();
        let lang = crate::lang::Lang::from_code("de");
        let cases = [
            ("Er sagte Anführungszeichen auf ja Anführungszeichen zu", "er sagte „ja“"),
            ("Und dann Auslassungspunkte", "und dann …"),
            ("Er kam Gedankenstrich doch", "er kam – doch"),
            ("wie geht Apostroph s", "wie geht's"),
        ];
        for (spoken, want) in cases {
            let crate::commands::Outcome::Text(t) = crate::commands::apply(spoken, lang) else { panic!("text expected") };
            assert_eq!(apply(&t, &p).replace(KEEP, ""), want, "{spoken}");
        }
    }

    #[test]
    fn capitalize_first_and_keep() {
        let p = ProfileCfg { capitalize_first: true, ..ProfileCfg::default() };
        assert_eq!(apply("„hallo welt.", &p), "„Hallo welt.");
        assert_eq!(apply("äpfel", &p), "Äpfel");
        assert_eq!(apply("", &p), "");
        assert_eq!(set_first_case("\n\nhallo", true), "\n\nHallo");
    }

    #[test]
    fn a_leading_number_keeps_the_next_word() {
        // The number stage marks every character it writes; the word after the number is not the first word
        for (text, on) in [("13 Gäste kommen", false), ("8:15 treffen wir uns", true), ("50 % mehr", true), ("2.1 ist fertig", true)] {
            let marked: String = text.chars().take_while(|c| !c.is_alphabetic()).flat_map(|c| [KEEP, c]).collect();
            let marked = marked + &text[text.find(char::is_alphabetic).unwrap()..];
            assert_eq!(set_first_case(&marked, on).replace(KEEP, ""), text, "{text}");
            assert_eq!(set_first_case(text, on), text, "{text}");
        }
        assert_eq!(set_first_case("„13 Gäste", false), "„13 Gäste");
        let chf: String = "CHF".chars().flat_map(|c| [KEEP, c]).collect();
        assert_eq!(set_first_case(&format!("{chf} 24.90 kostet das"), false).replace(KEEP, ""), "CHF 24.90 kostet das");
        // A spoken opening quote carries KEEP; the word after it is still the first word
        assert_eq!(set_first_case(&format!("{KEEP}„hallo"), true), format!("{KEEP}„Hallo"));
    }
}
