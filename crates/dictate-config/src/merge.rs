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

//! The changes that a program saves, worked into a file that somebody has edited since the program read it.

use serde_json::{Map, Value};

/// The lists that are a set of entries of their own: here the changes of both sides go together. In every other list the
/// entries belong together (the arguments of a command) or have fields and an order (profiles), so it counts as one value.
const SETS: &[&str] = &["blocklist", "typing.keyboard_only_app_ids", "vocabulary.terms", "actions.terminal_classes", "palette.project_roots"];

/// The changes from `before` to `wanted`, worked into `now`, the state of the file. What only one side has changed holds, and
/// in a list of [`SETS`] the entries that one side has added or removed. The error is the field that both have changed, each
/// in its own way: nothing may be saved then, or the change of one side would be lost.
pub(crate) fn into_file(before: &Value, wanted: &Value, now: &Value) -> Result<Value, String> {
    Ok(merge("", Some(before), Some(wanted), Some(now))?.unwrap_or(Value::Null))
}

fn merge(at: &str, before: Option<&Value>, wanted: Option<&Value>, now: Option<&Value>) -> Result<Option<Value>, String> {
    if wanted == before || wanted == now {
        return Ok(now.cloned());
    }
    if now == before {
        return Ok(wanted.cloned());
    }
    match (before, wanted, now) {
        (Some(Value::Object(before)), Some(Value::Object(wanted)), Some(Value::Object(now))) => {
            let mut out = Map::new();
            for key in now.keys().chain(wanted.keys().filter(|k| !now.contains_key(*k))) {
                if let Some(v) = merge(&below(at, key), before.get(key), wanted.get(key), now.get(key))? {
                    out.insert(key.clone(), v);
                }
            }
            Ok(Some(Value::Object(out)))
        }
        (Some(Value::Array(before)), Some(Value::Array(wanted)), Some(Value::Array(now))) if SETS.contains(&at) => {
            entries(before, wanted, now).map(|list| Some(Value::Array(list))).ok_or_else(|| at.to_owned())
        }
        _ => Err(at.to_owned()),
    }
}

/// `section.key`. Below that stand the names of a table such as `vocabulary.replacements`: they are text of the user, which
/// belongs in no message.
fn below(at: &str, key: &str) -> String {
    match at {
        "" => key.to_owned(),
        _ if at.contains('.') => at.to_owned(),
        _ => format!("{at}.{key}"),
    }
}

/// `now` without the entries that `wanted` has removed and with the ones that it has added. `None` if `wanted` has also
/// changed the order, or how often an entry stands there: that cannot be told apart from the changes in `now`.
fn entries(before: &[Value], wanted: &[Value], now: &[Value]) -> Option<Vec<Value>> {
    if !before.iter().filter(|e| wanted.contains(e)).eq(wanted.iter().filter(|e| before.contains(e))) {
        return None;
    }
    let mut out: Vec<Value> = now.iter().filter(|e| wanted.contains(e) || !before.contains(e)).cloned().collect();
    for e in wanted.iter().filter(|e| !before.contains(e)) {
        if !out.contains(e) {
            out.push(e.clone());
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn terms(before: &[&str], wanted: &[&str], now: &[&str]) -> Result<Value, String> {
        let v = |list: &[&str]| json!({"vocabulary": {"terms": list}});
        into_file(&v(before), &v(wanted), &v(now)).map(|v| v["vocabulary"]["terms"].clone())
    }

    #[test]
    fn both_sides_of_a_set_stay() {
        let ok = |before: &[&str], wanted: &[&str], now: &[&str], all: &[&str]| assert_eq!(terms(before, wanted, now), Ok(json!(all)));
        ok(&["a"], &["a", "mine"], &["a", "hand"], &["a", "hand", "mine"]);
        ok(&["a", "b", "c"], &["b", "c"], &["a", "b"], &["b"]);
        ok(&["a"], &["mine"], &["hand", "a"], &["hand", "mine"]);
        ok(&["a"], &["a", "same"], &["same", "a"], &["same", "a"]);
        ok(&["a", "b"], &["a"], &["a", "b"], &["a"]);
        ok(&["a", "b"], &["a", "b"], &["b", "a"], &["b", "a"]);
        ok(&[], &["mine"], &["hand"], &["hand", "mine"]);
        // a new order, or one of two equal entries gone, next to a change in the file
        for (before, wanted) in [(["a", "b"].as_slice(), ["b", "a"].as_slice()), (&["a", "a"], &["a"])] {
            assert_eq!(terms(before, wanted, &["a", "b", "hand"]), Err("vocabulary.terms".into()));
        }
    }

    #[test]
    fn a_list_that_belongs_together_is_never_mixed() {
        let v = |list: Value| json!({"palette": {"terminal": list}});
        let (old, a, b) = (v(json!(["foot"])), v(json!(["kitty", "-e"])), v(json!(["alacritty", "-e"])));
        assert_eq!(into_file(&old, &a, &b), Err("palette.terminal".into()));
        assert_eq!(into_file(&old, &a, &old), Ok(a.clone()));
        assert_eq!(into_file(&old, &old, &b), Ok(b.clone()));
        assert_eq!(into_file(&old, &a, &a), Ok(a));
    }

    #[test]
    fn a_table_is_merged_by_its_keys_and_a_message_names_none_of_them() {
        let v = |list: Value| json!({"vocabulary": {"replacements": list}});
        let old = v(json!({"one": "1", "two": "2"}));
        let hand = v(json!({"one": "1", "two": "II", "four": "4"}));
        assert_eq!(into_file(&old, &v(json!({"two": "2", "three": "3"})), &hand), Ok(v(json!({"two": "II", "three": "3", "four": "4"}))));
        for wanted in [json!({"one": "1", "two": "zwei"}), json!({"one": "1"}), json!({"one": "1", "two": "2", "four": "IV"})] {
            assert_eq!(into_file(&old, &v(wanted), &hand), Err("vocabulary.replacements".into()));
        }
        // removed in the file, changed here
        assert_eq!(into_file(&old, &v(json!({"one": "eins", "two": "2"})), &v(json!({"two": "2"}))), Err("vocabulary.replacements".into()));
    }

    /// Every name in [`SETS`] is a list of texts of the configuration; a renamed field would silently count as one value.
    #[test]
    fn the_sets_are_lists_of_the_configuration() {
        let config = crate::Config::default().to_json();
        for name in SETS {
            let field = name.split('.').try_fold(&config, |v, key| v.get(key));
            assert!(field.is_some_and(Value::is_array), "{name}");
        }
    }
}
