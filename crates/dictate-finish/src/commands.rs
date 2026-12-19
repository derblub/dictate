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

//! Sprachbefehle (Deutsch und Englisch).
//!
//! Der Rohtext wird in Wörter zerlegt; an jeder Stelle wird die längste passende Befehlsphrase gesucht
//! (Groß/klein und Satzzeichen egal). Whisper schreibt gesprochene Satzzeichen oft schon selbst, manchmal
//! zusätzlich zum Befehlswort („Hallo, Komma wie“, „geht's? Fragezeichen,“), manchmal mit dem falschen Zeichen
//! („Grüße. Komma“). Deshalb gilt:
//! - Satzzeichen, die Whisper an ein Befehlswort hängt, fallen weg („neue Zeile,“, „Fragezeichen,“): Whisper setzt
//!   um eingeschobene Befehle Pausenkommas, die nicht zum Text gehören.
//! - Steht am Ende schon ein Satzzeichen von Whisper, ersetzt ein Satzzeichen-Befehl es (gleiches Zeichen = nichts
//!   doppelt).
//! - Ein Satzzeichen von Whisper *vor* einem Umbruchbefehl bleibt immer („Grüße, neue Zeile“ → `Grüße,` + Umbruch).
//!   Whisper macht aus dem gesprochenen „Komma“ selbst ein „,“ (6 von 6 Läufen von t11 im Sprachtest: „Liebe Grüße,
//!   neue Zeile, Daniel.“), und im Text ist dieses Komma von einem Pausenkomma nicht zu unterscheiden. Ein Umbruch hat
//!   kein Satzzeichen, das er ersetzt; das Zeichen davor ist Inhalt (Punkt, Fragezeichen u. a. blieben schon immer).
//!   Nimmt Whisper doch ein Pausenkomma, steht es am Zeilenende, ein Tastendruck zum Löschen. Das umgekehrte Löschen
//!   eines gesprochenen Kommas wäre ein stiller Verlust.
//! - Ein Satzzeichen, das aus einem Befehl stammt, wird mit [`KEEP`] markiert. So ersetzt ein zweiter Befehl es
//!   nicht („Fragezeichen Ausrufezeichen“ → `?!`), und `punctuation = "strip"` im Profil lässt es stehen.
//! - Nach `.`, `?`, `!` und Zeilenumbrüchen aus Befehlen beginnt das nächste Wort groß. Exception (decision D6,
//!   letter style): after a comma and a German line break or paragraph the next line is not capitalised
//!   („Sehr geehrte Damen und Herren,“ + paragraph + „ich schreibe Ihnen“).
//!
//! Language and region ([`Lang`]): German phrases only in German dictation, English phrases only in English
//! dictation, except English phrases of more than one word, which stay usable in German dictation (D1). Regional
//! phrases (`Beistrich` in Austria) only in their region. Whether a phrase is a command or an ordinary word decides
//! [`rules`](crate::rules) with the context lists of the phrase's own language. The phrase tables are built once.
//!
//! Numbers: in German dictation and in `auto` the number stage ([`numbers`]) writes numbers, dates, times and
//! amounts first, so `Punkt`, `Komma` and `Strich` between two numbers never reach this pass, and rules 4 and 7 see the
//! written numbers. Marks the number stage wrote carry [`KEEP`] and are no recognizer marks.
//!
//! Recognizer forms (block G6, measurement M1 of the German plan): a command glued to the next word (`neue Zeilewelt`)
//! or to `innen` (`DoppelpunktInnen`), or joined by a hyphen to the word before (`Ja-Anführungszeichen zu`, `bei
//! Strich-danke`), is split into its words before matching ([`Rule::GluedWord`], [`Rule::HyphenGlue`],
//! [`Rule::BeiStrich`]); when the phrase turns out to be an ordinary word the pieces are joined again as the recognizer
//! wrote them. A recognizer comma after the first word of an opening bracket or quote phrase before its closing phrase in
//! the same sentence, or of a delete phrase at a sentence end (`Klammer, auf`, `löscht, das letzte Wort.`), does not stop
//! the phrase ([`Rule::PhraseComma`]). In Austria `bei Strich` is the comma, how both recognizers write `Beistrich`.
//! Decision of 19.12.2026: a comma right before a bracket or a dash is dropped, also a spoken `Komma`
//! ([`Rule::CommaBeforeBracket`]).
//!
//! Beobachtet mit large-v3-turbo (22.10.2026, Testsätze unter `/home/data/stt-test/v2c/`): „Testpunkt“ und
//! „Satzausrufezeichen“ (Befehl an das Wort davor geklebt), „Neuzeile“, „löscht das letzte Wort“, Kommas und Punkte
//! rund um Befehlswörter („Question mark, new paragraph, regards.“).

use super::KEEP;
use crate::lang::{Lang, Language, Region};
use crate::numbers;
use crate::rules::{self, Rule, Rules};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

/// Was ein Befehl bewirkt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Satzzeichen, an das vorige Wort angehängt
    Punct(char),
    /// Bindestrich ohne Leerzeichen auf beiden Seiten
    Hyphen,
    /// A mark with a space on both sides (dash, ellipsis)
    Spaced(char),
    /// A mark glued to the word before (`left`), to the word after (`right`), or to both
    Glue {
        c: char,
        left: bool,
        right: bool,
    },
    /// An opening bracket, glued to the word after; a recognizer pause comma before it is dropped
    Open(char),
    /// A closing bracket, glued to the word before; a recognizer pause comma before it is dropped
    Close(char),
    /// A quotation mark; the glyph depends on the language of the phrase and on the region
    Quote {
        open: bool,
    },
    /// Zeilenumbrüche
    Break(&'static str),
    DeleteWord,
    ScratchAll,
    /// Nur als einziges Diktat: das vorige Diktat per BackSpace löschen
    Undo,
    /// Das nächste Wort (oder die nächste Befehlsphrase) wörtlich tippen
    Literal,
}

pub struct Command {
    /// Deutsche Phrasen; die erste wird im GUI angezeigt
    pub de: &'static [&'static str],
    /// Additional German phrases used only in Austria, each verified against a public dictionary
    pub at: &'static [&'static str],
    /// Additional German phrases used only in Switzerland, each verified against a public dictionary
    pub ch: &'static [&'static str],
    pub en: &'static [&'static str],
    /// Sichtbarer Text (Englisch)
    pub effect: &'static str,
    pub act: Act,
}

/// Befehlstabelle; die erste Phrase je Sprache erscheint im GUI.
pub const COMMANDS: &[Command] = &[
    Command {
        de: &["neue Zeile", "neuer Zeile", "nächste Zeile", "Neuzeile", "Zeilenumbruch"],
        at: &[],
        ch: &[],
        en: &["new line", "newline", "next line", "line break"],
        effect: "Line break",
        act: Act::Break("\n"),
    },
    Command {
        de: &["neuer Absatz", "neuen Absatz", "neue Absatz", "nächster Absatz"],
        at: &[],
        ch: &[],
        en: &["new paragraph", "next paragraph"],
        effect: "Blank line",
        act: Act::Break("\n\n"),
    },
    // `bei Strich`: both recognizers write the spoken `Beistrich` as two words (G6, M1)
    Command { de: &["Komma"], at: &["Beistrich", "bei Strich"], ch: &[], en: &["comma"], effect: "Types ,", act: Act::Punct(',') },
    Command { de: &["Punkt"], at: &[], ch: &[], en: &["period", "full stop"], effect: "Types .", act: Act::Punct('.') },
    Command { de: &["Fragezeichen"], at: &[], ch: &[], en: &["question mark"], effect: "Types ?", act: Act::Punct('?') },
    Command {
        de: &["Ausrufezeichen", "Ausrufzeichen", "Rufzeichen"],
        at: &[],
        ch: &[],
        en: &["exclamation mark", "exclamation point"],
        effect: "Types !",
        act: Act::Punct('!'),
    },
    Command { de: &["Doppelpunkt"], at: &[], ch: &[], en: &["colon"], effect: "Types :", act: Act::Punct(':') },
    Command { de: &["Semikolon", "Strichpunkt"], at: &[], ch: &[], en: &["semicolon"], effect: "Types ;", act: Act::Punct(';') },
    Command { de: &["Bindestrich"], at: &[], ch: &[], en: &["hyphen", "dash"], effect: "Types - (no spaces)", act: Act::Hyphen },
    Command { de: &["Gedankenstrich"], at: &[], ch: &[], en: &["en dash", "em dash"], effect: "Types – (with spaces)", act: Act::Spaced('–') },
    Command {
        de: &["Anführungszeichen auf", "Anführungszeichen unten", "Anführung auf", "Gänsefüßchen auf"],
        at: &[],
        ch: &[],
        en: &["open quote", "open quotes", "begin quote"],
        effect: "Opening quote „ (English: “)",
        act: Act::Quote { open: true },
    },
    Command {
        de: &["Anführungszeichen zu", "Anführungszeichen oben", "Anführung zu", "Gänsefüßchen zu"],
        at: &[],
        ch: &[],
        en: &["close quote", "close quotes", "end quote", "unquote"],
        effect: "Closing quote “ (English: ”)",
        act: Act::Quote { open: false },
    },
    Command {
        de: &["Klammer auf", "Klammer öffnen", "runde Klammer auf"],
        at: &[],
        ch: &[],
        en: &["open bracket", "open parenthesis"],
        effect: "Types ( attached to the next word",
        act: Act::Open('('),
    },
    Command {
        de: &["Klammer zu", "Klammer schließen", "runde Klammer zu"],
        at: &[],
        ch: &[],
        en: &["close bracket", "close parenthesis"],
        effect: "Types ) attached to the word before",
        act: Act::Close(')'),
    },
    Command {
        de: &["Auslassungspunkte"], at: &[], ch: &[], en: &["ellipsis", "dot dot dot"], effect: "Types … (with a space before)", act: Act::Spaced('…')
    },
    Command {
        de: &["Schrägstrich"],
        at: &[],
        ch: &[],
        en: &["slash", "forward slash"],
        effect: "Types / (no spaces)",
        act: Act::Glue { c: '/', left: true, right: true },
    },
    Command { de: &["Apostroph"], at: &[], ch: &[], en: &["apostrophe"], effect: "Types ' (no spaces)", act: Act::Glue { c: '\'', left: true, right: true } },
    Command {
        de: &["Sternchen"],
        at: &[],
        ch: &[],
        en: &["asterisk"],
        effect: "Types * attached to the word before",
        act: Act::Glue { c: '*', left: true, right: false },
    },
    Command { de: &["Unterstrich"], at: &[], ch: &[], en: &["underscore"], effect: "Types _ (no spaces)", act: Act::Glue { c: '_', left: true, right: true } },
    Command {
        de: &["At-Zeichen", "At Zeichen", "Klammeraffe"],
        at: &[],
        ch: &[],
        en: &["at sign"],
        effect: "Types @ (no spaces)",
        act: Act::Glue { c: '@', left: true, right: true },
    },
    Command { de: &["eckige Klammer auf"], at: &[], ch: &[], en: &["open square bracket"], effect: "Types [ attached to the next word", act: Act::Open('[') },
    Command {
        de: &["eckige Klammer zu"],
        at: &[],
        ch: &[],
        en: &["close square bracket"],
        effect: "Types ] attached to the word before",
        act: Act::Close(']'),
    },
    Command {
        de: &["lösch das letzte Wort", "lösche das letzte Wort", "löscht das letzte Wort", "letztes Wort löschen"],
        at: &[],
        ch: &[],
        en: &["delete last word", "delete the last word"],
        effect: "Removes the last word of this dictation",
        act: Act::DeleteWord,
    },
    Command {
        de: &["alles löschen", "lösch alles", "lösche alles"],
        at: &[],
        ch: &[],
        en: &["scratch that", "delete everything"],
        effect: "Discards this dictation so far",
        act: Act::ScratchAll,
    },
    Command {
        de: &["rückgängig", "rückgängig machen", "mach das rückgängig"],
        at: &[],
        ch: &[],
        en: &["undo that", "undo"],
        effect: "Deletes the previous dictation (say it alone)",
        act: Act::Undo,
    },
    Command { de: &["wörtlich"], at: &[], ch: &[], en: &["literally"], effect: "Types the next word as it is, e.g. \"wörtlich Komma\"", act: Act::Literal },
];

/// Glieder an das Wort davor geklebter Befehle, die Whisper so schreibt („Satzausrufezeichen“). Nur lange,
/// eindeutige Wörter; „…punkt“ (Standpunkt, Zeitpunkt) und „…komma“ bleiben bewusst außen vor.
const GLUED: &[(&str, char)] = &[("ausrufezeichen", '!'), ("fragezeichen", '?')];

/// First words of German command phrases that the recognizer joined with a hyphen to the word before it in M1
/// (`Ja-Anführungszeichen zu`, `Hallo-Ausrufezeichen`), lowercase. Only these: the other marks end ordinary hyphenated
/// words (`Doppel-Schrägstrich`, `Rechts-Schrägstrich`, `Riesen-Fragezeichen`, review of PR #95, S1).
const HYPHEN_HEADS: &[&str] = &["anführungszeichen", "ausrufezeichen"];

/// Commands that make a gender form before `innen` (decision D4), as the recognizer glues them to it
/// (`DoppelpunktInnen`).
const GENDER_HEADS: &[&str] = &["doppelpunkt", "sternchen", "unterstrich"];

/// Adjectives of the line-break phrases (`neue Zeile`, `nächste Zeile`) before which the recognizer glues `Zeile` to
/// the next word.
const LINE_ADJECTIVES: &[&str] = &["neue", "neuer", "nächste"];

/// First words of the phrases whose first word may carry a recognizer comma (`Klammer, auf`, `löscht, das letzte
/// Wort`), lowercase with `ß` as `ss`; only for the delete-word and the opening phrases ([`Phrase::german`]), never the
/// scratch phrases (`lösche, alles` would discard a dictation).
const COMMA_HEADS: &[&str] = &["klammer", "anführungszeichen", "anführung", "gänsefüsschen", "lösch", "lösche", "löscht"];

/// Relative pronouns and articles: after `Klammer, auf` one of them makes it a clause (`die Klammer, auf der das Bild
/// hängt`), no command.
const RELATIVE: &[&str] = &["der", "die", "das", "dem", "den", "denen", "deren", "dessen", "welche", "welcher", "welches", "welchem", "welchen"];

/// Ergebnis der Befehlsstufe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Text (mit [`KEEP`]-Markierungen)
    Text(String),
    /// Das Diktat war nur „rückgängig“
    Undo,
}

/// Satzzeichen, die Whisper selbst setzt und ein Befehl ersetzen darf.
fn is_mark(c: char) -> bool {
    matches!(c, ',' | '.' | ';' | ':' | '!' | '?')
}

/// Ein Wort des Rohtexts: Originaltext und normalisierte Form (klein, ohne Satzzeichen am Rand).
pub(crate) struct Tok<'a> {
    pub(crate) orig: &'a str,
    pub(crate) norm: String,
    /// Whisper hat ein Satzzeichen ans Wort gehängt („falsch,“)
    pub(crate) trailing_mark: bool,
    /// This word and the next were one word of the recognizer, split by [`split_form`]: what stood between them (`""` or
    /// `"-"`), written again when both stay words
    pub(crate) joiner: Option<&'static str>,
    /// The `innen` split from a gender command (`DoppelpunktInnen`): written lowercase
    lower: bool,
}

fn edge_trim(w: &str) -> &str {
    w.trim_matches(|c: char| !c.is_alphanumeric())
}

fn tok<'a>(w: &'a str, joiner: Option<&'static str>, lower: bool) -> Tok<'a> {
    // A mark with [`KEEP`] before it comes from the number stage (`2.` of a date), not from the recognizer
    let mut rev = w.chars().rev();
    let trailing_mark = matches!((rev.next(), rev.next()), (Some(c), before) if is_mark(c) && before != Some(KEEP));
    Tok { orig: w, norm: edge_trim(w).to_lowercase(), trailing_mark, joiner, lower }
}

/// The words of `s`; with German phrases active (`split`), the recognizer forms of [`split_form`] are split.
fn tokens<'a>(s: &'a str, split: bool, rules: Rules) -> Vec<Tok<'a>> {
    let mut v: Vec<Tok> = Vec::new();
    let mut words = s.split_whitespace().peekable();
    while let Some(w) = words.next() {
        match split_form(w, &v, words.peek().copied(), rules).filter(|_| split) {
            Some((a, joiner, b, lower)) => {
                v.push(tok(a, Some(joiner), false));
                v.push(tok(b, None, lower));
            }
            None => v.push(tok(w, None, false)),
        }
    }
    v
}

/// `w` starts with `head` (ASCII letters, any case): the byte length of the head.
fn starts_ci(w: &str, head: &str) -> Option<usize> {
    w.get(..head.len()).filter(|p| p.eq_ignore_ascii_case(head)).map(|_| head.len())
}

/// A recognizer form of a German command inside one word `w` (G6, M1): the two pieces, what stood between them, and
/// whether the second piece is written lowercase. `before` are the words before, `next` is the word after.
/// - `Zeile` glued to the next word after `neue`, `neuer` or `nächste` (`Zeilewelt`): never `Zeilen…`, the form of
///   real compounds (`neue Zeilenlänge`);
/// - a gender command glued to `innen` (`DoppelpunktInnen`);
/// - a word of [`HYPHEN_HEADS`] after a hyphen, never inside a noun phrase ([`in_noun_phrase`]): `Anführungszeichen`
///   only before `zu` or `auf` (`Ja-Anführungszeichen zu`), `Ausrufezeichen` only at the end or before a capital
///   (`Hallo-Ausrufezeichen Anführungszeichen zu`);
/// - `Strich-` after `bei` (`bei Strich-danke`, the Austrian comma), when the rest is lowercase or the last word with a
///   sentence mark (`bei Strich-Danke.`); `bei Strich-Code` is a noun.
fn split_form<'a>(w: &'a str, before: &[Tok], next: Option<&str>, rules: Rules) -> Option<(&'a str, &'static str, &'a str, bool)> {
    let prev = before.last();
    let core_alpha = |s: &str| {
        let c = edge_trim(s);
        c.chars().count() >= 2 && c.chars().all(char::is_alphabetic)
    };
    if rules.on(Rule::GluedWord) {
        let after_line_adjective = prev.is_some_and(|p| !p.trailing_mark && LINE_ADJECTIVES.contains(&p.norm.as_str()));
        if let Some(n) = starts_ci(w, "zeile").filter(|_| after_line_adjective) {
            let rest = &w[n..];
            if core_alpha(rest) && rest.starts_with(char::is_alphabetic) && !rest.starts_with(['n', 'N']) {
                return Some((&w[..n], "", rest, false));
            }
        }
        for head in GENDER_HEADS {
            if let Some(n) = starts_ci(w, head) {
                if edge_trim(&w[n..]).eq_ignore_ascii_case("innen") && w[n..].starts_with(['i', 'I']) {
                    return Some((&w[..n], "", &w[n..], true));
                }
            }
        }
    }
    let (a, b) = w.split_once('-')?;
    if b.contains('-') || !core_alpha(a) || !a.ends_with(char::is_alphabetic) || !b.starts_with(char::is_alphabetic) || !core_alpha(b) {
        return None;
    }
    let head = edge_trim(b).to_lowercase();
    if rules.on(Rule::HyphenGlue) && HYPHEN_HEADS.contains(&head.as_str()) && !in_noun_phrase(before) {
        let fits = match head.as_str() {
            "anführungszeichen" => next.is_some_and(|n| matches!(edge_trim(n).to_lowercase().as_str(), "zu" | "auf")),
            _ => next.is_none_or(|n| n.starts_with(char::is_uppercase)),
        };
        if fits {
            return Some((a, "-", b, false));
        }
    }
    let after_bei = prev.is_some_and(|p| !p.trailing_mark && p.norm == "bei") && a.eq_ignore_ascii_case("strich");
    let last_with_mark = next.is_none() && b.ends_with(['.', '!', '?']);
    if rules.on(Rule::BeiStrich) && after_bei && (b.starts_with(char::is_lowercase) || last_with_mark) {
        return Some((a, "-", b, false));
    }
    None
}

/// The word after `before` stands in a noun phrase: after a determiner, a number or a quantifier, or after a determiner
/// and one more word (`ein klares Ja-Ausrufezeichen`, `drei Riesen-Ausrufezeichen`, review of PR #95, S1).
fn in_noun_phrase(before: &[Tok]) -> bool {
    let n = before.len();
    let Some(p) = before.last().filter(|p| !p.trailing_mark) else { return false };
    let quantifier = numbers::QUANTIFIERS.contains(&p.norm.as_str()) || matches!(p.norm.as_str(), "alle" | "beide" | "manche" | "zahlreiche");
    let determiner_before = n >= 2 && !before[n - 2].trailing_mark && rules::is_determiner(&before[n - 2].norm);
    rules::is_determiner(&p.norm) || numbers::is_number(&p.norm) || quantifier || determiner_before
}

/// The kind of a bracket or quote command for pairing an opening phrase with its closing phrase (G6): one bit per kind,
/// and whether it opens.
fn pairing(act: Act) -> Option<(u8, bool)> {
    match act {
        Act::Open('(') => Some((1, true)),
        Act::Close(')') => Some((1, false)),
        Act::Open('[') => Some((2, true)),
        Act::Close(']') => Some((2, false)),
        Act::Quote { open } => Some((4, open)),
        _ => None,
    }
}

/// One spoken form of a command, normalised for matching.
struct Phrase {
    /// Lowercase words
    words: Vec<String>,
    cmd: &'static Command,
    /// A German phrase (German context rules apply), otherwise English
    german: bool,
    /// Gender of the head noun when the German phrase can also be an ordinary noun phrase („der Punkt“, „die neue
    /// Zeile“); punctuation, hyphen and break phrases only
    gender: Option<rules::Gender>,
    /// The head noun of the phrase, lowercase and folded (`zeile` of „neue Zeile“, `klammer` of „Klammer auf“); empty
    /// when the phrase is no noun phrase
    head: String,
    /// Leading adjectives of the phrase, lowercase („neue“ of „neue Zeile“)
    adjectives: Vec<String>,
    /// The first word may carry a recognizer comma (`Klammer, auf`, [`COMMA_HEADS`])
    comma_after_first: bool,
}

/// Phrases that can also be an ordinary noun phrase; the editing commands cannot.
fn noun_like(act: Act) -> bool {
    !matches!(act, Act::DeleteWord | Act::ScratchAll | Act::Undo | Act::Literal)
}

/// `ß` and `ss` match each other (`Klammer schließen` = `Klammer schliessen`, the Swiss spelling). Only for comparing
/// phrases: the normalised token keeps its `ß`, because number words (`dreißig`) and the rule lists read it.
fn fold(s: &str) -> Cow<'_, str> {
    if s.contains(['ß', 'ẞ']) {
        Cow::Owned(s.replace(['ß', 'ẞ'], "ss"))
    } else {
        Cow::Borrowed(s)
    }
}

/// The phrases of one language and region, indexed by their first word, longest phrase first.
struct Table {
    phrases: Vec<Phrase>,
    by_first: HashMap<String, Vec<usize>>,
}

impl Table {
    fn build(lang: Lang) -> Table {
        let mut phrases = Vec::new();
        for cmd in COMMANDS {
            let german = matches!(lang.language, Language::German | Language::Both);
            let regional: &[&str] = match lang.region {
                Region::De => &[],
                Region::At => cmd.at,
                Region::Ch => cmd.ch,
            };
            if german {
                for p in cmd.de.iter().chain(regional) {
                    phrases.push(Phrase::german(p, cmd));
                }
            }
            for p in cmd.en {
                // D1: in German dictation only English phrases of more than one word
                let multi = p.split_whitespace().count() > 1;
                if lang.language != Language::German || multi {
                    phrases.push(Phrase {
                        words: words(p),
                        cmd,
                        german: false,
                        gender: None,
                        head: String::new(),
                        adjectives: Vec::new(),
                        comma_after_first: false,
                    });
                }
            }
        }
        phrases.sort_by_key(|p| std::cmp::Reverse(p.words.len()));
        let mut by_first: HashMap<String, Vec<usize>> = HashMap::new();
        for (k, p) in phrases.iter().enumerate() {
            by_first.entry(p.words[0].clone()).or_default().push(k);
        }
        Table { phrases, by_first }
    }

    /// The table for `lang`, built once per language and region.
    fn get(lang: Lang) -> &'static Table {
        static TABLES: LazyLock<Vec<(Lang, Table)>> = LazyLock::new(|| {
            let mut v = Vec::new();
            for language in [Language::German, Language::English, Language::Both] {
                for region in [Region::De, Region::At, Region::Ch] {
                    let lang = Lang { language, region };
                    v.push((lang, Table::build(lang)));
                }
            }
            v
        });
        &TABLES.iter().find(|(l, _)| *l == lang).expect("every language and region has a table").1
    }

    /// Longest phrase starting at `i`. `closers` is [`Table::closers`] of `toks`; `None` only inside that scan, where an
    /// opening phrase with a recognizer comma always counts (it ends the reach of a closer, which errs towards text).
    fn match_at(&self, toks: &[Tok], i: usize, rules: Rules, closers: Option<&[u8]>) -> Option<&Phrase> {
        let candidates = self.by_first.get(fold(&toks[i].norm).as_ref())?;
        candidates.iter().map(|&k| &self.phrases[k]).find(|p| {
            let n = p.words.len();
            if i + n > toks.len() || !toks[i..i + n].iter().zip(&p.words).all(|(t, w)| fold(&t.norm) == w.as_str()) {
                return false;
            }
            if !rules.on(Rule::BeiStrich) && p.words == ["bei", "strich"] {
                return false;
            }
            // Innerhalb der Phrase dürfen keine Satzzeichen stehen, außer am letzten Wort („neue Zeile.“ ja,
            // „neue. Zeile“ nein)
            let inner = &toks[i..i + n - 1];
            if inner.iter().all(|t| !t.trailing_mark) {
                return true;
            }
            // G6: a recognizer comma after the first word (`Klammer, auf`, `löscht, das letzte Wort`)
            if !(p.comma_after_first && rules.on(Rule::PhraseComma) && toks[i].orig.ends_with(',') && inner[1..].iter().all(|t| !t.trailing_mark)) {
                return false;
            }
            let end = i + n;
            // The delete phrase with the comma only where a scratch phrase counts (D7): at the end of the dictation or
            // before a recognizer sentence mark; in running text the comma makes it a clause (`Er löscht, das letzte Wort
            // war richtig`, review of PR #95, N3)
            if p.cmd.act == Act::DeleteWord {
                return end == toks.len() || rules::ends_sentence(&toks[end - 1]);
            }
            let Some(closers) = closers else { return true };
            // An opening bracket or quote with the comma counts only when its closing phrase follows in the same sentence
            // (`Achte auf Anführungszeichen, auf Kommas und Punkte` is a list), and never before a relative pronoun (`die
            // Klammer, auf der …`)
            let clause = toks.get(end).is_some_and(|t| RELATIVE.contains(&t.norm.as_str()));
            !clause && pairing(p.cmd.act).is_some_and(|(kind, _)| closers.get(end).is_some_and(|c| c & kind != 0))
        })
    }

    /// For each word index of `toks` (and one past the end), the kinds ([`pairing`]) of the closing phrases that start
    /// at or after it in the same sentence, before an opening phrase of their kind (review of PR #95, B1 and S2). One
    /// pass from the end, so the stage stays linear in the words.
    fn closers(&self, toks: &[Tok], rules: Rules) -> Vec<u8> {
        let mut v = vec![0; toks.len() + 1];
        let mut kinds = 0u8;
        for j in (0..toks.len()).rev() {
            // A sentence mark on word `j` ends the sentence behind it
            if rules::ends_sentence(&toks[j]) {
                kinds = 0;
            }
            if let Some((kind, opens)) = self.match_at(toks, j, rules, None).and_then(|p| pairing(p.cmd.act)) {
                if opens {
                    kinds &= !kind;
                } else {
                    kinds |= kind;
                }
            }
            v[j] = kinds;
        }
        v
    }
}

impl Phrase {
    fn german(p: &str, cmd: &'static Command) -> Phrase {
        let words = words(p);
        // In the table adjectives are lowercase and nouns capitalised („neue Zeile“, „Klammer auf“): the head noun is
        // the last capitalised word
        let head = if noun_like(cmd.act) {
            p.split_whitespace().rfind(|w| w.chars().next().is_some_and(char::is_uppercase)).map(|h| fold(&h.to_lowercase()).into_owned()).unwrap_or_default()
        } else {
            String::new()
        };
        let gender = rules::gender_of(&head);
        let adjectives = p.split_whitespace().take_while(|w| w.chars().next().is_some_and(char::is_lowercase)).map(str::to_lowercase).collect();
        let opening = matches!(cmd.act, Act::Open(_) | Act::Quote { open: true });
        let comma_after_first = words.len() > 1 && COMMA_HEADS.contains(&words[0].as_str()) && (opening || cmd.act == Act::DeleteWord);
        Phrase { words, cmd, german: true, gender, head, adjectives, comma_after_first }
    }

    fn len(&self) -> usize {
        self.words.len()
    }
}

fn words(p: &str) -> Vec<String> {
    fold(&p.to_lowercase()).split_whitespace().map(String::from).collect()
}

/// Baut den Ausgabetext auf.
#[derive(Default)]
struct Out {
    s: String,
    /// Nächstes Wort ohne Leerzeichen anhängen (nach Bindestrich)
    glue: bool,
    /// Nächstes Wort groß beginnen
    cap: bool,
    /// Next word lowercase (a label of a domain name, rule 3)
    lower: bool,
    /// The quotes opened by commands and not closed yet: whether each one is a German phrase, so the closing quote
    /// matches the opening one (`„hallo“`, never `„hallo”`)
    quotes: Vec<bool>,
    /// Where the last closing quote of a command ended in `s` (just behind the quote), for N-c of the review of PR #84
    /// ([`Out::open_quote`])
    last_close: Option<usize>,
    /// The last word was the first piece of a split recognizer word ([`split_form`]) and stayed a word: the next word
    /// is joined to it with this text, as the recognizer wrote them. A command in between clears it.
    join: Option<&'static str>,
}

impl Out {
    fn trim_spaces(&mut self) {
        let n = self.s.trim_end_matches(' ').len();
        self.s.truncate(n);
    }

    fn word(&mut self, w: &str) {
        if let Some(j) = self.join.take() {
            self.s.push_str(j);
        } else if !self.s.is_empty() && !self.s.ends_with('\n') && !self.glue {
            self.s.push(' ');
        }
        if self.lower {
            self.s.push_str(&w.to_lowercase());
        } else if self.cap {
            self.s.push_str(&capitalize(w));
        } else {
            self.s.push_str(w);
        }
        self.glue = false;
        self.cap = false;
        self.lower = false;
    }

    /// Rule 3: a glued `.` inside a domain name; the label before it and the one after it are lowercase.
    fn domain_dot(&mut self) {
        self.trim_spaces();
        let start = self.s.rfind([' ', '\n']).map_or(0, |k| k + 1);
        let label = self.s[start..].to_lowercase();
        self.s.truncate(start);
        self.s.push_str(&label);
        self.s.push(KEEP);
        self.s.push('.');
        self.glue = true;
        self.cap = false;
        self.lower = true;
    }

    /// Letztes Zeichen ist ein Satzzeichen von Whisper (nicht aus einem Befehl)?
    fn ends_with_whisper_mark(&self) -> bool {
        let mut it = self.s.chars().rev();
        matches!((it.next(), it.next()), (Some(c), prev) if is_mark(c) && prev != Some(KEEP))
    }

    fn punct(&mut self, c: char) {
        self.trim_spaces();
        if self.ends_with_whisper_mark() {
            self.s.pop();
        }
        // Am Anfang eines Diktats gibt es kein Wort, an das das Zeichen gehört; es wird trotzdem getippt
        // (Fortsetzung des vorigen Diktats)
        self.s.push(KEEP);
        self.s.push(c);
        self.glue = false;
        self.cap = matches!(c, '.' | '?' | '!');
    }

    /// A space before the next piece unless the text is empty, ends a line, or the last mark is glued to it.
    fn space_before(&mut self) {
        if !self.s.is_empty() && !self.s.ends_with(['\n', ' ']) && !self.glue {
            self.s.push(' ');
        }
    }

    /// A mark of the command, glued to the word before (`left`) and/or the word after (`right`). The capital of the
    /// next word is not touched.
    fn glued(&mut self, c: char, left: bool, right: bool) {
        if left {
            self.trim_spaces();
        } else {
            self.space_before();
        }
        self.s.push(KEEP);
        self.s.push(c);
        self.glue = right;
    }

    /// A mark with a space before and after (dash, ellipsis).
    fn spaced(&mut self, c: char) {
        self.trim_spaces();
        self.space_before();
        self.s.push(KEEP);
        self.s.push(c);
        self.glue = false;
    }

    /// The last character written is a letter or digit (a word the gender mark can attach to).
    fn ends_with_word(&self) -> bool {
        let t = self.s.trim_end_matches(' ');
        // a pause comma of the recognizer behind the word does not count
        let t = if self.ends_with_whisper_mark() { t.strip_suffix(',').unwrap_or(t) } else { t };
        t.chars().next_back().is_some_and(char::is_alphanumeric)
    }

    /// A gender mark (`Lehrer:innen`, `Lehrer*innen`, `Kolleg_innen`): glued to the word before and to `innen`, which
    /// stays lowercase.
    fn gender_mark(&mut self, c: char) {
        // A pause comma of the recognizer before the command (`Die Lehrer, Doppelpunkt innen`) is no text
        self.drop_pause_comma();
        self.s.push(KEEP);
        self.s.push(c);
        self.glue = true;
        self.cap = false;
        self.lower = true;
    }

    /// A pause comma of the recognizer right before a bracket or quote is no text. A comma from a spoken `Komma`
    /// carries [`KEEP`] and stays here; before a bracket or a dash [`Out::drop_comma`] drops it too (decision of
    /// 19.12.2026).
    fn drop_pause_comma(&mut self) {
        self.trim_spaces();
        if self.ends_with_whisper_mark() && self.s.ends_with(',') {
            self.s.pop();
        }
    }

    /// A comma right before a bracket or a dash, also one from a spoken `Komma` (decision of 19.12.2026,
    /// [`Rule::CommaBeforeBracket`]).
    fn drop_comma(&mut self) {
        self.trim_spaces();
        if self.s.ends_with(',') {
            self.s.pop();
            if self.s.ends_with(KEEP) {
                self.s.pop();
            }
        }
    }

    /// An opening bracket or quote: glued to the next word.
    fn open(&mut self, c: char) {
        self.drop_pause_comma();
        self.glued(c, false, true);
    }

    /// An opening quote. A recognizer comma right before it is a pause and is dropped (`Er sagte „ja“`), except in the
    /// middle of direct speech: after a closing quote and its comma, an accompanying clause of a few words and the
    /// comma behind it is grammar (`„Komm“, rief sie, „schnell“`, N-c of the review of PR #84).
    fn open_quote(&mut self, c: char) {
        if !self.accompanying_comma_before() {
            self.drop_pause_comma();
        }
        self.glued(c, false, true);
    }

    /// The text ends with `…“, clause,` where the first comma stayed behind a closing quote and the clause is up to
    /// six words without a sentence mark, a colon, a bracket, a quote or a line break.
    fn accompanying_comma_before(&self) -> bool {
        let Some(close) = self.last_close.filter(|&k| self.s.is_char_boundary(k)) else { return false };
        let head = &self.s[..close];
        let Some(rest) = self.s[close..].strip_prefix(',') else { return false };
        let closed_by_command = head.chars().rev().nth(1) == Some(KEEP) && head.ends_with(['“', '”', '»']);
        let clause = rest.trim_matches(' ');
        let Some(clause) = clause.strip_suffix(',') else { return false };
        let words = clause.split(' ').filter(|w| !w.is_empty()).count();
        // A clause that starts with its subject (`sie sagte`) opens new speech instead of interrupting it (`„A“, sie
        // sagte „B“`): the accompanying clause of direct speech starts with the verb (`rief sie`)
        let subject_first = clause.split(' ').find(|w| !w.is_empty()).is_none_or(|w| {
            w.starts_with(char::is_uppercase) || matches!(w.to_lowercase().as_str(), "er" | "sie" | "es" | "ich" | "wir" | "ihr" | "du" | "man")
        });
        closed_by_command
            && !subject_first
            && self.ends_with_whisper_mark()
            && (1..=6).contains(&words)
            && !clause.contains(['.', '?', '!', ':', ';', '\n', KEEP, '(', ')', '[', ']', '„', '“', '”', '«', '»', ','])
    }

    /// A closing bracket: glued to the word before. A sentence mark the recognizer hung on the command
    /// (`Klammer zu.`) moves behind the closing mark; a pause comma there is dropped like the one before.
    fn close(&mut self, c: char, mark: Option<char>) {
        self.drop_pause_comma();
        self.glued(c, true, false);
        if let Some(m) = mark {
            self.s.push(m);
            self.cap = matches!(m, '.' | '?' | '!');
        }
    }

    /// A closing quote. `mark` is what the recognizer hung on the command: a sentence mark moves behind the quote,
    /// unless the quoted text already ends with one (`„Hallo.“`, not `„Hallo.“.`); a comma stays when an accompanying
    /// clause follows (`„Ja“, sagte er.`, the caller decides). After a quote that ends with `?` or `!` the next word
    /// keeps the capital the recognizer wrote (`„Hallo!“ und ging`).
    fn close_quote(&mut self, c: char, mark: Option<char>) {
        self.drop_pause_comma();
        let inside = self.s.trim_end_matches(' ').chars().next_back().filter(|c| matches!(c, '.' | '?' | '!'));
        self.glued(c, true, false);
        self.last_close = Some(self.s.len());
        match mark {
            Some(',') => {
                self.s.push(',');
                self.cap = false;
            }
            Some(m) if inside.is_none() => {
                self.s.push(m);
                self.cap = matches!(m, '.' | '?' | '!');
            }
            _ => self.cap = inside == Some('.'),
        }
    }

    fn hyphen(&mut self) {
        self.trim_spaces();
        self.s.push(KEEP);
        self.s.push('-');
        self.glue = true;
        self.cap = false;
    }

    /// `letter_style`: a comma before the break leaves the next line lowercase (D6, German phrases)
    fn line_break(&mut self, br: &str, letter_style: bool) {
        self.trim_spaces();
        // Satzzeichen vor dem Umbruch bleiben, auch ein Komma von Whisper: es kann das umgewandelte gesprochene
        // „Komma“ sein (siehe Modulkopf); nur Leerzeichen am Zeilenende fallen weg
        let after_comma = self.s.trim_end_matches('\n').ends_with(',');
        self.s.push_str(br);
        self.glue = false;
        self.cap = !(letter_style && after_comma);
    }

    fn delete_word(&mut self) {
        let t = self.s.trim_end_matches(' ');
        let cut = if t.ends_with('\n') {
            // Am Ende steht ein Umbruch: der fällt weg
            t.trim_end_matches('\n').len()
        } else {
            t.rfind(char::is_whitespace).map(|i| i + 1).unwrap_or(0)
        };
        self.s.truncate(cut);
        self.trim_spaces();
        self.glue = false;
        self.cap = false;
    }

    fn scratch(&mut self) {
        *self = Out::default();
    }
}

/// Erster Buchstabe groß.
pub fn capitalize(w: &str) -> String {
    let mut out = String::with_capacity(w.len());
    let mut done = false;
    for c in w.chars() {
        if !done && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            done = true;
        } else {
            out.push(c);
        }
    }
    out
}

/// Wendet die Sprachbefehle auf den Rohtext an.
pub fn apply(raw: &str, lang: Lang) -> Outcome {
    apply_numbers(raw, lang, numbers::mode(lang.language))
}

/// [`apply`] with the number stage in `numbers` (`None`: off, `features.format_numbers = false`).
pub fn apply_numbers(raw: &str, lang: Lang, numbers: Option<numbers::Mode>) -> Outcome {
    apply_with(raw, lang, numbers, Rules::default())
}

/// [`apply`] with some context rules switched off; only for the rule-coverage test of the German test set.
#[doc(hidden)]
pub fn apply_without(raw: &str, lang: Lang, off: &[Rule]) -> Outcome {
    apply_with(raw, lang, numbers::mode(lang.language), Rules { off })
}

/// The acts added in block G2; their English phrases follow the English article rule too („the slash“, „the open
/// quote“).
fn new_noun_act(act: Act) -> bool {
    matches!(act, Act::Spaced(_) | Act::Glue { .. } | Act::Open(_) | Act::Close(_) | Act::Quote { .. })
}

/// The phrase at `i` is an ordinary word in its context (section 5.1 of the German plan).
fn is_word(toks: &[Tok], i: usize, p: &Phrase, all_lower: bool, rules: Rules) -> bool {
    let single_punct = p.len() == 1 && matches!(p.cmd.act, Act::Punct(_));
    // `bei Strich drei`: a mark on a scale, not the Austrian comma
    if p.words == ["bei", "strich"] && !toks[i + 1].trailing_mark && toks.get(i + 2).is_some_and(|t| numbers::is_number(&t.norm)) {
        return true;
    }
    if p.german {
        let point = single_punct && p.cmd.act == Act::Punct('.');
        if point && rules.on(Rule::PointBeforeTime) && rules::before_time(toks, i) {
            return true;
        }
        if point && rules.on(Rule::AgendaItem) && rules::agenda_item(toks, i) {
            return true;
        }
        if single_punct && rules.on(Rule::Idiom) && rules::in_idiom(toks, i) {
            return true;
        }
        // „mit Sternchen bitte“, „in Anführungszeichen oben“: right after a preposition that takes a noun
        // Only the nouns of block G2 and the hyphen: after `mit`, `in` or `für` a spoken `Punkt` or `Fragezeichen` is
        // mostly a command (`Kommst du mit Fragezeichen`, the verb particle of `mitkommen`)
        if (new_noun_act(p.cmd.act) || p.cmd.act == Act::Hyphen) && rules.on(Rule::Preposition) && rules::after_preposition(toks, i) {
            return true;
        }
        if let (Some(g), true) = (p.gender, rules.on(Rule::Determiner)) {
            let adjectives: Vec<&str> = p.adjectives.iter().map(String::as_str).collect();
            let plural = rules::plural_same(&p.head);
            if rules::determiner_before(toks, i, i + p.len(), g, plural, &adjectives, p.cmd.act == Act::Hyphen, all_lower) {
                return true;
            }
        }
    } else if (single_punct || new_noun_act(p.cmd.act)) && rules.on(Rule::EnglishArticle) && rules::english_article_before(toks, i) {
        return true;
    }
    p.cmd.act == Act::ScratchAll && (p.german || rules::ENGLISH_SCRATCH_GUARD) && rules::scratch_is_text(toks, i, i + p.len(), p.german, rules)
}

fn apply_with(raw: &str, lang: Lang, number_mode: Option<numbers::Mode>, rules: Rules) -> Outcome {
    // Rule 6 reads capitalisation; without any capital letter only the word right before a phrase counts
    let all_lower = !raw.chars().any(char::is_uppercase);
    let numbered = match number_mode {
        Some(mode) => numbers::rewrite(raw, lang.region, mode, rules),
        None => raw.into(),
    };
    let toks = tokens(&numbered, lang.language != Language::English, rules);
    let table = Table::get(lang);
    // Only a dictation with a recognizer comma behind a bracket or quote word needs the closers
    let comma_opener = |t: &Tok| t.orig.ends_with(',') && COMMA_HEADS.contains(&fold(&t.norm).as_ref());
    let closers = if rules.on(Rule::PhraseComma) && toks.iter().any(comma_opener) { table.closers(&toks, rules) } else { Vec::new() };
    let closers = Some(closers.as_slice());
    // „rückgängig“ zählt nur als einziges Diktat
    if !toks.is_empty() {
        if let Some(p) = table.match_at(&toks, 0, rules, closers) {
            if p.cmd.act == Act::Undo && p.len() == toks.len() {
                return Outcome::Undo;
            }
        }
    }
    let mut out = Out::default();
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        let found = table.match_at(&toks, i, rules, closers).filter(|p| p.cmd.act != Act::Undo);
        // Rule 3 comes before the rules that make `Punkt` a word
        if found.is_some_and(|p| p.german && p.len() == 1 && p.cmd.act == Act::Punct('.')) && rules.on(Rule::Domain) && rules::domain_at(&toks, i) {
            out.join = None;
            out.domain_dot();
            i += 1;
            continue;
        }
        let m = found.filter(|p| !is_word(&toks, i, p, all_lower, rules));
        match m {
            Some(p) => {
                // The piece before a split recognizer word stays apart from the command (`Ja` of `Ja-Anführungszeichen`)
                out.join = None;
                i += p.len();
                // D4: a spoken `Doppelpunkt`, `Sternchen` or `Unterstrich` right before `innen` is a gender mark
                let gender_mark = match p.cmd.act {
                    Act::Punct(c @ ':') | Act::Glue { c: c @ ('*' | '_'), .. } => Some(c),
                    _ => None,
                };
                let noun_at = i.checked_sub(p.len() + 1);
                let person = noun_at.is_some_and(|k| rules::person_noun(&toks[k], k.checked_sub(1).map(|j| &toks[j]), all_lower));
                if let Some(c) =
                    gender_mark.filter(|_| p.german && rules.on(Rule::GenderGlue) && rules::gender_suffix(&toks, i) && person && out.ends_with_word())
                {
                    out.gender_mark(c);
                    continue;
                }
                match p.cmd.act {
                    Act::Punct(c) => out.punct(c),
                    Act::Hyphen => out.hyphen(),
                    Act::Spaced(c) => {
                        // A pause comma of the recognizer before a spoken dash is no text, nor a spoken `Komma` (decision
                        // of 19.12.2026)
                        if c == '–' {
                            out.drop_pause_comma();
                            if rules.on(Rule::CommaBeforeBracket) {
                                out.drop_comma();
                            }
                        }
                        out.spaced(c);
                        // `Kommst du Auslassungspunkte?` keeps its question; a period behind the ellipsis is dropped
                        if let Some(m) = kept_mark(&toks[i - 1]).filter(|m| c == '…' && matches!(m, '?' | '!')) {
                            out.s.push(m);
                            out.cap = true;
                        }
                    }
                    Act::Glue { c, left, right } => out.glued(c, left, right),
                    // Decision of 19.12.2026: no comma before a bracket, also not a spoken one
                    Act::Open(c) => {
                        if rules.on(Rule::CommaBeforeBracket) {
                            out.drop_comma();
                        }
                        out.open(c);
                    }
                    Act::Close(c) => {
                        if rules.on(Rule::CommaBeforeBracket) {
                            out.drop_comma();
                        }
                        out.close(c, kept_mark(&toks[i - 1]));
                    }
                    Act::Quote { open } => {
                        if open {
                            out.quotes.push(p.german);
                            out.open_quote(quote_glyph(true, p.german, lang.region));
                        } else {
                            // The closing quote follows the opening one, also when the phrases differ in language
                            let german = out.quotes.pop().unwrap_or(p.german);
                            let mark = rules::closing_comma(&toks[i - 1], toks.get(i)).or_else(|| kept_mark(&toks[i - 1]));
                            out.close_quote(quote_glyph(false, german, lang.region), mark);
                        }
                    }
                    Act::Break(b) => out.line_break(b, p.german),
                    Act::DeleteWord => out.delete_word(),
                    Act::ScratchAll => out.scratch(),
                    Act::Undo => unreachable!("gefiltert"),
                    Act::Literal => {
                        // Folgt eine Befehlsphrase, wird sie ganz wörtlich übernommen, sonst ein Wort
                        let k = if i < toks.len() { table.match_at(&toks, i, rules, closers).map(Phrase::len).unwrap_or(1) } else { 1 };
                        for w in toks.iter().skip(i).take(k) {
                            out.word(w.orig);
                        }
                        i += k;
                    }
                }
            }
            None => {
                i += 1;
                // Glued German commands („Satzausrufezeichen“) only where German phrases are active
                if let Some((prefix, c)) = split_glued(t).filter(|_| lang.language != Language::English) {
                    out.word(prefix);
                    out.punct(c);
                    out.join = None;
                } else {
                    // The `innen` of a split gender command is lowercase, unless it is joined to its command again
                    if t.lower && out.join.is_none() {
                        out.lower = true;
                    }
                    out.word(t.orig);
                    out.join = t.joiner;
                }
            }
        }
    }
    // Umbrüche am Rand bleiben (ein Diktat darf mit „neue Zeile“ beginnen oder enden)
    Outcome::Text(out.s.trim_matches(' ').to_string())
}

/// The quotation mark of a phrase: German phrases write „ “ in Germany and Austria and « » in Switzerland, English
/// phrases write “ ”.
fn quote_glyph(open: bool, german: bool, region: Region) -> char {
    match (german, region, open) {
        (false, _, true) => '“',
        (false, _, false) => '”',
        (true, Region::Ch, true) => '«',
        (true, Region::Ch, false) => '»',
        (true, _, true) => '„',
        (true, _, false) => '“',
    }
}

/// The sentence mark the recognizer hung on the last word of a closing phrase (`Klammer zu.`); a comma is a pause.
fn kept_mark(t: &Tok) -> Option<char> {
    t.trailing_mark.then(|| t.orig.chars().next_back()).flatten().filter(|c| *c != ',')
}

/// „Satzausrufezeichen.“ → („Satz“, '!'); Satzzeichen von Whisper hinter dem Glied fallen weg. A hyphen before the
/// part (`Riesen-Fragezeichen`) is a compound that [`split_form`] already decided on (G6): it stays a word.
fn split_glued<'a>(t: &Tok<'a>) -> Option<(&'a str, char)> {
    let core = t.orig.trim_end_matches(|c: char| !c.is_alphanumeric());
    GLUED.iter().find_map(|(suffix, c)| {
        let n = suffix.chars().count();
        let total = core.chars().count();
        if total < n + 2 {
            return None;
        }
        let split = core.char_indices().nth(total - n)?.0;
        (core[split..].to_lowercase() == *suffix && !core[..split].ends_with('-')).then_some((&core[..split], *c))
    })
}

/// Befehlstabelle für `{"cmd":"commands"}` und das GUI.
pub fn table_json() -> serde_json::Value {
    COMMANDS
        .iter()
        .map(|c| {
            let (de, en) =
                if c.act == Act::Literal { (format!("{} …", c.de[0]), format!("{} …", c.en[0])) } else { (c.de[0].to_string(), c.en[0].to_string()) };
            serde_json::json!({"de": de, "en": en, "effect": c.effect})
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ergebnis ohne Markierungen, beide Sprachen aktiv (`auto`, wie vor der Sprachtrennung)
    fn run(s: &str) -> String {
        run_in(s, Lang::default())
    }

    fn run_in(s: &str, lang: Lang) -> String {
        match apply(s, lang) {
            Outcome::Text(t) => t.replace(KEEP, ""),
            Outcome::Undo => "<undo>".into(),
        }
    }

    #[test]
    fn acceptance_sentence() {
        assert_eq!(run("Hallo Komma wie geht's Fragezeichen neuer Absatz Gruß"), "Hallo, wie geht's?\n\nGruß");
        assert_eq!(run("Hello comma how are you question mark new paragraph regards"), "Hello, how are you?\n\nRegards");
    }

    #[test]
    fn real_whisper_outputs() {
        // Ausgaben von large-v3-turbo-q5_0 auf piper-Testsätzen (siehe Modulkommentar)
        let cases = [
            // Whisper hat das Komma schon gesetzt und zusätzlich „Fragezeichen,“ geschrieben
            ("Hallo, wie geht's? Fragezeichen, neuer Absatz Gruß.", "Hallo, wie geht's?\n\nGruß."),
            // Komma doppelt: Zeichen plus Wort
            ("Liebe Grüße, Komma Daniel.", "Liebe Grüße, Daniel."),
            // falsches Zeichen von Whisper vor dem Befehl
            ("Liebe Grüße. Komma Daniel.", "Liebe Grüße, Daniel."),
            ("Wir treffen uns um drei Doppelpunkt, danach essen wir.", "Wir treffen uns um drei: danach essen wir."),
            ("Das ist ein Test. Punkt. Neue Zeile und noch ein Satz.", "Das ist ein Test.\nUnd noch ein Satz."),
            ("Das ist ein Test, Punkt. Neue Zeile. Noch ein Satz, Ausrufezeichen.", "Das ist ein Test.\nNoch ein Satz!"),
            ("Das ist ein Testpunkt Neue Zeile und noch ein Satzausrufezeichen.", "Das ist ein Testpunkt\nUnd noch ein Satz!"),
            ("Das ist falsch, löscht das letzte Wort.", "Das ist"),
            ("Wörtlich Komma", "Komma"),
            ("Bitte schreib wörtlich Komma und dann weiter.", "Bitte schreib Komma und dann weiter."),
            ("Erste Zeile Neuzeile zweite Zeile Punkt", "Erste Zeile\nZweite Zeile."),
            ("How, how are you? Question mark, new paragraph, regards.", "How, how are you?\n\nRegards."),
            ("This is a test, period new line, another sentence, exclamation mark.", "This is a test.\nAnother sentence!"),
            ("This is wrong. Delete last word.", "This is"),
            ("Literally, comma.", "comma."),
            ("Ich schreibe ein E-Mail-Programm.", "Ich schreibe ein E-Mail-Programm."),
            ("Das E-Mail Bindestrich Programm", "Das E-Mail-Programm"),
        ];
        for (input, want) in cases {
            assert_eq!(run(input), want, "input {input:?}");
        }
    }

    #[test]
    fn undo_only_alone() {
        for s in ["rückgängig", "Rückgängig.", "Undo that.", "mach das rückgängig", "undo"] {
            assert_eq!(apply(s, Lang::default()), Outcome::Undo, "{s}");
        }
        // mitten im Diktat ist es ein normales Wort
        assert_eq!(run("Das mache ich rückgängig"), "Das mache ich rückgängig");
    }

    #[test]
    fn scratch_and_delete() {
        assert_eq!(run("Das ist Müll, alles löschen. Neuer Text."), "Neuer Text.");
        assert_eq!(run("Scratch that."), "");
        assert_eq!(run("eins zwei drei delete last word delete last word"), "eins");
        assert_eq!(run("lösch das letzte Wort"), "");
        assert_eq!(run("Zeile neue Zeile löschen lösch das letzte Wort"), "Zeile\n");
    }

    #[test]
    fn no_doubles_and_combinations() {
        assert_eq!(run("Was, Komma"), "Was,");
        assert_eq!(run("Wirklich Fragezeichen Ausrufezeichen"), "Wirklich?!");
        assert_eq!(run("Wirklich? Fragezeichen"), "Wirklich?");
        assert_eq!(run("Liebe Grüße Komma neue Zeile Daniel"), "Liebe Grüße,\nDaniel");
    }

    #[test]
    fn whisper_mark_before_line_break_stays() {
        // Satz t11 des Sprachtests: gesprochen „Liebe Grüße Komma neue Zeile Daniel Punkt“. Whisper macht aus „Komma“
        // selbst ein „,“ und setzt oft ein Pausenkomma hinter den Befehl; das Komma vor dem Umbruch muss bleiben
        let cases = [
            // gesprochenes Wort
            ("Liebe Grüße Komma neue Zeile Daniel Punkt", "Liebe Grüße,\nDaniel."),
            // Whisper hat „Komma“ schon als Zeichen geschrieben, mit und ohne Pausenkomma hinter dem Befehl
            ("Liebe Grüße, neue Zeile, Daniel.", "Liebe Grüße,\nDaniel."),
            ("Liebe Grüße, neue Zeile Daniel", "Liebe Grüße,\nDaniel"),
            ("Liebe Grüße, Neue Zeile. Daniel.", "Liebe Grüße,\nDaniel."),
            // Zeichen und Wort zugleich
            ("Liebe Grüße, Komma neue Zeile Daniel", "Liebe Grüße,\nDaniel"),
            ("Liebe Grüße, Komma, neue Zeile, Daniel.", "Liebe Grüße,\nDaniel."),
            ("Liebe Grüße Komma, neue Zeile, Daniel.", "Liebe Grüße,\nDaniel."),
            // falsches Zeichen von Whisper, das Befehlswort gewinnt
            ("Liebe Grüße. Komma neue Zeile Daniel", "Liebe Grüße,\nDaniel"),
            // ohne jedes Satzzeichen kommt auch keins hinzu
            ("Liebe Grüße neue Zeile Daniel", "Liebe Grüße\nDaniel"),
            ("Liebe Grüße neue Zeile, Daniel", "Liebe Grüße\nDaniel"),
            // Punkt, Fragezeichen, Ausrufezeichen vor dem Umbruch (Wort oder Zeichen)
            ("Das ist ein Test Punkt neue Zeile Noch ein Satz", "Das ist ein Test.\nNoch ein Satz"),
            ("Das ist ein Test. Neue Zeile. Noch ein Satz.", "Das ist ein Test.\nNoch ein Satz."),
            ("Das ist ein Test. Punkt. Neue Zeile. Noch ein Satz.", "Das ist ein Test.\nNoch ein Satz."),
            ("Das ist ein Test, Punkt, neue Zeile, noch ein Satz.", "Das ist ein Test.\nNoch ein Satz."),
            ("Stimmt das? Neue Zeile. Ja!", "Stimmt das?\nJa!"),
            ("Stimmt es Fragezeichen neue Zeile Ja Ausrufezeichen", "Stimmt es?\nJa!"),
            // mehrere Umbrüche, Komma nur dort, wo Whisper eins gesetzt hat
            ("Milch, neue Zeile, Brot neue Zeile Eier, neue Zeile", "Milch,\nBrot\nEier,\n"),
        ];
        for (input, want) in cases {
            assert_eq!(run(input), want, "input {input:?}");
        }
    }

    #[test]
    fn whisper_mark_before_paragraph_stays() {
        // Satz t12 (Rohtexte aus drei Läufen) und Verwandte. Decision D6 (17.12.2026): after a comma and a German
        // break the next line is not capitalised (letter style), so the two letter salutations keep „ich“ lowercase
        // instead of `Ich`
        let cases = [
            ("Ist das schon alles? Fragezeichen. Neuer Absatz. Ja, Ausrufezeichen.", "Ist das schon alles?\n\nJa!"),
            ("Ist das schon alles? Neuer Absatz. Ja, Ausrufezeichen.", "Ist das schon alles?\n\nJa!"),
            ("Ist das schon alles Fragezeichen neuer Absatz Ja Ausrufezeichen", "Ist das schon alles?\n\nJa!"),
            ("Ist das schon alles? Neuer Absatz Ja!", "Ist das schon alles?\n\nJa!"),
            ("Sehr geehrte Damen und Herren, neuer Absatz, ich schreibe Ihnen.", "Sehr geehrte Damen und Herren,\n\nich schreibe Ihnen."),
            ("Sehr geehrte Damen und Herren Komma neuer Absatz ich schreibe Ihnen Punkt", "Sehr geehrte Damen und Herren,\n\nich schreibe Ihnen."),
            ("Das war es schon. Neuer Absatz.", "Das war es schon.\n\n"),
        ];
        for (input, want) in cases {
            assert_eq!(run(input), want, "input {input:?}");
        }
    }

    #[test]
    fn whisper_mark_before_break_english() {
        let cases = [
            ("Kind regards comma new line John period", "Kind regards,\nJohn."),
            ("Kind regards, new line, John.", "Kind regards,\nJohn."),
            ("Kind regards, comma, new line, John.", "Kind regards,\nJohn."),
            ("Kind regards new line John", "Kind regards\nJohn"),
            ("This is a test, period new line, another sentence, exclamation mark.", "This is a test.\nAnother sentence!"),
            ("Is that all? Question mark, new paragraph, yes, exclamation mark.", "Is that all?\n\nYes!"),
            ("Is that all? New paragraph. Yes!", "Is that all?\n\nYes!"),
            ("Dear John, next paragraph, thank you.", "Dear John,\n\nThank you."),
            ("Dear John, line break, thanks.", "Dear John,\nThanks."),
        ];
        for (input, want) in cases {
            assert_eq!(run(input), want, "input {input:?}");
        }
    }

    #[test]
    fn spoken_comma_survives_markers() {
        // Das Komma aus dem Befehl trägt die Markierung (bleibt im Profil „strip“); das von Whisper nicht
        let Outcome::Text(spoken) = apply("Liebe Grüße Komma neue Zeile Daniel", Lang::default()) else { panic!("Text erwartet") };
        assert_eq!(spoken, format!("Liebe Grüße{KEEP},\nDaniel"));
        let Outcome::Text(whisper) = apply("Liebe Grüße, neue Zeile, Daniel.", Lang::default()) else { panic!("Text erwartet") };
        assert_eq!(whisper, "Liebe Grüße,\nDaniel.");
    }

    #[test]
    fn nouns_after_articles_stay_words() {
        assert_eq!(run("Der Punkt ist wichtig"), "Der Punkt ist wichtig");
        assert_eq!(run("Hier fehlt ein Komma"), "Hier fehlt ein Komma");
        assert_eq!(run("Ende des Satzes Punkt"), "Ende des Satzes.");
    }

    #[test]
    fn umlauts_and_case() {
        assert_eq!(run("Ich mag Äpfel KOMMA Birnen und Öl PUNKT"), "Ich mag Äpfel, Birnen und Öl.");
        assert_eq!(run("satz punkt ärger"), "satz. Ärger");
    }

    #[test]
    fn literal_takes_whole_phrase() {
        assert_eq!(run("schreib wörtlich neue Zeile bitte"), "schreib neue Zeile bitte");
        assert_eq!(run("wörtlich wörtlich"), "wörtlich");
    }

    #[test]
    fn plain_text_unchanged() {
        for s in ["", "Hallo Welt.", "Version 1.2, Build 7", "Er sagte: „Ja.“"] {
            assert_eq!(run(s), s);
        }
    }

    #[test]
    fn language_split() {
        let de = Lang::from_code("de");
        let en = Lang::from_code("en");
        // D1: English single words are words in German dictation, English phrases of several words stay commands
        assert_eq!(run_in("Das ist mein Dash Board", de), "Das ist mein Dash Board");
        assert_eq!(run_in("Hallo comma Welt period", de), "Hallo comma Welt period");
        assert_eq!(run_in("Hallo new line Welt question mark", de), "Hallo\nWelt?");
        assert_eq!(apply("undo", de), Outcome::Text("undo".into()));
        assert_eq!(apply("undo that", de), Outcome::Undo);
        // German phrases are words in English dictation
        assert_eq!(run_in("Hello Komma world Punkt", en), "Hello Komma world Punkt");
        assert_eq!(run_in("Hello comma world period", en), "Hello, world.");
        // English articles block only English phrases: „an“ is a German verb particle („an Punkt“)
        assert_eq!(run("Wir kommen später an Punkt"), "Wir kommen später an.");
        assert_eq!(run("This is an period"), "This is an period");
        // Glued German commands only where German is active
        assert_eq!(run_in("Satzausrufezeichen", en), "Satzausrufezeichen");
    }

    #[test]
    fn regional_phrases() {
        let at = Lang { language: Language::German, region: Region::At };
        assert_eq!(run_in("Das passt Beistrich danke", at), "Das passt, danke");
        assert_eq!(run_in("Das passt Beistrich danke", Lang::from_code("de")), "Das passt Beistrich danke");
        // A masculine noun after a matching determiner stays a word
        assert_eq!(run_in("Hier fehlt ein Beistrich", at), "Hier fehlt ein Beistrich");
    }

    #[test]
    fn letter_style_only_after_a_comma() {
        let de = Lang::from_code("de");
        assert_eq!(run_in("Liebe Grüße Komma neue Zeile deine Anna", de), "Liebe Grüße,\ndeine Anna");
        assert_eq!(run_in("Ende Punkt neue Zeile weiter", de), "Ende.\nWeiter");
        assert_eq!(run_in("Ende neue Zeile weiter", de), "Ende\nWeiter");
        // English keeps the capital after a comma
        assert_eq!(run_in("Dear John comma new paragraph thank you", Lang::from_code("en")), "Dear John,\n\nThank you");
    }

    #[test]
    fn noun_like_german_phrases_have_a_gender() {
        // Rule 6 needs the gender of every punctuation, hyphen and break phrase; a new phrase must add it to
        // `rules::HEAD_GENDER`
        for cmd in COMMANDS.iter().filter(|c| noun_like(c.act)) {
            for p in cmd.de.iter().chain(cmd.at).chain(cmd.ch) {
                assert!(Phrase::german(p, cmd).gender.is_some(), "no gender for {p:?}");
            }
        }
    }

    #[test]
    fn new_commands_in_english() {
        let en = Lang::from_code("en");
        let cases = [
            ("Hello open bracket world close bracket again", "Hello (world) again"),
            ("Say open quote hi close quote now", "Say “hi” now"),
            ("Say begin quote hi unquote now", "Say “hi” now"),
            ("Wait ellipsis what", "Wait … what"),
            ("yes slash no", "yes/no"),
            ("it apostrophe s", "it's"),
            ("max underscore test", "max_test"),
            ("info at sign example", "info@example"),
            ("price asterisk see below", "price* see below"),
            ("Er open square bracket x close square bracket", "Er [x]"),
            ("Wait en dash what", "Wait – what"),
            ("Wait em dash what", "Wait – what"),
            // the comma before an accompanying clause stays, one before a conjunction goes (review of PR #84, S2)
            ("Say open quote hello close quote, he said.", "Say “hello”, he said."),
            ("Say open quote hello close quote, and left", "Say “hello” and left"),
            // an English article makes the phrase a noun, also with several words (N6)
            ("The open quote is missing", "The open quote is missing"),
            // an English article makes the single word a noun
            ("The slash is missing", "The slash is missing"),
            ("An ellipsis follows", "An ellipsis follows"),
            // the gender marks are German
            ("Lehrer colon innen", "Lehrer: innen"),
        ];
        for (input, want) in cases {
            assert_eq!(run_in(input, en), want, "input {input:?}");
        }
    }

    #[test]
    fn english_single_words_stay_words_in_german_dictation() {
        let de = Lang::from_code("de");
        for s in ["yes slash no", "an ellipsis", "it apostrophe s", "max underscore test", "price asterisk"] {
            assert_eq!(run_in(s, de), s, "{s}");
        }
        // phrases of several words keep working (D1)
        assert_eq!(run_in("Hallo open bracket Welt close bracket", de), "Hallo (Welt)");
        assert_eq!(run_in("Hallo en dash Welt", de), "Hallo – Welt");
    }

    #[test]
    fn eszett_and_double_s_match_each_other() {
        for region in [Region::De, Region::At, Region::Ch] {
            let lang = Lang { language: Language::German, region };
            for phrase in ["Klammer schließen", "Klammer schliessen", "KLAMMER SCHLIESSEN"] {
                assert_eq!(run_in(&format!("Hallo Klammer öffnen Welt {phrase} Ende"), lang), "Hallo (Welt) Ende", "{region:?} {phrase}");
            }
            // the number words keep their ß: the fold is only for phrases
            assert_eq!(run_in("dreißig Leute", lang), "30 Leute");
        }
    }

    #[test]
    fn quote_glyph_follows_language_and_region() {
        let at = Lang { language: Language::German, region: Region::At };
        let ch = Lang { language: Language::German, region: Region::Ch };
        assert_eq!(run_in("Er sagte Anführungszeichen auf ja Anführungszeichen zu", at), "Er sagte „ja“");
        assert_eq!(run_in("Er sagte Anführungszeichen auf ja Anführungszeichen zu", ch), "Er sagte «ja»");
        // A closing quote follows its opening quote, also when the phrases differ in language (N4)
        assert_eq!(run_in("Er sagte Anführungszeichen auf hallo close quote", at), "Er sagte „hallo“");
        assert_eq!(run_in("Er sagte open quote hallo Anführungszeichen zu", at), "Er sagte “hallo”");
        // English phrases write English quotes in every region
        assert_eq!(run_in("Er sagte open quote ja close quote", ch), "Er sagte “ja”");
    }

    #[test]
    fn pause_comma_before_brackets_and_quotes_only_from_the_recognizer() {
        let de = Lang::from_code("de");
        // a recognizer comma is dropped; since the decision of 19.12.2026 a spoken Komma before a bracket as well
        assert_eq!(run_in("Ruf mich, Klammer auf ab Montag, Klammer zu", de), "Ruf mich (ab Montag)");
        assert_eq!(run_in("Ruf mich Komma Klammer auf ab Montag Klammer zu", de), "Ruf mich (ab Montag)");
        // a period of the recognizer is a sentence end and stays, also behind the closing mark
        assert_eq!(run_in("Ruf mich. Klammer auf ab Montag Klammer zu.", de), "Ruf mich. (ab Montag).");
        // a quote glues to a word that starts a sentence and keeps the capital
        assert_eq!(run_in("Ende Punkt Anführungszeichen auf ja", de), "Ende. „Ja");
        let Outcome::Text(t) = apply("Ruf mich Klammer auf", de) else { panic!("text") };
        assert!(t.contains(&format!("{KEEP}(")), "the bracket carries the marker");
    }

    #[test]
    fn spoken_numbers_off_leave_the_decimal_rules_to_the_stage() {
        // Review of PR #81, R2. Plan 4.3: „with numbers off the command pass sees the words (… rule 2 of `Punkt` and
        // `Komma` needs the stage)“. Pinned; whether a word rule should cover it is open for G4
        let de = Lang::from_code("de");
        let off = |s: &str| match apply_numbers(s, de, None) {
            Outcome::Text(t) => t.replace(KEEP, ""),
            Outcome::Undo => "<undo>".into(),
        };
        assert_eq!(off("zwei Punkt eins ist fertig"), "zwei. Eins ist fertig");
        assert_eq!(off("sieben Komma zwei"), "sieben, zwei");
        // the same text with the stage on
        assert_eq!(run_in("zwei Punkt eins ist fertig", de), "2.1 ist fertig");
        assert_eq!(run_in("sieben Komma zwei", de), "7,2");
    }

    /// G6: recognizer forms of commands (M1). A split that does not give a command joins its pieces again.
    #[test]
    fn recognizer_forms_of_commands() {
        let de = Lang::from_code("de");
        let at = Lang { language: Language::German, region: Region::At };
        let cases = [
            // a command glued to the next word or to `innen`
            ("Hallo neue Zeilewelt!", "Hallo\nWelt!"),
            ("Hallo nächste Zeilewelt", "Hallo\nWelt"),
            ("Die Lehrer DoppelpunktInnen kommen", "Die Lehrer:innen kommen"),
            ("Die Lehrer Sterncheninnen und Kolleg UnterstrichInnen", "Die Lehrer*innen und Kolleg_innen"),
            ("Um acht Uhr DoppelpunktInnen.", "Um 8 Uhr: innen."),
            // a command joined by a hyphen
            ("Sie sagte Anführungszeichen auf Ja-Anführungszeichen zu", "Sie sagte „Ja“"),
            ("Er rief Hallo-Ausrufezeichen", "Er rief Hallo!"),
            // a recognizer comma after the first word of a phrase
            ("Hallo Klammer, auf Welt Klammer zu", "Hallo (Welt)"),
            ("Er sagte Anführungszeichen, auf ja Anführungszeichen zu", "Er sagte „ja“"),
            ("Hallo Klammer, auf Anführungszeichen, auf Welt Anführungszeichen zu Klammer zu.", "Hallo („Welt“)."),
            ("Ja Klammer, auf eins Klammer zu. Nein Klammer, auf zwei Klammer zu.", "Ja (eins). Nein (zwei)."),
            // the delete phrase with a comma where a scratch phrase counts (D7): at the end or before a sentence mark
            ("Das ist falsch löscht, das letzte Wort.", "Das ist"),
            ("Das ist falsch löscht, das letzte Wort. Weiter", "Das ist Weiter"),
            ("Das ist falsch löscht, das letzte Wort", "Das ist"),
        ];
        for (input, want) in cases {
            assert_eq!(run_in(input, de), want, "input {input:?}");
        }
        // ordinary text: compounds with `Zeilen…`, a determiner before the phrase (the pieces are joined again), a
        // hyphenated noun after a determiner, other hyphenated words, a relative clause after a comma, scratch with a comma
        for same in [
            "Hallo neue Zeilenwelt",
            "Die neue Zeilenlänge passt",
            "Die neue Zeilewelt",
            "Der DoppelpunktInnen",
            "Die Innenseite",
            "Das ist ein Riesen-Fragezeichen",
            "Ja-Anführungszeichen",
            // review of PR #95, S1: hyphenated compounds with a mark
            "Wir trennen mit Doppel-Schrägstrich die Pfade",
            "Er schreibt Doppel-Semikolon im Code",
            "Die Zeile endet mit Doppel-Doppelpunkt",
            "Rechts-Schrägstrich und Links-Schrägstrich",
            "Er nutzt Halbgeviert-Gedankenstrich im Satz",
            "Er schrieb drei Riesen-Fragezeichen",
            "Viele Riesen-Fragezeichen bleiben",
            "Hinter allem steht ein dickes Riesen-Fragezeichen",
            "Zwei Riesen-Ausrufezeichen am Ende",
            "Ihre Antwort war ein klares Ja-Ausrufezeichen",
            "Er sagte Ja-Anführungszeichen und ging",
            // N3: the delete phrase with a comma in running text is a clause
            "Das ist falsch löscht, das letzte Wort richtig.",
            "Er löscht, das letzte Wort habe ich",
            "Der Fehler löscht, das letzte Wort war richtig",
            "Die Büro-Klammer auf dem Tisch",
            "Ich schreibe ein E-Mail-Programm",
            "Die Klammer, auf der das Bild hängt",
            "Wir brauchen Anführungszeichen, auf die man achtet",
            "Das ist alles, löschen wir es",
            "Er löscht, das ist alles",
            "Den Rest lösche, alles andere bleibt",
            "Den Rest lösch, alles",
            "Achte auf Anführungszeichen, auf Kommas und auf Punkte",
            "Es gibt Anführungszeichen, unten und oben",
        ] {
            assert_eq!(run_in(same, de), same, "{same:?}");
        }
        // review of PR #95, S2: a closer of another kind, or one only in a later sentence, leaves the comma opener text
        for (input, want) in [
            ("Setz Anführungszeichen, auf jeden Fall. Dann Klammer auf eins Klammer zu", "Setz Anführungszeichen, auf jeden Fall. Dann (eins)"),
            ("Klammer, auf jeden Fall gut. Später sagte er Anführungszeichen auf ja Anführungszeichen zu", "Klammer, auf jeden Fall gut. Später sagte er „ja“"),
            ("Hallo Klammer, auf Welt Anführungszeichen zu", "Hallo Klammer, auf Welt“"),
        ] {
            assert_eq!(run_in(input, de), want, "input {input:?}");
        }
        // the form without the comma is as before G6: a delete command also in running text
        assert_eq!(run_in("Das ist falsch löscht das letzte Wort richtig.", de), "Das ist richtig.");
        // `bei Strich` is the Austrian comma, also with a recognizer comma or hyphen; never before a number
        assert_eq!(run_in("Das passt bei Strich danke", at), "Das passt, danke");
        assert_eq!(run_in("Das passt bei Strich-danke", at), "Das passt, danke");
        assert_eq!(run_in("Das passt bei Strich, danke", at), "Das passt, danke");
        assert_eq!(run_in("Der Pegel steht bei Strich drei", at), "Der Pegel steht bei Strich drei");
        assert_eq!(run_in("Das passt bei Strich-Danke.", at), "Das passt, Danke.");
        // review of PR #95, S4: a hyphenated noun after `bei Strich` (the last word without a sentence mark, or a word
        // before more text)
        for same in [
            "Das zahlt man bei Strich-Code",
            "Wir bleiben bei Strich-Zeichnungen",
            "Wir bleiben bei Strich-Zeichnungen und Farbe.",
            "Das zahlt man bei Strich-Code-Kassen",
        ] {
            assert_eq!(run_in(same, at), same, "{same:?}");
        }
        // the limit: with a sentence mark at the end of the dictation the noun reads like the recognizer form
        // `bei Strich-Danke.` (w11), which the text cannot tell apart
        assert_eq!(run_in("Das zahlt man bei Strich-Code.", at), "Das zahlt man, Code.");
        for same in ["Das passt bei Strich danke", "Das passt bei Strich-danke"] {
            assert_eq!(run_in(same, de), same);
        }
        // English dictation splits nothing
        assert_eq!(run_in("Hello neue Zeilewelt", Lang::from_code("en")), "Hello neue Zeilewelt");
        // each rule carries its form
        let without = |s: &str, r: Rule| match apply_without(s, de, &[r]) {
            Outcome::Text(t) => t.replace(KEEP, ""),
            Outcome::Undo => "<undo>".into(),
        };
        assert_eq!(without("Hallo neue Zeilewelt", Rule::GluedWord), "Hallo neue Zeilewelt");
        assert_eq!(without("Er rief Hallo-Ausrufezeichen", Rule::HyphenGlue), "Er rief Hallo-Ausrufezeichen");
        assert_eq!(without("Hallo Klammer, auf Welt Klammer zu", Rule::PhraseComma), "Hallo Klammer, auf Welt)");
        let without_at = |s: &str, r: Rule| match apply_without(s, at, &[r]) {
            Outcome::Text(t) => t.replace(KEEP, ""),
            Outcome::Undo => "<undo>".into(),
        };
        assert_eq!(without_at("Das passt bei Strich danke", Rule::BeiStrich), "Das passt bei Strich danke");
        assert_eq!(without_at("Das passt bei Strich-danke", Rule::BeiStrich), "Das passt bei Strich-danke");
    }

    #[test]
    fn comma_openers_stay_linear() {
        // Review of PR #95, B1: the closers of the comma openers come from one pass, not from a search per opener (which
        // doubled with each opener). 200 openers without a closer stay text; a time bound far above the linear time
        let de = Lang::from_code("de");
        let text = vec!["Die Klammer, auf Wiedersehen"; 200].join(" ");
        let t = std::time::Instant::now();
        assert_eq!(run_in(&text, de), text);
        assert!(t.elapsed() < std::time::Duration::from_secs(2), "{:?}", t.elapsed());
        // with one closer at the end only the last opener reaches it (the next opener of its kind ends the reach)
        let closed = format!("{} Klammer zu", vec!["Klammer, auf A"; 200].join(" "));
        assert_eq!(run_in(&closed, de), format!("{} (A)", vec!["Klammer, auf A"; 199].join(" ")));
    }

    #[test]
    fn comma_before_a_bracket_or_dash_is_dropped() {
        // Decision of Daniel, 19.12.2026: a comma right before a bracket or a dash is dropped, the recognizer's and a
        // spoken `Komma` alike
        let de = Lang::from_code("de");
        for (input, want) in [
            ("Ruf mich Komma Klammer auf ab Montag Klammer zu", "Ruf mich (ab Montag)"),
            ("Ruf mich, Komma Klammer auf ab Montag Klammer zu", "Ruf mich (ab Montag)"),
            ("Das ist gut Komma Gedankenstrich wirklich", "Das ist gut – wirklich"),
            ("Ruf mich Klammer auf ab Montag Komma Klammer zu", "Ruf mich (ab Montag)"),
            // other marks and quotes keep a spoken comma
            ("Er sagte Komma Anführungszeichen auf ja Anführungszeichen zu", "Er sagte, „ja“"),
            ("Eins Komma zwei", "1,2"),
        ] {
            assert_eq!(run_in(input, de), want, "input {input:?}");
        }
        let without = |s: &str| match apply_without(s, de, &[Rule::CommaBeforeBracket]) {
            Outcome::Text(t) => t.replace(KEEP, ""),
            Outcome::Undo => "<undo>".into(),
        };
        assert_eq!(without("Ruf mich Komma Klammer auf ab Montag Klammer zu"), "Ruf mich, (ab Montag)");
        assert_eq!(without("Das ist gut Komma Gedankenstrich wirklich"), "Das ist gut, – wirklich");
    }

    #[test]
    fn tables_built_once() {
        let a = Table::get(Lang::default()) as *const Table;
        let b = Table::get(Lang::default()) as *const Table;
        assert_eq!(a, b);
    }

    #[test]
    fn gui_fallback_table_in_sync() {
        // Die Seite zeigt ohne Daemon eine eigene Kopie (das Settings-Binary linkt die Pipeline nicht)
        let src = include_str!("../../dictate-settings/src/gui/pages/commands.rs");
        for e in table_json().as_array().unwrap() {
            let f = |k: &str| e[k].as_str().unwrap().replace('"', "\\\"");
            let row = format!("(\"{}\", \"{}\", \"{}\")", f("de"), f("en"), f("effect"));
            assert!(src.contains(&row), "missing in crates/dictate-settings/src/gui/pages/commands.rs: {row}");
        }
    }

    #[test]
    fn table_has_both_languages() {
        let t = table_json();
        let a = t.as_array().unwrap();
        assert_eq!(a.len(), COMMANDS.len());
        assert_eq!(a[0], serde_json::json!({"de": "neue Zeile", "en": "new line", "effect": "Line break"}));
        assert!(a.iter().all(|e| !e["de"].as_str().unwrap().is_empty() && !e["en"].as_str().unwrap().is_empty()));
    }
}
