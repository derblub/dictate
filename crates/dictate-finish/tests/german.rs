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

fn text(o: Outcome) -> String {
    match o {
        Outcome::Text(t) => t.replace(KEEP, ""),
        Outcome::Undo => "<undo>".into(),
    }
}

/// Failures of the set with some rules switched off: (id, region, input, expected, actual).
fn failures(off: &[Rule]) -> Vec<(String, Region, String, String, String)> {
    let mut v = Vec::new();
    for r in rows() {
        for &reg in &r.regions {
            let got = text(apply_without(&r.input, german(reg), off));
            if got != r.expected {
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
            let got = text(apply(&r.input, german(reg)));
            let e = per_class.entry(r.class.as_str()).or_default();
            e.0 += 1;
            let swiss_eszett = r.all_regions && reg == Region::Ch && got.contains('ß');
            if got != r.expected || swiss_eszett {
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
            let got = text(apply(&input, german(reg)));
            if first_word(&got) != first_word(&expected) {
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
            let got = text(apply(line, german(reg)));
            if got != line {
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
            let got = text(apply(&r.input, both(reg)));
            if got != expected {
                bad.push(format!("{} [{reg:?}] {:?} -> {got:?}", r.id, r.input));
            }
        }
    }
    for line in NO_COMMANDS.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let got = text(apply(line, both(Region::De)));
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
                assert_eq!(text(apply(input, en)), want);
            }
            assert!(pairs.iter().any(|(i, want)| text(apply_without(i, en, &[rule])) != *want), "no English row needs {rule:?}");
            continue;
        }
        let f = failures(&[rule]);
        assert!(!f.is_empty(), "no row of set.tsv needs {rule:?}");
    }
}
