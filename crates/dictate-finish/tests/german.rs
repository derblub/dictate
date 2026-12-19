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

//! German test set of the local stage (`PLAN-german-commands.md`, section 6): bar B1 (every row exact), the text part
//! of bar B4 (no swallowed sentence start), the no-command corpus and the rule-coverage test (section 5.4).
//!
//! All sentences are synthetic. On failure the test prints id, class, input, expected and actual text of the set; it
//! never sees dictations. Quick run: `cargo test --release -p dictate-finish --test german`.

use dictate_finish::commands::{apply, apply_without, Outcome};
use dictate_finish::rules::Rule;
use dictate_finish::spelling;
use dictate_finish::{Lang, Language, Region, KEEP};
use std::collections::BTreeMap;

const SET: &str = include_str!("german/set.tsv");
const NO_COMMANDS: &str = include_str!("german/no_commands.txt");
const ALL_REGIONS: [Region; 3] = [Region::De, Region::At, Region::Ch];

struct Row {
    id: String,
    regions: Vec<Region>,
    /// Region `*`: the row runs in DE, AT and CH, and the CH run must not contain `ß` (section 6.1)
    all_regions: bool,
    class: String,
    input: String,
    expected: String,
    decision: String,
}

fn region(code: &str) -> Region {
    match code {
        "DE" => Region::De,
        "AT" => Region::At,
        "CH" => Region::Ch,
        other => panic!("unknown region {other:?}"),
    }
}

fn rows() -> Vec<Row> {
    let mut lines = SET.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty());
    let header = lines.next().expect("header line");
    assert_eq!(header, "id\tregion\tclass\tinput\texpected\tdecision\tnote");
    let rows: Vec<Row> = lines
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            assert_eq!(c.len(), 7, "row needs 7 columns: {l:?}");
            let regions = if c[1] == "*" { ALL_REGIONS.to_vec() } else { c[1].split(',').map(|r| region(r.trim())).collect() };
            Row {
                id: c[0].into(),
                regions,
                all_regions: c[1] == "*",
                class: c[2].into(),
                input: c[3].into(),
                expected: c[4].replace("\\n", "\n"),
                decision: c[5].into(),
            }
        })
        .collect();
    let mut ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    ids.sort();
    let n = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), n, "duplicate ids in set.tsv");
    rows
}

fn version() -> u32 {
    let line = SET.lines().next().expect("version line");
    line.strip_prefix("# version ").and_then(|r| r.split_whitespace().next()).and_then(|v| v.parse().ok()).expect("first line: # version N (date)")
}

fn german(region: Region) -> Lang {
    Lang { language: Language::German, region }
}

/// The typed text of an outcome: the stage after the commands (regional spelling and the built-in lists, section 4.4
/// and 4.5) is part of it, as in `dictate_finish::process`.
fn text(o: Outcome, lang: Lang) -> String {
    text_without(o, lang, &[])
}

/// [`text`] with the rules `off` switched off in the spelling stage as well.
fn text_without(o: Outcome, lang: Lang, off: &[Rule]) -> String {
    match o {
        Outcome::Text(t) => spelling::apply_without(&t, lang, off).replace(KEEP, ""),
        Outcome::Undo => "<undo>".into(),
    }
}

/// What a row or corpus line must give in `region`: Switzerland writes `ss` for `ß` everywhere (section 4.4), so an
/// expectation with `ß` in a row of every region holds there with `ss`.
fn for_region(expected: &str, region: Region) -> String {
    if region == Region::Ch {
        expected.replace('ß', "ss").replace('ẞ', "SS")
    } else {
        expected.to_string()
    }
}

/// Failures of the set with some rules switched off: (id, region, input, expected, actual).
fn failures(off: &[Rule]) -> Vec<(String, Region, String, String, String)> {
    let mut v = Vec::new();
    for r in rows() {
        for &reg in &r.regions {
            let got = text_without(apply_without(&r.input, german(reg), off), german(reg), off);
            if got != for_region(&r.expected, reg) {
                v.push((format!("{} ({})", r.id, r.class), reg, r.input.clone(), r.expected.clone(), got));
            }
        }
    }
    v
}

#[test]
fn set_rows_exact() {
    assert_eq!(version(), 1);
    let rows = rows();
    let mut per_class: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let mut report = String::new();
    let mut runs = 0;
    for r in &rows {
        for &reg in &r.regions {
            runs += 1;
            let got = text(apply(&r.input, german(reg)), german(reg));
            let e = per_class.entry(r.class.as_str()).or_default();
            e.0 += 1;
            let swiss_eszett = r.all_regions && reg == Region::Ch && got.contains('ß');
            if got != for_region(&r.expected, reg) || swiss_eszett {
                e.1 += 1;
                report
                    .push_str(&format!("{} [{reg:?}] class {}\n  input    {:?}\n  expected {:?}\n  actual   {:?}\n", r.id, r.class, r.input, r.expected, got));
            }
        }
    }
    let failed: usize = per_class.values().map(|(_, f)| f).sum();
    let counts: Vec<String> = per_class.iter().map(|(c, (n, f))| format!("{c} {}/{n}", n - f)).collect();
    assert!(failed == 0, "{failed} of {runs} runs failed ({})\n{report}", counts.join(", "));
    println!("german set v{}: {} rows, {runs} runs exact ({})", version(), rows.len(), counts.join(", "));
}

/// The harness runs the commands and the stage behind them by hand; `dictate_finish::process` must give the same text
/// for every row, so the order of the stages (commands, regional spelling, vocabulary) holds in the real pipeline too.
#[test]
fn process_gives_the_text_of_the_set() {
    let replacements = BTreeMap::new();
    let mut bad = Vec::new();
    for r in rows().into_iter().filter(|r| r.expected != "<undo>") {
        for &reg in &r.regions {
            let opts = dictate_finish::FinishOptions {
                voice_commands: true,
                format_numbers: true,
                vocabulary: true,
                replacements: &replacements,
                profiles_enabled: false,
                profiles: &[],
                trailing_space: false,
                default_ai_mode: "",
                lang: german(reg),
            };
            let got = dictate_finish::process(&opts, &r.input, None, None, None).text;
            let want = text(apply(&r.input, german(reg)), german(reg));
            if got != want {
                bad.push(format!("{} [{reg:?}] {:?}: process {got:?}, stages {want:?}", r.id, r.input));
            }
        }
    }
    assert!(bad.is_empty(), "{} rows differ between process and the stages\n{}", bad.len(), bad.join("\n"));
}

/// Review of PR #87, nit 10: the user's vocabulary comes after the built-in stages, in the whole pipeline. Rows of the
/// set run through `process` with a vocabulary; a swap of the stages or a missing key form shows here, not only in the
/// unit tests of the crate.
#[test]
fn vocabulary_wins_over_the_stages_in_process() {
    let replacements: BTreeMap<String, String> = [("Sankt Gallen", "Gallen (SG)"), ("E Mail", "Email"), ("Straße", "Weg"), ("Merge-Request", "MR")]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    let run = |input: &str, reg: Region| {
        let opts = dictate_finish::FinishOptions {
            voice_commands: true,
            format_numbers: true,
            vocabulary: true,
            replacements: &replacements,
            profiles_enabled: false,
            profiles: &[],
            trailing_space: false,
            default_ai_mode: "",
            lang: german(reg),
        };
        dictate_finish::process(&opts, input, None, None, None).text
    };
    for reg in ALL_REGIONS {
        assert_eq!(run("Wir fahren nach Sankt Gallen", reg), "Wir fahren nach Gallen (SG)", "{reg:?}");
        assert_eq!(run("Ich schicke dir eine E Mail", reg), "Ich schicke dir eine Email", "{reg:?}");
        assert_eq!(run("Der Merge Request ist offen", reg), "Der MR ist offen", "{reg:?}");
        // the key with ß matches in every region, also in Switzerland where the text has `ss` by then
        assert_eq!(run("Die Straße ist lang", reg), "Die Weg ist lang", "{reg:?}");
    }
    // without the key the list and the Swiss spelling apply
    assert_eq!(
        dictate_finish::process(
            &dictate_finish::FinishOptions {
                replacements: &BTreeMap::new(),
                vocabulary: true,
                voice_commands: true,
                format_numbers: true,
                profiles_enabled: false,
                profiles: &[],
                trailing_space: false,
                default_ai_mode: "",
                lang: german(Region::Ch)
            },
            "Die Straße",
            None,
            None,
            None
        )
        .text,
        "Die Strasse"
    );
}

fn first_word(s: &str) -> Option<String> {
    s.split_whitespace().next().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
}

/// Bar B4, text part: the first word of every row without an editing command, and of every corpus line, survives.
#[test]
fn no_swallowed_sentence_start() {
    let mut bad = Vec::new();
    let corpus = NO_COMMANDS.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).map(|l| (l.to_string(), l.to_string()));
    let set = rows().into_iter().filter(|r| r.class != "edit").map(|r| (r.input, r.expected));
    for (input, expected) in set.chain(corpus) {
        for reg in ALL_REGIONS {
            let got = text(apply(&input, german(reg)), german(reg));
            if first_word(&got) != first_word(&for_region(&expected, reg)) {
                bad.push(format!("[{reg:?}] {input:?} -> {got:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "B4: {} swallowed starts\n{}", bad.len(), bad.join("\n"));
}

/// Every command word used as an ordinary word passes unchanged (section 5.4).
#[test]
fn no_command_corpus_unchanged() {
    let mut bad = Vec::new();
    for line in NO_COMMANDS.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        for reg in ALL_REGIONS {
            let got = text(apply(line, german(reg)), german(reg));
            if got != for_region(line, reg) {
                bad.push(format!("[{reg:?}] {line:?} -> {got:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{} false commands\n{}", bad.len(), bad.join("\n"));
}

/// Rows whose text differs in `auto`: there the number stage leaves the recognizer's digits, `%` and times as they
/// are (review of PR #81, S8). Row id and the text in `auto`, the same in every region of the row.
const AUTO_DIFFERS: &[(&str, &str)] = &[
    ("n16", "Das kostet 24 Euro 90."),
    // Only the spoken cents change
    ("n21", "Das kostet 19 Euro 99"),
    ("n26", "Der Bus fährt um 8 Uhr 15"),
    ("n27", "Um 14.30 Uhr geht es los"),
    ("n28", "Das sind 50 Prozent"),
    ("n45", "Das kostet 24,90 Euro"),
    ("n46", "Das sind 50% mehr"),
    ("n51", "Das Auto kostet 1.200,50 Euro"),
    // The `St.` list and the Denglisch list work in German dictation only (decision D8)
    ("r05", "Wir fahren nach Sankt Gallen"),
    ("r20", "Sankt Moritz und Sankt Pölten liegen weit auseinander"),
    ("r21", "Wir fahren nach Sankt Johann im Pongau"),
    ("r25", "Sankt Gallen.\nWeiter"),
    ("r26", "Er wohnt (Sankt Gallen)"),
    ("r27", "sankt gallen und sankt moritz"),
    ("r30", "Wir fahren nach Sankt Gallen und lesen die Straße"),
    ("r31", "Sankt Anton an der Jessnitz und Sankt Anton an der Jeßnitz"),
    ("r32", "Wir fahren nach Sankt Paul im Lavanttal und Sankt Stefan-Afiesl"),
    ("r34", "Sankt Johann in Tirol und Sankt Johann im Pongau"),
    ("d02", "Der Merge Request ist offen"),
    ("d03", "Ich schicke dir eine E Mail"),
    ("d06", "Zwei E Mails und ein Pull Request sind da"),
    ("d07", "Die E Mail Adresse fehlt noch"),
    ("d08", "Der Merge Request.\nWeiter"),
    ("d10", "Die Mail kommt von einem E Mail Programm"),
    ("d11", "Die E Mail ist groß"),
    // G6: the Swiss thousands groups of recognizer digits and the recognizer forms of `St.` are German dictation only
    ("w26", "Es waren 25.000 Leute da."),
    ("w27", "Es kamen 1.250.000 Besucher."),
    ("w28", "Es waren 25 000 Leute da."),
    ("w34", "Wir fahren nach St Gallen und lesen die Strasse."),
    ("w35", "Sanktgallen.\nWeiter"),
];

/// With `language = "auto"` both tables are active and each context list applies to its own phrases, so every row
/// that does not depend on D1 (English single words) and every corpus line give the same text as in German dictation,
/// except the rows of [`AUTO_DIFFERS`].
#[test]
fn set_and_corpus_hold_in_auto() {
    let mut bad = Vec::new();
    let both = |region| Lang { language: Language::Both, region };
    for r in rows().into_iter().filter(|r| !r.decision.contains("D1")) {
        let expected = AUTO_DIFFERS.iter().find(|(id, _)| *id == r.id).map_or(r.expected.as_str(), |(_, t)| t);
        for &reg in &r.regions {
            let got = text(apply(&r.input, both(reg)), both(reg));
            if got != for_region(expected, reg) {
                bad.push(format!("{} [{reg:?}] {:?} -> {got:?}", r.id, r.input));
            }
        }
    }
    for line in NO_COMMANDS.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let got = text(apply(line, both(Region::De)), both(Region::De));
        if got != line {
            bad.push(format!("corpus {line:?} -> {got:?}"));
        }
    }
    assert!(bad.is_empty(), "{} differences in auto\n{}", bad.len(), bad.join("\n"));
}

/// Every idiom of rule 5 appears in a row or corpus line that keeps it as words, so a wrong or dead entry shows up
/// (review of PR #79, N4).
#[test]
fn every_idiom_is_exercised() {
    let kept: Vec<String> = rows()
        .into_iter()
        .filter(|r| r.input == r.expected)
        .map(|r| r.input)
        .chain(NO_COMMANDS.lines().filter(|l| !l.starts_with('#')).map(str::to_string))
        .map(|s| s.to_lowercase())
        .collect();
    for idiom in dictate_finish::rules::idioms() {
        assert!(kept.iter().any(|s| s.contains(&idiom)), "no unchanged row or corpus line uses the idiom {idiom:?}");
    }
}

/// Switching any rule off must break at least one row; a rule no row needs is dead or untested (section 5.4). The
/// English article rule never applies in German dictation, so English minimal pairs cover it.
#[test]
fn every_rule_is_needed() {
    for &rule in Rule::ALL {
        if rule == Rule::EnglishArticle {
            let en = Lang::from_code("en");
            let pairs = [("This is the period", "This is the period"), ("A comma is missing", "A comma is missing")];
            for (input, want) in pairs {
                assert_eq!(text(apply(input, en), en), want);
            }
            assert!(pairs.iter().any(|(i, want)| text(apply_without(i, en, &[rule]), en) != *want), "no English row needs {rule:?}");
            continue;
        }
        let f = failures(&[rule]);
        assert!(!f.is_empty(), "no row of set.tsv needs {rule:?}");
    }
}
