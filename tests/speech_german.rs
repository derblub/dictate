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

//! Synthetic German set through the whole chain (GPU, Pulse): the spoken rows of
//! `crates/dictate-finish/tests/german/set.tsv` (commands, numbers, places, regions; chosen and read by local voices with
//! `scripts/synth-german-testset.py`, `PLAN-german-commands.md` 6.3 and M7) run like the recordings of `speech_testset.rs`:
//! virtual Pulse source, own daemon with its own socket and configuration, `start`/`stop` like holding Mod+e. One daemon per
//! region (the rows of AT and CH run with that region).
//! `cargo test --release --test speech_german -- --ignored --nocapture --test-threads=1` (or `scripts/check.sh --only speech`)
//!
//! - Audio: `$DICTATE_GERMAN_DIR` (default `$DICTATE_TEST_ROOT/audio/german`, `index.tsv` and `<id>.wav`; 16 kHz mono).
//!   Without the folder the test skips. The sentences are synthetic: the result file and the output may hold them.
//! - Checks (per row, majority of `DICTATE_GERMAN_RUNS` runs, odd, default 3, stops once settled): `marks` (punctuation and
//!   line breaks in the order of the expected text, as in `speech_testset.rs`, except one final period the recognizer adds
//!   to a text that has none: `marks_match`) and `start` (the first word of the
//!   expected text is the first word of the typed text, bar B4). `exact` (equal text, same final period rule) and the CER are reported only: what the
//!   recognizers write for a command or a number class is measurement M1.
//! - Known misses: `tests/speech/german-known-misses.tsv` names every (engine, row, check) that fails reproducibly with its
//!   cause. A failure that is not listed fails the test; a listed one that passes is reported and should be removed.
//!   The file is never edited to make a run green: a new line needs a cause found in the output.
//! - Result per run as TSV to `$DICTATE_SPEECH_OUT` (default `$DICTATE_TEST_ROOT/logs/speech/german-<time>.tsv`).
//! - `DICTATE_SPEECH_ENGINE_MODEL=<model>` runs the same rows with another model: a Parakeet folder (build with
//!   `--features onnx`) or a ggml file.
//! - `DICTATE_GERMAN_IDS=a01,n01` only these rows (diagnosis).
//! - `german_replay` (no audio, no GPU): `DICTATE_GERMAN_REPLAY=<result file>` types the recorded raw texts of a former
//!   run again with the local stage of this tree and gives the same verdict, so a change of the stage can be checked
//!   against what the recognizers really wrote (block G6).

mod daemon_common;
mod pulse_common;
mod speech_text;
mod test_root;

use dictate::config::Config;
use pulse_common::{wav_ms, E2e};
use speech_text::{char_errors, char_errors_blind, marks, prompt_from_env, start_ok};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

const SET: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/crates/dictate-finish/tests/german/set.tsv");
const KNOWN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/speech/german-known-misses.tsv");
const LEAD_MS: u64 = 150;
const STOP_AFTER_MS: u64 = 300;
const RUNS: usize = 3;

struct Row {
    id: String,
    class: String,
    /// Region the row was read for and runs in (`DE`, `AT`, `CH`)
    region: String,
    voice: String,
    expected: String,
}

fn engine_model() -> Option<String> {
    std::env::var("DICTATE_SPEECH_ENGINE_MODEL").ok().filter(|m| !m.is_empty())
}

fn engine_name() -> &'static str {
    // Parakeet is a folder of ONNX files, Whisper a single ggml file (`DICTATE_SPEECH_ENGINE_MODEL` may name either)
    if engine_model().is_some_and(|m| m.to_lowercase().contains("parakeet")) {
        "parakeet"
    } else {
        "whisper"
    }
}

/// Rows of the audio folder (`index.tsv`) with their expected text from the set file.
fn parse_rows(set: &str, index: &str) -> Vec<Row> {
    let mut expected = BTreeMap::new();
    for line in set.lines().filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("id\t")) {
        let c: Vec<&str> = line.split('\t').collect();
        assert!(c.len() >= 5, "set.tsv: expected at least 5 columns: {line:?}");
        expected.insert(c[0].to_string(), (c[2].to_string(), c[4].replace("\\n", "\n")));
    }
    index
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with("id\t"))
        .map(|line| {
            let c: Vec<&str> = line.split('\t').collect();
            assert!(c.len() >= 3, "index.tsv: expected id, region, voice: {line:?}");
            let (class, exp) = expected.get(c[0]).unwrap_or_else(|| panic!("index.tsv: row {} is not in set.tsv", c[0]));
            Row { id: c[0].into(), class: class.clone(), region: c[1].into(), voice: c[2].into(), expected: exp.clone() }
        })
        .collect()
}

/// (engine, id, check) → cause
fn parse_known(text: &str) -> BTreeMap<(String, String, String), String> {
    let mut m = BTreeMap::new();
    for line in text.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#') && !l.starts_with("engine\t")) {
        let c: Vec<&str> = line.split('\t').collect();
        assert_eq!(c.len(), 4, "german-known-misses.tsv: expected engine, id, check, cause: {line:?}");
        assert!(["whisper", "parakeet"].contains(&c[0]) && ["marks", "start"].contains(&c[2]), "german-known-misses.tsv: {line:?}");
        assert!(!c[3].trim().is_empty(), "german-known-misses.tsv: a miss needs its cause: {line:?}");
        assert!(m.insert((c[0].into(), c[1].into(), c[2].into()), c[3].into()).is_none(), "german-known-misses.tsv: duplicate {line:?}");
    }
    m
}

/// The typed text without a single final period that the recognizer added to an expected text that has none. The expected
/// texts are what the stage writes for a text without a final period; a recognizer ends most sentences with one, which is
/// no mistake of a command.
fn without_recognizer_period<'a>(expected: &str, text: &'a str) -> &'a str {
    let text = text.trim_end_matches(' ');
    if expected.ends_with(['.', '?', '!']) {
        text
    } else {
        text.strip_suffix('.').unwrap_or(text)
    }
}

/// `marks` of the typed text equal those of the expected text, apart from that final period.
fn marks_match(expected: &str, text: &str) -> bool {
    marks(expected) == marks(without_recognizer_period(expected, text))
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n")
}

/// Pass and fail counts of one check over the runs of one row
#[derive(Clone, Copy, Default)]
struct Tally {
    pass: usize,
    fail: usize,
}

impl Tally {
    fn add(&mut self, ok: bool) {
        if ok {
            self.pass += 1;
        } else {
            self.fail += 1;
        }
    }
    fn settled(&self, k: usize) -> bool {
        self.pass > k / 2 || self.fail > k / 2
    }
    fn ok(&self) -> bool {
        self.pass > self.fail
    }
}

#[test]
#[ignore]
fn german_set_over_pulse() {
    let dir = std::env::var_os("DICTATE_GERMAN_DIR").map(PathBuf::from).unwrap_or_else(|| test_root::audio("german"));
    let Ok(index) = std::fs::read_to_string(dir.join("index.tsv")) else {
        println!("SKIP: no synthetic German set in {} (scripts/synth-german-testset.py)", dir.display());
        return;
    };
    let mut rows = parse_rows(&std::fs::read_to_string(SET).unwrap(), &index);
    if let Ok(only) = std::env::var("DICTATE_GERMAN_IDS") {
        let only: Vec<&str> = only.split(',').map(str::trim).collect();
        rows.retain(|r| only.contains(&r.id.as_str()));
    }
    let wav = |r: &Row| dir.join(format!("{}.wav", r.id));
    let missing: Vec<&str> = rows.iter().filter(|r| !wav(r).is_file()).map(|r| r.id.as_str()).collect();
    assert!(missing.is_empty(), "audio missing in {}: {missing:?} (scripts/synth-german-testset.py)", dir.display());
    let k: usize = std::env::var("DICTATE_GERMAN_RUNS").ok().map(|v| v.parse().expect("DICTATE_GERMAN_RUNS: number")).unwrap_or(RUNS);
    assert!(k % 2 == 1, "DICTATE_GERMAN_RUNS must be odd (majority vote), got {k}");
    let known = parse_known(&std::fs::read_to_string(KNOWN).unwrap());
    let engine = engine_name();

    let mut marks_t = vec![Tally::default(); rows.len()];
    let mut start_t = vec![Tally::default(); rows.len()];
    let mut exact_t = vec![Tally::default(); rows.len()];
    let mut cer: Vec<(usize, usize)> = vec![(0, 0); rows.len()];
    let mut cer_blind: Vec<(usize, usize)> = vec![(0, 0); rows.len()];
    let mut last: Vec<(String, String)> = vec![(String::new(), String::new()); rows.len()];
    let mut tsv = format!(
        "# speech_german engine={engine} runs={k} audio={} prompt={:?}\nid\trun\tregion\tclass\tvoice\tmarks\tstart\texact\tcer\texpected\ttext\traw\tcer_blind\n",
        dir.display(),
        prompt_from_env()
    );
    for region in ["DE", "AT", "CH"] {
        let idx: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].region == region).collect();
        if idx.is_empty() {
            continue;
        }
        let mut cfg = Config::default();
        if let Some(model) = engine_model() {
            cfg.model = model;
        }
        cfg.features.ai = false;
        cfg.features.history = false;
        cfg.initial_prompt = prompt_from_env();
        cfg.region = region.into();
        let e = E2e::start(cfg);
        for round in 1..=k {
            for &i in &idx {
                if marks_t[i].settled(k) && start_t[i].settled(k) {
                    continue;
                }
                let r = &rows[i];
                let w = wav(r);
                let d = e.dictate(&w, LEAD_MS, wav_ms(&w), STOP_AFTER_MS, &format!("{}-{round}", r.id));
                let (m, s, x) =
                    (marks_match(&r.expected, &d.text), start_ok(&r.expected, &d.text), without_recognizer_period(&r.expected, &d.text) == r.expected);
                marks_t[i].add(m);
                start_t[i].add(s);
                exact_t[i].add(x);
                let (dist, len) = char_errors(&r.expected, &d.text);
                cer[i] = (cer[i].0 + dist, cer[i].1 + len);
                let blind = char_errors_blind(&r.expected, &d.text);
                cer_blind[i] = (cer_blind[i].0 + blind.0, cer_blind[i].1 + blind.1);
                let flag = |b: bool| if b { "ok" } else { "FAIL" };
                writeln!(
                    tsv,
                    "{}\t{round}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.3}\t{}\t{}\t{}\t{:.3}",
                    r.id,
                    r.region,
                    r.class,
                    r.voice,
                    flag(m),
                    flag(s),
                    flag(x),
                    dist as f64 / len.max(1) as f64,
                    esc(&r.expected),
                    esc(&d.text),
                    esc(&d.raw),
                    blind.0 as f64 / blind.1.max(1) as f64
                )
                .unwrap();
                last[i] = (d.text, d.raw);
            }
        }
        drop(e);
    }

    // Per class summary and the verdict against the known misses
    let mut by_class: BTreeMap<&str, [usize; 4]> = BTreeMap::new();
    let mut unexpected = Vec::new();
    let mut stale = Vec::new();
    let mut listed_seen = 0;
    for (i, r) in rows.iter().enumerate() {
        let c = by_class.entry(r.class.as_str()).or_default();
        c[0] += 1;
        c[1] += usize::from(marks_t[i].ok());
        c[2] += usize::from(start_t[i].ok());
        c[3] += usize::from(exact_t[i].ok());
        for (check, ok) in [("marks", marks_t[i].ok()), ("start", start_t[i].ok())] {
            let key = (engine.to_string(), r.id.clone(), check.to_string());
            match (ok, known.contains_key(&key)) {
                (false, true) => listed_seen += 1,
                (false, false) => {
                    unexpected.push(format!("{} ({}, region {}) {check}: expected {:?}, typed {:?}", r.id, r.class, r.region, r.expected, last[i].0))
                }
                (true, true) => stale.push(format!("{} {check}", r.id)),
                (true, false) => {}
            }
        }
    }
    println!("engine {engine}, {} row(s), runs up to {k}: per class rows / marks ok / start ok / exact", rows.len());
    for (class, c) in &by_class {
        println!("  {class:<10} {:>3} {:>3} {:>3} {:>3}", c[0], c[1], c[2], c[3]);
    }
    let (dist, len) = cer.iter().fold((0, 0), |(d, l), x| (d + x.0, l + x.1));
    let (dist_blind, len_blind) = cer_blind.iter().fold((0, 0), |(d, l), x| (d + x.0, l + x.1));
    println!(
        "CER over all rows {:.4}, number-blind {:.4} (reported only), known misses seen {listed_seen}, listed but passing: {stale:?}",
        dist as f64 / len.max(1) as f64,
        dist_blind as f64 / len_blind.max(1) as f64
    );
    let out = std::env::var_os("DICTATE_SPEECH_OUT").map(PathBuf::from).unwrap_or_else(|| {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        test_root::root().join("logs/speech").join(format!("german-{secs}.tsv"))
    });
    if let Some(p) = out.parent() {
        std::fs::create_dir_all(p).unwrap();
    }
    std::fs::write(&out, tsv).unwrap();
    println!("results: {}", out.display());
    assert!(unexpected.is_empty(), "{} failure(s) not in german-known-misses.tsv:\n{}", unexpected.len(), unexpected.join("\n"));
}

/// The escaped text of a result file back to its characters ([`esc`]).
fn unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// The recorded raw texts of a former run (`DICTATE_GERMAN_REPLAY`, a result file of [`german_set_over_pulse`]) typed
/// again by the local stage of this tree, with the region of each row and the expectation of today's `set.tsv`. Every
/// recorded run of a row counts (majority as in the live test); the engine is read from the header line. The verdict
/// against `german-known-misses.tsv` is the one of the live test, plus the number of runs whose typed text changed.
#[test]
#[ignore]
fn german_replay() {
    let Some(path) = std::env::var_os("DICTATE_GERMAN_REPLAY") else {
        println!("SKIP: DICTATE_GERMAN_REPLAY names no result file of german_set_over_pulse");
        return;
    };
    let file = std::fs::read_to_string(&path).unwrap();
    let engine = file
        .lines()
        .next()
        .and_then(|h| h.split_whitespace().find_map(|f| f.strip_prefix("engine=")))
        .expect("first line: # speech_german engine=<engine> …")
        .to_string();
    let mut expected = BTreeMap::new();
    for line in std::fs::read_to_string(SET).unwrap().lines().filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("id\t")) {
        let c: Vec<&str> = line.split('\t').collect();
        expected.insert(c[0].to_string(), c[4].replace("\\n", "\n"));
    }
    let known = parse_known(&std::fs::read_to_string(KNOWN).unwrap());
    let mut tallies: BTreeMap<String, (Tally, Tally)> = BTreeMap::new();
    let (mut runs, mut changed) = (0, std::collections::BTreeSet::new());
    for line in file.lines().filter(|l| !l.starts_with('#') && !l.starts_with("id\t") && !l.is_empty()) {
        let c: Vec<&str> = line.split('\t').collect();
        assert!(c.len() >= 12, "result file: expected 12 columns: {line:?}");
        let (id, region, recorded, raw) = (c[0], c[2], unesc(c[10]), unesc(c[11]));
        let Some(exp) = expected.get(id) else { panic!("row {id} of the result file is not in set.tsv") };
        let mut cfg = Config::default();
        cfg.features.ai = false;
        cfg.features.history = false;
        cfg.region = region.into();
        let text = dictate::pipeline::process(&cfg, &raw, None, None, None).text;
        runs += 1;
        if text.trim_end() != recorded.trim_end() {
            changed.insert(id.to_string());
        }
        let t = tallies.entry(id.to_string()).or_default();
        t.0.add(marks_match(exp, &text));
        t.1.add(start_ok(exp, &text));
    }
    let (mut unexpected, mut stale, mut seen) = (Vec::new(), Vec::new(), 0);
    for (id, (m, st)) in &tallies {
        for (check, ok) in [("marks", m.ok()), ("start", st.ok())] {
            match (ok, known.contains_key(&(engine.clone(), id.clone(), check.to_string()))) {
                (false, true) => seen += 1,
                (false, false) => unexpected.push(format!("{id} {check}")),
                (true, true) => stale.push(format!("{id} {check}")),
                (true, false) => {}
            }
        }
    }
    println!("engine {engine}: {} rows, {runs} runs; rows that type another text than recorded: {changed:?}", tallies.len());
    println!("known misses seen {seen}, listed but passing: {stale:?}");
    assert!(unexpected.is_empty(), "failures not in german-known-misses.tsv: {unexpected:?}");
}

/// Private recordings through the whole chain, for measurements that must not leave the machine (December dictations of
/// the author, the PolySchnack set; `PLAN-german-commands.md` M2 and M5). Every `*.wav` of `DICTATE_PRIVATE_DIR` is dictated
/// once in file order; the raw and the typed text of each go to the JSON lines file `DICTATE_PRIVATE_OUT` (mode 0600, outside
/// the repository); the output of the test names ids, lengths and times only, never a text. Nothing is copied: the audio is
/// read in place. `DICTATE_PRIVATE_REGION` (default `DE`), `DICTATE_SPEECH_ENGINE_MODEL` as above, `DICTATE_PRIVATE_IDS`
/// (comma list of file stems) selects files.
#[test]
#[ignore]
fn private_set_over_pulse() {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let (Some(dir), Some(out)) = (std::env::var_os("DICTATE_PRIVATE_DIR").map(PathBuf::from), std::env::var_os("DICTATE_PRIVATE_OUT").map(PathBuf::from))
    else {
        println!("SKIP: DICTATE_PRIVATE_DIR and DICTATE_PRIVATE_OUT are not set");
        return;
    };
    let only: Option<Vec<String>> = std::env::var("DICTATE_PRIVATE_IDS").ok().map(|v| v.split(',').map(|s| s.trim().to_string()).collect());
    let mut files: Vec<PathBuf> =
        std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "wav")).collect();
    files.sort();
    files.retain(|p| only.as_ref().is_none_or(|o| o.iter().any(|id| p.file_stem().is_some_and(|s| s.to_string_lossy() == *id))));
    assert!(!files.is_empty(), "no .wav files selected in {}", dir.display());
    let mut cfg = Config::default();
    if let Some(model) = engine_model() {
        cfg.model = model;
    }
    cfg.features.ai = false;
    cfg.features.history = false;
    cfg.initial_prompt = prompt_from_env();
    cfg.region = std::env::var("DICTATE_PRIVATE_REGION").unwrap_or_else(|_| "DE".into());
    let e = E2e::start(cfg);
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&out).unwrap();
    for w in &files {
        let id = w.file_stem().unwrap().to_string_lossy().to_string();
        let ms = wav_ms(w);
        let t = std::time::Instant::now();
        let d = e.dictate(w, LEAD_MS, ms, STOP_AFTER_MS, &format!("private-{id}"));
        let line = serde_json::json!({"id": id, "text": d.text, "raw": d.raw, "audio_ms": ms});
        writeln!(file, "{line}").unwrap();
        println!("{id}: audio {ms} ms, run {} ms, {} chars typed", t.elapsed().as_millis(), d.text.chars().count());
    }
    drop(e);
    println!("{} file(s) done, results in {} (private, mode 0600)", files.len(), out.display());
}

// Without audio (runs in the normal `cargo test`)

#[test]
fn known_misses_name_rows_of_the_set() {
    let set = std::fs::read_to_string(SET).unwrap();
    let ids: Vec<&str> = set.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split('\t').next()).collect();
    for ((engine, id, check), cause) in parse_known(&std::fs::read_to_string(KNOWN).unwrap()) {
        assert!(ids.contains(&id.as_str()), "{engine} {id} {check}: not a row of set.tsv ({cause})");
    }
}

#[test]
fn rows_take_expected_text_and_region_from_the_files() {
    let set = "id\tregion\tclass\tinput\texpected\tdecision\tnote\nx01\t*\tpunct\tHallo Punkt\tHallo.\t\t\nx02\tAT\tedit\tA neue Zeile B\tA\\nB\t\t\n";
    let index = "id\tregion\tvoice\tspoken\nx02\tAT\tv\tA neue Zeile B\nx01\tDE\tw\tHallo Punkt\n";
    let rows = parse_rows(set, index);
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].id.as_str(), rows[0].region.as_str(), rows[0].class.as_str(), rows[0].expected.as_str()), ("x02", "AT", "edit", "A\nB"));
    assert_eq!((rows[1].voice.as_str(), rows[1].expected.as_str()), ("w", "Hallo."));
}

#[test]
fn marks_ignore_only_a_recognizer_final_period() {
    assert!(marks_match("Das kostet 24,90 €", "Das kostet 24,90 €. "));
    assert!(marks_match("Hallo\nWelt", "Hallo\nWelt."));
    assert!(marks_match("Ende.\n\nWeiter", "Ende.\n\nWeiter."));
    assert!(marks_match("Wir kommen an.", "Wir kommen an. "));
    assert!(marks_match("Komm?", "Komm? "));
    // a missing mark, a further mark and a second final period are still differences
    assert!(!marks_match("Das passt, danke", "Das passt danke."));
    assert!(!marks_match("Hallo\nWelt", "Hallo Welt."));
    assert!(!marks_match("Wir kommen an.", "Wir kommen an"));
    assert!(!marks_match("Das ist fertig", "Das ist. fertig."));
}

#[test]
fn result_file_escapes_round_trip() {
    for s in ["Hallo\nWelt", "a\tb", "back\\slash", "Ende.\n\nWeiter", ""] {
        assert_eq!(unesc(&esc(s)), s);
    }
}

#[test]
fn majority_tally() {
    let mut t = Tally::default();
    assert!(!t.settled(3));
    t.add(true);
    t.add(false);
    assert!(!t.settled(3));
    t.add(true);
    assert!(t.settled(3) && t.ok());
    let mut u = Tally::default();
    u.add(false);
    u.add(false);
    assert!(u.settled(3) && !u.ok());
}
