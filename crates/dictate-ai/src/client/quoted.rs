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

//! Takes what a request sent from the configuration out of the text of a server: the API key, and the model, whose field can
//! hold a pasted key. Servers quote in many forms: escaped for JSON, percent-encoded, as HTML, wrapped into lines, cut off.
//! So the text is read once as it stands and once per way to undo such a form, up to two of them on top of each other, and
//! every place found is replaced in the text itself. Of the key every piece counts, wherever a server has cut it.

use std::collections::HashMap;

const HIDDEN: &str = "(not shown)";
/// From this length on a piece of the key counts, and the beginning of a model, which then also counts inside a word: a model
/// named `m` leaves the other words whole.
const LONG: usize = 8;

/// A value that was sent.
pub(super) struct Sent {
    /// In lower case, as [`fold`] makes it
    chars: Vec<char>,
    kind: Kind,
}

enum Kind {
    /// Counts with every piece; where each of its characters stands
    Key(HashMap<char, Vec<usize>>),
    /// Counts from its beginning, so that the names of other models stay readable
    Model,
    /// A short model. It counts only as a word of its own, written as it is
    Word,
}

impl Sent {
    pub(super) fn key(value: &str) -> Option<Sent> {
        let chars = without_fillers(value);
        let mut places: HashMap<char, Vec<usize>> = HashMap::new();
        for (i, c) in chars.iter().enumerate() {
            places.entry(*c).or_default().push(i);
        }
        (!chars.is_empty()).then_some(Sent { chars, kind: Kind::Key(places) })
    }

    pub(super) fn model(value: &str) -> Option<Sent> {
        let chars = without_fillers(value);
        if chars.is_empty() {
            return None;
        }
        Some(if chars.len() < LONG { Sent { chars: value.trim().chars().map(fold).collect(), kind: Kind::Word } } else { Sent { chars, kind: Kind::Model } })
    }

    /// Where the value ends if enough of it starts at `at`: the index after its last character.
    fn end(&self, text: &[Char], at: usize) -> Option<usize> {
        match &self.kind {
            Kind::Key(places) => {
                // what goes on from the character before is a part of the place found there
                let goes_on = |from: usize| at > 0 && from > 0 && fold(text[at - 1].c) == self.chars[from - 1];
                let from = places.get(&fold(text[at].c)).into_iter().flatten().copied().filter(|from| !goes_on(*from));
                from.filter_map(|from| self.end_from(text, at, from)).max()
            }
            Kind::Model | Kind::Word => self.end_from(text, at, 0),
        }
    }

    /// [`Sent::end`] for the part of the value that begins with its character `from`.
    fn end_from(&self, text: &[Char], at: usize, from: usize) -> Option<usize> {
        let word = matches!(self.kind, Kind::Word);
        let (mut i, mut end, mut found) = (at, at, 0);
        while let (Some(want), Some(c)) = (self.chars.get(from + found), text.get(i)) {
            if fold(c.c) == *want {
                (found, end) = (found + 1, i + 1);
            } else if found == 0 || word || !(is_filler(c.c) || is_hyphenation(text, i)) {
                break;
            }
            i += 1;
        }
        let alone = || !(at > 0 && text[at - 1].c.is_alphanumeric() || text.get(end).is_some_and(|c| c.c.is_alphanumeric()));
        let whole = found == self.chars.len() && (!word || alone());
        (whole || !word && found >= LONG).then_some(end)
    }
}

/// `text` without the `sent` values, whatever their case.
pub(super) fn without(text: &str, sent: &[Sent]) -> String {
    let mut found: Vec<(usize, usize)> = Vec::new();
    for view in views(text) {
        for value in sent {
            for at in 0..view.len() {
                found.extend(value.end(&view, at).map(|end| (view[at].start, view[end - 1].end)));
            }
        }
    }
    found.sort_unstable();
    let (mut out, mut done) = (String::new(), 0);
    for (start, end) in found {
        // overlapping places are one, so nothing stays of the longer of two values
        if out.is_empty() || start > done {
            out.push_str(&text[done..start]);
            out.push_str(HIDDEN);
        }
        done = done.max(end);
    }
    out.push_str(&text[done..]);
    out
}

/// A character as a reading of the text gives it, and the bytes of the text it stands for.
#[derive(Clone, Copy, PartialEq)]
struct Char {
    c: char,
    start: usize,
    end: usize,
}

/// The readings of `text`: as it is, and with every [`Decoder`] applied, also one after the other.
fn views(text: &str) -> Vec<Vec<Char>> {
    let mut all = vec![text.char_indices().map(|(i, c)| Char { c, start: i, end: i + c.len_utf8() }).collect::<Vec<_>>()];
    let mut from = 0;
    for _ in 0..2 {
        let known = all.len();
        for i in from..known {
            for decoder in [percent as Decoder, html, backslash] {
                let view = decoded(&all[i], decoder);
                if !all.contains(&view) {
                    all.push(view);
                }
            }
        }
        from = known;
    }
    all
}

/// The character that an escape at the beginning of the text stands for, and the length of the escape.
type Decoder = fn(&[Char]) -> Option<(char, usize)>;

fn decoded(text: &[Char], decoder: Decoder) -> Vec<Char> {
    let (mut out, mut i) = (Vec::with_capacity(text.len()), 0);
    while i < text.len() {
        let (c, n) = decoder(&text[i..]).unwrap_or((text[i].c, 1));
        out.push(Char { c, start: text[i].start, end: text[i + n - 1].end });
        i += n;
    }
    out
}

/// `%2F`, and several of them for one character beyond ASCII
fn percent(text: &[Char]) -> Option<(char, usize)> {
    let byte = |i: usize| (text.get(3 * i)?.c == '%').then(|| number(text.get(3 * i + 1..3 * i + 3)?, 16)).flatten().and_then(|n| u8::try_from(n).ok());
    let first = byte(0)?;
    let len = if first < 0x80 { 1 } else { first.leading_ones() as usize };
    let bytes: Vec<u8> = (0..len.min(4)).map_while(byte).collect();
    Some((std::str::from_utf8(&bytes).ok()?.chars().next()?, 3 * len))
}

/// `&#47;`, `&#x2F;`, `&sol;`
fn html(text: &[Char]) -> Option<(char, usize)> {
    const NAMES: [(&str, char); 37] = [
        ("amp", '&'),
        ("lt", '<'),
        ("gt", '>'),
        ("quot", '"'),
        ("apos", '\''),
        ("nbsp", ' '),
        ("shy", '\u{ad}'),
        ("plus", '+'),
        ("sol", '/'),
        ("bsol", '\\'),
        ("equals", '='),
        ("colon", ':'),
        ("semi", ';'),
        ("period", '.'),
        ("comma", ','),
        ("lowbar", '_'),
        ("hyphen", '-'),
        ("dash", '-'),
        ("percnt", '%'),
        ("num", '#'),
        ("excl", '!'),
        ("quest", '?'),
        ("ast", '*'),
        ("commat", '@'),
        ("dollar", '$'),
        ("lpar", '('),
        ("rpar", ')'),
        ("lsqb", '['),
        ("rsqb", ']'),
        ("lcub", '{'),
        ("rcub", '}'),
        ("verbar", '|'),
        ("vert", '|'),
        ("grave", '`'),
        ("tab", '\t'),
        ("newline", '\n'),
        ("zerowidthspace", '\u{200b}'),
    ];
    if text.first()?.c != '&' {
        return None;
    }
    let len = text.iter().take(18).position(|c| c.c == ';')?;
    let inner = &text[1..len];
    let c = match inner.first()?.c {
        '#' if matches!(inner.get(1)?.c, 'x' | 'X') => char::from_u32(number(&inner[2..], 16)?)?,
        '#' => char::from_u32(number(&inner[1..], 10)?)?,
        _ => {
            let name: String = inner.iter().map(|c| c.c.to_ascii_lowercase()).collect();
            NAMES.iter().find(|(n, _)| *n == name)?.1
        }
    };
    Some((c, len + 1))
}

/// The escapes of JSON and of programs that quote like it: `\/`, `\n`, `\x2f`, `\u002f`
fn backslash(text: &[Char]) -> Option<(char, usize)> {
    if text.first()?.c != '\\' {
        return None;
    }
    let unit = |at: usize| (text.get(at)?.c == '\\' && text.get(at + 1)?.c == 'u').then(|| number(text.get(at + 2..at + 6)?, 16)).flatten();
    match text.get(1)?.c {
        'u' => {
            let first = unit(0)?;
            match char::from_u32(first) {
                Some(c) => Some((c, 6)),
                // two halves of one character
                None => char::decode_utf16([first as u16, unit(6)? as u16]).next()?.ok().map(|c| (c, 12)),
            }
        }
        'x' => Some((char::from_u32(number(text.get(2..4)?, 16)?)?, 4)),
        'n' => Some(('\n', 2)),
        'r' => Some(('\r', 2)),
        't' => Some(('\t', 2)),
        'b' => Some(('\u{8}', 2)),
        'f' => Some(('\u{c}', 2)),
        c => c.is_ascii_punctuation().then_some((c, 2)),
    }
}

fn number(digits: &[Char], radix: u32) -> Option<u32> {
    if digits.is_empty() || digits.len() > 8 {
        return None;
    }
    digits.iter().try_fold(0u32, |n, d| n.checked_mul(radix)?.checked_add(d.c.to_digit(radix)?))
}

/// One character for both cases, enough to compare by
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn without_fillers(value: &str) -> Vec<char> {
    value.chars().filter(|c| !is_filler(*c)).map(fold).collect()
}

/// What stands between the characters of a value without being part of it: breaks, spaces, soft hyphens, invisible characters.
fn is_filler(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// A hyphen at the end of a line
fn is_hyphenation(text: &[Char], i: usize) -> bool {
    matches!(text[i].c, '-' | '\u{2010}') && text.get(i + 1).is_some_and(|c| matches!(c.c, '\n' | '\r'))
}
