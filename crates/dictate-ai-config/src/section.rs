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

//! A section of the configuration file as a separate program reads it (read-only, plan section 2.4). Every program names a
//! mistake as dictation does: the field of a wrong value, the section and the line of an unknown setting. Dictation knows the
//! path from `serde_path_to_error`; this crate has no such dependency and finds it itself ([`find`]).

use crate::file::{expand_modes, refused, LineOf, Step};
use crate::AiCfg;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// The section `name` as type `T`, its defaults when the file has none (`v` is the value of the key after TOML).
///
/// An error names the field and never quotes a value: a key pasted in the wrong field must not end up in a message.
pub fn section<T: DeserializeOwned + Default>(name: &str, v: Option<Value>, line_of: LineOf) -> Result<T, String> {
    let Some(v) = v else { return Ok(T::default()) };
    if !v.is_object() {
        return Err(format!("{name}: must be a table"));
    }
    value(name, v, line_of)
}

/// The value `v` of the key `name` as type `T`, with the errors of [`section`].
pub fn value<T: DeserializeOwned>(name: &str, v: Value, line_of: LineOf) -> Result<T, String> {
    T::deserialize(&v).map_err(|e| {
        let mut path = vec![Step::Name(name)];
        let msg = find(&v, &|v| T::deserialize(v).err().map(|e| e.to_string()), &mut path);
        refused(&path, &msg.unwrap_or_else(|| e.to_string()), line_of).to_string()
    })
}

/// Follows an error of serde to the place in `v` it belongs to: `path` grows to it, the result is the message there. `error`
/// is the message for a value in the place of `v`. Every entry is tried alone, in the order in which serde reads them.
fn find<'a>(v: &'a Value, error: &dyn Fn(Value) -> Option<String>, path: &mut Vec<Step<'a>>) -> Option<String> {
    match v {
        Value::Object(entries) => {
            let empty = error(Value::Object(Map::new()));
            // where an empty table lacks something already, one entry alone lacks the others: that says nothing about the entry
            let lacks_others = empty.as_ref().is_some_and(|e| e.starts_with("missing field "));
            // refused for another reason: there is to be no table here, whatever stands in it
            let entries = entries.iter().filter(|_| empty.is_none() || lacks_others);
            for (k, x) in entries {
                let alone = |x: Value| error(Value::Object(Map::from_iter([(k.clone(), x)])));
                if alone(x.clone()).is_some_and(|e| !(lacks_others && e.starts_with("missing field "))) {
                    path.push(Step::Name(k));
                    return find(x, &alone, path);
                }
            }
        }
        Value::Array(entries) => {
            let is_list = error(Value::Array(Vec::new())).is_none();
            for (i, x) in entries.iter().enumerate().filter(|_| is_list) {
                let alone = |x: Value| error(Value::Array(vec![x]));
                if alone(x.clone()).is_some() {
                    path.push(Step::Index(i));
                    return find(x, &alone, path);
                }
            }
        }
        _ => {}
    }
    error(v.clone())
}

/// The section `[ai]`: `v` is the value of the key `ai` after TOML (`None` when the file has no such section, which gives the
/// defaults). The file form of the modes is expanded ([`expand_modes`]) and the checks of the section run
/// ([`AiCfg::check`]), so every program sees the modes the daemon sees. All tools read the section through this one function
/// (phase 1, block 9).
pub fn ai_section(v: Option<Value>, line_of: LineOf) -> Result<AiCfg, String> {
    let Some(mut v) = v else { return Ok(AiCfg::default()) };
    let Some(map) = v.as_object_mut() else { return Err("ai: must be a table".into()) };
    expand_modes(map).map_err(|e| e.to_string())?;
    let cfg: AiCfg = section("ai", Some(v), line_of)?;
    cfg.check().map_err(|e| e.to_string())?;
    Ok(cfg)
}

/// [`ai_section`] for a value that comes from no file.
pub fn ai_from_value(v: Option<Value>) -> Result<AiCfg, String> {
    ai_section(v, &|_| None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PROMPT_CLEAN;
    use serde_json::json;

    /// Defaults without the section, the file form of the modes, field errors without the values of the file.
    #[test]
    fn the_section_ai_reads_as_the_configuration_reads_it() {
        assert_eq!(ai_from_value(None).unwrap(), AiCfg::default());
        assert_eq!(ai_from_value(Some(json!("x"))).unwrap_err(), "ai: must be a table");
        let c = ai_from_value(Some(json!({"provider": "anthropic", "removed_modes": ["email"], "modes": {"mine": "Do it."}}))).unwrap();
        assert_eq!(c.provider, "anthropic");
        assert!(!c.modes.contains_key("email") && c.modes["mine"] == "Do it." && c.modes["clean"] == PROMPT_CLEAN);
        assert!(ai_from_value(Some(json!({"timeout_ms": 5}))).unwrap_err().starts_with("ai.timeout_ms: must be"));
        let e = ai_from_value(Some(json!({"secret_value_xyz": 1}))).unwrap_err();
        assert!(e.starts_with("ai: unknown setting, expected one of `preset`, ") && !e.contains("secret_value_xyz"), "{e}");
        let e = ai_section(Some(json!({"timeout": 1})), &|path| (path == ["ai", "timeout"]).then_some(3)).unwrap_err();
        assert_eq!(e, "ai: unknown setting (line 3), did you mean `timeout_ms`?");
        let e = ai_from_value(Some(json!({"timeout_ms": "value_in_file"}))).unwrap_err();
        assert_eq!(e, "ai.timeout_ms: invalid type: string, expected u64");
        let e = ai_from_value(Some(json!({"modes": {"clean": 1}}))).unwrap_err();
        assert_eq!(e, "ai.modes.clean: invalid type: integer, expected a string");
    }

    #[derive(Debug, Default, PartialEq, serde::Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Section {
        on: bool,
        words: Vec<String>,
        targets: Vec<Target>,
    }

    #[derive(Debug, PartialEq, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Target {
        name: String,
        port: u16,
    }

    #[test]
    fn an_error_names_the_field_it_is_in() {
        for (v, want) in [
            (json!({"on": 1}), "s.on: invalid type: integer, expected a boolean"),
            (json!({"on": true, "words": "KEY"}), "s.words: invalid type: string, expected a sequence"),
            (json!({"words": ["a", ["KEY"]]}), "s.words[1]: invalid type: sequence, expected a string"),
            (json!({"targets": [{"name": "a", "port": 1}, {"name": "b"}]}), "s.targets[1]: missing field `port`"),
            (json!({"targets": [{"name": "a", "port": "KEY"}]}), "s.targets[0].port: invalid type: string, expected u16"),
            (json!({"targets": [{"port": 1, "KEY": 2}]}), "s.targets[0]: unknown setting (line 4), expected one of `name`, `port`"),
            (json!({"word": []}), "s: unknown setting (line 4), did you mean `words`?"),
            (json!([]), "s: must be a table"),
        ] {
            assert_eq!(section::<Section>("s", Some(v), &|_| Some(4)).unwrap_err(), want);
        }
        assert_eq!(section::<Section>("s", None, &|_| None).unwrap(), Section::default());
        assert_eq!(value::<String>("language", json!(1), &|_| None).unwrap_err(), "language: invalid type: integer, expected a string");
    }
}
