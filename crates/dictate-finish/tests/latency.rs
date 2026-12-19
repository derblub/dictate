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

//! Bar B5 of `PLAN-german-commands.md`: p99 wall time of the local stage without AI for a 300-word synthetic dictation,
//! over 1,000 runs. Ignored by default because timing depends on the machine; run it on a release build:
//! `cargo test --release -p dictate-finish --test latency -- --ignored --nocapture`.

use dictate_finish::{process, FinishOptions, Lang, Language, Region};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const PARTS: &[&str] = &[
    "Sehr geehrte Damen und Herren Komma neuer Absatz",
    "wir haben den Bericht gelesen Punkt",
    "Der Punkt ist wichtig und die neue Zeile bleibt leer Punkt",
    "Kommst du morgen Fragezeichen neue Zeile",
    "Bitte mitbringen Doppelpunkt Stifte Komma Papier Komma Kreide Punkt",
    "Es regnet Strichpunkt wir bleiben zu Hause Punkt",
    "Das ist ein großes Fragezeichen für uns alle Punkt",
    "Wir kommen später an Punkt",
    "Das kostet vierundzwanzig Euro neunzig und wir treffen uns um acht Uhr fünfzehn Punkt",
    "Am fünften Mai zweitausendachtundzwanzig kamen fünfundzwanzigtausend Leute Punkt",
    "Version zwei Punkt eins hat fünfzig Prozent mehr Seiten Punkt",
    "Sie sagte Anführungszeichen auf ja Anführungszeichen zu Komma und ging Punkt",
    "Die Liste Klammer auf Stand Mai Klammer zu ist fertig Punkt",
    "Die Lehrer Doppelpunkt innen kommen und ja Schrägstrich nein Auslassungspunkte",
];

/// The part G4 adds: `ß`, a place of the `St.` list, the Denglisch list and a Sankt that is no place.
const G4_PARTS: &[&str] = &[
    "Wir fahren nach Sankt Gallen und lesen die Straße Punkt",
    "Die E Mail und der Merge Request sind groß Punkt",
    "Am Sankt Martins Tag gießen wir die Pflanzen Punkt",
];

/// A synthetic German dictation of exactly 300 words with commands (also brackets, quotes and gender forms), determiners, numbers and plain text.
/// `with_g4` replaces the tail of the cycle by [`G4_PARTS`] so the text still has 300 words.
fn dictation(with_g4: bool) -> String {
    let parts: Vec<&str> = if with_g4 { PARTS.iter().chain(G4_PARTS).copied().collect() } else { PARTS.to_vec() };
    let words: Vec<&str> = parts.iter().flat_map(|p| p.split_whitespace()).cycle().take(300).collect();
    words.join(" ")
}

fn measure(text: &str, lang: Lang) -> (Duration, Duration, Duration) {
    assert_eq!(text.split_whitespace().count(), 300);
    let replacements = BTreeMap::new();
    let opts = FinishOptions {
        voice_commands: true,
        format_numbers: true,
        vocabulary: true,
        replacements: &replacements,
        profiles_enabled: false,
        profiles: &[],
        trailing_space: true,
        default_ai_mode: "",
        lang,
    };
    // Warm-up, also builds any lazily built tables
    for _ in 0..50 {
        std::hint::black_box(process(&opts, text, None, None, None));
    }
    let mut times: Vec<Duration> = (0..1000)
        .map(|_| {
            let t = Instant::now();
            std::hint::black_box(process(&opts, std::hint::black_box(text), None, None, None));
            t.elapsed()
        })
        .collect();
    times.sort();
    (times[499], times[989], times[999])
}

#[test]
#[ignore = "timing; run with --ignored on a release build"]
fn local_stage_p99_for_300_words() {
    // The text of G1 to G3 (the baseline of the earlier measurements) and the text with the G4 stages, in DE and CH
    let german = |region| Lang { language: Language::German, region };
    for (name, text, lang) in [
        ("G3 text, DE", dictation(false), german(Region::De)),
        ("G4 text, DE", dictation(true), german(Region::De)),
        ("G4 text, AT", dictation(true), german(Region::At)),
        ("G4 text, CH", dictation(true), german(Region::Ch)),
    ] {
        let (p50, p99, max) = measure(&text, lang);
        println!("{name}: local stage, 300 words, 1000 runs: p50 {p50:?}, p99 {p99:?}, max {max:?}");
        assert!(p99 <= Duration::from_millis(1), "{name}: p99 {p99:?} over the 1 ms budget of B5");
    }

    // The stage of G4 alone (regional spelling and the built-in lists) on the typed text, to see its share
    let typed = match dictate_finish::commands::apply(&dictation(true), german(Region::Ch)) {
        dictate_finish::commands::Outcome::Text(t) => t,
        dictate_finish::commands::Outcome::Undo => unreachable!("the dictation is no undo"),
    };
    let mut times: Vec<Duration> = (0..1000)
        .map(|_| {
            let t = Instant::now();
            std::hint::black_box(dictate_finish::spelling::apply(std::hint::black_box(&typed), german(Region::Ch)));
            t.elapsed()
        })
        .collect();
    times.sort();
    println!("spelling stage alone, CH, 1000 runs: p50 {:?}, p99 {:?}, max {:?}", times[499], times[989], times[999]);
}

/// Wall time of the local stage for `text` over `runs` runs after a warm-up: p50, p99 and the maximum.
fn timed(text: &str, lang: Lang, runs: usize) -> (Duration, Duration, Duration) {
    let replacements = BTreeMap::new();
    let opts = FinishOptions {
        voice_commands: true,
        format_numbers: true,
        vocabulary: true,
        replacements: &replacements,
        profiles_enabled: false,
        profiles: &[],
        trailing_space: true,
        default_ai_mode: "",
        lang,
    };
    std::hint::black_box(process(&opts, text, None, None, None));
    let mut times: Vec<Duration> = (0..runs)
        .map(|_| {
            let t = Instant::now();
            std::hint::black_box(process(&opts, std::hint::black_box(text), None, None, None));
            t.elapsed()
        })
        .collect();
    times.sort();
    (times[runs / 2], times[runs * 99 / 100 - 1], times[runs - 1])
}

/// Review of PR #95 (B1): a recognizer comma after `Klammer` (`Klammer, auf`) opens a bracket only before a closing
/// phrase. That check must stay linear: many comma openers without a closer, and a long dictation with them, stay within
/// the budget of B5 (1 ms per 300 words), scaled to their length.
#[test]
#[ignore = "timing; run with --ignored on a release build"]
fn comma_openers_stay_linear() {
    let de = Lang { language: Language::German, region: Region::De };
    let openers = |n: usize| vec!["Die Klammer, auf Wiedersehen"; n].join(" ");
    // A few openers first: before the fix the time doubled with each one
    for n in [12, 16] {
        let (p50, _, max) = timed(&openers(n), de, 20);
        println!("{n} comma openers, no closer ({} words): p50 {p50:?}, max {max:?}", 4 * n);
    }
    let long: Vec<&str> = PARTS
        .iter()
        .chain(["Die Klammer, auf Wiedersehen", "Setz Anführungszeichen, auf jeden Fall Punkt"].iter())
        .flat_map(|p| p.split_whitespace())
        .cycle()
        .take(2000)
        .collect();
    for (name, text) in [("200 comma openers, no closer", openers(200)), ("2,000 words with comma openers", long.join(" "))] {
        let words = text.split_whitespace().count();
        let (p50, p99, max) = timed(&text, de, 200);
        let budget = Duration::from_micros(1000 * words as u64 / 300);
        println!("{name} ({words} words), 200 runs: p50 {p50:?}, p99 {p99:?}, max {max:?}, budget {budget:?}");
        assert!(p99 <= budget / 2, "{name}: p99 {p99:?} over half the budget {budget:?}");
    }
}

/// Review of PR #95, S3: the list check of a comma series of digits (`null eins, zwei, …`) walks the series once, so a
/// long series stays linear, as a digit string and as a list that ends in `und` and a number.
#[test]
#[ignore = "timing; run with --ignored on a release build"]
fn comma_digit_series_stay_linear() {
    let de = Lang { language: Language::German, region: Region::De };
    let digits = ["eins", "zwei", "drei", "vier", "fünf", "sechs", "sieben", "acht", "neun"];
    let series = |n: usize, list: bool| {
        let mut words = vec!["null".to_string(), "eins,".to_string()];
        words.extend(digits.iter().cycle().take(n - if list { 4 } else { 2 }).map(|d| format!("{d},")));
        if list {
            words.extend(["drei".to_string(), "und".to_string()]);
        }
        let last = words.pop().expect("words").trim_end_matches(',').to_string();
        words.push(last);
        if list {
            words.push("vier".into());
        }
        words.join(" ")
    };
    for list in [false, true] {
        let (small, _, _) = timed(&series(1000, list), de, 100);
        let (p50, p99, max) = timed(&series(2000, list), de, 100);
        let budget = Duration::from_micros(1000 * 2000 / 300);
        println!("comma series of digits (list: {list}): 1,000 words p50 {small:?}; 2,000 words p50 {p50:?}, p99 {p99:?}, max {max:?}");
        assert!(p50 < small * 3, "list {list}: 2,000 words take {p50:?}, 1,000 words {small:?}: not linear");
        assert!(p99 <= budget / 2, "list {list}: p99 {p99:?} over half the budget {budget:?}");
    }
}
