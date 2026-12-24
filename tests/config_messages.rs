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

//! No message about the configuration contains what stands in it: an API key pasted in the wrong place would otherwise end
//! up in a reply, in the journal or in a screenshot. The tests put an invented key into every field, under every name and
//! into broken lines, and read the result with all five programs, from the old file and from the new ones.

mod daemon_common;

use dictate::config::{Config, ConfigError};
use dictate_config_files::{ConfigSet, File};
use std::path::Path;
use toml::{Table, Value};

const MARK: &str = "KEYMARKER";
/// An invented key, and one with the marks that messages use to separate a value from their own text
const KEYS: [&str; 2] = [concat!("sk", "-KEYMARKER0123456789abcdefghijklmnop"), "KEYMARKER1`, expected \"KEYMARKER2\", expected KEYMARKER3: KEYMARKER4"];

/// Reads the set at `base` with every program: the messages of those that refuse it.
fn messages(base: &Path) -> Vec<(&'static str, String)> {
    let dictation = Config::load(Some(base)).err().map(|e| {
        let field = e.downcast_ref::<ConfigError>().map(|c| c.field.clone()).unwrap_or_default();
        // `{:?}` is what a start that fails prints
        format!("{field} | {e:#} | {e:?}")
    });
    [
        ("dictation", dictation),
        ("text", dictate_text::config::load(base).err()),
        ("actions", dictate_actions::config::Config::load(base).err()),
        ("palette", dictate_palette::config::Config::load(base).err()),
        ("diagnose", dictate_diagnose::config::Config::load(base).err()),
    ]
    .into_iter()
    .filter_map(|(who, e)| Some((who, e?)))
    .collect()
}

/// A valid configuration with an entry in every list and every table.
fn full() -> Table {
    let mut t: Table = toml::from_str(&toml::to_string(&Config::default().to_json()).unwrap()).unwrap();
    let more: Table = toml::from_str(
        "[ai.mode_models]\nclean = \"m\"\n[vocabulary]\nterms = [\"term\"]\n[vocabulary.replacements]\na = \"b\"\n\
         [[profiles]]\nname = \"mail\"\nmatch_class = [\"mail\"]\nai_mode = \"clean\"\n[[diagnose.ping_targets]]\nname = \"nas\"\naddress = \"nas.lan\"\n",
    )
    .unwrap();
    fn merge(t: &mut Table, more: Table) {
        for (k, v) in more {
            match (t.get_mut(&k), v) {
                (Some(Value::Table(old)), Value::Table(new)) => merge(old, new),
                (_, v) => drop(t.insert(k, v)),
            }
        }
    }
    merge(&mut t, more);
    t
}

/// Every place of `v`, as the steps that lead to it.
fn places(v: &Value, at: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    let children: Vec<(String, &Value)> = match v {
        Value::Table(t) => t.iter().map(|(k, v)| (k.clone(), v)).collect(),
        Value::Array(a) => a.iter().enumerate().map(|(i, v)| (i.to_string(), v)).collect(),
        _ => Vec::new(),
    };
    for (step, child) in children {
        at.push(step);
        out.push(at.clone());
        places(child, at, out);
        at.pop();
    }
}

fn at<'a>(v: &'a mut Value, place: &[String]) -> &'a mut Value {
    place.iter().fold(v, |v, step| match v {
        Value::Table(t) => t.get_mut(step).unwrap(),
        Value::Array(a) => &mut a[step.parse::<usize>().unwrap()],
        _ => unreachable!(),
    })
}

/// Every configuration that has the key pasted in one wrong place: instead of a value, as a further entry or as a name.
fn pasted(key: &str) -> Vec<(String, Table)> {
    let (full, mut all) = (Value::Table(full()), Vec::new());
    places(&full, &mut Vec::new(), &mut all);
    all.push(Vec::new());
    let mut out = Vec::new();
    for place in all {
        let mut add = |how: &str, change: &dyn Fn(&mut Value)| {
            let mut v = full.clone();
            change(at(&mut v, &place));
            if let Value::Table(t) = v {
                out.push((format!("{} {how}", place.join(".")), t));
            }
        };
        let text = || Value::String(key.into());
        add("is the key", &|v| *v = text());
        add("is a list with the key", &|v| *v = Value::Array(vec![text()]));
        add("is a table with the key", &|v| *v = Value::Table(Table::from_iter([(key.to_string(), text())])));
        add("has the key as a name", &|v| {
            if let Value::Table(t) = v {
                t.insert(key.into(), Value::String(String::new()));
            }
        });
        add("has the key as a further entry", &|v| {
            if let Value::Array(a) = v {
                a.push(text());
            }
        });
    }
    out
}

#[test]
fn a_key_pasted_in_a_wrong_place_is_in_no_message() {
    let dir = daemon_common::temp_dir();
    let (mut refused, mut leaks) = (std::collections::BTreeMap::new(), Vec::new());
    let mut check = |what: &str, found: Vec<(&'static str, String)>| {
        for (who, e) in found {
            *refused.entry(who).or_insert(0) += 1;
            if e.contains(MARK) {
                leaks.push(format!("{who}: {what}: {e}"));
            }
        }
    };
    for key in KEYS {
        for (i, (what, doc)) in pasted(key).into_iter().enumerate() {
            let base = dir.path().join(format!("{}-{i}", key.len())).join("config.toml");
            std::fs::create_dir_all(base.parent().unwrap()).unwrap();
            std::fs::write(&base, toml::to_string(&doc).unwrap()).unwrap();
            check(&what, messages(&base));
            // a request of the settings window: the same values without a file
            let asked = Config::from_value(serde_json::to_value(&doc).unwrap()).and_then(|c| c.validate_new());
            check(&what, asked.err().map(|e| ("set_config", format!("{} | {e}", e.field))).into_iter().collect());
            // and the new files
            let set = ConfigSet::of(&base);
            let seeds: Vec<_> = File::ALL.into_iter().map(|f| (f, set.seed(f))).collect();
            for (f, seed) in seeds {
                match seed {
                    Ok(t) => std::fs::write(set.path(f).unwrap(), toml::to_string(&t).unwrap()).unwrap(),
                    Err(e) => check(&what, vec![("seed", e)]),
                }
            }
            check(&what, messages(&base).into_iter().map(|(_, e)| ("new files", e)).collect());
            std::fs::remove_dir_all(base.parent().unwrap()).unwrap();
        }
    }
    assert!(leaks.is_empty(), "{} messages contain the key, the first ones:\n{}", leaks.len(), leaks[..leaks.len().min(12)].join("\n"));
    // the sweep reaches the checks of every program
    assert!(refused.len() == 8 && refused.values().all(|n| *n > 10), "{refused:?}");
}

/// Lines that are no TOML, with the key in them. The message says where to look, not what stands there.
#[test]
fn a_broken_line_is_named_by_its_number_only() {
    let key = KEYS[0];
    let broken = [
        format!("api_key = \"{key}"),
        format!("api_key = {key}"),
        format!("api_key = '{key}"),
        format!("api_key = \"\\q{key}\""),
        format!("api_key = \"\"\"{key}"),
        format!("api_key {key}"),
        format!("{key} = = 1"),
        format!("\"{key}\" = 1\n\"{key}\" = 2"),
        format!("[{key}"),
        format!("[[{key}]]\n[{key}]"),
        format!("x = {{ {key} = 1, {key} = 2 }}"),
        format!("x = [{key}"),
        format!("x = 1{key}"),
        key.to_string(),
    ];
    let dir = daemon_common::temp_dir();
    let base = dir.path().join("config.toml");
    let set = ConfigSet::of(&base);
    for line in &broken {
        std::fs::write(&base, format!("# a comment\n{line}\n")).unwrap();
        let found = messages(&base);
        assert_eq!(found.len(), 5, "{line}: {found:?}");
        assert!(found.iter().all(|(_, e)| !e.contains(MARK) && e.contains("config.toml: not a valid TOML file (")), "{line}: {found:?}");
        assert!(found[0].1.contains("(line 2: ") || found[0].1.contains("(line 3: "), "{line}: {found:?}");
        // saving over a file that was broken by hand meanwhile
        let e = format!("{:#}", Config::default().save(&base).unwrap_err());
        assert!(!e.contains(MARK) && e.contains("not a valid TOML file (line "), "{line}: {e}");
        std::fs::write(&base, "").unwrap();

        for f in File::ALL {
            let path = set.path(f).unwrap();
            std::fs::write(&path, format!("schema_version = 2\n{line}\n")).unwrap();
            let found = messages(&base);
            assert!(!found.is_empty() && found.iter().all(|(_, e)| !e.contains(MARK) && e.contains(f.name())), "{line}: {found:?}");
            std::fs::remove_file(&path).unwrap();
        }
    }
}
