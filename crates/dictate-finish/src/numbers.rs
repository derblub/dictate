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

//! German numbers, dates, times, amounts and phone numbers (`PLAN-german-commands.md`, section 4.3; decisions D2 and
//! D3).
//!
//! Runs on the raw text right before the command pass, in German dictation and in `auto`, so that the command pass sees
//! the formatted numbers (rules 4 and 7 of section 5.1 read them). Every character this stage writes carries
//! [`KEEP`], so a profile with `punctuation = "strip"` keeps `2.`, `1.200,50` and `8:15`. Digits the recognizer wrote
//! are never turned into words; a mixed form such as `19 Euro neunundneunzig` is one amount.
//!
//! What it writes (DE and AT; CH where it differs):
//! - Cardinals from 13 become digits (`fünfundvierzig` → `45`); 0 to 12 stay words in running text (D2). A thousands
//!   separator from five digits on (`18.000`, CH `18'000`), never for four (`2500`, years such as `2028`).
//! - Decimal comma, rule 2 of `Komma`: `sieben Komma zwei` → `7,2` (also in CH). The unit word after it stays.
//! - Amounts, always grouped: `vierundzwanzig Euro neunzig` → `24,90 €`, `1.250 €`; `Franken` → `1.200,50 CHF`.
//!   CH: `CHF 2'400.50`, and `EUR 24.90` for euro.
//! - Percent with a space: `fünfzig Prozent` → `50 %`, and the recognizer's `50%` → `50 %`.
//! - Time: `acht Uhr fünfzehn` → `8:15` without `Uhr` (D2), a full hour `14 Uhr`, `8 Uhr` (a time overrides the rule
//!   for small numbers). The recognizer's `8.15 Uhr` and `8:15 Uhr` become `8:15`. CH: `8.15 Uhr`. Colloquial times
//!   (`halb neun`, `viertel nach acht`) stay words.
//! - Ordinal before a month: `am zweiten Jänner` → `am 2. Jänner`. Month names (`Jänner`, `Feber`) are never changed.
//! - Rule 2 of `Punkt`: between two numbers, the right one not followed by `Uhr` → `2.1`, `192.168.0.1`.
//! - `Strich` between two numbers → `2028-05`.
//! - Spoken digit strings (`null sechs fünf null …`): one digit string, with one space after a mobile prefix of the
//!   region when the length fits its numbering plan (D3: `0664 1234567`); groups spoken after the prefix stay groups
//!   (`0664 12 34 56`). A string is at least two digits starting with `null` (not only zeros), or at least five digits
//!   that are not counting up or down, or four after a word such as `PIN` or `Nummer`. `null acht fünfzehn` → `08/15`.
//!
//! Recognizer forms (block G6): a digit string goes on across the recognizer's pause commas once the digits before the
//! first comma are one (`null eins, sieben, zwei` → `0172`), and so do the groups of a phone number; a pause comma beside
//! a spoken `Komma` between two numbers does not stop the decimal comma; a currency glued to its cents after a number
//! (`Frankenfünfzig`) is read as two words; a recognizer digit token right after another one is part of a digit
//! sequence and no amount (`066 412 3456 Euro`); a lone `ein` between two spoken digits is the digit 1 (`null ein sieben …`,
//! G7 part 3), never before a noun or at the end of a string. In Switzerland the recognizer's thousands groups take the apostrophe
//! (`25.000` → `25'000`, decision of 19.12.2026), never in a decimal, date, time, version, IP address or phone number.
//!
//! [`mode`] decides whether the stage runs and how much of it: in `auto` only spoken German number words change.

use crate::lang::{Language, Region};
use crate::rules::{Rule, Rules};
use crate::KEEP;
use std::borrow::Cow;

/// Lowercase with `ß` as `ss` (Swiss spelling and `dreißig`/`dreissig` read the same).
fn fold(w: &str) -> Cow<'_, str> {
    if !w.chars().any(|c| c.is_uppercase() || c == 'ß') {
        return Cow::Borrowed(w);
    }
    Cow::Owned(w.to_lowercase().replace('ß', "ss"))
}

/// 1 to 19 as a whole word or a word part. `eins` only where the number ends (`hunderteins`), `ein` only before
/// another part (`einundzwanzig`, `eintausend`).
fn small(s: &str, standalone: bool) -> Option<u64> {
    Some(match s {
        "eins" if standalone => 1,
        "ein" if !standalone => 1,
        "zwei" | "zwo" => 2,
        "drei" => 3,
        "vier" => 4,
        "fünf" => 5,
        "sechs" => 6,
        "sieben" => 7,
        "acht" => 8,
        "neun" => 9,
        "zehn" => 10,
        "elf" => 11,
        "zwölf" => 12,
        "dreizehn" => 13,
        "vierzehn" => 14,
        "fünfzehn" => 15,
        "sechzehn" => 16,
        "siebzehn" => 17,
        "achtzehn" => 18,
        "neunzehn" => 19,
        _ => return None,
    })
}

fn tens(s: &str) -> Option<u64> {
    Some(match s {
        "zwanzig" => 20,
        "dreissig" => 30,
        "vierzig" => 40,
        "fünfzig" => 50,
        "sechzig" => 60,
        "siebzig" => 70,
        "achtzig" => 80,
        "neunzig" => 90,
        _ => return None,
    })
}

/// 1 to 99.
fn below_100(s: &str, standalone: bool) -> Option<u64> {
    if let Some(v) = small(s, standalone).or_else(|| tens(s)) {
        return Some(v);
    }
    let (unit, ten) = s.split_once("und")?;
    let unit = small(unit, false).filter(|v| *v <= 9)?;
    Some(unit + tens(ten)?)
}

/// 1 to 9,999 written with `hundert`; the hundreds may be 1 to 99 (`neunzehnhundert` in years).
fn below_1000(s: &str, standalone: bool) -> Option<u64> {
    let Some((h, rest)) = s.split_once("hundert") else { return below_100(s, standalone) };
    let h = if h.is_empty() { 1 } else { below_100(h, false)? };
    let rest = rest.strip_prefix("und").unwrap_or(rest);
    let rest = if rest.is_empty() { 0 } else { below_100(rest, standalone)? };
    Some(h * 100 + rest)
}

/// A German cardinal written as one word, 0 to 999,999 (`null`, `tausendzweihundertneunundvierzig`,
/// `neunzehnhundertneunundneunzig`). Case and `ß`/`ss` do not matter; `ein` alone is the article, not a number.
pub fn cardinal(word: &str) -> Option<u64> {
    let s = fold(word);
    let s = s.as_ref();
    if s == "null" {
        return Some(0);
    }
    let Some((t, rest)) = s.split_once("tausend") else { return below_1000(s, true) };
    let t = if t.is_empty() { 1 } else { below_1000(t, false).filter(|t| *t < 1000)? };
    let rest = rest.strip_prefix("und").unwrap_or(rest);
    let rest = if rest.is_empty() { 0 } else { below_1000(rest, true).filter(|r| *r < 1000)? };
    Some(t * 1000 + rest)
}

/// A German ordinal with an adjective ending (`zweiten`, `dritte`, `einundzwanzigster`, `hundertsten`).
pub fn ordinal(word: &str) -> Option<u64> {
    let s = fold(word);
    let stem = ["en", "er", "em", "es", "e"].iter().find_map(|e| s.strip_suffix(e))?;
    match stem {
        "erst" => return Some(1),
        "dritt" => return Some(3),
        "siebt" | "siebent" => return Some(7),
        "acht" => return Some(8),
        _ => {}
    }
    if let Some(v) = stem.strip_suffix("st").and_then(cardinal).filter(|v| *v >= 20) {
        return Some(v);
    }
    stem.strip_suffix('t').and_then(cardinal).filter(|v| (2..20).contains(v) && ![3, 7, 8].contains(v))
}

/// One spoken digit 0–9 (`null`, `eins`, `zwo`, …).
fn digit_word(norm: &str) -> Option<char> {
    let v = if norm == "null" { 0 } else { small(norm, true).filter(|v| *v <= 9)? };
    char::from_digit(v as u32, 10)
}

/// A token of the command pass is a number: digits (also produced by this stage) or a cardinal word.
pub(crate) fn is_number(norm: &str) -> bool {
    norm.starts_with(|c: char| c.is_ascii_digit()) || cardinal(norm).is_some()
}

/// Words before a bare `hundert` or `tausend` that make it vague („ein paar tausend“).
pub(crate) const QUANTIFIERS: &[&str] = &["paar", "einige", "mehrere", "viele", "wenige", "etliche", "einigen", "mehreren", "vielen", "etlichen"];

const MONTHS: &[&str] =
    &["januar", "jänner", "februar", "feber", "märz", "april", "mai", "juni", "juli", "august", "september", "oktober", "november", "dezember"];

/// Mobile prefixes of one numbering plan and the length of a whole number with them, the leading `0` included (D3).
struct Mobile {
    prefixes: &'static [&'static str],
    min: usize,
    max: usize,
}

/// Germany. Sources: Bundesnetzagentur, numbering overview: (0)15, (0)16 and (0)17 are numbers for mobile services,
/// so in Germany a mobile prefix cannot be a landline; „Länge der Rufnummernblöcke (Mobile Dienste)“: numbers in (0)15
/// have eleven digits without the `0`. (0)16 and (0)17 are not in that list; numbers in use have ten or eleven.
const MOBILE_DE: &[Mobile] = &[
    Mobile { prefixes: &["0151", "0152", "0155", "0157", "0159"], min: 12, max: 12 },
    Mobile { prefixes: &["0160", "0162", "0163", "0170", "0171", "0172", "0173", "0174", "0175", "0176", "0177", "0178", "0179"], min: 11, max: 12 },
];
/// Austria. Source: KEM-V 2009 § 61 (1): „Mobile Rufnummern bestehen aus einer dreistelligen Bereichskennzahl und
/// einer sieben- bis neunstelligen Teilnehmernummer“, in the ranges 650–653, 655, 657, 659–661 and 663–699; that is 11
/// to 13 digits. Ten digits (a six-digit subscriber number) are an assumption, not in § 61: the ranges hold no landline,
/// so grouping a shorter number cannot show a wrong area code.
const MOBILE_AT: &[Mobile] =
    &[Mobile { prefixes: &["0650", "0660", "0661", "0664", "0670", "0676", "0677", "0678", "0680", "0681", "0688", "0699"], min: 10, max: 13 }];
/// Switzerland. Source: BAKOM, SR 784.101.113/2.2, section 5.5.3 (mobile numbers `0yz abc xxxx`, yz = 68, 69, 72, 73,
/// 75 to 79).
const MOBILE_CH: &[Mobile] = &[Mobile { prefixes: &["068", "069", "072", "073", "075", "076", "077", "078", "079"], min: 10, max: 10 }];

/// The mobile prefixes of a region. Each region groups only its own: a German mobile prefix is also the start of
/// Vienna numbers (`01 71…`), and every Austrian one the start of a German area code (`06502`, `0661` Fulda, `069`
/// Frankfurt), with lengths that overlap. A wrong grouping would show a wrong area code, so they stay one digit
/// string.
fn mobile(region: Region) -> &'static [Mobile] {
    match region {
        Region::De => MOBILE_DE,
        Region::At => MOBILE_AT,
        Region::Ch => MOBILE_CH,
    }
}

/// The prefix of `d` in `lists` whose length rule `d` meets.
fn mobile_prefix(d: &str, lists: &[Mobile]) -> Option<&'static str> {
    lists.iter().find_map(|m| m.prefixes.iter().find(|p| d.starts_with(**p) && (m.min..=m.max).contains(&d.len())).copied())
}

/// The mobile lists of every region. Pair collection (`phone`) looks at all of them: a number spoken in pairs stays one
/// digit string whatever the region (an Austrian number in Germany, which the service fills until the region option
/// exists), and a prefix of one region is the start of landline numbers in another (`01 71…` Vienna, `0661` Fulda,
/// `069` Frankfurt, `07242` Wels), so the collection has to defend itself against a count after the number instead
/// (`phone`, review of PR #81 R1 and PR #84 S6).
const ALL_MOBILE: [&[Mobile]; 3] = [MOBILE_DE, MOBILE_AT, MOBILE_CH];

/// The shortest valid length for a number starting with a mobile prefix of any region, if it starts with one.
fn known_prefix_min(d: &str) -> Option<usize> {
    ALL_MOBILE.iter().flat_map(|l| l.iter()).filter(|m| m.prefixes.iter().any(|p| d.starts_with(p))).map(|m| m.min).min()
}

/// `d` starts with a mobile prefix of some region and has a length that region's numbering plan allows (too short and
/// too long both fail: `06912345620` is no CH mobile number).
fn known_number(d: &str) -> bool {
    ALL_MOBILE.iter().flat_map(|l| l.iter()).any(|m| m.prefixes.iter().any(|p| d.starts_with(p)) && (m.min..=m.max).contains(&d.len()))
}

/// Words that announce a code or number; after them four spoken digits are a digit string (`PIN vier sieben eins zwei`).
fn cue(norm: &str) -> bool {
    norm.ends_with("nummer") || matches!(norm, "pin" | "puk" | "tan" | "code" | "durchwahl" | "telefon" | "handy" | "nr")
}

/// Words before a version or section number (`Version 2.100`, `Kapitel 1.200`): the recognizer's digits after them keep
/// their points in Switzerland.
fn version_cue(norm: &str) -> bool {
    matches!(norm, "version" | "v" | "release" | "build" | "update" | "kapitel" | "abschnitt" | "ziffer" | "artikel" | "art" | "paragraf" | "paragraph")
}

/// `s` is a non-empty run of ASCII digits.
fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The marks around a recognizer number are those of running text (brackets, quotes, sentence marks), so it is no part
/// of a path, a URL or code (`/25.000/`, `` `25.000` ``).
fn prose_edges(lead: &str, trail: &str) -> bool {
    lead.chars().all(|c| "([„“\"«‚‹".contains(c)) && trail.chars().all(|c| ".,;:!?)]“”\"»‘’›…".contains(c))
}

/// Four groups of at most three digits, each 0 to 255 without a leading zero: an IPv4 address (`192.168.100.200`), not
/// thousands groups (`1.250.000.000` has the leading zeros of a number).
fn ipv4_like(core: &str) -> bool {
    let groups: Vec<&str> = core.split('.').collect();
    groups.len() == 4
        && groups.iter().all(|g| all_digits(g) && g.len() <= 3 && (g.len() == 1 || !g.starts_with('0')) && g.parse::<u16>().is_ok_and(|v| v <= 255))
}

/// The byte length of a currency word glued to the cents after it (`Frankenfünfzig.` → 7), when the rest is a number
/// word of 1 to 99.
fn glued_currency(tok: &str) -> Option<usize> {
    let n = ["franken", "euro"].iter().find(|c| tok.get(..c.len()).is_some_and(|p| p.eq_ignore_ascii_case(c)))?.len();
    let rest = Word::new(&tok[n..]);
    (rest.lead.is_empty() && rest.card.is_some_and(|v| (1..=99).contains(&v))).then_some(n)
}

/// How much of the number stage runs (S8). This and the voice-commands switch in `lib.rs` are the only places that
/// decide whether numbers are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// German dictation: spoken numbers, and the recognizer's digits, `50%` and `8.15 Uhr` are tidied
    Full,
    /// `auto`: only spoken German number words change; the recognizer's digits, `%` and times stay as they are, so
    /// English text keeps `1200 Euro` and `50%`
    Spoken,
}

/// Whether the number stage runs for a dictation language, and how much of it.
pub fn mode(language: Language) -> Option<Mode> {
    match language {
        Language::German => Some(Mode::Full),
        Language::Both => Some(Mode::Spoken),
        Language::English => None,
    }
}

/// One word of the raw text: leading marks, core, trailing marks.
struct Word<'a> {
    raw: &'a str,
    lead: &'a str,
    core: &'a str,
    trail: &'a str,
    /// Core, lowercase, `ß` as `ss`
    norm: String,
    /// Value as a one-word cardinal
    card: Option<u64>,
    /// Value as an ordinal (`zweiten`)
    ord: Option<u64>,
}

impl<'a> Word<'a> {
    fn new(raw: &'a str) -> Word<'a> {
        let start = raw.find(|c: char| c.is_alphanumeric()).unwrap_or(raw.len());
        let end = raw.rfind(|c: char| c.is_alphanumeric()).map(|i| i + raw[i..].chars().next().map_or(1, char::len_utf8)).unwrap_or(start);
        let core = &raw[start..end.max(start)];
        let norm = fold(core).into_owned();
        let card = cardinal(&norm);
        let ord = if card.is_none() { ordinal(&norm) } else { None };
        Word { raw, lead: &raw[..start], core, trail: &raw[end.max(start)..], norm, card, ord }
    }
}

/// A number read from one or more words.
#[derive(Debug, Clone)]
enum Num {
    /// Digits without separators. `spoken`: from number words; `run`: a spoken digit string (`null fünf` → `05`)
    Int { digits: String, spoken: bool, run: bool },
    /// Decimal number: integer digits and fraction digits
    Dec { int: String, frac: String },
}

/// A piece of the output: produced (gets [`KEEP`] on every character) or a word of the input passed through.
enum Piece<'a> {
    Made(String),
    Orig(&'a str),
}

/// A recognised expression: words `start..end`, written as `pieces`; `trail` replaces the last word's trailing marks.
struct Expr<'a> {
    end: usize,
    pieces: Vec<Piece<'a>>,
    trail: &'a str,
}

struct Parser<'w, 'a> {
    w: &'w [Word<'a>],
    region: Region,
    mode: Mode,
    rules: Rules<'w>,
    /// The text has no capital letter, so a noun cannot be told by its case
    all_lower: bool,
}

/// Separator of thousands (D2).
fn separator(region: Region) -> char {
    if region == Region::Ch {
        '\''
    } else {
        '.'
    }
}

fn group(digits: &str, sep: char) -> String {
    let n = digits.len();
    let mut s = String::with_capacity(n + n / 3);
    for (k, c) in digits.chars().enumerate() {
        if k > 0 && (n - k).is_multiple_of(3) {
            s.push(sep);
        }
        s.push(c);
    }
    s
}

/// A number in running text: grouped from five digits on.
fn plain(digits: &str, region: Region) -> String {
    if digits.len() >= 5 {
        group(digits, separator(region))
    } else {
        digits.to_string()
    }
}

/// Digits of a recognizer token: `24`, `1.200`, `18'000`, or a decimal `24,90`.
fn digits_token(core: &str) -> Option<Num> {
    if core.is_empty() || !core.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    if core.chars().all(|c| c.is_ascii_digit()) {
        return Some(Num::Int { digits: core.to_string(), spoken: false, run: false });
    }
    if let Some((int, frac)) = core.split_once(',') {
        let Some(Num::Int { digits, .. }) = digits_token(int) else { return None };
        if frac.is_empty() || !frac.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        return Some(Num::Dec { int: digits, frac: frac.to_string() });
    }
    // Thousands groups: 1–3 digits, then groups of exactly three
    let mut groups = core.split(['.', '\'']);
    let first = groups.next()?;
    let rest: Vec<&str> = groups.collect();
    let ok = (1..=3).contains(&first.len()) && !rest.is_empty() && rest.iter().all(|g| g.len() == 3);
    let digits: String = core.chars().filter(char::is_ascii_digit).collect();
    (ok && digits.len() == core.chars().filter(|c| !matches!(c, '.' | '\'')).count()).then_some(Num::Int { digits, spoken: false, run: false })
}

/// Value of digits that fit a small range (hours, minutes, cents, days).
fn value(digits: &str) -> Option<u64> {
    (digits.len() <= 6).then(|| digits.parse().ok()).flatten()
}

impl<'w, 'a> Parser<'w, 'a> {
    /// Word `k` exists and can continue an expression: no mark between it and the word before.
    fn joinable(&self, k: usize) -> bool {
        k > 0 && k < self.w.len() && self.w[k - 1].trail.is_empty() && self.w[k].lead.is_empty()
    }

    /// Word `k` exists and follows the word before after exactly one recognizer comma (`eins, zwei`): a pause.
    fn after_pause_comma(&self, k: usize) -> bool {
        k > 0 && k < self.w.len() && self.w[k - 1].trail == "," && self.w[k].lead.is_empty()
    }

    /// Word `k` continues a digit string or the groups of a phone number: joined, or after a pause comma (G6) unless it
    /// starts a new number ([`Parser::comma_piece`]) or the comma series is a list. `list` holds the answer of
    /// [`Parser::comma_list`] for the series once it was asked, so a long series is walked once.
    fn continues_digits(&self, k: usize, list: &mut Option<bool>) -> bool {
        self.joinable(k) || (self.comma_piece(k) && !*list.get_or_insert_with(|| self.comma_list(k)))
    }

    /// Word `k` follows a pause comma and may continue the number before it (G6, rule `DigitCommas`). Review of PR #95,
    /// S3: a zero-led group (`null` joined to another digit, `null zwei`) starts a new number (`null eins, null zwei, null
    /// drei` is a list); a lone `null` between commas is a digit of the string.
    fn comma_piece(&self, k: usize) -> bool {
        let zero_led = |k: usize| self.w[k].norm == "null" && self.joinable(k + 1) && digit_word(&self.w[k + 1].norm).is_some();
        self.rules.on(Rule::DigitCommas) && self.after_pause_comma(k) && !zero_led(k)
    }

    /// The comma series of numbers that goes on at word `k` ends in `und` or `oder` and a number: a list (`null eins, zwei,
    /// drei und vier`, review of PR #95, S3), never bridged. Walks the series once.
    fn comma_list(&self, k: usize) -> bool {
        let mut e = k;
        while e < self.w.len() && self.w[e].card.is_some() && (e == k || self.joinable(e) || self.after_pause_comma(e)) {
            e += 1;
        }
        e < self.w.len() && matches!(self.w[e].norm.as_str(), "und" | "oder") && self.joinable(e) && self.joinable(e + 1) && self.w[e + 1].card.is_some()
    }

    /// Word `k` is a recognizer digit token (`412`) right after another one (`066`), with nothing but a space between.
    fn digit_token_before(&self, k: usize) -> bool {
        k > 0 && self.joinable(k) && all_digits(self.w[k - 1].core)
    }

    /// A spoken `Komma` at `k` between two numbers, also with the recognizer's pause comma before it (`sieben, Komma`).
    fn komma_at(&self, k: usize) -> bool {
        self.is(k, "komma") || (self.rules.on(Rule::CommaBeforeKomma) && self.after_pause_comma(k) && self.w.get(k).is_some_and(|w| w.norm == "komma"))
    }

    /// The right side of a decimal `Komma` at `k - 1`, also after the recognizer's pause comma behind it (`Komma, zwei`).
    fn fraction(&self, k: usize) -> Option<(usize, String)> {
        if self.rules.on(Rule::CommaBeforeKomma) && self.after_pause_comma(k) {
            return self.part_at(k);
        }
        self.part(k)
    }

    /// Word `k` is a number word of 10 to 999 (a group of a phone number spoken in pairs), not a digit.
    fn card_group(&self, k: usize) -> bool {
        digit_word(&self.w[k].norm).is_none() && self.w[k].card.is_some_and(|v| (10..=999).contains(&v))
    }

    /// Word `k` is a noun that follows a number: it continues the expression, is capitalised (any word in lowercase-only
    /// text) and is no number itself.
    fn count_noun(&self, k: usize) -> bool {
        self.noun(k) && self.w[k].card.is_none() && digit_word(&self.w[k].norm).is_none()
    }

    fn is(&self, k: usize, norm: &str) -> bool {
        self.joinable(k) && self.w[k].norm == norm
    }

    /// Word `k` continues the expression and is capitalised: the recognizer writes nouns so, and a small number
    /// before one is a count („zwei Leute“), not minutes or cents.
    fn noun(&self, k: usize) -> bool {
        self.joinable(k) && (self.all_lower || self.w[k].core.starts_with(char::is_uppercase))
    }

    /// A run of spoken digits at `i` is a digit string: two or more starting with `null` and not only zeros, or five
    /// or more that are not counting up or down (`eins zwei drei vier fünf`), or four after a word such as `PIN`.
    fn digit_string(&self, i: usize, d: &str) -> bool {
        let b = d.as_bytes();
        if b.iter().all(|c| *c == b'0') {
            return false;
        }
        if b.len() >= 2 && b[0] == b'0' {
            return true;
        }
        let counting = b.windows(2).all(|p| p[1] == p[0] + 1) || b.windows(2).all(|p| p[0] == p[1] + 1);
        let cued = (i.saturating_sub(2)..i).any(|j| cue(&self.w[j].norm));
        !counting && (b.len() >= 5 || (b.len() == 4 && cued))
    }

    /// `ein` as the number 1 before `Uhr`, a currency, `Prozent` or a decimal comma („ein Uhr dreißig“, „ein Euro
    /// fünfzig“, „ein Komma fünf“), `einen` before a currency; elsewhere they are articles („eine Uhr“ is a watch).
    fn one(&self, k: usize) -> Option<(usize, Num)> {
        let units: &[&str] = match self.w[k].norm.as_str() {
            "ein" => &["uhr", "euro", "franken", "prozent"],
            "einen" => &["euro", "franken"],
            _ => return None,
        };
        let unit = units.iter().any(|u| self.is(k + 1, u));
        let decimal = self.w[k].norm == "ein" && self.rules.on(Rule::DecimalComma) && self.is(k + 1, "komma") && self.part(k + 2).is_some();
        (unit || decimal).then(|| (k + 1, Num::Int { digits: "1".into(), spoken: true, run: false }))
    }

    /// A cardinal over one to three words split at `hundert` or `tausend` (`zwei tausend`, `zweitausend fünfhundert`).
    fn spoken(&self, k: usize) -> Option<(usize, u64)> {
        let single = self.w.get(k)?.card?;
        for n in (2..=3).rev() {
            if k + n > self.w.len() || !(k + 1..k + n).all(|j| self.joinable(j) && self.w[j].card.is_some()) {
                continue;
            }
            let parts: Vec<&str> = self.w[k..k + n].iter().map(|w| w.norm.as_str()).collect();
            let at_magnitude =
                parts.windows(2).all(|p| p[0].ends_with("hundert") || p[0].ends_with("tausend") || p[1].starts_with("hundert") || p[1].starts_with("tausend"));
            if at_magnitude {
                if let Some(v) = cardinal(&parts.concat()) {
                    return Some((k + n, v));
                }
            }
        }
        Some((k + 1, single))
    }

    /// A number at `k`: a recognizer token or spoken words.
    fn atom(&self, k: usize) -> Option<(usize, Num)> {
        let w = self.w.get(k)?;
        if let Some(spaced) = self.swiss_spaced(k) {
            return Some(spaced);
        }
        if let Some(n) = digits_token(w.core) {
            // In `auto` the recognizer's digits stay as they are (S8), except beside a spoken `Komma`, `Punkt` or
            // `Strich`, which are German words (`7 Komma 2` → `7,2`)
            let joiner = |j: usize| matches!(self.w[j].norm.as_str(), "komma" | "punkt" | "strich");
            let beside = (k > 0 && self.joinable(k) && joiner(k - 1)) || (self.joinable(k + 1) && joiner(k + 1));
            return (self.mode == Mode::Full || beside).then_some((k + 1, n));
        }
        let (end, v) = self.spoken(k)?;
        Some((end, Num::Int { digits: v.to_string(), spoken: true, run: false }))
    }

    /// Spoken digits from `k` on (`null fünf` → `05`), as long as they go. A lone `ein` between two digits is the digit 1
    /// when the run is a digit string then ([`Parser::spoken_digit`]); otherwise the run stops before it.
    fn digit_run(&self, k: usize) -> (usize, String) {
        let (e, d, first_ein) = self.collect_digits(k, false);
        match first_ein {
            Some((before, short)) if !self.digit_string(k, &d) => (before, short),
            _ => (e, d),
        }
    }

    /// [`Parser::digit_run`] inside a digit string that is already known (the pieces after a pause comma, the groups of a
    /// phone number): a lone `ein` before a digit is the digit 1 there without asking again.
    fn digit_run_in_string(&self, k: usize) -> (usize, String) {
        let (e, d, _) = self.collect_digits(k, true);
        (e, d)
    }

    /// The digits from word `k` on, and where the run stood before its first lone `ein` (for the fallback of
    /// [`Parser::digit_run`]).
    fn collect_digits(&self, k: usize, in_string: bool) -> (usize, String, Option<(usize, String)>) {
        let mut d = String::new();
        let mut e = k;
        let mut first_ein = None;
        while e < self.w.len() && (e == k || self.joinable(e)) {
            let Some(c) = self.spoken_digit(e, e > k || in_string) else { break };
            if c == '1' && self.w[e].norm == "ein" && first_ein.is_none() {
                first_ein = Some((e, d.clone()));
            }
            d.push(c);
            e += 1;
        }
        (e, d, first_ein)
    }

    /// Word `e` as one spoken digit: `null`, `eins`, `zwo`, … A lone `ein` is the digit 1 (rule `DigitEin`, found in G7 part
    /// 3: Parakeet writes `null ein sieben …` for `null eins sieben …`) only between digits: `after_digit` says a digit of
    /// the string stands before it, and a digit word or a group of a phone number (`ein zwölf`) has to follow it, joined (`ein sieben`) or across a pause comma
    /// (`ein, sieben`, as `DigitCommas` reads them). Before a noun or at the start of a run it is the article (`ein
    /// Haus`, `ein zwei Tage`), and a string never ends in it, since `null sieben ein Mann` cannot be told from a count.
    fn spoken_digit(&self, e: usize, after_digit: bool) -> Option<char> {
        if let Some(c) = digit_word(&self.w[e].norm) {
            return Some(c);
        }
        if self.w[e].norm != "ein" || !after_digit || !self.rules.on(Rule::DigitEin) {
            return None;
        }
        let next = self.w.get(e + 1)?;
        let reaches = self.joinable(e + 1) || (self.rules.on(Rule::DigitCommas) && self.after_pause_comma(e + 1));
        (reaches && (digit_word(&next.norm).is_some() || self.card_group(e + 1))).then_some('1')
    }

    /// The digit string `d` ending at word `e` goes on across the recognizer's pause commas (`null eins, sieben, zwei`):
    /// single spoken digits after a comma are more digits of it. One digit right before a noun is a count (`…, vier
    /// Leute`) and stays a word. Called only once the digits before the first comma are a digit string, so a list
    /// (`zwei, sieben, neun`) is never touched. Review of PR #95, S3: a zero-led group starts a new number and a comma
    /// series that ends in `und` or `oder` and a number is a list ([`Parser::comma_piece`], [`Parser::comma_list`]); then
    /// nothing is bridged, so a run is never half digits, half words.
    fn bridge_commas(&self, mut e: usize, mut d: String) -> (usize, String) {
        if !self.comma_piece(e) || self.comma_list(e) {
            return (e, d);
        }
        while self.comma_piece(e) && self.spoken_digit(e, true).is_some() {
            let (next, more) = self.digit_run_in_string(e);
            if more.len() == 1 && self.count_noun(next) {
                break;
            }
            d.push_str(&more);
            e = next;
        }
        (e, d)
    }

    /// The right side of `Komma`, `Punkt` or `Strich`: spoken digits, or a whole number.
    fn part(&self, k: usize) -> Option<(usize, String)> {
        if !self.joinable(k) {
            return None;
        }
        self.part_at(k)
    }

    /// [`Parser::part`] without the check that word `k` is joined to the word before.
    fn part_at(&self, k: usize) -> Option<(usize, String)> {
        let (e, d) = self.digit_run(k);
        let more = e < self.w.len() && self.joinable(e) && self.w[e].card.is_some();
        if !d.is_empty() && !more {
            return Some((e, d));
        }
        // Leading zeros before a whole number: „null vierzig“ → `040`
        if !d.is_empty() && d.bytes().all(|b| b == b'0') {
            if let Some((end, Num::Int { digits, .. })) = self.atom(e) {
                return Some((end, d + &digits));
            }
        }
        match self.atom(k)? {
            (e, Num::Int { digits, .. }) => Some((e, digits)),
            _ => None,
        }
    }

    /// A word that names a quantity after a number; a number before it is not cents or minutes.
    fn unit_word(&self, k: usize) -> bool {
        self.joinable(k) && matches!(self.w[k].norm.as_str(), "uhr" | "euro" | "franken" | "cent" | "rappen" | "prozent")
    }

    /// Minutes or cents at `k`: `null fünf`, `fünfzehn`, `15`. Returns the end, the value, and whether it is one bare
    /// digit (`zwei`, not `null zwei`), which may also count the noun after it.
    fn small_part(&self, k: usize) -> Option<(usize, u64, bool)> {
        if !self.joinable(k) {
            return None;
        }
        let (e, d) = self.digit_run(k);
        if d.len() == 2 && d.starts_with('0') {
            return Some((e, value(&d)?, false));
        }
        match self.atom(k)? {
            (e, Num::Int { digits, .. }) if digits.len() <= 2 => Some((e, value(&digits)?, digits.len() == 1)),
            _ => None,
        }
    }

    fn expr(&self, i: usize) -> Option<Expr<'a>> {
        let w = &self.w[i];
        let prev = (i > 0 && self.joinable(i)).then(|| self.w[i - 1].norm.as_str());
        // Ordinal before a month: „am zweiten Jänner“ → „am 2. Jänner“; „die ersten August-Tage“ is no date
        if let Some(d) = w.ord.filter(|d| (1..=31).contains(d) && prev != Some("die")) {
            if self.joinable(i + 1) && MONTHS.contains(&self.w[i + 1].norm.as_str()) {
                return Some(Expr { end: i + 1, pieces: vec![Piece::Made(format!("{d}."))], trail: w.trail });
            }
        }
        // The recognizer's time „8.15 Uhr“ / „8:15 Uhr“
        if let Some(t) = self.written_time(i) {
            return Some(t);
        }
        // „null acht fünfzehn“ is the idiom, not a phone number
        if w.norm == "null" && self.is(i + 1, "acht") && self.is(i + 2, "fünfzehn") && !(self.joinable(i + 3) && is_number(&self.w[i + 3].norm)) {
            return Some(Expr { end: i + 3, pieces: vec![Piece::Made("08/15".into())], trail: self.w[i + 2].trail });
        }
        let (mut k, mut num) = match self.one(i) {
            Some(one) => one,
            None => self.atom(i)?,
        };
        if matches!(w.norm.as_str(), "tausend" | "hundert") {
            // „tausend Dank“; „ein paar tausend Leute“, „mehrere hundert“ are no exact numbers
            let quantifier = prev.is_some_and(|p| QUANTIFIERS.contains(&p));
            // „2 Tausend“: the recognizer's digit before it stays as it is
            let digit_before = i > 0 && self.joinable(i) && digits_token(self.w[i - 1].core).is_some();
            if self.is(k, "dank") || quantifier || digit_before {
                return None;
            }
        }
        // Colloquial time: „zwanzig nach acht“, „fünfundzwanzig vor zwölf“ stay words
        if (self.is(k, "nach") || self.is(k, "vor")) && self.joinable(k + 1) && self.w[k + 1].card.is_some_and(|h| h <= 24) {
            return None;
        }
        // The recognizer's „50%“
        if self.mode == Mode::Full && w.trail.starts_with('%') {
            return Some(Expr { end: k, pieces: vec![Piece::Made(self.number(&num)), Piece::Made("%".into())], trail: &w.trail[1..] });
        }
        if let Num::Int { spoken: true, .. } = num {
            let (e, d) = self.digit_run(i);
            if e > k && self.digit_string(i, &d) {
                let (e, d) = self.bridge_commas(e, d);
                k = e;
                num = Num::Int { digits: d, spoken: true, run: true };
            }
        }
        // A year in two halves after „Jahr“: „im Jahr zwanzig zwanzig“ → 2020
        if let Num::Int { digits, spoken: true, run: false } = &num {
            let year = matches!(prev, Some("jahr" | "anno")) && k == i + 1 && (10..=99).contains(&value(digits).unwrap_or(0));
            if let Some((e, low)) = year.then(|| self.part(k)).flatten().filter(|(_, d)| d.len() <= 2) {
                return Some(Expr { end: e, pieces: vec![Piece::Made(format!("{digits}{low:0>2}"))], trail: self.w[e - 1].trail });
            }
        }
        // Rule 2 of „Komma“: decimal comma between two numbers, not in a list („eins Komma zwei Komma drei“)
        if let Num::Int { digits, .. } = &num {
            if self.rules.on(Rule::DecimalComma) && self.komma_at(k) {
                if let Some((e, frac)) = self.fraction(k + 1) {
                    let list_after = self.komma_at(e) && self.fraction(e + 1).is_some();
                    let after_komma = self.joinable(i) || (self.rules.on(Rule::CommaBeforeKomma) && self.after_pause_comma(i));
                    let list_before = i >= 2 && self.komma_at(i - 1) && after_komma && is_number(&self.w[i - 2].norm);
                    if !list_after && !list_before {
                        num = Num::Dec { int: digits.clone(), frac };
                        k = e;
                    }
                }
            }
        }
        if let Some(t) = self.time(&num, i, k) {
            return Some(t);
        }
        if let Some(a) = self.amount(&num, i, k) {
            return Some(a);
        }
        if self.is(k, "prozent") {
            return Some(Expr { end: k + 1, pieces: vec![Piece::Made(self.number(&num)), Piece::Made("%".into())], trail: self.w[k].trail });
        }
        if let Num::Int { digits, .. } = &num {
            // Rule 2 of „Punkt“: between two numbers, the right one not followed by „Uhr“
            if let Some(e) = self.chain(k, digits, "punkt", '.', Rule::NumberPoint) {
                return Some(e);
            }
            if let Some(e) = self.chain(k, digits, "strich", '-', Rule::NumberDash) {
                return Some(e);
            }
        }
        let text = match &num {
            Num::Int { digits, run: true, .. } => {
                let (end, text) = self.phone(digits, k);
                k = end;
                text
            }
            Num::Int { digits, spoken: true, .. } if value(digits).is_some_and(|v| v >= 13) => plain(digits, self.region),
            // The recognizer's thousands groups in Switzerland (decision of 19.12.2026)
            Num::Int { digits, spoken: false, run: false } if self.swiss_written(i, k) => group(digits, '\''),
            // A decimal the recognizer wrote stays as it is
            Num::Dec { .. } if k > i + 1 => self.number(&num),
            _ => return None,
        };
        Some(Expr { end: k, pieces: vec![Piece::Made(text)], trail: self.w[k - 1].trail })
    }

    /// Swiss thousands groups of the recognizer apply here: region CH, German dictation, and no word before that makes
    /// the digits a code, phone, version or section number (`Nummer`, `PIN`, `Version`, `Kapitel`).
    fn swiss_context(&self, k: usize) -> bool {
        self.region == Region::Ch
            && self.mode == Mode::Full
            && self.rules.on(Rule::SwissGroups)
            && !(k.saturating_sub(2)..k).any(|j| cue(&self.w[j].norm) || version_cue(&self.w[j].norm))
    }

    /// The digits from word `k` to `end` stand alone: no recognizer digit token joined before or after them (a phone
    /// number `079 123 45 67`), and no `Uhr` after them.
    fn digits_alone(&self, k: usize, end: usize) -> bool {
        let after = self.joinable(end) && (self.w[end].core.starts_with(|c: char| c.is_ascii_digit()) || self.w[end].norm == "uhr");
        !self.digit_token_before(k) && !after
    }

    /// A number the recognizer wrote in thousands groups separated by spaces (`25 000`), in Switzerland only: a first
    /// group of one to three digits without a leading zero, then groups of exactly three digits.
    fn swiss_spaced(&self, k: usize) -> Option<(usize, Num)> {
        let first = &self.w[k];
        if !self.swiss_context(k) || !all_digits(first.core) || first.core.len() > 3 || first.core.starts_with('0') {
            return None;
        }
        let mut e = k + 1;
        while self.joinable(e) && all_digits(self.w[e].core) && self.w[e].core.len() == 3 {
            e += 1;
        }
        if e == k + 1 || !self.digits_alone(k, e) || !prose_edges(first.lead, self.w[e - 1].trail) {
            return None;
        }
        let digits: String = self.w[k..e].iter().map(|w| w.core).collect();
        Some((e, Num::Int { digits, spoken: false, run: false }))
    }

    /// The recognizer's number at words `i..k` is in thousands groups that Switzerland writes with the apostrophe: the
    /// space form of [`Parser::swiss_spaced`], or one token with points (`25.000`, `1.250.000`). Not a decimal (never an
    /// `Int`), a date or time (groups of two or four digits fail [`digits_token`]), a leading zero (`0.125`), an IPv4
    /// address, a token with letters, `/` or code marks around it, or digits with a cue word before them.
    fn swiss_written(&self, i: usize, k: usize) -> bool {
        if k > i + 1 {
            return true;
        }
        let w = &self.w[i];
        self.swiss_context(i)
            && w.core.contains('.')
            && !w.core.contains('\'')
            && !w.core.starts_with('0')
            && !ipv4_like(w.core)
            && prose_edges(w.lead, w.trail)
            && self.digits_alone(i, k)
    }

    /// A number in running text, spoken or written: integers grouped from five digits, decimals with a comma.
    fn number(&self, n: &Num) -> String {
        match n {
            Num::Int { digits, .. } => plain(digits, self.region),
            Num::Dec { int, frac } => format!("{},{frac}", plain(int, self.region)),
        }
    }

    /// `a Punkt b Punkt c` or `a Strich b`: digits joined without spaces.
    fn chain(&self, k: usize, first: &str, joiner: &str, sep: char, rule: Rule) -> Option<Expr<'a>> {
        if !self.rules.on(rule) {
            return None;
        }
        let mut s = first.to_string();
        let mut e = k;
        while self.is(e, joiner) {
            let Some((next, d)) = self.part(e + 1) else { break };
            // „zwölf Punkt Zwei Tage“: a capitalised number word starts a sentence
            let capital = !self.w[e + 1].core.starts_with(|c: char| c.is_ascii_digit()) && self.w[e + 1].core.starts_with(char::is_uppercase);
            if joiner == "punkt" && (self.is(next, "uhr") || capital) {
                break;
            }
            s.push(sep);
            s.push_str(&d);
            e = next;
        }
        (e > k).then(|| Expr { end: e, pieces: vec![Piece::Made(s)], trail: self.w[e - 1].trail })
    }

    /// The spoken digit string `run` ending at word `e`. After a mobile prefix of the region and a length its
    /// numbering plan allows, one space after the prefix (D3); groups spoken after the prefix stay groups (S6:
    /// „null sechs sechs vier zwölf vierunddreißig sechsundfünfzig“ → `0664 12 34 56`). Otherwise one digit string.
    /// Returns the end and the text.
    fn phone(&self, run: &str, e: usize) -> (usize, String) {
        let mut groups: Vec<String> = Vec::new();
        let mut end = e;
        // Groups only while the number is still too short for its prefix: a whole number stays clear of a count after it
        if let Some(min) = known_prefix_min(run).filter(|min| run.len() < *min) {
            let mut len = run.len();
            let mut list = None;
            while self.continues_digits(end, &mut list) {
                let (next, g) = if self.spoken_digit(end, true).is_some() {
                    self.digit_run_in_string(end)
                } else if let Some(v) = self.w[end].card.filter(|v| (10..=999).contains(v)) {
                    (end + 1, v.to_string())
                } else {
                    break;
                };
                // A group before a noun is a count („… fünf sechs zwanzig Leute“), also in a number that is still too
                // short: the Vienna landline `01 71 …` has nine digits and starts like a German mobile number. A
                // group of single digits stays (`null sieben neun … sieben Leute` is not touched here)
                // Only the first group: after groups in pairs the number may well end before a noun (`0171 12 34 56 70
                // Leute`), and a number that is complete already refuses a count by its length below
                let count = groups.is_empty() && self.card_group(end) && self.count_noun(next);
                // Past the shortest length, a number before a noun is a count as well
                if len + g.len() > 13 || (len >= min && self.noun(next)) || count {
                    break;
                }
                len += g.len();
                groups.push(g);
                end = next;
            }
            let all = format!("{run}{}", groups.concat());
            if !known_number(&all) {
                // Not a whole number (too short, or too long for every numbering plan): the groups stay words
                groups.clear();
                end = e;
            }
        }
        let all = format!("{run}{}", groups.concat());
        match mobile_prefix(&all, mobile(self.region)) {
            Some(p) => {
                let mut text = p.to_string();
                for g in std::iter::once(&run[p.len()..]).chain(groups.iter().map(String::as_str)).filter(|g| !g.is_empty()) {
                    text.push(' ');
                    text.push_str(g);
                }
                (end, text)
            }
            None => (end, all),
        }
    }

    /// `acht Uhr fünfzehn` → `8:15` (CH `8.15 Uhr`), `vierzehn Uhr` → `14 Uhr`.
    fn time(&self, num: &Num, i: usize, k: usize) -> Option<Expr<'a>> {
        let Num::Int { digits, spoken, run: false } = num else { return None };
        let hour = value(digits).filter(|h| *h <= 24 && digits.len() <= 2)?;
        if !self.is(k, "uhr") {
            return None;
        }
        // „um halb neun Uhr“, „zwanzig nach acht Uhr“: a colloquial time stays words
        if i > 0 && self.joinable(i) {
            let colloquial = match self.w[i - 1].norm.as_str() {
                "halb" | "viertel" | "dreiviertel" => true,
                "nach" | "vor" => {
                    i >= 2 && self.joinable(i - 1) && (is_number(&self.w[i - 2].norm) || matches!(self.w[i - 2].norm.as_str(), "viertel" | "dreiviertel"))
                }
                _ => false,
            };
            if colloquial {
                return None;
            }
        }
        let uhr = &self.w[k];
        let minutes = self.minutes(k + 1);
        match minutes {
            Some((end, m)) if self.region == Region::Ch => {
                Some(Expr { end: end + 1, pieces: vec![Piece::Made(format!("{hour}.{m:02}")), Piece::Orig(uhr.core)], trail: self.w[end].trail })
            }
            Some((end, m)) => Some(Expr { end: end + 1, pieces: vec![Piece::Made(format!("{hour}:{m:02}"))], trail: self.w[end].trail }),
            // The recognizer's „8 Uhr“ stays as it is
            None if !spoken => None,
            None => Some(Expr { end: k + 1, pieces: vec![Piece::Made(hour.to_string()), Piece::Orig(uhr.core)], trail: uhr.trail }),
        }
    }

    /// Minutes after `Uhr` at `k`: the index of their last word and the value. Not before `Minuten`, and one bare digit
    /// before a noun is a count („um acht Uhr zwei Leute“).
    fn minutes(&self, k: usize) -> Option<(usize, u64)> {
        let (end, m, bare) = self.small_part(k)?;
        // „acht Uhr dreißig Minuten“ may be a time or a duration after it: the words stay numbers, no time
        if m > 59 || self.unit_word(end) || self.is(end, "minuten") {
            return None;
        }
        (!(bare && self.noun(end))).then_some((end - 1, m))
    }

    /// The recognizer's `8.15 Uhr` or `8:15 Uhr` at `i`.
    fn written_time(&self, i: usize) -> Option<Expr<'a>> {
        if self.mode != Mode::Full {
            return None;
        }
        let core = self.w[i].core;
        let (h, m) = core.split_once([':', '.'])?;
        let ok = (1..=2).contains(&h.len()) && m.len() == 2 && h.chars().chain(m.chars()).all(|c| c.is_ascii_digit());
        let (hour, minute) = (value(h)?, value(m)?);
        if !ok || hour > 24 || minute > 59 || !self.is(i + 1, "uhr") {
            return None;
        }
        let uhr = &self.w[i + 1];
        let pieces =
            if self.region == Region::Ch { vec![Piece::Made(format!("{hour}.{m}")), Piece::Orig(uhr.core)] } else { vec![Piece::Made(format!("{hour}:{m}"))] };
        // Unchanged in CH when already written that way
        if self.region == Region::Ch && core == format!("{hour}.{m}") {
            return None;
        }
        Some(Expr { end: i + 2, pieces, trail: uhr.trail })
    }

    /// `N Euro [M [Cent]]`, `N Franken [M [Rappen]]`, `N Euro und M Cent`; always grouped (D2). The number starts at
    /// word `i`; a recognizer digit token right after another one is part of a digit sequence (`066 412 3456 Euro`, a
    /// phone number the recognizer grouped itself) and no amount.
    fn amount(&self, num: &Num, i: usize, k: usize) -> Option<Expr<'a>> {
        if matches!(num, Num::Int { spoken: false, .. }) && self.rules.on(Rule::DigitGroups) && self.digit_token_before(i) {
            return None;
        }
        let euro = if self.is(k, "euro") {
            true
        } else if self.is(k, "franken") {
            false
        } else {
            return None;
        };
        let (int, mut cents) = match num {
            Num::Int { digits, run: false, .. } => (digits.trim_start_matches('0').to_string(), None),
            Num::Dec { int, frac } => (int.clone(), Some(if frac.len() == 1 { format!("{frac}0") } else { frac.clone() })),
            Num::Int { run: true, .. } => return None,
        };
        let int = if int.is_empty() { "0".to_string() } else { int };
        let mut end = k + 1;
        if cents.is_none() {
            let small_word = |w: &str| matches!(w, "cent" | "rappen");
            // „Euro neunzig“, „Euro neunzig Cent“, „Euro und neunzig Cent“
            let with_und = self.is(end, "und");
            let at = if with_und { end + 1 } else { end };
            if let Some((e, c, bare)) = self.small_part(at) {
                let unit_after = self.joinable(e) && small_word(&self.w[e].norm);
                // „hundert Euro zwei Jahre lang“: one bare digit before a noun is a count
                let count = bare && self.noun(e);
                if unit_after || (!with_und && !self.unit_word(e) && !count) {
                    cents = Some(format!("{c:02}"));
                    end = if unit_after { e + 1 } else { e };
                }
            }
        }
        let sep = separator(self.region);
        let int = group(&int, sep);
        let pieces = if self.region == Region::Ch {
            let n = match &cents {
                Some(c) => format!("{int}.{c}"),
                None => int,
            };
            vec![Piece::Made(if euro { "EUR" } else { "CHF" }.into()), Piece::Made(n)]
        } else {
            let n = match &cents {
                Some(c) => format!("{int},{c}"),
                None => int,
            };
            vec![Piece::Made(n), Piece::Made(if euro { "€" } else { "CHF" }.into())]
        };
        Some(Expr { end, pieces, trail: self.w[end - 1].trail })
    }
}

/// `s` with [`KEEP`] before every character.
fn keep(s: &str, out: &mut String) {
    for c in s.chars() {
        out.push(KEEP);
        out.push(c);
    }
}

/// Writes the numbers of `raw` (section 4.3) in `mode`. `rules` can switch off rule 2 of `Punkt` and `Komma` and the `Strich`
/// rule (rule-coverage test). Returns `raw` itself when nothing changes.
pub(crate) fn rewrite<'r>(raw: &'r str, region: Region, mode: Mode, rules: Rules) -> Cow<'r, str> {
    let mut words: Vec<Word> = Vec::new();
    for tok in raw.split_whitespace() {
        // A currency glued to the cents after a number (`zweitausend Frankenfünfzig`) is read as two words
        let after_number = words.last().is_some_and(|w: &Word| w.trail.is_empty() && (w.card.is_some() || all_digits(w.core)));
        if let Some(n) = glued_currency(tok).filter(|_| after_number && rules.on(Rule::GluedCurrency)) {
            words.push(Word::new(&tok[..n]));
            words.push(Word::new(&tok[n..]));
        } else {
            words.push(Word::new(tok));
        }
    }
    let numeric =
        |w: &Word| w.card.is_some() || w.core.starts_with(|c: char| c.is_ascii_digit()) || matches!(w.norm.as_str(), "ein" | "einen") || w.ord.is_some();
    if !words.iter().any(numeric) {
        return Cow::Borrowed(raw);
    }
    let all_lower = !raw.chars().any(char::is_uppercase);
    let p = Parser { w: &words, region, mode, rules, all_lower };
    let mut out = String::with_capacity(raw.len() * 2);
    let mut changed = false;
    let mut i = 0;
    let space = |out: &mut String| {
        if !out.is_empty() {
            out.push(' ');
        }
    };
    while i < words.len() {
        // „wörtlich“ types the next word as it is
        if matches!(words[i].norm.as_str(), "wörtlich" | "literally") {
            for w in words.iter().skip(i).take(2) {
                space(&mut out);
                out.push_str(w.raw);
            }
            i += 2;
            continue;
        }
        match p.expr(i) {
            Some(e) => {
                space(&mut out);
                out.push_str(words[i].lead);
                for (k, piece) in e.pieces.iter().enumerate() {
                    if k > 0 {
                        out.push(' ');
                    }
                    match piece {
                        Piece::Made(s) => keep(s, &mut out),
                        Piece::Orig(s) => out.push_str(s),
                    }
                }
                out.push_str(e.trail);
                i = e.end;
                changed = true;
            }
            None => {
                space(&mut out);
                out.push_str(words[i].raw);
                i += 1;
            }
        }
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &str, region: Region) -> String {
        rewrite(s, region, Mode::Full, Rules::default()).replace(KEEP, "")
    }

    #[test]
    fn cardinals() {
        for (w, n) in [
            ("null", 0),
            ("eins", 1),
            ("zwölf", 12),
            ("einundzwanzig", 21),
            ("dreißig", 30),
            ("dreissig", 30),
            ("hundert", 100),
            ("einhundert", 100),
            ("hunderteins", 101),
            ("hundertundeins", 101),
            ("tausend", 1000),
            ("eintausend", 1000),
            ("zweitausendfünfhundert", 2500),
            ("neunzehnhundertneunundneunzig", 1999),
            ("hunderteintausend", 101_000),
            ("neunhundertneunundneunzigtausendneunhundertneunundneunzig", 999_999),
            ("Zwanzig", 20),
            ("zwoundzwanzig", 22),
        ] {
            assert_eq!(cardinal(w), Some(n), "{w}");
        }
        for w in ["ein", "eine", "einen", "Grund", "Jahrtausend", "tausendfach", "Hundertschaft", "Sekunde", "Elfmeter", "Achtung", "", "undzwanzig"] {
            assert_eq!(cardinal(w), None, "{w}");
        }
    }

    #[test]
    fn ordinals() {
        for (w, n) in [
            ("ersten", 1),
            ("zweiten", 2),
            ("dritte", 3),
            ("sechsten", 6),
            ("siebten", 7),
            ("achten", 8),
            ("zwölften", 12),
            ("neunzehnten", 19),
            ("zwanzigsten", 20),
            ("einunddreißigsten", 31),
            ("hundertsten", 100),
        ] {
            assert_eq!(ordinal(w), Some(n), "{w}");
        }
        for w in ["Leute", "beste", "letzten", "acht", "Acht", "Rest", "zweit"] {
            assert_eq!(ordinal(w), None, "{w}");
        }
    }

    #[test]
    fn grouping() {
        assert_eq!(group("1200", '.'), "1.200");
        assert_eq!(group("999999", '\''), "999'999");
        assert_eq!(plain("2500", Region::De), "2500");
        assert_eq!(plain("18000", Region::Ch), "18'000");
    }

    #[test]
    fn marks_every_character() {
        assert_eq!(rewrite("um acht Uhr fünfzehn", Region::De, Mode::Full, Rules::default()), format!("um {KEEP}8{KEEP}:{KEEP}1{KEEP}5"));
        assert!(matches!(rewrite("Hallo Welt", Region::De, Mode::Full, Rules::default()), Cow::Borrowed(_)));
    }

    #[test]
    fn words_and_marks_around() {
        assert_eq!(run("„dreizehn Leute“", Region::De), "„13 Leute“");
        assert_eq!(run("Es sind dreizehn.", Region::De), "Es sind 13.");
        // A recognizer mark inside the expression ends it
        assert_eq!(run("acht Uhr, fünfzehn Leute", Region::De), "8 Uhr, 15 Leute");
        assert_eq!(run("wörtlich dreizehn", Region::De), "wörtlich dreizehn");
        assert_eq!(run("Tausend Dank", Region::De), "Tausend Dank");
        assert_eq!(run("ein paar tausend Leute und mehrere hundert Gäste", Region::De), "ein paar tausend Leute und mehrere hundert Gäste");
        assert_eq!(run("es ist zwanzig nach acht", Region::De), "es ist zwanzig nach acht");
        assert_eq!(run("zwanzig nach Wien", Region::De), "20 nach Wien");
    }

    #[test]
    fn one_before_a_unit() {
        assert_eq!(run("um ein Uhr dreißig", Region::De), "um 1:30");
        assert_eq!(run("ein Euro fünfzig", Region::De), "1,50 €");
        assert_eq!(run("ein Komma fünf Liter", Region::De), "1,5 Liter");
        assert_eq!(run("ein Prozent", Region::De), "1 %");
        assert_eq!(run("ein Tag und eine Nacht", Region::De), "ein Tag und eine Nacht");
        assert_eq!(run("Ich kaufe eine Uhr", Region::De), "Ich kaufe eine Uhr");
        assert_eq!(run("Das kostet einen Euro", Region::De), "Das kostet 1 €");
    }

    #[test]
    fn leading_zeros_on_the_right() {
        assert_eq!(run("Akte zweitausendneunzehn Strich null siebzig", Region::De), "Akte 2019-070");
        assert_eq!(run("Ticket zweitausendachtundzwanzig Strich null fünf", Region::De), "Ticket 2028-05");
    }

    #[test]
    fn recognizer_digits_stay_digits() {
        for s in ["Wir bleiben 4 Tage", "Um 8 Uhr.", "Version 1.2, Build 7", "Seite 13", "Es kostet 2.500 Leute"] {
            assert_eq!(run(s, Region::De), s);
        }
        assert_eq!(run("Das sind 50% mehr.", Region::De), "Das sind 50 % mehr.");
        assert_eq!(run("Um 14.30 Uhr", Region::De), "Um 14:30");
        assert_eq!(run("Um 14:30 Uhr", Region::Ch), "Um 14.30 Uhr");
        assert_eq!(run("Um 14.30 Uhr", Region::Ch), "Um 14.30 Uhr");
    }

    #[test]
    fn amounts() {
        assert_eq!(run("zwölf Euro und fünfzig Cent", Region::De), "12,50 €");
        assert_eq!(run("fünf Euro", Region::At), "5 €");
        assert_eq!(run("1200 Euro", Region::De), "1.200 €");
        assert_eq!(run("24,90 Euro", Region::De), "24,90 €");
        assert_eq!(run("1.200,50 Euro", Region::De), "1.200,50 €");
        assert_eq!(run("1.200,50 Euro", Region::Ch), "EUR 1'200.50");
        assert_eq!(run("sieben Komma fünf Euro", Region::De), "7,50 €");
        assert_eq!(run("zwanzig Euro zwanzig Prozent", Region::De), "20 € 20 %");
        assert_eq!(run("hundert Franken", Region::De), "100 CHF");
        assert_eq!(run("vierundzwanzig Euro neunzig", Region::Ch), "EUR 24.90");
        assert_eq!(run("zwanzig Franken fünfzig Rappen", Region::Ch), "CHF 20.50");
    }

    #[test]
    fn digit_strings() {
        // Each region groups its own mobile prefixes, with a length its numbering plan allows (D3)
        let at = "null sechs fünf null neun acht sieben sechs fünf vier drei";
        assert_eq!(run(at, Region::At), "0650 9876543");
        assert_eq!(run(at, Region::De), "06509876543");
        assert_eq!(run(at, Region::Ch), "06509876543");
        let de = "null eins sieben eins eins zwei drei vier fünf sechs sieben";
        assert_eq!(run(de, Region::De), "0171 1234567");
        assert_eq!(run(de, Region::At), "01711234567");
        assert_eq!(run("null eins fünf eins eins zwei drei vier fünf sechs sieben acht", Region::De), "0151 12345678");
        // Too short for a German mobile number: a Vienna number stays one string in both regions
        let vienna = "null eins sieben eins zwei drei vier fünf sechs";
        assert_eq!(run(vienna, Region::De), "017123456");
        assert_eq!(run(vienna, Region::At), "017123456");
        // A German area code that starts like an Austrian prefix
        assert_eq!(run("null sechs fünf null zwei eins zwei drei vier fünf sechs", Region::De), "06502123456");
        assert_eq!(run("null sieben neun eins zwei drei vier fünf sechs sieben", Region::Ch), "079 1234567");
        assert_eq!(run("null sieben fünf eins zwei drei vier fünf sechs sieben", Region::Ch), "075 1234567");
        // Four digits only after a cue word, never counting up or down
        assert_eq!(run("vier sieben eins zwei", Region::De), "vier sieben eins zwei");
        assert_eq!(run("die PIN ist vier sieben eins zwei", Region::De), "die PIN ist 4712");
        assert_eq!(run("vier sieben eins zwei fünf", Region::De), "47125");
        assert_eq!(run("eins zwei eins zwei Test", Region::De), "eins zwei eins zwei Test");
        assert_eq!(run("fünf vier drei zwei eins los", Region::De), "fünf vier drei zwei eins los");
        assert_eq!(run("eins zwei drei vier", Region::De), "eins zwei drei vier");
        assert_eq!(run("zwei drei Fragen", Region::De), "zwei drei Fragen");
        // Only zeros are no digit string; the idiom
        assert_eq!(run("null null", Region::De), "null null");
        assert_eq!(run("das ist null acht fünfzehn", Region::De), "das ist 08/15");
    }

    #[test]
    fn phone_numbers_in_groups() {
        let at = "null sechs sechs vier zwölf vierunddreißig sechsundfünfzig";
        assert_eq!(run(at, Region::At), "0664 12 34 56");
        // In Germany the Austrian prefix is an area code: one digit string
        assert_eq!(run(at, Region::De), "0664123456");
        assert_eq!(run("null eins sieben eins zwölf vierunddreißig sechsundfünfzig achtundsiebzig", Region::De), "0171 12 34 56 78");
        assert_eq!(run("null sechs sechs vier eins zwei drei vierundvierzig fünfundfünfzig", Region::At), "0664 123 44 55");
        assert_eq!(run("null sechs sechs vier hundertdreiundzwanzig fünfundvierzig siebenundsechzig", Region::At), "0664 123 45 67");
        // A whole number does not take a count after it
        assert_eq!(run("null sechs sechs vier zwölf vierunddreißig sechsundfünfzig zwölf Leute", Region::At), "0664 12 34 56 zwölf Leute");
        assert_eq!(run("null sechs sechs vier eins zwei drei vier fünf sechs sieben zwanzig", Region::At), "0664 1234567 20");
        // Too short for a number with this prefix: the words stay
        assert_eq!(run("null sechs sechs vier zwölf Leute", Region::At), "0664 zwölf Leute");
    }

    #[test]
    fn counts_after_times_and_amounts() {
        assert_eq!(run("um acht Uhr zwei Leute kommen", Region::De), "um 8 Uhr zwei Leute kommen");
        assert_eq!(run("ab neun Uhr drei Termine", Region::Ch), "ab 9 Uhr drei Termine");
        assert_eq!(run("um acht Uhr fünf treffen wir uns", Region::De), "um 8:05 treffen wir uns");
        assert_eq!(run("um acht Uhr null zwei Leute", Region::De), "um 8:02 Leute");
        assert_eq!(run("um acht Uhr dreißig Minuten", Region::De), "um 8 Uhr 30 Minuten");
        assert_eq!(run("um acht Uhr fünf Minuten Pause", Region::De), "um 8 Uhr fünf Minuten Pause");
        // Without any capital letter every word after a bare digit may be the noun
        assert_eq!(run("um acht uhr zwei leute", Region::De), "um 8 uhr zwei leute");
        assert_eq!(run("hundert euro zwei jahre lang", Region::De), "100 € zwei jahre lang");
        assert_eq!(run("um acht uhr fünf", Region::De), "um 8:05");
        assert_eq!(run("Wir zahlen hundert Euro zwei Jahre lang", Region::De), "Wir zahlen 100 € zwei Jahre lang");
        assert_eq!(run("zwanzig Euro drei Cent", Region::De), "20,03 €");
        assert_eq!(run("zwanzig Euro null fünf", Region::De), "20,05 €");
        assert_eq!(run("zwanzig Euro neunzig Tage", Region::De), "20,90 € Tage");
    }

    #[test]
    fn colloquial_and_mixed_forms() {
        assert_eq!(run("um halb neun Uhr", Region::De), "um halb neun Uhr");
        assert_eq!(run("zwanzig nach acht Uhr", Region::De), "zwanzig nach acht Uhr");
        assert_eq!(run("Viertel nach acht Uhr", Region::De), "Viertel nach acht Uhr");
        assert_eq!(run("nach vierzehn Uhr", Region::De), "nach 14 Uhr");
        assert_eq!(run("2 Tausend Leute", Region::De), "2 Tausend Leute");
        assert_eq!(run("die ersten August Tage", Region::De), "die ersten August Tage");
        assert_eq!(run("am ersten August", Region::De), "am 1. August");
        assert_eq!(run("Es waren zwölf Punkt Zwei Tage", Region::De), "Es waren zwölf Punkt Zwei Tage");
        assert_eq!(run("Es waren vierzehn Punkt Zwei Tage", Region::De), "Es waren 14 Punkt Zwei Tage");
    }

    #[test]
    fn lists_are_no_decimals() {
        assert_eq!(run("eins Komma zwei Komma drei", Region::De), "eins Komma zwei Komma drei");
        assert_eq!(run("vierzehn Komma fünfzehn Komma sechzehn", Region::De), "14 Komma 15 Komma 16");
        assert_eq!(run("drei Komma fünf Komma das reicht", Region::De), "3,5 Komma das reicht");
    }

    #[test]
    fn auto_changes_only_spoken_words() {
        let spoken = |s: &str| rewrite(s, Region::De, Mode::Spoken, Rules::default()).replace(KEEP, "");
        for s in ["It costs 1200 Euro and is 50% more", "The meeting is at 8.15 Uhr", "null null seven", "It is 24,90 Euro"] {
            assert_eq!(spoken(s), s);
        }
        // `Komma` and `Punkt` are spoken German words, also between the recognizer's digits
        assert_eq!(spoken("7 Komma 2 Kilometer und Version 2 Punkt 1"), "7,2 Kilometer und Version 2.1");
        assert_eq!(spoken("dreizehn Leute zahlen zwanzig Euro"), "13 Leute zahlen 20 €");
        assert_eq!(mode(Language::English), None);
        assert_eq!(mode(Language::Both), Some(Mode::Spoken));
        assert_eq!(mode(Language::German), Some(Mode::Full));
    }

    /// G6: recognizer forms of digit strings, decimals and amounts. Every rule has text it must leave alone.
    #[test]
    fn recognizer_forms_of_numbers() {
        // Spoken digits across pause commas, once the digits before the first comma are a digit string
        assert_eq!(run("null eins, sieben, zwei, drei, vier, fünf, sechs, sieben, acht, neun", Region::De), "0172 3456789");
        assert_eq!(run("Null sieben, neun, eins, zwei, drei, vier, fünf, sechs, sieben.", Region::Ch), "079 1234567.");
        assert_eq!(run("null eins sieben eins, zwölf, vierunddreißig, sechsundfünfzig, achtundsiebzig", Region::De), "0171 12 34 56 78");
        // never half converted: a list, a lone zero, and a count after the string stay words
        for same in ["zwei, sieben, neun und zehn", "null, eins, zwei", "null, eins oder zwei Punkte", "eins, zwei, drei, vier, fünf"] {
            assert_eq!(run(same, Region::De), same);
        }
        assert_eq!(run("null sieben, eins, zwei, vier Leute warten", Region::De), "0712, vier Leute warten");
        assert_eq!(run("null sechs sechs vier, zwölf Leute", Region::At), "0664, zwölf Leute");
        // without the rule the half conversion of M2 comes back
        let off = |s: &str, r: Rule| rewrite(s, Region::De, Mode::Full, Rules { off: &[r] }).replace(KEEP, "");
        assert_eq!(off("null eins, sieben, zwei", Rule::DigitCommas), "01, sieben, zwei");
        // Review of PR #95, S3: a piece that starts with `null` starts a new number, and a series that ends in `und` or
        // `oder` and a digit is a list; both as before G6
        for (input, want) in [
            ("Die Plätze null eins, null zwei, null drei", "Die Plätze 01, 02, 03"),
            ("null eins, null zwei und null drei", "01, 02 und 03"),
            ("Gleis null eins, zwei, drei und vier", "Gleis 01, zwei, drei und vier"),
            ("Plätze null eins, zwei und drei sind frei", "Plätze 01, zwei und drei sind frei"),
            ("null eins, zwei, drei oder vier", "01, zwei, drei oder vier"),
        ] {
            assert_eq!(run(input, Region::De), want, "input {input:?}");
            assert_eq!(run(input, Region::De), off(input, Rule::DigitCommas), "as before G6: {input:?}");
        }
        // a lone `null` between commas is a digit of the string, no new number
        assert_eq!(run("null sieben, neun, eins, null, zwei, drei", Region::De), "0791023");
        assert_eq!(run("Null sieben neun, drei, null, null, eins, zwei, drei, vier.", Region::Ch), "079 3001234.");

        // A pause comma beside a spoken `Komma` between two numbers
        assert_eq!(run("sieben, Komma zwei Meter", Region::De), "7,2 Meter");
        assert_eq!(run("sieben Komma, zwei Meter", Region::Ch), "7,2 Meter");
        for same in ["sieben, Komma, das reicht", "Wir sind sieben, Komma ist falsch", "eins, Komma zwei, Komma drei"] {
            assert_eq!(run(same, Region::De), same);
        }
        assert_eq!(off("sieben, Komma zwei", Rule::CommaBeforeKomma), "sieben, Komma zwei");

        // A currency glued to the cents after a number
        assert_eq!(run("zweitausendvierhundert Frankenfünfzig.", Region::Ch), "CHF 2'400.50.");
        assert_eq!(run("zwölf Euroneunzig", Region::De), "12,90 €");
        for same in ["Die Eurozone wächst", "Frankenfünfzig", "zwölf Frankenstärke", "zwölf, Eurozwanzig"] {
            assert_eq!(run(same, Region::Ch), same);
        }
        assert_eq!(off("zwölf Euroneunzig", Rule::GluedCurrency), "zwölf Euroneunzig");

        // A recognizer digit token after another one is part of a digit sequence, no amount
        for same in ["Die Nummer ist 066 412 3456 Euro.", "Die Nummer ist 066412 3456 Euro", "25 000 Euro"] {
            assert_eq!(run(same, Region::At), same);
            assert_eq!(run(same, Region::De), same);
        }
        assert_eq!(run("Das kostet 3456 Euro", Region::De), "Das kostet 3.456 €");
        assert_eq!(off("066 412 3456 Euro", Rule::DigitGroups), "066 412 3.456 €");
    }

    /// G7 part 3: Parakeet writes `ein` for `eins` inside a spoken digit string (`null ein sieben …`); the stage typed
    /// `null ein 723456789`. A lone `ein` between two digits is the digit 1, nowhere else.
    #[test]
    fn a_lone_ein_in_a_digit_string_is_the_digit_one() {
        let off = |s: &str| rewrite(s, Region::De, Mode::Full, Rules { off: &[Rule::DigitEin] }).replace(KEEP, "");
        let phone = "null ein sieben zwei drei vier fünf sechs sieben acht neun";
        assert_eq!(run(phone, Region::De), "0172 3456789");
        assert_eq!(run(phone, Region::At), "01723456789");
        assert_eq!(run("null ein sieben zwei drei vier fünf sechs sieben acht neun.", Region::De), "0172 3456789.");
        // the same number with `eins`, and without the rule: the defect of the stage
        assert_eq!(run("null eins sieben zwei drei vier fünf sechs sieben acht neun", Region::De), "0172 3456789");
        assert_eq!(off(phone), "null ein 723456789");
        // more than one (each alone between digits), inside a string of five or more digits and after a cue word
        assert_eq!(run("null sieben ein zwei ein drei", Region::De), "071213");
        assert_eq!(run("die PIN ist vier ein sieben zwei", Region::De), "die PIN ist 4172");
        assert_eq!(run("drei ein vier fünf sechs", Region::De), "31456");
        // across the recognizer's pause commas, as `eins` is read there (G6)
        assert_eq!(run("null ein, sieben, zwei, drei, vier, fünf, sechs, sieben, acht, neun", Region::De), "0172 3456789");
        assert_eq!(run("null sieben, ein, zwei, drei, vier, fünf", Region::De), "0712345");
        assert_eq!(run("null sieben ein, zwei, drei, vier, fünf", Region::De), "0712345");
        // digits in pairs after the prefix
        assert_eq!(run("null eins sieben ein zwölf vierunddreißig sechsundfünfzig achtundsiebzig", Region::De), "0171 12 34 56 78");

        // the article and the count stay: no digit before it, no digit after it, or no digit string at all
        for same in [
            "ein Haus",
            "ein zwei Tage",
            "ein, zwei Tage",
            "ein sieben Zwerge",
            "Ich habe ein Haus",
            "null Fehler und ein Haus",
            "zwei ein drei",
            "vier drei ein zwei Tage",
            "null, ein, zwei",
        ] {
            assert_eq!(run(same, Region::De), same, "{same:?}");
        }
        // a string never ends in `ein`: `null sieben ein Mann` cannot be told from a count, and stays as before
        assert_eq!(run("null sieben ein Mann", Region::De), off("null sieben ein Mann"));
        assert_eq!(run("null sieben ein Mann", Region::De), "07 ein Mann");
        assert_eq!(run("null sieben, ein Mann", Region::De), "07, ein Mann");
        // the regression case of the review of PR #95: a list of zero-led groups is no digit string of its own
        assert_eq!(run("Die Plätze null eins, null zwei, null drei", Region::De), "Die Plätze 01, 02, 03");
        assert_eq!(run("Die Plätze null ein, null zwei, null drei", Region::De), "Die Plätze 01, 02, 03");
        assert_eq!(run("null eins, zwei, drei und vier", Region::De), off("null eins, zwei, drei und vier"));
        assert_eq!(run("null ein, zwei, drei und vier", Region::De), run("null eins, zwei, drei und vier", Region::De));
        // five digits with a one in the middle are a digit string like any other
        assert_eq!(run("eins ein zwei drei vier", Region::De), "11234");
    }

    /// G6, decision of 19.12.2026: in Switzerland the recognizer's thousands groups take the apostrophe; every other form
    /// with points or spaces stays.
    #[test]
    fn swiss_groups_of_recognizer_digits() {
        let ch = |s: &str| run(s, Region::Ch);
        assert_eq!(ch("Es waren 25.000 Leute da."), "Es waren 25'000 Leute da.");
        assert_eq!(ch("Es kamen 1.250.000 Besucher"), "Es kamen 1'250'000 Besucher");
        assert_eq!(ch("Es waren 25 000 Leute da"), "Es waren 25'000 Leute da");
        assert_eq!(ch("Es kostet 25 000 Franken"), "Es kostet CHF 25'000");
        assert_eq!(ch("(2.500) und 1.250.000.000."), "(2'500) und 1'250'000'000.");
        // decimals, dates, times, versions, sections, IP addresses, phone numbers, codes and words stay
        for same in [
            "Version 2.100",
            "Kapitel 1.200",
            "am 1.12.2026",
            "um 8.15 Uhr",
            "die IP 192.168.100.200 und 10.100.100.100",
            "0.125 und 1.250,5",
            "Die Nummer ist 079 123 456",
            "Sie ist 123 456 7890",
            "die PIN 1.234",
            "Nummer 1.234",
            "/25.000/ und `25.000` und 25.000er und 25.000-mal",
            "https://example.ch/25.000 und www.example.ch?n=25.000 und example.ch/a/25.000",
            "schon 25'000",
            "Zimmer 12 34",
        ] {
            assert_eq!(ch(same), same);
        }
        // the other regions and `auto` keep the recognizer's digits
        for same in ["Es waren 25.000 Leute da", "Es waren 25 000 Leute da"] {
            assert_eq!(run(same, Region::De), same);
            assert_eq!(run(same, Region::At), same);
            assert_eq!(rewrite(same, Region::Ch, Mode::Spoken, Rules::default()).replace(KEEP, ""), same);
        }
        assert_eq!(rewrite("25.000 Leute", Region::Ch, Mode::Full, Rules { off: &[Rule::SwissGroups] }).replace(KEEP, ""), "25.000 Leute");
    }

    #[test]
    fn multi_word_cardinals() {
        assert_eq!(run("zwei tausend fünfhundert Leute", Region::De), "2500 Leute");
        assert_eq!(run("zweitausend fünfhundert", Region::De), "2500");
        assert_eq!(run("neunzehnhundert neunundneunzig", Region::De), "1999");
        assert_eq!(run("zwanzig zwanzig", Region::De), "20 20");
        assert_eq!(run("im Jahr zwanzig zwanzig", Region::De), "im Jahr 2020");
        assert_eq!(run("anno neunzehn null fünf", Region::De), "anno 1905");
        assert_eq!(run("hundert tausend", Region::De), "100.000");
    }
}
