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

//! Spelling of the final local text that depends on the region and on built-in lists (`PLAN-german-commands.md`,
//! sections 4.4 and 4.5, decisions D5 and D8). It runs after the command pass and before the user's vocabulary, so the
//! user's own replacements win ([`crate::process`]; a user key written in its spoken form still matches, see
//! [`apply`]).
//!
//! - **Switzerland:** every `ß` becomes `ss` and `ẞ` becomes `SS`, in any language of the dictation.
//! - **`St.`:** in German dictation `Sankt` before the name of a place of the built-in list [`SAINT_PLACES`] becomes
//!   `St.`. There is no generic rule: `Sankt Martin` as a feast and every place that is not on the list stay as spoken.
//! - **Denglisch:** in German dictation a few compounds with English parts that the recognizer splits are joined
//!   with a hyphen ([`DENGLISCH`]). Loanwords and German verb forms (`gemergt`, `gepusht`, `Meeting`) are never touched.
//!
//! Nothing here logs text.

use crate::lang::{Lang, Language, Region};
use crate::KEEP;
use std::borrow::Cow;

/// Places whose `Sankt` is written `St.`: the part of the name after it. The source is the German label of the
/// municipalities of Austria, Switzerland and Germany in Wikidata (CC0), which follows the official municipality
/// registers of the three countries: every municipality whose name starts with `St.` there (query of 18.12.2026, see the
/// G4 entry of `PLAN-german-commands.md`). Left out on purpose:
///
/// - places whose official name is `Sankt …` (Sankt Augustin, Sankt Goar, most of Styria), because they are written out;
/// - bare names that are also the saint of a feast (Martin, Peter, Florian, Oswald, Veit, Michael, Nikolaus, …): `Sankt
///   Martin` stays as spoken and only the long forms of the places are on the list (`St. Martin im Innkreis`).
///
/// Matching ignores case and needs a word boundary after the name, so `Sankt Gallenkirch` is not `Sankt Gallen`.
pub const SAINT_PLACES: &[&str] = &[
    "Aegyd am Neuwalde",
    "Andrä im Lungau",
    "Andrä-Wördern",
    "Anton am Arlberg",
    "Anton an der Jeßnitz",
    "Anton im Montafon",
    "Bernhard-Frauenhofen",
    "Blasien",
    "Corona am Wechsel",
    "Egidien",
    "Egyden am Steinfeld",
    "Florian am Inn",
    "Gallen",
    "Gallenkirch",
    "Gangloff",
    "Georgen am Fillmannsbach",
    "Georgen am Längsee",
    "Georgen am Reith",
    "Georgen am Walde",
    "Georgen am Ybbsfelde",
    "Georgen an der Gusen",
    "Georgen an der Leys",
    "Georgen bei Grieskirchen",
    "Georgen bei Obernberg am Inn",
    "Georgen bei Salzburg",
    "Georgen im Attergau",
    "Georgen im Schwarzwald",
    "Gilgen",
    "Gotthard im Mühlkreis",
    "Ingbert",
    "Jakob in Defereggen",
    "Jakob in Haus",
    "Johann",
    "Johann am Walde",
    "Johann am Wimberg",
    "Johann im Pongau",
    "Johann im Walde",
    "Johann in Tirol",
    "Kathrein am Hauenstein",
    "Leon-Rot",
    "Leonhard am Forst",
    "Leonhard am Hornerwald",
    "Leonhard bei Freistadt",
    "Leonhard im Pitztal",
    "Margarethen an der Raab",
    "Margarethen an der Sierning",
    "Margarethen im Lungau",
    "Margrethen",
    "Marienkirchen am Hausruck",
    "Marienkirchen an der Polsenz",
    "Marienkirchen bei Schärding",
    "Märgen",
    "Martin am Tennengebirge",
    "Martin im Innkreis",
    "Martin im Mühlkreis",
    "Martin-Karlsbach",
    "Michael im Lungau",
    "Moritz",
    "Nikola an der Donau",
    "Oswald bei Freistadt",
    "Oswald bei Haslach",
    "Pantaleon-Erla",
    "Peter am Hart",
    "Peter am Kammersberg",
    "Peter am Wimberg",
    "Peter in der Au",
    "Pölten",
    "Ruprecht-Falkendorf",
    "Sigmund im Sellrain",
    "Thomas am Blasenstein",
    "Ulrich am Pillersee",
    "Ulrich bei Steyr",
    "Ulrich im Mühlkreis",
    "Ursen",
    "Veit an der Glan",
    "Veit an der Gölsen",
    "Veit im Innkreis",
    "Veit im Mühlkreis",
    "Veit im Pongau",
    "Veit in Defereggen",
    "Wendel",
    "Wolfgang im Salzkammergut",
];

/// One entry of the Denglisch list: the words the recognizer writes apart, the spelling, and the endings that may
/// follow the last word and stay attached (`E Mails` → `E-Mails`).
struct Compound {
    words: &'static [&'static str],
    spelling: &'static str,
    endings: &'static [&'static str],
}

/// The built-in spelling list of section 4.5, decision D8: `E-Mail` is the Duden spelling, and the two request
/// compounds follow the same hyphenation of a compound with an English part. `Open Source` is no entry and stays two
/// words. The list is deliberately short: a word that no one needs joined is left alone.
const DENGLISCH: &[Compound] = &[
    Compound { words: &["E", "Mail", "Adresse"], spelling: "E-Mail-Adresse", endings: &["", "n"] },
    Compound { words: &["E", "Mail"], spelling: "E-Mail", endings: &["", "s"] },
    Compound { words: &["Merge", "Request"], spelling: "Merge-Request", endings: &["", "s"] },
    Compound { words: &["Pull", "Request"], spelling: "Pull-Request", endings: &["", "s"] },
];

fn eq_ci(a: &str, b: &str) -> bool {
    a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase))
}

/// Spans of the words (runs of letters and digits) of `text`.
fn word_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                spans.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        spans.push((s, text.len()));
    }
    spans
}

/// `rest` starts with `name` (case does not matter) and the name ends at a word boundary: no letter or digit follows,
/// and no hyphen joined to one (`Gallen-Winkeln` is not `Gallen`).
fn starts_with_name(rest: &str, name: &str) -> bool {
    let mut it = rest.chars();
    for expected in name.chars() {
        match it.next() {
            Some(c) if c == expected || c.to_lowercase().eq(expected.to_lowercase()) => {}
            _ => return false,
        }
    }
    let mut after = it;
    match after.next() {
        None => true,
        Some(c) if c.is_alphanumeric() => false,
        Some('-') => !after.next().is_some_and(char::is_alphanumeric),
        Some(_) => true,
    }
}

/// The text of `lang` with its regional spelling and the built-in lists applied.
pub fn apply(text: &str, lang: Lang) -> Cow<'_, str> {
    let mut out: Cow<str> = Cow::Borrowed(text);
    if lang.language == Language::German {
        if let Some(changed) = lists(&out) {
            out = Cow::Owned(changed);
        }
    }
    if lang.region == Region::Ch && out.contains(['ß', 'ẞ']) {
        out = Cow::Owned(out.replace('ß', "ss").replace('ẞ', "SS"));
    }
    out
}

/// `Sankt` → `St.` before a listed place and the Denglisch compounds; `None` when nothing changes.
fn lists(text: &str) -> Option<String> {
    let spans = word_spans(text);
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut i = 0;
    while i < spans.len() {
        let (s, e) = spans[i];
        let word = &text[s..e];
        // `Sankt` + one space + a place of the list: only the first word changes; the dot carries the command marker, so
        // the profile `strip` keeps it
        if eq_ci(word, "Sankt") && text[e..].starts_with(' ') && SAINT_PLACES.iter().any(|p| starts_with_name(&text[e + 1..], p)) {
            edits.push((s, e, format!("St{KEEP}.")));
            i += 1;
            continue;
        }
        if let Some((n, end, spelling)) = compound_at(text, &spans, i) {
            edits.push((s, end, spelling));
            i += n;
            continue;
        }
        i += 1;
    }
    if edits.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut at = 0;
    for (s, e, with) in edits {
        out.push_str(&text[at..s]);
        out.push_str(&with);
        at = e;
    }
    out.push_str(&text[at..]);
    Some(out)
}

/// A Denglisch compound starting at word `i`: the number of words, the end of the span and the new spelling.
fn compound_at(text: &str, spans: &[(usize, usize)], i: usize) -> Option<(usize, usize, String)> {
    'entries: for c in DENGLISCH {
        if i + c.words.len() > spans.len() {
            continue;
        }
        let last = c.words.len() - 1;
        for (k, want) in c.words.iter().enumerate() {
            let (s, e) = spans[i + k];
            let word = &text[s..e];
            if k > 0 && &text[spans[i + k - 1].1..s] != " " {
                continue 'entries;
            }
            if k < last {
                if !eq_ci(word, want) {
                    continue 'entries;
                }
            } else {
                // The last word may carry an ending (`Mails`, `Adressen`)
                let ending = c.endings.iter().find(|end| eq_ci(word, &format!("{want}{end}")));
                let Some(ending) = ending else { continue 'entries };
                // Not the middle of a longer hyphenated word on either side (`Pro-E Mail`, `E Mail-Server` is fine)
                let before = spans[i].0;
                if text[..before].ends_with('-') {
                    continue 'entries;
                }
                let end = spans[i + k].1;
                let tail = &word[word.len() - ending.len()..];
                return Some((c.words.len(), end, format!("{}{}", c.spelling, tail)));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn de(region: Region) -> Lang {
        Lang { language: Language::German, region }
    }

    fn run(text: &str, lang: Lang) -> String {
        apply(text, lang).replace(KEEP, "")
    }

    #[test]
    fn eszett_only_in_switzerland() {
        let text = "Liebe Grüße aus der Straße, GROẞ und groß";
        assert_eq!(run(text, de(Region::De)), text);
        assert_eq!(run(text, de(Region::At)), text);
        assert_eq!(run(text, de(Region::Ch)), "Liebe Grüsse aus der Strasse, GROSS und gross");
        // in any dictation language
        assert_eq!(run("Straße", Lang { language: Language::Both, region: Region::Ch }), "Strasse");
        assert!(matches!(apply("Hallo Welt", de(Region::Ch)), Cow::Borrowed(_)));
    }

    #[test]
    fn saint_before_a_listed_place_only() {
        for region in [Region::De, Region::At, Region::Ch] {
            let l = de(region);
            assert_eq!(run("Wir fahren nach Sankt Gallen", l), "Wir fahren nach St. Gallen");
            assert_eq!(run("sankt moritz und Sankt Pölten", l), "St. moritz und St. Pölten");
            assert_eq!(run("Sankt Johann in Tirol", l), "St. Johann in Tirol");
            assert_eq!(run("Sankt Johann, Sankt Gallen.", l), "St. Johann, St. Gallen.");
            // the feast, a name of no place, a longer name and a hyphenated one stay
            assert_eq!(run("Am Sankt Martins Tag", l), "Am Sankt Martins Tag");
            assert_eq!(run("Sankt Martin feiern wir im November", l), "Sankt Martin feiern wir im November");
            assert_eq!(run("Sankt Nikolaus kommt", l), "Sankt Nikolaus kommt");
            assert_eq!(run("Sankt Augustin und Sankt Goar", l), "Sankt Augustin und Sankt Goar");
            assert_eq!(run("Sankt Gallenkirch", l), "St. Gallenkirch");
            assert_eq!(run("Sankt Galler Stiftsbibliothek", l), "Sankt Galler Stiftsbibliothek");
            assert_eq!(run("Sankt Gallen-Winkeln", l), "Sankt Gallen-Winkeln");
            assert_eq!(run("Sankt\nGallen", l), "Sankt\nGallen");
            assert_eq!(run("Sankt", l), "Sankt");
        }
        // The dot carries the command marker, so the profile `strip` keeps it
        assert_eq!(apply("Sankt Gallen", de(Region::De)), format!("St{KEEP}. Gallen"));
        // Only German dictation
        let english = Lang { language: Language::English, region: Region::De };
        assert_eq!(run("Sankt Gallen", english), "Sankt Gallen");
        let both = Lang { language: Language::Both, region: Region::De };
        assert_eq!(run("Sankt Gallen", both), "Sankt Gallen");
    }

    #[test]
    fn every_listed_place_is_written_once_and_sorted_by_boundary() {
        let mut seen = std::collections::BTreeSet::new();
        for p in SAINT_PLACES {
            assert!(seen.insert(p.to_lowercase()), "{p} listed twice");
            assert_eq!(run(&format!("Sankt {p}"), de(Region::De)), format!("St. {p}"));
            assert!(!p.starts_with("Sankt") && !p.starts_with("St."), "{p}");
        }
        // No bare saint of a feast
        for saint in [
            "Martin", "Nikolaus", "Peter", "Florian", "Oswald", "Veit", "Michael", "Georg", "Niklaus", "Valentin", "Lorenz", "Stefan", "Stephan", "Agatha",
            "Koloman",
        ] {
            assert!(!SAINT_PLACES.iter().any(|p| p.eq_ignore_ascii_case(saint)), "{saint}");
        }
    }

    #[test]
    fn denglisch_list() {
        let l = de(Region::De);
        assert_eq!(run("Ich schicke dir eine E Mail", l), "Ich schicke dir eine E-Mail");
        assert_eq!(run("Zwei e mails und die E Mail Adresse", l), "Zwei E-Mails und die E-Mail-Adresse");
        assert_eq!(run("Die E Mail Adressen fehlen", l), "Die E-Mail-Adressen fehlen");
        assert_eq!(run("Der Merge Request ist offen, zwei Pull Requests auch", l), "Der Merge-Request ist offen, zwei Pull-Requests auch");
        // Open Source, loanwords, verb forms and what is spelled already stay
        for same in [
            "Das ist Open Source",
            "Ich habe den Branch gemergt und gepusht",
            "Das Deployment und das Meeting",
            "Wir haben upgedatet",
            "Die E-Mail",
            "Per Email",
        ] {
            assert_eq!(run(same, l), same);
        }
        // one plain space only, no line break and no longer word
        assert_eq!(run("E\nMail", l), "E\nMail");
        assert_eq!(run("Merge Requestoren", l), "Merge Requestoren");
        // Only German dictation
        let en = Lang { language: Language::English, region: Region::De };
        assert_eq!(run("Merge Request", en), "Merge Request");
    }
}
