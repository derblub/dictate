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

//! Vokabular: Ersetzungen nach der Erkennung und Begriffe als Hinweis im Whisper-Prompt.
//!
//! Ersetzungen gelten nur für ganze Wörter (Unicode: „Öl“ trifft nicht „Öltank“), Groß/klein egal; ein
//! Leerzeichen in der Quelle passt auf beliebigen Leerraum im Text. Längere Quellen gewinnen vor kürzeren.

use crate::KEEP;
use unicode_segmentation::UnicodeSegmentation;

/// End of `s` with at most `max` characters, starting at a word boundary (the whole string if it is short enough).
///
/// A copy of `dictate_core::stream::tail_chars`: this crate must not link the core (the settings window and the overlay
/// reach it through the configuration and may not link the speech core either, `scripts/deps-policy.txt`). The test
/// `tests/tail_chars_copies.rs` of the root package runs both with the same input; change both copies together.
pub fn tail_chars(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let tail: String = s.chars().skip(n - max).collect();
    match tail.find(' ') {
        Some(i) => tail[i + 1..].to_string(),
        None => tail,
    }
}

/// Höchstlänge des festen Prompt-Teils (`initial_prompt` + Begriffe) in Zeichen.
pub const PROMPT_MAX_CHARS: usize = 200;

fn eq_ci(a: char, b: char) -> bool {
    // Lowercasing a single capital sigma loses the distinction between its two lowercase forms.
    let fold = |c: char| if c == 'ς' { 'σ' } else { c };
    a == b || fold(a).to_lowercase().eq(fold(b).to_lowercase())
}

/// Wortzeichen für die Grenzprüfung (Buchstaben und Ziffern aller Schriften, auch Umlaute).
fn is_word(c: char) -> bool {
    c.is_alphanumeric()
}

/// Passt `pat` (Zeichen) bei `text[i..]`? Liefert die Länge des Treffers in Zeichen. [`KEEP`] im Text zählt nicht:
/// die Zahlenstufe markiert jede Ziffer, ein Schlüssel `Paragraf 13` passt trotzdem.
fn match_len(text: &[char], i: usize, pat: &[char]) -> Option<usize> {
    let mut j = i;
    let mut k = 0;
    while k < pat.len() {
        while j < text.len() && text[j] == KEEP {
            j += 1;
        }
        if pat[k].is_whitespace() {
            // Leerraum in der Quelle: mindestens ein Leerraumzeichen im Text
            if j >= text.len() || !text[j].is_whitespace() {
                return None;
            }
            while j < text.len() && text[j].is_whitespace() {
                j += 1;
            }
            while k < pat.len() && pat[k].is_whitespace() {
                k += 1;
            }
            continue;
        }
        if j >= text.len() || !eq_ci(text[j], pat[k]) {
            return None;
        }
        j += 1;
        k += 1;
    }
    Some(j - i)
}

/// Wendet die Ersetzungen an.
pub fn replace<'a>(text: &str, replacements: impl IntoIterator<Item = (&'a String, &'a String)>) -> String {
    let rules: Vec<(Vec<char>, &str)> =
        replacements.into_iter().map(|(k, v)| (k.trim().chars().collect::<Vec<_>>(), v.as_str())).filter(|(k, _)| !k.is_empty()).collect();
    if rules.is_empty() {
        return text.to_string();
    }
    // Index whole clusters by character offset, just like match_len. A combining mark
    // neither starts a word nor ends the word it belongs to.
    let mut boundary = vec![false; text.chars().count() + 1];
    let mut word = Vec::with_capacity(boundary.len());
    let mut at = 0;
    boundary[0] = true;
    for cluster in text.graphemes(true) {
        let count = cluster.chars().count();
        word.extend(std::iter::repeat_n(cluster.chars().any(is_word), count));
        at += count;
        boundary[at] = true;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        // Grenzen ohne [`KEEP`]: `1` in `KEEP 1 KEEP 3` steht mitten im Wort
        let at_start = boundary[i] && !chars[..i].iter().rposition(|c| *c != KEEP).is_some_and(|j| word[j]);
        let hit = at_start
            .then(|| {
                rules
                    .iter()
                    .filter_map(|(pat, rep)| {
                        let n = match_len(&chars, i, pat)?;
                        let at_end = !chars[i + n..].iter().position(|c| *c != KEEP).is_some_and(|j| word[i + n + j]);
                        // Quelle, die selbst mit einem Nicht-Wortzeichen endet („C++“), braucht keine Grenze danach
                        (boundary[i + n] && (at_end || !word[i + n - 1])).then_some((n, *rep))
                    })
                    // Prefer the longest consumed text. Equal lengths keep explicit keys ahead of aliases.
                    .min_by_key(|(n, _)| std::cmp::Reverse(*n))
            })
            .flatten();
        match hit {
            Some((n, rep)) => {
                out.push_str(rep);
                i += n;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}

/// The neutral Whisper prompt P3 of the German command words (`PLAN-german-commands.md`, section 3, "Whisper command
/// prompt", decision D12): an example sentence that holds every common command and shares no phrase with the
/// December dictations. 197 characters. Measured with Whisper `ggml-large-v3-turbo-q5_0`, region DE: the command items
/// of the December dictations rise from 90.4 to 96.2 %, read-aloud text without commands gets slightly worse (CER 0.39
/// to 0.58 %, first word wrong in 3 of 54 runs). It is off by default and a setting of the user (`command_prompt`).
pub const COMMAND_PROMPT: &str = "Liebe Frau Meier Komma neuer Absatz der Wagen steht bereit Punkt Sind Sie später frei Fragezeichen Ich warte hier Doppelpunkt Montag Ausrufezeichen Klammer auf wichtig Klammer zu Anführungszeichen.";

/// Fixed prompt part for Whisper: [`COMMAND_PROMPT`] first when `command_prompt` is on, then `initial_prompt` and (with
/// vocabulary on) the terms, separated by commas. The part of the user (`initial_prompt` and terms) is cut to
/// [`PROMPT_MAX_CHARS`] at a term boundary; the command prompt comes on top and does not count there, so the terms
/// stand last, closest to the audio.
pub fn prompt_base(command_prompt: bool, initial_prompt: &str, use_vocabulary: bool, terms: &[String]) -> String {
    let user = user_prompt(initial_prompt, use_vocabulary, terms);
    match (command_prompt, user.is_empty()) {
        (false, _) => user,
        (true, true) => COMMAND_PROMPT.to_string(),
        (true, false) => format!("{COMMAND_PROMPT} {user}"),
    }
}

/// The part of the user: `initial_prompt` and the vocabulary terms, cut to [`PROMPT_MAX_CHARS`].
fn user_prompt(initial_prompt: &str, use_vocabulary: bool, terms: &[String]) -> String {
    let mut base = tail_chars(initial_prompt.trim(), PROMPT_MAX_CHARS);
    if !use_vocabulary {
        return base;
    }
    let mut first = true;
    for t in terms.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
        let sep = if first {
            if base.is_empty() {
                ""
            } else {
                " "
            }
        } else {
            ", "
        };
        if base.chars().count() + sep.chars().count() + t.chars().count() > PROMPT_MAX_CHARS {
            break;
        }
        base.push_str(sep);
        base.push_str(t);
        first = false;
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn rep(text: &str, pairs: &[(&str, &str)]) -> String {
        let m: BTreeMap<String, String> = pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        replace(text, &m)
    }

    #[test]
    fn whole_words_case_insensitive() {
        let r = [("post gress", "PostgreSQL"), ("öl", "Oel")];
        assert_eq!(rep("Ich nutze Post Gress und post  gress.", &r), "Ich nutze PostgreSQL und PostgreSQL.");
        assert_eq!(rep("Öl, Öltank, Heizöl, ÖL", &r), "Oel, Öltank, Heizöl, Oel");
        assert_eq!(rep("postgressql bleibt", &r), "postgressql bleibt");
    }

    #[test]
    fn longer_source_wins() {
        let r = [("awesome", "Awesome"), ("awesome wm", "AwesomeWM")];
        assert_eq!(rep("ich mag awesome wm und awesome", &r), "ich mag AwesomeWM und Awesome");
    }

    #[test]
    fn umlaut_boundaries_and_symbols() {
        let r = [("müller", "Mueller"), ("c++", "C++")];
        assert_eq!(rep("Herr Müller, Herr Müllers, über müller", &r), "Herr Mueller, Herr Müllers, über Mueller");
        assert_eq!(rep("ich schreibe c++ code", &r), "ich schreibe C++ code");
        assert_eq!(rep("", &r), "");
    }

    #[test]
    fn command_prompt_is_p3_and_comes_before_the_user_part() {
        // the text of D12, 197 characters, within the limit of the prompt part
        assert_eq!(COMMAND_PROMPT.chars().count(), 197);
        assert!(COMMAND_PROMPT.starts_with("Liebe Frau Meier Komma neuer Absatz") && COMMAND_PROMPT.ends_with("Klammer zu Anführungszeichen."));
        let terms = vec!["PostgreSQL".to_string(), "chezmoi".to_string()];
        // off: exactly what it was before the setting
        assert_eq!(prompt_base(false, "Diktat.", true, &terms), "Diktat. PostgreSQL, chezmoi");
        assert_eq!(prompt_base(false, "", false, &terms), "");
        // on: the command prompt, then the user part
        assert_eq!(prompt_base(true, "", false, &[]), COMMAND_PROMPT);
        assert_eq!(prompt_base(true, "Diktat.", true, &terms), format!("{COMMAND_PROMPT} Diktat. PostgreSQL, chezmoi"));
        // the user part keeps its own limit, the command prompt does not take it away
        let long = (0..100).map(|i| format!("Begriff{i}")).collect::<Vec<_>>();
        let p = prompt_base(true, "", true, &long);
        assert!(p.starts_with(COMMAND_PROMPT) && p.chars().count() <= COMMAND_PROMPT.chars().count() + 1 + PROMPT_MAX_CHARS, "{}", p.len());
        assert_eq!(p, format!("{COMMAND_PROMPT} {}", prompt_base(false, "", true, &long)));
    }

    #[test]
    fn regression_combining_marks_stay_with_their_base() {
        let text = "Cafe\u{301} Café";
        assert_eq!(rep(text, &[("Cafe", "Bistro")]), text);
        let joined = "Cafe\u{301}bar";
        assert_eq!(rep(joined, &[("bar", "X"), ("Cafe\u{301}", "Y")]), joined);
    }

    #[test]
    fn regression_longest_match_counts_actual_input() {
        assert_eq!(rep("A B C", &[("A    B", "short"), ("A B C", "long")]), "long");
    }

    #[test]
    fn regression_sigma_at_word_end() {
        assert_eq!(rep("ΚΌΣΜΟΣ", &[("κόσμος", "world")]), "world");
    }
}
