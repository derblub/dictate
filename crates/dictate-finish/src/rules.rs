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

//! Context rules that decide whether a command phrase is a command or an ordinary word
//! (`PLAN-german-commands.md`, section 5.1).
//!
//! Every rule reads at most a few words around the phrase and uses static lists, so the command stage stays linear in
//! the number of words. Each rule has a [`Rule`] value so a test can switch it off and prove that a row of the German
//! test set needs it (rule coverage, section 5.4).
//!
//! German rules, in the order of section 5.1 as far as they exist without number handling:
//! - 1 `wörtlich` before the phrase: handled by the `Literal` command itself.
//! - 5 a fixed idiom (`Punkt für Punkt`, `ohne Punkt und Komma`): word ([`Rule::Idiom`]).
//! - 6 a German determiner, quantifier or contracted preposition that agrees in gender with the command noun, with up to
//!   two adjectives between them whose ending fits the determiner: word ([`Rule::Determiner`]). A capitalised word
//!   between them is a noun and ends the look-back; in lowercase-only input only the word right before counts.
//! - 8 otherwise: command.
//!
//! Rules 2, 3, 4 and 7 need numbers or domain names and come with the number stage.
//!
//! Scratch (`alles löschen` and its variants) has its own guard (decision D7): it counts only at the end of the
//! dictation or right before a sentence mark of the recognizer, never within three words after a modal or auxiliary
//! verb of the same clause and never right after a subject pronoun (then the phrase is a conjugated verb: „ich lösche alles“).

use crate::commands::Tok;

/// A rule that can turn a command phrase into an ordinary word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// German, 5.1 rule 5: the word is part of a fixed idiom
    Idiom,
    /// German, 5.1 rule 6: a determiner agreeing in gender, possibly with adjectives between
    Determiner,
    /// English: an article right before a single punctuation word („the period“)
    EnglishArticle,
    /// D7: scratch only at the end of the dictation or before a sentence mark of the recognizer
    ScratchEnd,
    /// 5.1: scratch never shortly after a modal or auxiliary verb in the same clause („wir müssen heute alles löschen“)
    ScratchModal,
    /// Scratch never right after a subject pronoun („ich lösche alles“)
    ScratchSubject,
}

impl Rule {
    /// Every rule, for the rule-coverage test.
    pub const ALL: &'static [Rule] = &[Rule::Idiom, Rule::Determiner, Rule::EnglishArticle, Rule::ScratchEnd, Rule::ScratchModal, Rule::ScratchSubject];
}

/// Rules switched off; empty in production. Only the rule-coverage test switches rules off.
#[derive(Debug, Clone, Copy, Default)]
pub struct Rules<'a> {
    pub off: &'a [Rule],
}

impl Rules<'_> {
    pub fn on(&self, r: Rule) -> bool {
        !self.off.contains(&r)
    }
}

/// Grammatical gender of a command noun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gender {
    M,
    F,
    N,
}

use Gender::{F, M, N};

/// Gender of the head noun (the last word, lowercase) of a German command phrase that is also an ordinary noun.
/// Every German punctuation, hyphen and break phrase must have an entry (unit test in `commands.rs`).
const HEAD_GENDER: &[(&str, Gender)] = &[
    ("punkt", M),
    ("doppelpunkt", M),
    ("strichpunkt", M),
    ("bindestrich", M),
    ("beistrich", M),
    ("komma", N),
    ("fragezeichen", N),
    ("ausrufezeichen", N),
    ("ausrufzeichen", N),
    ("rufzeichen", N),
    ("semikolon", N),
    ("zeile", F),
    ("neuzeile", F),
    ("zeilenumbruch", M),
    ("absatz", M),
];

pub fn gender_of(head: &str) -> Option<Gender> {
    HEAD_GENDER.iter().find(|(w, _)| *w == head).map(|(_, g)| *g)
}

/// Determiners and the gender and adjective ending each one allows in the singular (any case): „der“ is masculine
/// nominative (der neue Punkt) or feminine genitive and dative (der neuen Zeile).
fn determiner(w: &str) -> &'static [(Gender, &'static str)] {
    // Weak declension after definite-like words, mixed declension after ein-like words
    const DER: &[(Gender, &str)] = &[(M, "e"), (F, "en")];
    const DIE: &[(Gender, &str)] = &[(F, "e")];
    const DAS: &[(Gender, &str)] = &[(N, "e")];
    const DEN: &[(Gender, &str)] = &[(M, "en")];
    const DEM: &[(Gender, &str)] = &[(M, "en"), (N, "en")];
    const DIESES: &[(Gender, &str)] = &[(N, "e"), (M, "en"), (N, "en")];
    const EIN: &[(Gender, &str)] = &[(M, "er"), (N, "es")];
    const EINE: &[(Gender, &str)] = &[(F, "e")];
    const EINER: &[(Gender, &str)] = &[(F, "en")];
    const ZUR: &[(Gender, &str)] = &[(F, "en")];
    const INS: &[(Gender, &str)] = &[(N, "e")];
    match w {
        "der" => DER,
        "die" => DIE,
        "das" => DAS,
        "den" => DEN,
        "dem" | "des" => DEM,
        // contracted prepositions with „dem“, „der“, „das“
        "am" | "beim" | "im" | "vom" | "zum" => DEM,
        "zur" => ZUR,
        "ins" | "ans" | "aufs" | "durchs" | "fürs" | "ums" => INS,
        _ => {
            const WEAK: &[&str] = &["dies", "jed", "jen", "welch"];
            const MIXED: &[&str] = &["ein", "kein", "mein", "dein", "unser", "euer", "eur"];
            if let Some(stem) = WEAK.iter().find(|s| w.starts_with(**s)) {
                return match &w[stem.len()..] {
                    "er" => DER,
                    "e" => DIE,
                    "es" => DIESES,
                    "en" => DEN,
                    "em" => DEM,
                    _ => &[],
                };
            }
            if let Some(stem) = MIXED.iter().find(|s| w.starts_with(**s)) {
                // „unser“ itself is the bare form, „unsere“ etc. carry the ending
                return match &w[stem.len()..] {
                    "" if *stem != "eur" => EIN,
                    "e" => EINE,
                    "en" => DEN,
                    "em" | "es" => DEM,
                    "er" => EINER,
                    _ => &[],
                };
            }
            &[]
        }
    }
}

/// A word that can be an inflected adjective: lowercase, letters only, ending in -e, -en, -er, -es or -em.
fn adjective_like(t: &Tok) -> bool {
    let w = t.orig;
    w.chars().next().is_some_and(char::is_lowercase) && w.chars().all(char::is_alphabetic) && ["e", "en", "er", "es", "em"].iter().any(|e| w.ends_with(e))
}

/// Rule 6: the German phrase starting at `start` reads as a noun phrase. `gender` is the gender of its head noun and
/// `inner_adjs` its own leading adjectives in lowercase („neue“ of „neue Zeile“). `all_lower` is true when the whole
/// dictation has no capital letter; then no adjective outside the phrase is accepted.
pub(crate) fn determiner_before(toks: &[Tok], start: usize, gender: Gender, inner_adjs: &[&str], all_lower: bool) -> bool {
    let max_outer = if all_lower { 0 } else { 2 };
    let mut outer: Vec<&str> = Vec::new();
    let mut j = start;
    while j > 0 {
        j -= 1;
        let t = &toks[j];
        // „ein Test. Punkt“: a mark from the recognizer ends the noun phrase (the adjective ending is exact: „neue“
        // fits -e, „neuen“ does not)
        if t.trailing_mark {
            return false;
        }
        let forms = determiner(&t.norm);
        if !forms.is_empty() {
            return forms.iter().any(|(g, ending)| *g == gender && outer.iter().chain(inner_adjs.iter()).all(|a| a.ends_with(ending)));
        }
        if outer.len() < max_outer && adjective_like(t) {
            outer.push(&t.norm);
            continue;
        }
        return false;
    }
    false
}

/// Rule 5: fixed idioms in which a punctuation word is an ordinary word (lowercase, word by word).
const IDIOMS: &[&[&str]] = &[
    &["punkt", "für", "punkt"],
    &["ohne", "punkt", "und", "komma"],
    &["toter", "punkt"],
    &["toten", "punkt"],
    &["wunder", "punkt"],
    &["wunden", "punkt"],
    &["springende", "punkt"],
    &["springenden", "punkt"],
    &["schwacher", "punkt"],
    &["schwachen", "punkt"],
];

/// Rule 5: the token at `i` is part of an idiom of [`IDIOMS`].
pub(crate) fn in_idiom(toks: &[Tok], i: usize) -> bool {
    let w = toks[i].norm.as_str();
    IDIOMS.iter().any(|idiom| {
        idiom.iter().enumerate().filter(|(_, x)| **x == w).any(|(k, _)| {
            i >= k
                && i - k + idiom.len() <= toks.len()
                && toks[i - k..i - k + idiom.len()].iter().zip(idiom.iter()).all(|(t, x)| t.norm == *x)
                // a recognizer mark inside the idiom breaks it
                && toks[i - k..i - k + idiom.len() - 1].iter().all(|t| !t.trailing_mark)
        })
    })
}

/// English articles before a single punctuation word („the period“, „a comma“).
const EN_ARTICLES: &[&str] = &["the", "a", "an"];

pub(crate) fn english_article_before(toks: &[Tok], i: usize) -> bool {
    i > 0 && !toks[i - 1].trailing_mark && EN_ARTICLES.contains(&toks[i - 1].norm.as_str())
}

/// How many words before a scratch phrase the modal guard reads.
const MODAL_WINDOW: usize = 3;

/// German modal and auxiliary verb forms; scratch shortly after one in the same clause is ordinary text.
const DE_MODALS: &[&str] = &[
    "muss",
    "musst",
    "müssen",
    "müsst",
    "musste",
    "mussten",
    "müsste",
    "müssten",
    "soll",
    "sollst",
    "sollen",
    "sollt",
    "sollte",
    "sollten",
    "kann",
    "kannst",
    "können",
    "könnt",
    "konnte",
    "konnten",
    "könnte",
    "könnten",
    "darf",
    "darfst",
    "dürfen",
    "dürft",
    "durfte",
    "dürfte",
    "dürften",
    "will",
    "willst",
    "wollen",
    "wollt",
    "wollte",
    "wollten",
    "möchte",
    "möchtest",
    "möchten",
    "möchtet",
    "mag",
    "mögen",
    "werde",
    "wirst",
    "wird",
    "werden",
    "werdet",
    "würde",
    "würdest",
    "würden",
    "würdet",
    "lass",
    "lasst",
    "lassen",
];
/// English modal verbs and the infinitive marker.
const EN_MODALS: &[&str] = &["should", "must", "can", "could", "will", "would", "might", "may", "shall", "to", "let's", "lets"];
/// Subject pronouns: right before a scratch phrase they make it a conjugated verb.
const DE_SUBJECTS: &[&str] = &["ich", "du", "er", "sie", "es", "wir", "ihr", "man"];
const EN_SUBJECTS: &[&str] = &["i", "you", "he", "she", "we", "they"];

/// Sentence marks of the recognizer after which a scratch phrase counts (D7).
fn ends_sentence(t: &Tok) -> bool {
    t.orig.trim_end_matches(['"', '\'', '“', '”', '»', '«', ')']).ends_with(['.', '!', '?', '…'])
}

/// Scratch guard: the scratch phrase at `start..end` is ordinary text. `german` selects the word lists.
pub(crate) fn scratch_is_text(toks: &[Tok], start: usize, end: usize, german: bool, rules: Rules) -> bool {
    if rules.on(Rule::ScratchEnd) && end < toks.len() && !ends_sentence(&toks[end - 1]) {
        return true;
    }
    let (modals, subjects) = if german { (DE_MODALS, DE_SUBJECTS) } else { (EN_MODALS, EN_SUBJECTS) };
    if rules.on(Rule::ScratchSubject) && start > 0 && !toks[start - 1].trailing_mark && subjects.contains(&toks[start - 1].norm.as_str()) {
        return true;
    }
    if rules.on(Rule::ScratchModal) {
        // At most three words back (section 5.1), and not past a mark of the recognizer: the word carrying it ends the
        // clause before. Unpunctuated text is one long clause, so a wider look-back would block a real scratch
        let clause = toks[..start].iter().rev().take(MODAL_WINDOW).take_while(|t| !t.trailing_mark).count();
        if toks[start - clause..start].iter().any(|t| modals.contains(&t.norm.as_str())) {
            return true;
        }
    }
    false
}
