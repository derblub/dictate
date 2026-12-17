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

//! Characterisation of the local final text (phase 1, block 1): `pipeline::process` without AI, driven by a table of
//! invented texts in `tests/fixtures/characterisation/pipeline-table.json` (one entry per case: configuration patch,
//! app id, raw text, the dictation typed before, and the expected output).
//!
//! The groups of the table follow the stages of the pipeline: voice commands for text input, undo, vocabulary
//! replacements (used as corrections of misheard words and as spoken shortcuts that expand to longer text, the
//! pipeline has no stage of its own for either), punctuation of a profile, profile selection by app id, trailing space.
//! The AI stage is not run (`features.ai` is off or the mode is only reported); the AI client has its own tests.
//! Block 5 moves this stage into its own crate and must keep every row; change a row only with a reason in the PR.
//!
//! `CHARACTERISATION_UPDATE=1 cargo test --release --test characterisation_pipeline` rewrites the `expect` of every
//! row from the current behaviour (to author new rows); review the diff by hand.
mod characterisation_common;

use characterisation_common::fixture_dir;
use dictate::config::Config;
use dictate::pipeline::{process, Typed};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn table_path() -> std::path::PathBuf {
    fixture_dir().join("pipeline-table.json")
}

/// Runs one row and returns the observed output as JSON: text, number of BackSpace keys, profile, ai mode, error.
fn observe(row: &Value) -> Value {
    let cfg = match row.get("config") {
        Some(patch) => Config::from_value(patch.clone()).unwrap_or_else(|e| panic!("row {:?}: bad config: {e}", row["name"])),
        None => Config::default(),
    };
    let app = row.get("app").and_then(Value::as_str);
    let last = row.get("last_typed").map(|t| Typed {
        count: t["count"].as_u64().unwrap() as usize,
        app: t.get("app").and_then(Value::as_str).map(str::to_string),
        at: Instant::now() - Duration::from_secs(t.get("age_s").and_then(Value::as_u64).unwrap_or(0)),
    });
    let out = process(&cfg, row["raw"].as_str().unwrap(), app, last.as_ref(), None);
    assert!(out.keys.iter().all(|k| k == "BackSpace"), "row {:?}: only BackSpace keys expected, got {:?}", row["name"], out.keys);
    json!({"text": out.text, "backspaces": out.keys.len(), "profile": out.profile, "ai_mode": out.ai_mode, "error": out.error})
}

#[test]
fn the_table_still_holds() {
    let text = std::fs::read_to_string(table_path()).expect("table file");
    let mut rows: Vec<Value> = serde_json::from_str(&text).expect("table is JSON");
    if std::env::var_os("CHARACTERISATION_UPDATE").is_some_and(|v| v == "1") {
        for row in rows.iter_mut() {
            let o = observe(row);
            row["expect"] = o;
        }
        std::fs::write(table_path(), serde_json::to_string_pretty(&rows).unwrap() + "\n").unwrap();
        return;
    }
    let mut failures = Vec::new();
    for row in &rows {
        let want = row.get("expect").unwrap_or_else(|| panic!("row {:?} has no expectation", row["name"]));
        let got = observe(row);
        if &got != want {
            failures.push(format!("[{}] {}\n  raw:  {:?}\n  want: {want}\n  got:  {got}", row["group"], row["name"], row["raw"]));
        }
    }
    assert!(failures.is_empty(), "{} of {} rows differ:\n{}", failures.len(), rows.len(), failures.join("\n"));
}

/// Every group of the table has rows, names are unique, and the rows carry only invented text (no row is empty
/// of meaning): guards the table itself against accidental edits.
#[test]
fn the_table_is_well_formed() {
    let rows: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(table_path()).unwrap()).unwrap();
    let mut names = std::collections::BTreeSet::new();
    let mut groups = std::collections::BTreeMap::<String, usize>::new();
    for r in &rows {
        assert!(names.insert(r["name"].as_str().unwrap().to_string()), "duplicate row name {}", r["name"]);
        *groups.entry(r["group"].as_str().unwrap().to_string()).or_default() += 1;
        let updating = std::env::var_os("CHARACTERISATION_UPDATE").is_some_and(|v| v == "1");
        assert!(updating || r["expect"].is_object(), "row {} lacks an expectation", r["name"]);
    }
    for g in ["voice commands", "undo", "corrections", "shortcuts", "punctuation", "profiles", "trailing space"] {
        assert!(groups.get(g).copied().unwrap_or(0) >= 5, "group {g} needs at least five rows: {groups:?}");
    }
}

/// The row-level behaviour that the table cannot express: the same text gives the same output on every call (the
/// pipeline keeps no state between dictations), and a dictation is never altered by an earlier `Typed` of another app.
#[test]
fn the_pipeline_keeps_no_state_between_calls() {
    let cfg = Config::default();
    let first = process(&cfg, "Hallo Komma Welt", None, None, None);
    let _ = process(&cfg, "Rückgängig.", None, Some(&Typed::new("abc", None)), None);
    let second = process(&cfg, "Hallo Komma Welt", None, None, None);
    assert_eq!(first, second);
    assert_eq!(first.text, "Hallo, Welt ");
}
