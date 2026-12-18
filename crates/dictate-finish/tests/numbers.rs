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

//! Number stage of `PLAN-german-commands.md` (section 4.3, block G3): every German cardinal from 0 to 999,999 converts
//! back to its value, ordinals before a month become dates, and the profile `strip` keeps formatted numbers.
//!
//! The number words come from the same generator as the speech test (`tests/speech_testset.rs` of the main package), so
//! both sides agree on how a number is spoken.

use dictate_finish::commands::{apply, Outcome};
use dictate_finish::numbers::cardinal;
use dictate_finish::{process, FinishOptions, Lang, Language, ProfileCfg, Region, KEEP};
use std::collections::BTreeMap;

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

/// 1–99; `ein` instead of `eins` before another word part (as in `tests/speech_testset.rs`).
fn below_100(n: u64, standalone: bool) -> String {
    match n {
        0 => String::new(),
        1 if !standalone => "ein".into(),
        1..=19 => UNITS[n as usize].into(),
        _ if n.is_multiple_of(10) => TENS[(n / 10) as usize].into(),
        _ => format!("{}und{}", below_100(n % 10, false), TENS[(n / 10) as usize]),
    }
}

/// 1–999, `hundert` instead of `einhundert`.
fn below_1000(n: u64, standalone: bool) -> String {
    let (h, r) = (n / 100, n % 100);
    let head = match h {
        0 => String::new(),
        1 => "hundert".into(),
        _ => format!("{}hundert", below_100(h, false)),
    };
    head + &below_100(r, standalone)
}

/// German cardinal as one word, 0 to 999,999.
fn de_cardinal(n: u64) -> String {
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

/// Ordinal in the dative as after `am` (`dreiundzwanzigsten`, `dritten`).
fn de_ordinal(n: u64) -> String {
    match n {
        1 => "ersten".into(),
        3 => "dritten".into(),
        7 => "siebten".into(),
        8 => "achten".into(),
        2..=19 => de_cardinal(n) + "ten",
        _ => de_cardinal(n) + "sten",
    }
}

fn german(region: Region) -> Lang {
    Lang { language: Language::German, region }
}

fn text(s: &str, region: Region) -> String {
    match apply(s, german(region)) {
        Outcome::Text(t) => t.replace(KEEP, ""),
        Outcome::Undo => "<undo>".into(),
    }
}

/// The parser reads every cardinal back, and the stage writes it as digits from 13 on (grouped from five digits, D2)
/// and leaves 0 to 12 as words.
#[test]
fn every_cardinal_converts_back() {
    for n in 0..=999_999u64 {
        let word = de_cardinal(n);
        assert_eq!(cardinal(&word), Some(n), "{word}");
        // Swiss spelling reads the same
        assert_eq!(cardinal(&word.replace('ß', "ss")), Some(n), "{word}");
    }
    // Through the whole stage: every number below 2,000 and a spread over the rest (the full range runs above)
    let mut checked = 0;
    for n in (0..2000u64).chain((2000..=999_999).step_by(7)) {
        let word = de_cardinal(n);
        for region in [Region::De, Region::Ch] {
            let got = text(&format!("Es sind {word} Leute"), region);
            let number = got.strip_prefix("Es sind ").and_then(|r| r.strip_suffix(" Leute")).unwrap_or_else(|| panic!("{word}: {got:?}"));
            if n <= 12 {
                assert_eq!(number, word, "small numbers stay words");
                continue;
            }
            let sep = if region == Region::Ch { '\'' } else { '.' };
            let digits = n.to_string();
            assert_eq!(number.contains(sep), digits.len() >= 5, "{word}: {number}");
            assert_eq!(number.replace(sep, ""), digits, "{word}");
        }
        checked += 1;
    }
    assert!(checked > 140_000);
}

#[test]
fn every_day_before_a_month_is_a_date() {
    for d in 1..=31 {
        let ordinal = de_ordinal(d);
        for month in ["Jänner", "Feber", "März", "Dezember"] {
            assert_eq!(text(&format!("am {ordinal} {month}"), Region::At), format!("am {d}. {month}"));
        }
    }
}

fn strip_profile() -> ProfileCfg {
    ProfileCfg { name: "terminal".into(), match_class: vec!["kitty".into()], punctuation: "strip".into(), trailing_space: false, ..ProfileCfg::default() }
}

/// The profile `strip` removes the recognizer's marks but keeps every character of a formatted number (`KEEP`).
#[test]
fn strip_profile_keeps_formatted_numbers() {
    let replacements = BTreeMap::new();
    let profiles = [strip_profile()];
    for (region, input, want) in [
        (Region::At, "Am zweiten Jänner, um acht Uhr fünfzehn.", "am 2. Jänner um 8:15"),
        (Region::De, "Das kostet tausendzweihundert Euro fünfzig.", "das kostet 1.200,50 €"),
        (Region::De, "Version zwei Punkt eins, fünfzig Prozent.", "version 2.1 50 %"),
        (Region::Ch, "Das kostet zweitausendvierhundert Franken fünfzig.", "das kostet CHF 2'400.50"),
        (Region::Ch, "Um acht Uhr fünfzehn.", "um 8.15 Uhr"),
    ] {
        let opts = FinishOptions {
            voice_commands: true,
            format_numbers: true,
            vocabulary: false,
            replacements: &replacements,
            profiles_enabled: true,
            profiles: &profiles,
            trailing_space: false,
            default_ai_mode: "",
            lang: german(region),
        };
        assert_eq!(process(&opts, input, Some("kitty"), None, None).text, want, "{input}");
    }
}

/// English dictation has no number stage.
#[test]
fn english_dictation_keeps_number_words() {
    let en = Lang::from_code("en");
    let Outcome::Text(t) = apply("dreizehn Leute", en) else { panic!("text expected") };
    assert_eq!(t, "dreizehn Leute");
}
