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

//! Normalisation and scoring shared by the speech tests (`speech_testset.rs`, `speech_german.rs`): the CER of the
//! test set and the checks `marks` and `start`. Included with `mod speech_text;` (the tests are separate targets).
#![allow(dead_code)]

/// `DICTATE_SPEECH_PROMPT`: the initial prompt the measurement gives Whisper (G7 part 2, `PLAN-german-commands.md`); unset or
/// empty is off, which is the default of the product. Parakeet takes no prompt.
pub fn prompt_from_env() -> String {
    std::env::var("DICTATE_SPEECH_PROMPT").unwrap_or_default()
}

const UNITS: [&str; 20] = [
    "null",
    "eins",
    "zwei",
    "drei",
    "vier",
    "fünf",
    "sechs",
    "sieben",
    "acht",
    "neun",
    "zehn",
    "elf",
    "zwölf",
    "dreizehn",
    "vierzehn",
    "fünfzehn",
    "sechzehn",
    "siebzehn",
    "achtzehn",
    "neunzehn",
];
const TENS: [&str; 10] = ["", "", "zwanzig", "dreißig", "vierzig", "fünfzig", "sechzig", "siebzig", "achtzig", "neunzig"];
const MONTHS: [&str; 12] = ["januar", "februar", "märz", "april", "mai", "juni", "juli", "august", "september", "oktober", "november", "dezember"];
const FILLERS: [&str; 7] = ["äh", "ähm", "äm", "öh", "öhm", "hm", "hmm"];

/// 1–99; `ein` statt `eins` vor einem weiteren Wortteil („einundzwanzig“, „eintausend“ gibt es hier nicht).
pub fn below_100(n: u64, standalone: bool) -> String {
    match n {
        0 => String::new(),
        1 if !standalone => "ein".into(),
        1..=19 => UNITS[n as usize].into(),
        _ if n.is_multiple_of(10) => TENS[(n / 10) as usize].into(),
        _ => format!("{}und{}", below_100(n % 10, false), TENS[(n / 10) as usize]),
    }
}

/// 1–999, „hundert“ statt „einhundert“ (so wird gesprochen).
pub fn below_1000(n: u64, standalone: bool) -> String {
    let (h, r) = (n / 100, n % 100);
    let head = match h {
        0 => String::new(),
        1 => "hundert".into(),
        _ => format!("{}hundert", below_100(h, false)),
    };
    head + &below_100(r, standalone)
}

/// Deutsche Grundzahl als ein Wort, 0 bis 999 999 („tausendzweihundertneunundvierzig“); größere bleiben Ziffern.
pub fn de_cardinal(n: u64) -> String {
    match n {
        0 => "null".into(),
        1..=999 => below_1000(n, true),
        1000..=999_999 => {
            let (t, r) = (n / 1000, n % 1000);
            let head = if t == 1 { "tausend".to_string() } else { below_1000(t, false) + "tausend" };
            head + &below_1000(r, true)
        }
        _ => n.to_string(),
    }
}

/// Ordnungszahl im Dativ wie nach „am“ („dreiundzwanzigsten“, „dritten“); andere Endungen kosten nur wenige Zeichen.
pub fn de_ordinal(n: u64) -> String {
    match n {
        1 => "ersten".into(),
        3 => "dritten".into(),
        7 => "siebten".into(),
        8 => "achten".into(),
        2..=19 => de_cardinal(n) + "ten",
        _ if n >= 100 && (1..20).contains(&(n % 100)) => de_cardinal(n - n % 100) + &de_ordinal(n % 100),
        _ => de_cardinal(n) + "sten",
    }
}

#[derive(Debug, PartialEq)]
pub enum Tok {
    W(String),
    N(String),
    Dot,
    Colon,
    Comma,
    Gap,
}

pub fn tokens(s: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let flush = |cur: &mut String, out: &mut Vec<Tok>| {
        if cur.is_empty() {
            return;
        }
        let t = std::mem::take(cur);
        out.push(if t.chars().all(|c| c.is_ascii_digit()) { Tok::N(t) } else { Tok::W(t) });
    };
    for c in s.to_lowercase().chars() {
        let same_kind = cur.chars().next().is_none_or(|p| p.is_ascii_digit() == c.is_ascii_digit());
        if c.is_alphanumeric() {
            if !same_kind {
                flush(&mut cur, &mut out);
            }
            cur.push(c);
            continue;
        }
        flush(&mut cur, &mut out);
        out.push(match c {
            '.' => Tok::Dot,
            ':' => Tok::Colon,
            ',' => Tok::Comma,
            // Symbols the local stage writes for spoken words (`24,90 €`, `50 %`)
            '€' => Tok::W("euro".into()),
            '%' => Tok::W("prozent".into()),
            _ => Tok::Gap,
        });
    }
    flush(&mut cur, &mut out);
    out
}

/// Normalisierte Wörter: klein, ohne Satzzeichen, ohne Füllwörter, Ziffern als Zahlwörter. Erkennt „14.30 Uhr“ /
/// „14:30 Uhr“ (→ „vierzehn uhr dreißig“), the local stage's time without `Uhr` („14:30“, decision D2 of
/// `PLAN-german-commands.md`), `€` and `%` as words, an amount with cents as spoken („24,90 €“ → „vierundzwanzig euro
/// neunzig“), Tausenderpunkte („1.249“) und Ordnungszahlen vor Monatsnamen („23. Oktober“); jede andere Ziffernfolge
/// ist eine eigene Grundzahl („1,2,3“ → „eins zwei drei“).
pub fn words(s: &str) -> Vec<String> {
    let t = tokens(s);
    let next_word = |mut j: usize| -> Option<&str> {
        while j < t.len() {
            match &t[j] {
                Tok::W(w) => return Some(w),
                Tok::Gap | Tok::Dot | Tok::Comma => j += 1,
                _ => return None,
            }
        }
        None
    };
    let num = |s: &str| -> String { s.parse::<u64>().map(de_cardinal).unwrap_or_else(|_| s.to_string()) };
    let mut out = Vec::new();
    let mut i = 0;
    while i < t.len() {
        match &t[i] {
            Tok::W(w) => {
                if !FILLERS.contains(&w.as_str()) {
                    out.push(w.clone());
                }
                i += 1;
            }
            Tok::N(a) => {
                // Uhrzeit: H.MM / H:MM vor „Uhr“, H:MM also without it (the local stage drops „Uhr“, D2)
                if let (Some(sep @ (Tok::Dot | Tok::Colon)), Some(Tok::N(m))) = (t.get(i + 1), t.get(i + 2)) {
                    let uhr = next_word(i + 3) == Some("uhr");
                    if a.len() <= 2 && m.len() == 2 && !uhr && *sep == Tok::Colon {
                        out.push(num(a));
                        out.push("uhr".into());
                        if m != "00" {
                            out.push(num(m));
                        }
                        i += 3;
                        continue;
                    }
                    if a.len() <= 2 && m.len() == 2 && uhr {
                        out.push(num(a));
                        out.push("uhr".into());
                        if m != "00" {
                            out.push(num(m));
                        }
                        i += 3;
                        while !matches!(t.get(i), Some(Tok::W(_)) | None) {
                            i += 1;
                        }
                        i += 1; // „uhr“
                        continue;
                    }
                }
                // Tausenderpunkte: 1.249, 12.000.000
                let mut j = i;
                let mut digits = a.clone();
                while a.len() <= 3 && matches!(t.get(j + 1), Some(Tok::Dot)) {
                    match t.get(j + 2) {
                        Some(Tok::N(g)) if g.len() == 3 => {
                            digits.push_str(g);
                            j += 2;
                        }
                        _ => break,
                    }
                }
                // Betrag mit Cent: „24,90 €“, „1.200,50 Euro“ → „… euro fünfzig“, as spoken
                if let (Some(Tok::Comma), Some(Tok::N(c))) = (t.get(j + 1), t.get(j + 2)) {
                    if c.len() == 2 && next_word(j + 3) == Some("euro") {
                        out.push(num(&digits));
                        out.push("euro".into());
                        if c != "00" {
                            out.push(num(c));
                        }
                        i = j + 3;
                        while !matches!(t.get(i), Some(Tok::W(_)) | None) {
                            i += 1;
                        }
                        i += 1; // „euro“
                        continue;
                    }
                }
                if j > i {
                    out.push(num(&digits));
                    i = j + 1;
                    continue;
                }
                // Ordnungszahl vor einem Monatsnamen: „23. Oktober“
                if matches!(t.get(i + 1), Some(Tok::Dot)) && next_word(i + 2).is_some_and(|w| MONTHS.contains(&w)) {
                    out.push(a.parse::<u64>().map(de_ordinal).unwrap_or_else(|_| a.clone()));
                    i += 2;
                    continue;
                }
                out.push(num(a));
                i += 1;
            }
            _ => i += 1,
        }
    }
    out
}

/// The parts a German cardinal is written from; a word is a cardinal when it splits into these without a rest.
const CARDINAL_PARTS: [&str; 39] = [
    "null",
    "eins",
    "ein",
    "zwei",
    "zwo",
    "drei",
    "vier",
    "fünf",
    "sechs",
    "sech",
    "sieben",
    "acht",
    "neun",
    "zehn",
    "elf",
    "zwölf",
    "dreizehn",
    "vierzehn",
    "fünfzehn",
    "sechzehn",
    "siebzehn",
    "achtzehn",
    "neunzehn",
    "zwanzig",
    "dreißig",
    "dreissig",
    "vierzig",
    "fünfzig",
    "sechzig",
    "siebzig",
    "achtzig",
    "neunzig",
    "hundert",
    "tausend",
    "und",
    "million",
    "millionen",
    "milliarde",
    "milliarden",
];
const ORDINAL_ENDINGS: [&str; 5] = ["e", "en", "er", "es", "em"];

/// Edits a word may need before it stops being a number: none up to 5 characters, then one more per 8 characters.
fn spelling_budget(len: usize) -> usize {
    if len <= 5 {
        0
    } else {
        len / 8 + 1
    }
}

/// The edits it takes to read `w` as a cardinal of one word, written the German way (`dreiundzwanzig`, `tausendzweihundert`,
/// `einhundert`, also the ASCII form `dreissig`), or `None` when it is none. A cardinal is allowed to be close: the number words a
/// recognizer garbles (`zweundzwanzig`, `tausendweihundert`, `zweitausendsechundzwanzig`) are numbers, not long words against the
/// mask (the plain CER charges one letter for them). A part of four letters or more may be one edit off, up to [`spelling_budget`]
/// edits in all, but only next to at least one part that is spelled right: `lieben`,
/// `wundert` and `siegen` are one edit from `sieben` and `hundert` and stay words. The bare article forms (`ein`, `eine`,
/// `einen` …) are no numbers, `eins` is; a lone `und` is none.
fn cardinal_cost(w: &str) -> Option<usize> {
    const FAR: usize = usize::MAX / 2;
    let c: Vec<char> = w.chars().collect();
    let n = c.len();
    // `cost[i][exact]`: the fewest edits to read `c[..i]` as number parts, `exact` once a part other than `und` and `ein` is spelled right
    let mut cost = vec![[FAR; 2]; n + 1];
    cost[0][0] = 0;
    for i in 0..n {
        for exact in 0..2 {
            let here = cost[i][exact];
            if here >= FAR {
                continue;
            }
            for part in CARDINAL_PARTS {
                let p: Vec<char> = part.chars().collect();
                let lens: &[usize] = if p.len() >= 4 { &[p.len() - 1, p.len(), p.len() + 1] } else { &[p.len()] };
                for &len in lens {
                    let j = i + len;
                    // `und` joins two parts and never opens or closes a word
                    if j > n || (part == "und" && (i == 0 || j == n)) {
                        continue;
                    }
                    let edits = levenshtein(&c[i..j], &p);
                    if edits > usize::from(p.len() >= 4) {
                        continue;
                    }
                    let spelled_right = usize::from(edits == 0 && part != "und" && part != "ein");
                    let to = &mut cost[j][exact | spelled_right];
                    *to = (*to).min(here + edits);
                }
            }
        }
    }
    Some(cost[n][1]).filter(|&e| e <= spelling_budget(n))
}

/// An ordinal (`dritten`, `dreiundzwanzigste`, `hundertsten`): a cardinal stem plus `t` (2 to 19) or `st` (20 and up: tens,
/// hundreds, thousands) and an ending; the edits as in [`cardinal_cost`]. Not `dreisten`, not `einte`.
fn ordinal_cost(w: &str) -> Option<usize> {
    ORDINAL_ENDINGS
        .iter()
        .filter_map(|e| w.strip_suffix(e))
        .filter_map(|stem| {
            if matches!(stem, "erst" | "dritt" | "siebt" | "acht") {
                return Some(0);
            }
            let big = |c: &str| ["zig", "ßig", "ssig", "hundert", "tausend", "million", "milliarde"].iter().any(|e| c.ends_with(e));
            let by_st = stem.strip_suffix("st").filter(|c| big(c)).and_then(cardinal_cost);
            let by_t = stem.strip_suffix('t').filter(|&c| c != "ein").and_then(cardinal_cost);
            by_st.into_iter().chain(by_t).min()
        })
        .min()
}

/// The edits it takes to read a word of the normalised text as a number (digits left over after `words`, a cardinal or an
/// ordinal), or `None` when it is a word. Zero for a number spelled right.
fn number_cost(w: &str) -> Option<usize> {
    if w.chars().all(|c| c.is_ascii_digit()) {
        return Some(0);
    }
    cardinal_cost(w).into_iter().chain(ordinal_cost(w)).min()
}

/// A word of the normalised text that is a number.
fn is_number_word(w: &str) -> bool {
    number_cost(w).is_some()
}

/// The words of `s` that [`words_blind`] masks only because they are close to a number, not spelled like one (for the sensitivity
/// of the measurement: on a correctly spelled reference there must be none).
pub fn words_masked_by_spelling(s: &str) -> Vec<String> {
    words(s).into_iter().filter(|w| number_cost(w).is_some_and(|e| e > 0)).collect()
}

/// The mask that stands for every number expression in [`words_blind`].
pub const NUMBER_MASK: &str = "#";

/// Like [`words`], but a number expression is one mask word, whatever it looks like: digits, number words, a phone number
/// grouped in a different way, a year as `zwanzig zwanzig` or `2020`, `und` and `Komma` between numbers, `eine Million`.
/// Currency words are left alone (`# euro #`), only `euro und # cent` is read as `euro #` because `24,90 €` has neither
/// `und` nor `cent`. What a number is spelled like is measured by the number items of the sets, not by this normalisation.
pub fn words_blind(s: &str) -> Vec<String> {
    let w = words(s);
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < w.len() {
        // `eine Million`: the article belongs to the number
        let opens = is_number_word(&w[i]) || (matches!(w[i].as_str(), "ein" | "eine") && w.get(i + 1).is_some_and(|n| n.starts_with("milli")));
        if !opens {
            out.push(w[i].clone());
            i += 1;
            continue;
        }
        // one run: numbers, with `und` or `komma` between two of them
        let mut j = i + 1;
        loop {
            match w.get(j).map(String::as_str) {
                Some(x) if is_number_word(x) => j += 1,
                Some("und" | "komma") if w.get(j + 1).is_some_and(|n| is_number_word(n)) => j += 2,
                _ => break,
            }
        }
        // amounts: `euro und fünfzig cent` is `euro #`, a `cent` after a number is part of it
        if matches!(w.get(j).map(String::as_str), Some("cent" | "cents" | "rappen")) {
            j += 1;
        }
        if out.len() >= 2 && out[out.len() - 1] == "und" && matches!(out[out.len() - 2].as_str(), "euro" | "franken") {
            out.pop();
        }
        out.push(NUMBER_MASK.into());
        i = j;
    }
    out
}

/// [`char_errors`] after [`words_blind`]: errors in everything that is not a number, the number items measure the numbers.
pub fn char_errors_blind(reference: &str, hypothesis: &str) -> (usize, usize) {
    let r: Vec<char> = words_blind(reference).concat().chars().collect();
    let h: Vec<char> = words_blind(hypothesis).concat().chars().collect();
    (levenshtein(&r, &h), r.len())
}

pub fn levenshtein(a: &[char], b: &[char]) -> usize {
    let mut d: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = d[0];
        d[0] = i;
        for j in 1..=b.len() {
            let cur = d[j];
            d[j] = (prev + usize::from(a[i - 1] != b[j - 1])).min(d[j] + 1).min(d[j - 1] + 1);
            prev = cur;
        }
    }
    d[b.len()]
}

/// (Distanz, Länge der Referenz) über die normalisierten Zeichen ohne Leerraum.
pub fn char_errors(reference: &str, hypothesis: &str) -> (usize, usize) {
    let r: Vec<char> = words(reference).concat().chars().collect();
    let h: Vec<char> = words(hypothesis).concat().chars().collect();
    (levenshtein(&r, &h), r.len())
}

/// Gerüst eines Textes: nur Satzzeichen und Zeilenumbrüche, in Reihenfolge.
pub fn marks(text: &str) -> String {
    text.chars().filter(|c| matches!(c, ',' | '.' | ';' | ':' | '?' | '!' | '\n')).collect()
}

/// The first word of the reference (after [`words`]) is the first word of the text: nothing was lost at the start.
/// A misheard first word is no loss and counts as a difference too, so the check is as strict as bar B4 says.
pub fn start_ok(reference: &str, text: &str) -> bool {
    let (r, h) = (words(reference), words(text));
    !r.is_empty() && r.first() == h.first()
}
