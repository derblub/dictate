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
//! Every rule reads a few words around the phrase (at most one clause) and uses static lists, so the command stage
//! stays linear in the number of words. Each rule has a [`Rule`] value so a test can switch it off and prove that a row
//! of the German test set needs it (rule coverage, section 5.4).
//!
//! German rules, in the order of section 5.1 as far as they exist without number handling:
//! - 1 `wörtlich` before the phrase: handled by the `Literal` command itself.
//! - 5 a fixed idiom (`Punkt für Punkt`, `ohne Punkt und Komma`, `toter Punkt`): word ([`Rule::Idiom`]). The other
//!   words of the idiom must be written lowercase by the recognizer unless they start a sentence („kein Wunder Punkt“
//!   is a sentence end).
//! - 6 a German determiner, quantifier or contracted preposition that agrees in gender or number with the command noun,
//!   with up to two adjectives between them whose ending fits the determiner: word ([`Rule::Determiner`]).
//!   - A capitalised word between them is a noun and ends the look-back; in lowercase-only input only the word right
//!     before counts.
//!   - Nouns whose plural equals the singular (`Fragezeichen`) also agree with plural determiners („die
//!     Fragezeichen“, „ein paar Fragezeichen“).
//!   - Not an adjective: adverbs of a stop list („das heute Fragezeichen“), an adverbial superlative after `am` („am
//!     besten Komma“), „zum einen/anderen“, and a past participle after a form of `haben` or `sein` right before an
//!     unpunctuated phrase at the end of a clause („hast du dem geschrieben Fragezeichen“). An infinitive cannot be told
//!     from an -en adjective without a lexicon, so „ich will den sehen Punkt“ stays a word (row a47, a known limit). A
//!     hyphen between two adjectives with the same ending, before a noun, joins them („der deutsche Bindestrich
//!     französische Vertrag“).
//! - 2 between two numbers, the right one not followed by `Uhr`: glued `.` (`2.1`); the same for `Komma` (decimal
//!   comma `7,2`) and `Strich` (`2028-05`). These three run in the number stage ([`numbers`](crate::numbers)) before
//!   the command pass ([`Rule::NumberPoint`], [`Rule::DecimalComma`], [`Rule::NumberDash`]).
//! - 3 before a top-level domain of [`TLDS`] and after a word without a mark: glued `.`, the domain lowercase, no
//!   capital after it ([`Rule::Domain`]).
//! - 4 before a time (`Punkt acht Uhr`, `Punkt 8:15`): word ([`Rule::PointBeforeTime`]). A bare number after `Punkt`
//!   does not count („fertig Punkt zwei Dinge fehlen“ ends a sentence).
//! - 7 after `zu` or `unter`, or at the start of the dictation, and before a number (`zu Punkt drei`): word, an agenda
//!   item ([`Rule::AgendaItem`]).
//! - 8 otherwise: command.
//!
//! Gender forms (4.6, D4): `Doppelpunkt`, `Sternchen` and `Unterstrich` right before `innen` are glued on both sides and
//! `innen` stays lowercase ([`Rule::GenderGlue`]); never generated, only when spoken.
//!
//! Rule 6 also covers the phrases of block G2 (`die Klammer auf der Seite`, `der Schrägstrich fehlt`, `die Sternchen`).
//!
//! Scratch (`alles löschen` and its variants) has its own guard (decision D7). It counts only at the end of the
//! dictation or right before a sentence mark of the recognizer, and it is ordinary text
//! - after a modal or auxiliary verb of the same clause (the whole clause when the recognizer wrote marks, otherwise
//!   three words back),
//! - right after a negation („bitte nicht alles löschen“, „auf keinen Fall alles löschen“; „das ist nicht gut alles
//!   löschen“ discards),
//! - right after a subject pronoun that agrees with the verb form („ich lösche alles“, „dass sie alles löschen“),
//! - right before a question mark („alles löschen?“) and inside quotation marks („„Alles löschen!““).
//!
//! The English scratch phrases count everywhere (Daniel, 18.12.2026); the English lists below stay for
//! [`ENGLISH_SCRATCH_GUARD`].

use crate::commands::Tok;
use crate::numbers;

/// A rule that can turn a command phrase into an ordinary word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// German, 5.1 rule 2 of `Punkt`: between two numbers a glued `.` (number stage)
    NumberPoint,
    /// German, 5.1 rule 2 of `Komma`: between two numbers a decimal comma (number stage)
    DecimalComma,
    /// German, 5.1 `Strich`: between two numbers a glued `-` (number stage)
    NumberDash,
    /// German, 5.1 rule 3: `Punkt` before a top-level domain is a glued `.`
    Domain,
    /// German, 5.1 rule 4: `Punkt` before a time is a word
    PointBeforeTime,
    /// German, 5.1 rule 7: `Punkt` after `zu`, `unter` or at the start, before a number, is a word
    AgendaItem,
    /// German, 5.1 rule 5: the word is part of a fixed idiom
    Idiom,
    /// German, 5.1 rule 6: a determiner agreeing in gender or number, possibly with adjectives between
    Determiner,
    /// English: an article right before a single punctuation word („the period“)
    EnglishArticle,
    /// D7: scratch only at the end of the dictation or before a sentence mark of the recognizer
    ScratchEnd,
    /// 5.1: scratch never after a modal or auxiliary verb in the same clause („wir müssen heute alles löschen“)
    ScratchModal,
    /// Scratch never right after a subject pronoun that agrees with the verb form („ich lösche alles“)
    ScratchSubject,
    /// Scratch never after a negation in the same clause („bitte nicht alles löschen“)
    ScratchNegation,
    /// Scratch never right before a question mark („alles löschen?“)
    ScratchQuestion,
    /// Scratch never inside quotation marks („„Alles löschen!““)
    ScratchQuote,
    /// D4, 4.6: `Doppelpunkt`, `Sternchen` and `Unterstrich` right before `innen` are a gender mark glued on both sides
    GenderGlue,
    /// 5.1 rule 6 extended: a command noun right after `mit`, `ohne`, `für` or `in` is a word
    Preposition,
    /// G6, a recognizer form: spoken digits and the groups of a phone number go on across the recognizer's pause commas
    /// once the digits before the first comma are a digit string (`null eins, sieben, zwei` → `0172`; number stage)
    DigitCommas,
    /// G6: a recognizer comma right before or after a spoken `Komma` between two numbers is a pause (`sieben, Komma zwei`
    /// → `7,2`; number stage)
    CommaBeforeKomma,
    /// G6: a currency glued to the spoken cents after a number (`zweitausend Frankenfünfzig`; number stage)
    GluedCurrency,
    /// G6: a recognizer digit token right after another one is part of a digit sequence (`066 412 3456 Euro`), never an
    /// amount (number stage)
    DigitGroups,
    /// G7 part 3: a lone `ein` between two spoken digits is the digit 1 (`null ein sieben …`, how Parakeet writes `null
    /// eins sieben …`); never before a noun, at the start or at the end of a digit string (number stage)
    DigitEin,
    /// G6, decision of 19.12.2026: in Switzerland the thousands groups of recognizer digits take the apostrophe
    /// (`25.000` → `25'000`; number stage)
    SwissGroups,
    /// G6: a command glued to the next word (`neue Zeilewelt`) or to `innen` (`DoppelpunktInnen`) is split off
    GluedWord,
    /// G6: an opening or closing quote or an exclamation mark joined by a hyphen to the word before (`Ja-Anführungszeichen
    /// zu`, `Hallo-Ausrufezeichen`) is split off; never inside a noun phrase (`ein klares Ja-Ausrufezeichen`)
    HyphenGlue,
    /// G6: a recognizer comma after the first word of an opening bracket or quote phrase before its closing phrase
    /// (`Klammer, auf … Klammer zu`), or of a delete phrase at the end of a sentence (`löscht, das letzte Wort.`), does
    /// not stop the phrase
    PhraseComma,
    /// G6: in Austria `bei Strich` is the comma (`Beistrich` as two words), also joined by a hyphen to a lowercase word or
    /// to the last word (`bei Strich-danke`)
    BeiStrich,
    /// G6: `St` without its dot and `Sankt` glued to the place become `St.` before a listed place (`St Gallen`,
    /// `Sanktgallen`; spelling stage)
    SaintForms,
    /// G6, decision of 19.12.2026: a comma right before a bracket or a dash is dropped, also a spoken `Komma` (`Ruf mich
    /// Komma Klammer auf` → `Ruf mich (`)
    CommaBeforeBracket,
}

impl Rule {
    /// Every rule, for the rule-coverage test.
    pub const ALL: &'static [Rule] = &[
        Rule::NumberPoint,
        Rule::DecimalComma,
        Rule::NumberDash,
        Rule::Domain,
        Rule::PointBeforeTime,
        Rule::AgendaItem,
        Rule::Idiom,
        Rule::Determiner,
        Rule::EnglishArticle,
        Rule::ScratchEnd,
        Rule::ScratchModal,
        Rule::ScratchSubject,
        Rule::ScratchNegation,
        Rule::ScratchQuestion,
        Rule::ScratchQuote,
        Rule::GenderGlue,
        Rule::Preposition,
        Rule::DigitCommas,
        Rule::CommaBeforeKomma,
        Rule::GluedCurrency,
        Rule::DigitGroups,
        Rule::DigitEin,
        Rule::SwissGroups,
        Rule::GluedWord,
        Rule::HyphenGlue,
        Rule::PhraseComma,
        Rule::BeiStrich,
        Rule::SaintForms,
        Rule::CommaBeforeBracket,
    ];
}

/// Whether the English scratch phrases („scratch that“, „delete everything“) get the scratch guard. Daniel decided on
/// 18.12.2026 (review of PR #79, S6) that D7 covers only German: English scratch counts everywhere, as before, and
/// discards everything dictated before it.
pub const ENGLISH_SCRATCH_GUARD: bool = false;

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

/// Grammatical gender of a command noun, or the plural.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gender {
    M,
    F,
    N,
    /// Plural; only for nouns whose plural equals the singular ([`plural_same`])
    Pl,
}

use Gender::{Pl, F, M, N};

/// Gender of the head noun (the last word, lowercase) of a German command phrase that is also an ordinary noun.
/// Every German punctuation, hyphen and break phrase must have an entry (unit test in `commands.rs`).
const HEAD_GENDER: &[(&str, Gender)] = &[
    ("punkt", M),
    ("doppelpunkt", M),
    ("strichpunkt", M),
    ("bindestrich", M),
    ("beistrich", M),
    // `bei Strich`, how both recognizers write the spoken `Beistrich` (G6)
    ("strich", M),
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
    ("gedankenstrich", M),
    ("anführungszeichen", N),
    ("anführung", F),
    ("gänsefüsschen", N),
    ("klammer", F),
    ("auslassungspunkte", Pl),
    ("schrägstrich", M),
    ("apostroph", M),
    ("sternchen", N),
    ("unterstrich", M),
    ("klammeraffe", M),
    ("zeichen", N),
    ("at-zeichen", N),
];

pub fn gender_of(head: &str) -> Option<Gender> {
    HEAD_GENDER.iter().find(|(w, _)| *w == head).map(|(_, g)| *g)
}

/// The plural of the head noun is the same word („die Fragezeichen“, „die Sternchen“): every `…zeichen` and `…chen`.
pub fn plural_same(head: &str) -> bool {
    head.ends_with("zeichen") || head.ends_with("chen")
}

/// `w` (lowercase) is a determiner, quantifier or contracted preposition of rule 6 (`der`, `ein`, `zum`).
pub(crate) fn is_determiner(w: &str) -> bool {
    !determiner(w).is_empty()
}

/// Determiners and the gender and adjective ending each one allows (any case): „der“ is masculine nominative (der neue
/// Punkt), feminine genitive and dative (der neuen Zeile) or genitive plural (der neuen Fragezeichen).
fn determiner(w: &str) -> &'static [(Gender, &'static str)] {
    // Weak declension after definite-like words, mixed declension after ein-like words, strong after quantifiers
    const DER: &[(Gender, &str)] = &[(M, "e"), (F, "en"), (Pl, "en")];
    const DIE: &[(Gender, &str)] = &[(F, "e"), (Pl, "en")];
    const DAS: &[(Gender, &str)] = &[(N, "e")];
    const DEN: &[(Gender, &str)] = &[(M, "en"), (Pl, "en")];
    const DEM: &[(Gender, &str)] = &[(M, "en"), (N, "en")];
    const DIESES: &[(Gender, &str)] = &[(N, "e"), (M, "en"), (N, "en")];
    const EIN: &[(Gender, &str)] = &[(M, "er"), (N, "es")];
    const EINE: &[(Gender, &str)] = &[(F, "e")];
    const EINEN: &[(Gender, &str)] = &[(M, "en")];
    const EINER: &[(Gender, &str)] = &[(F, "en")];
    const KEINE: &[(Gender, &str)] = &[(F, "e"), (Pl, "en")];
    const KEINER: &[(Gender, &str)] = &[(F, "en"), (Pl, "en")];
    const ZUR: &[(Gender, &str)] = &[(F, "en")];
    const INS: &[(Gender, &str)] = &[(N, "e")];
    const STRONG_PL: &[(Gender, &str)] = &[(Pl, "e"), (Pl, "en")];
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
        // plural quantifiers („ein paar Fragezeichen“)
        // „alle“, „allen“, „beide“ and „viele“ are left out: before a spoken mark they are mostly pronouns („Hallo
        // an alle Ausrufezeichen“, „Danke euch allen Ausrufezeichen“)
        "paar" | "einige" | "mehrere" | "wenige" => STRONG_PL,
        _ => {
            const WEAK: &[&str] = &["dies", "jed", "jen", "welch"];
            const MIXED: &[&str] = &["ein", "kein", "mein", "dein", "sein", "ihr", "unser", "euer", "eur"];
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
                // „unser“ itself is the bare form, „unsere“ etc. carry the ending; „ein“ has no plural
                let singular = *stem == "ein";
                return match &w[stem.len()..] {
                    // bare „sein“ is also the verb, bare „ihr“ also the pronoun („kommt ihr Fragezeichen“)
                    "" if !matches!(*stem, "eur" | "sein" | "ihr") => EIN,
                    "e" if singular => EINE,
                    "e" => KEINE,
                    "en" if singular => EINEN,
                    "en" => DEN,
                    "em" | "es" => DEM,
                    "er" if singular => EINER,
                    "er" => KEINER,
                    _ => &[],
                };
            }
            &[]
        }
    }
}

/// Lowercase words ending like an adjective that are adverbs, prepositions, conjunctions or pronouns.
const NOT_ADJECTIVES: &[&str] = &[
    "heute",
    "gerne",
    "schade",
    "alleine",
    "bitte",
    "gerade",
    "ohne",
    "eben",
    "oben",
    "unten",
    "hinten",
    "vorne",
    "innen",
    "außen",
    "neben",
    "morgen",
    "selten",
    "immer",
    "wieder",
    "weiter",
    "aber",
    "oder",
    "später",
    "früher",
    "lieber",
    "eher",
    "sicher",
    "unter",
    "über",
    "hinter",
    "außer",
    "gegen",
    "danke",
    "irgendwie",
    "wie",
    "nie",
    "sie",
    "ihnen",
    "denen",
    "deren",
    "dessen",
    "selber",
    "jeder",
    "sehr",
];

/// A word that can be an inflected adjective: lowercase, letters only, ending in -e, -en, -er, -es or -em, not on
/// the stop list.
fn adjective_like(t: &Tok) -> bool {
    let w = t.orig;
    w.chars().next().is_some_and(char::is_lowercase)
        && w.chars().all(char::is_alphabetic)
        && ["e", "en", "er", "es", "em"].iter().any(|e| w.ends_with(e))
        && !NOT_ADJECTIVES.contains(&t.norm.as_str())
}

/// Forms of `haben` and `sein`: with one of them in the clause, a past participle at the end of the clause is a verb
/// („ich habe dem geholfen“).
const DE_AUXILIARIES: &[&str] =
    &["habe", "hast", "hat", "haben", "habt", "hatte", "hattest", "hatten", "bin", "bist", "ist", "sind", "seid", "war", "warst", "waren"];

/// A strong past participle such as „geschrieben“, „geholfen“: `ge…en`, but not an inflected weak participle
/// („gesuchten“), an inflected strong one („geschriebenen“) or a common adjective ending („gemeinsamen“,
/// „gewöhnlichen“, „geringen“).
fn participle(w: &str) -> bool {
    w.starts_with("ge")
        && w.ends_with("en")
        && w.chars().count() > 5
        && !["ten", "enen", "lichen", "samen", "igen", "ischen", "baren"].iter().any(|e| w.ends_with(e))
}

/// Ordinals that stay adjectives after `am` although they end in -sten („am ersten Punkt“).
const ORDINALS_STEN: &[&str] = &["ersten", "letzten", "nächsten"];

/// The token at `k` is the last word of its clause: the end of the dictation, a mark of the recognizer on it, or a
/// capitalised word after it (a new sentence in unpunctuated text).
fn ends_clause(toks: &[Tok], k: usize) -> bool {
    toks[k].trailing_mark || toks.get(k + 1).is_none_or(|t| t.orig.chars().next().is_some_and(char::is_uppercase))
}

/// The clause before `start`, back to the last mark of the recognizer.
fn clause_before<'t, 'a>(toks: &'t [Tok<'a>], start: usize) -> &'t [Tok<'a>] {
    let n = toks[..start].iter().rev().take_while(|t| !t.trailing_mark).count();
    &toks[start - n..start]
}

/// Rule 6: the German phrase at `start..end` reads as a noun phrase. `gender` is the gender of its head noun,
/// `plural` whether that noun also reads as a plural, `inner_adjs` its own leading adjectives in lowercase („neue“ of
/// „neue Zeile“) and `hyphen` whether the phrase is the hyphen command. `all_lower` is true when the whole dictation
/// has no capital letter; then no adjective outside the phrase is accepted.
#[allow(clippy::too_many_arguments)]
pub(crate) fn determiner_before(
    toks: &[Tok],
    start: usize,
    end: usize,
    gender: Gender,
    plural: bool,
    inner_adjs: &[&str],
    hyphen: bool,
    all_lower: bool,
) -> bool {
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
            let agrees =
                forms.iter().any(|(g, ending)| (*g == gender || (plural && *g == Pl)) && outer.iter().chain(inner_adjs.iter()).all(|a| a.ends_with(ending)));
            return agrees && !adverbial(toks, j, end, &outer, hyphen);
        }
        if outer.len() < max_outer && adjective_like(t) {
            outer.push(&t.norm);
            continue;
        }
        return false;
    }
    false
}

/// The words between the determiner at `det` and the phrase ending at `end` are not adjectives of the phrase's noun
/// after all. `outer` holds them, nearest first.
fn adverbial(toks: &[Tok], det: usize, end: usize, outer: &[&str], hyphen: bool) -> bool {
    let Some(&nearest) = outer.first() else { return false };
    let d = toks[det].norm.as_str();
    // „am besten Komma“, „am meisten Punkt“: adverbial superlative
    if d == "am" && outer.iter().any(|a| a.ends_with("sten") && !ORDINALS_STEN.contains(a)) {
        return true;
    }
    // „zum einen Komma zum anderen Komma“
    if d == "zum" && matches!(outer, ["einen"] | ["anderen"]) {
        return true;
    }
    // „hast du dem geschrieben Fragezeichen“: a past participle after a form of `haben` or `sein`, right before an
    // unpunctuated phrase at the end of a clause. With a mark from the recognizer („Ich bin beim nächsten Punkt.“,
    // „Hast du den wichtigen Punkt?“) or an -en adjective („Ich habe den wichtigen Punkt“) it stays a noun phrase
    if outer.len() == 1
        && participle(nearest)
        && !toks[end - 1].trailing_mark
        && ends_clause(toks, end - 1)
        && clause_before(toks, det).iter().any(|t| DE_AUXILIARIES.contains(&t.norm.as_str()))
    {
        return true;
    }
    // „der deutsche Bindestrich französische Vertrag“: the hyphen joins two adjectives with the same ending
    if hyphen {
        if let Some(next) = toks.get(end) {
            let ending = ["en", "er", "es", "em", "e"].iter().find(|e| nearest.ends_with(**e));
            // a noun must follow, or the -e word is a finite verb („Der kurze Bindestrich fehlte hier“)
            let noun_after = toks.get(end + 1).is_some_and(|t| t.orig.chars().next().is_some_and(char::is_uppercase));
            if !toks[end - 1].trailing_mark && !next.trailing_mark && adjective_like(next) && noun_after && ending.is_some_and(|e| next.norm.ends_with(e)) {
                return true;
            }
        }
    }
    false
}

/// Rule 5: fixed idioms in which a punctuation word is an ordinary word (lowercase, word by word). Idioms that rule 6
/// already covers („der springende Punkt“, „einen wunden Punkt“) are not listed.
const IDIOMS: &[&[&str]] = &[&["punkt", "für", "punkt"], &["ohne", "punkt", "und", "komma"], &["toter", "punkt"]];

/// The idioms of rule 5, for the per-entry coverage test.
#[doc(hidden)]
pub fn idioms() -> impl Iterator<Item = String> {
    IDIOMS.iter().map(|i| i.join(" "))
}

/// The token at `k` starts a sentence: the first token, or one after a sentence mark of the recognizer.
fn sentence_start(toks: &[Tok], k: usize) -> bool {
    k == 0 || ends_sentence(&toks[k - 1])
}

/// Rule 5: the token at `i` is part of an idiom of [`IDIOMS`].
pub(crate) fn in_idiom(toks: &[Tok], i: usize) -> bool {
    let w = toks[i].norm.as_str();
    IDIOMS.iter().any(|idiom| {
        idiom.iter().enumerate().filter(|(_, x)| **x == w).any(|(k, _)| {
            if i < k || i - k + idiom.len() > toks.len() {
                return false;
            }
            let span = i - k..i - k + idiom.len();
            span.clone().zip(idiom.iter()).all(|(m, x)| {
                let t = &toks[m];
                // The other words must be lowercase as written unless they start a sentence: „kein Wunder Punkt“ is
                // the noun „Wunder“ and a sentence end
                let case_ok = matches!(*x, "punkt" | "komma") || sentence_start(toks, m) || t.orig.chars().next().is_some_and(char::is_lowercase);
                t.norm == *x && case_ok
            })
                // a recognizer mark inside the idiom breaks it
                && toks[span.start..span.end - 1].iter().all(|t| !t.trailing_mark)
        })
    })
}

/// Top-level domains of rule 3. Left out on purpose: domains that are German or English words (`es`, `in`, `so`,
/// `to`, `it`, `be`, `me`, `info`, `app`).
pub const TLDS: &[&str] = &["at", "de", "ch", "li", "lu", "eu", "com", "org", "net", "io", "dev", "nl", "fr", "uk", "edu", "gov"];

/// A label of a domain name as written: letters, digits and hyphens.
fn label(t: &Tok) -> bool {
    !t.orig.is_empty() && t.orig.chars().all(|c| c.is_alphanumeric() || c == '-')
}

/// A top-level domain as the recognizer writes it: lowercase or all capitals, never capitalised („Punkt De facto“).
/// All capitals only after a label that is not capitalised: `EU`, `UK` and `FR` are words more often than domains
/// („Brüssel Punkt EU und USA“).
fn tld(t: &Tok, label: &Tok) -> bool {
    let core = t.orig.trim_end_matches(|c: char| !c.is_alphanumeric());
    let capitalised = |o: &str| o.starts_with(char::is_uppercase) && o.chars().any(char::is_lowercase);
    TLDS.contains(&t.norm.as_str()) && (core.chars().all(char::is_lowercase) || (core.chars().all(char::is_uppercase) && !capitalised(label.orig)))
}

/// The rest of a domain name from `k` on: a top-level domain, or a label and another `Punkt` (`www Punkt beispiel
/// Punkt at`), at most three labels.
fn domain_rest(toks: &[Tok], k: usize, depth: usize) -> bool {
    let Some(t) = toks.get(k) else { return false };
    if tld(t, &toks[k - 2]) {
        return true;
    }
    depth < 2 && label(t) && toks.get(k + 1).is_some_and(|p| p.norm == "punkt" && !p.trailing_mark) && domain_rest(toks, k + 2, depth + 1)
}

/// Rule 3: the `Punkt` at `i` joins a domain name (`beispiel Punkt at` → `beispiel.at`).
pub(crate) fn domain_at(toks: &[Tok], i: usize) -> bool {
    i > 0 && !toks[i - 1].trailing_mark && label(&toks[i - 1]) && !toks[i].trailing_mark && domain_rest(toks, i + 1, 0)
}

/// The token is a number: digits (also from the number stage) or a German cardinal word.
fn number(t: &Tok) -> bool {
    numbers::is_number(&t.norm)
}

/// Rule 4: the `Punkt` at `i` stands before a time: a number followed by `Uhr`, or a time the number stage wrote
/// (`8:15`).
pub(crate) fn before_time(toks: &[Tok], i: usize) -> bool {
    if toks[i].trailing_mark {
        return false;
    }
    let Some(next) = toks.get(i + 1) else { return false };
    let written_time = next.norm.starts_with(|c: char| c.is_ascii_digit()) && next.norm.contains(':');
    number(next) && (written_time || (!next.trailing_mark && toks.get(i + 2).is_some_and(|t| t.norm == "uhr")))
}

/// Rule 7: the `Punkt` at `i` names an agenda item: after `zu` or `unter` (or first in the dictation) and before a
/// number.
pub(crate) fn agenda_item(toks: &[Tok], i: usize) -> bool {
    let after = i == 0 || (!toks[i - 1].trailing_mark && matches!(toks[i - 1].norm.as_str(), "zu" | "unter"));
    after && !toks[i].trailing_mark && toks.get(i + 1).is_some_and(number)
}

/// 4.6, decision D4: the word after the command at `i - 1` is `innen` (plural gender forms only; the singular `in` is
/// the preposition: „Folgendes Doppelpunkt in der Schule“ is an ordinary colon).
pub(crate) fn gender_suffix(toks: &[Tok], i: usize) -> bool {
    toks.get(i).is_some_and(|t| t.norm == "innen")
}

/// Endings of person nouns that take a gender form (`Lehrer`, `Student`, `Konsument`, `Jurist`, `Ingenieur`, `Autor`,
/// `Lehrling`).
const PERSON_ENDINGS: &[&str] = &["er", "ent", "ant", "ist", "eur", "or", "ling"];
/// Stems of person nouns that take `innen` and do not end like [`PERSON_ENDINGS`] (`Kolleg:innen`).
const PERSON_STEMS: &[&str] = &["kolleg", "ärzt", "kund", "gäst", "expert", "pädagog", "freund", "anwält", "nachbar", "köch", "beamt"];
/// Words before a noun that mark it as a singular (`das Zimmer`, `im Winter`, `ein Fehler`); `der` is missing on
/// purpose, it is also the genitive plural (`die Rechte der Lehrer:innen`).
const SINGULAR_BEFORE: &[&str] = &["das", "dem", "im", "am", "zum", "beim", "vom", "ein", "einem", "einen", "kein", "keinem", "mein", "dein", "sein", "unser"];
/// Nouns and first names that end like a person noun but are none. A short list of the common cases (`Der Keller
/// Doppelpunkt innen ist es feucht`, `Hallo Peter Doppelpunkt innen`); everything else stays a limit.
const NOT_PERSONS: &[&str] = &[
    "keller",
    "winter",
    "sommer",
    "fehler",
    "zimmer",
    "motor",
    "container",
    "rauchmelder",
    "computer",
    "monitor",
    "server",
    "router",
    "ordner",
    "wasser",
    "peter",
    "walter",
    "werner",
    "rainer",
    "dieter",
    "günter",
    "oliver",
    "viktor",
    "oscar",
    "rudolf",
];

/// The word before a gender mark looks like a person noun: capitalised (or any word in lowercase-only input), ending
/// like one of [`PERSON_ENDINGS`] or one of [`PERSON_STEMS`], and with no mark but a pause comma behind it. This keeps
/// `Hinweis Doppelpunkt innen bitte` and `Um acht Uhr Doppelpunkt innen` ordinary text (review of PR #84, S1).
pub(crate) fn person_noun(t: &Tok, before: Option<&Tok>, all_lower: bool) -> bool {
    let core = t.orig.trim_end_matches(|c: char| !c.is_alphanumeric());
    if t.trailing_mark && !t.orig.ends_with(',') {
        return false;
    }
    if !core.chars().all(char::is_alphabetic) || !(all_lower || core.starts_with(char::is_uppercase)) {
        return false;
    }
    let w = core.to_lowercase();
    // A singular article or a contracted preposition right before the noun makes it a singular (`im Winter`, `das
    // Zimmer`): the gender plurals come with `die`, `der` (genitive), an adjective or no article
    if before.is_some_and(|b| !b.trailing_mark && SINGULAR_BEFORE.contains(&b.norm.as_str())) {
        return false;
    }
    if NOT_PERSONS.contains(&w.as_str()) {
        return false;
    }
    PERSON_STEMS.contains(&w.as_str()) || (w.chars().count() > 3 && PERSON_ENDINGS.iter().any(|e| w.ends_with(e)))
}

/// The comma of the recognizer behind a closing quote is kept when an accompanying clause follows (`„Ja“, sagte er.`):
/// the next word is written lowercase and is no conjunction (`„hallo“ und ging` has no comma).
pub(crate) fn closing_comma(last: &Tok, next: Option<&Tok>) -> Option<char> {
    let comma = last.trailing_mark && last.orig.ends_with(',');
    let accompanying = next.is_some_and(|n| n.orig.starts_with(char::is_lowercase) && !matches!(n.norm.as_str(), "und" | "oder" | "and" | "or"));
    (comma && accompanying).then_some(',')
}

/// Prepositions that take a noun right after them, so a command word there is the noun (`mit Sternchen`, `ohne Komma`).
pub(crate) fn after_preposition(toks: &[Tok], i: usize) -> bool {
    i > 0 && !toks[i - 1].trailing_mark && matches!(toks[i - 1].norm.as_str(), "mit" | "ohne" | "für" | "in")
}

/// English articles before a single punctuation word („the period“, „a comma“).
const EN_ARTICLES: &[&str] = &["the", "a", "an"];

pub(crate) fn english_article_before(toks: &[Tok], i: usize) -> bool {
    i > 0 && !toks[i - 1].trailing_mark && EN_ARTICLES.contains(&toks[i - 1].norm.as_str())
}

/// How many words before a scratch phrase the modal and negation guards read in unpunctuated input.
const UNPUNCTUATED_WINDOW: usize = 3;

/// German modal and auxiliary verb forms; scratch after one in the same clause is ordinary text.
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
/// German negations; a word starting with `kein` counts too („auf keinen Fall“).
const DE_NEGATIONS: &[&str] = &["nicht", "nie", "niemals"];
const EN_NEGATIONS: &[&str] = &["not", "don't", "never", "no"];
/// Subject pronouns that agree with the verb form of a German scratch phrase: „ich lösch(e) alles“, „wir/sie …
/// alles löschen“. „es“ is no subject here („vergiss es lösch alles“).
const DE_SUBJECTS_FIRST_PERSON: &[&str] = &["ich"];
const DE_SUBJECTS_PLURAL: &[&str] = &["wir", "sie"];
const EN_SUBJECTS: &[&str] = &["i", "you", "he", "she", "we", "they"];

/// Opening quotation marks.
const OPENING_QUOTES: &[char] = &['„', '“', '"', '«', '»', '‚', '\'', '‹'];

/// Sentence marks of the recognizer after which a scratch phrase counts (D7).
pub(crate) fn ends_sentence(t: &Tok) -> bool {
    let core = t.orig.trim_end_matches(['"', '\'', '“', '”', '»', '«', ')']);
    // A mark the number stage wrote (`2.` of a date) is no sentence end
    let mut rev = core.chars().rev();
    matches!(rev.next(), Some('.' | '!' | '?' | '…')) && rev.next() != Some(crate::KEEP)
}

/// Scratch guard: the scratch phrase at `start..end` is ordinary text. `german` selects the word lists.
pub(crate) fn scratch_is_text(toks: &[Tok], start: usize, end: usize, german: bool, rules: Rules) -> bool {
    let last = &toks[end - 1];
    if rules.on(Rule::ScratchEnd) && end < toks.len() && !ends_sentence(last) {
        return true;
    }
    // „Alles löschen?“ asks, it does not order
    if rules.on(Rule::ScratchQuestion) && last.orig.trim_end_matches(['"', '\'', '“', '”', '»', '«', ')']).ends_with('?') {
        return true;
    }
    // „Er sagte: „Alles löschen!““: quoted, not said to dictate
    let first = &toks[start];
    let quoted = first.orig.starts_with(OPENING_QUOTES) || (start > 0 && toks[start - 1].orig.chars().all(|c| OPENING_QUOTES.contains(&c)));
    if rules.on(Rule::ScratchQuote) && quoted {
        return true;
    }
    let subjects: &[&str] = match (german, first.norm.starts_with("lösch")) {
        (true, true) => DE_SUBJECTS_FIRST_PERSON,
        (true, false) => DE_SUBJECTS_PLURAL,
        (false, _) => EN_SUBJECTS,
    };
    if rules.on(Rule::ScratchSubject) && start > 0 && !toks[start - 1].trailing_mark && subjects.contains(&toks[start - 1].norm.as_str()) {
        return true;
    }
    // With marks from the recognizer the clause reaches back to the last mark; unpunctuated text is one long clause,
    // so there only three words count (a wider look-back would block a real scratch)
    let punctuated = toks.iter().any(|t| t.trailing_mark);
    let clause = clause_before(toks, start);
    let window = if punctuated { clause } else { &clause[clause.len().saturating_sub(UNPUNCTUATED_WINDOW)..] };
    let (modals, negations) = if german { (DE_MODALS, DE_NEGATIONS) } else { (EN_MODALS, EN_NEGATIONS) };
    if rules.on(Rule::ScratchModal) && window.iter().any(|t| modals.contains(&t.norm.as_str())) {
        return true;
    }
    // Only right before the phrase: „bitte nicht alles löschen“, „auf keinen Fall alles löschen“; „das ist nicht gut
    // alles löschen“ discards
    let before = &clause[clause.len().saturating_sub(3)..];
    let negated =
        before.last().is_some_and(|t| negations.contains(&t.norm.as_str())) || (german && before.iter().map(|t| t.norm.as_str()).eq(["auf", "keinen", "fall"]));
    if rules.on(Rule::ScratchNegation) && negated {
        return true;
    }
    false
}
