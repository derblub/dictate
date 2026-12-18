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

use dictate_finish::{process, FinishOptions};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// A synthetic German dictation of exactly 300 words with commands (also brackets, quotes and gender forms), determiners, numbers and plain text.
fn dictation() -> String {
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
    let words: Vec<&str> = PARTS.iter().flat_map(|p| p.split_whitespace()).cycle().take(300).collect();
    words.join(" ")
}

#[test]
#[ignore = "timing; run with --ignored on a release build"]
fn local_stage_p99_for_300_words() {
    let text = dictation();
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
        lang: dictate_finish::Lang::from_code("de"),
    };
    // Warm-up, also builds any lazily built tables
    for _ in 0..50 {
        std::hint::black_box(process(&opts, &text, None, None, None));
    }
    let mut times: Vec<Duration> = (0..1000)
        .map(|_| {
            let t = Instant::now();
            std::hint::black_box(process(&opts, std::hint::black_box(&text), None, None, None));
            t.elapsed()
        })
        .collect();
    times.sort();
    let p50 = times[499];
    let p99 = times[989];
    println!("local stage, 300 words, 1000 runs: p50 {p50:?}, p99 {p99:?}, max {:?}", times[999]);
    assert!(p99 <= Duration::from_millis(1), "p99 {p99:?} over the 1 ms budget of B5");
}
