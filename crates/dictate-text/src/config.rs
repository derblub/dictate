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

//! The section `[ai]` of the configuration file of dictation, read-only (plan section 2.4: until block 12 every section
//! has one writer, the daemon). The file form of the modes (`[ai.modes]` as changes to the built-in modes,
//! `ai.removed_modes`, superseded built-in prompts) is read by the same function as in `dictate-config`
//! ([`dictate_ai::expand_modes`]), and the same checks apply ([`dictate_ai::AiCfg::check`]), so both programs see the
//! same modes. The other sections of the file are not read.

use dictate_ai::AiCfg;
use std::path::Path;

/// Reads `[ai]` from `path`. A missing file or a file without the section gives the defaults, as the daemon does with
/// a missing file. Errors name the file and the field. They may quote a mode name or a value (as `Config::validate` did
/// before the split), but never a key, and never an endpoint: the endpoint checks give fixed texts, so credentials in an
/// endpoint are not repeated. TOML syntax errors and type errors quote nothing of the file.
pub fn load(path: &Path) -> Result<AiCfg, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(AiCfg::default()),
        Err(e) => return Err(format!("reading {}: {e}", path.display())),
    };
    from_toml(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// [`load`] on the text of a file.
pub fn from_toml(text: &str) -> Result<AiCfg, String> {
    // `message()` instead of `Display`: the latter quotes the line of the file
    let doc: toml::Table = toml::from_str(text).map_err(|e| format!("not a valid TOML file ({})", e.message().trim()))?;
    let Some(ai) = doc.get("ai") else { return Ok(AiCfg::default()) };
    let mut v = serde_json::to_value(ai).map_err(|e| format!("ai: {e}"))?;
    let Some(section) = v.as_object_mut() else { return Err("ai: must be a table".into()) };
    dictate_ai::expand_modes(section).map_err(|e| e.to_string())?;
    let cfg: AiCfg = serde_json::from_value(v).map_err(|e| type_error(&e))?;
    cfg.check().map_err(|e| e.to_string())?;
    Ok(cfg)
}

/// The error of serde for `[ai]` without the value it quotes (`invalid type: string "...", expected u64`): an unknown key
/// keeps its name, any other error says only that a key has the wrong kind of value.
fn type_error(e: &serde_json::Error) -> String {
    let msg = e.to_string();
    match msg.strip_prefix("unknown field `").and_then(|rest| rest.split_once('`')) {
        Some((key, _)) if key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => format!("ai: unknown field `{key}`"),
        _ => "ai: a key has a value of the wrong type (see the settings window or the README for the keys of [ai])".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dictate_ai::{BUILTIN_MODES, PROMPT_CLEAN};

    #[test]
    fn missing_file_and_missing_section_give_the_defaults() {
        assert_eq!(load(Path::new("/nonexistent/dictate/config.toml")).unwrap(), AiCfg::default());
        assert_eq!(from_toml("language = \"de\"\n").unwrap(), AiCfg::default());
    }

    #[test]
    fn modes_are_read_in_their_file_form() {
        let c = from_toml("[ai]\nprovider = \"anthropic\"\nremoved_modes = [\"email\"]\ndefault_mode = \"mine\"\n[ai.modes]\nmine = \"Do it.\"\n").unwrap();
        assert_eq!(c.provider, "anthropic");
        assert_eq!(c.modes.len(), BUILTIN_MODES.len());
        assert!(!c.modes.contains_key("email"));
        assert_eq!(c.modes["mine"], "Do it.");
        assert_eq!(c.modes["clean"], PROMPT_CLEAN);
    }

    #[test]
    fn errors_name_the_field_and_no_value() {
        let e = from_toml("[ai]\ntimeout_ms = 5\n").unwrap_err();
        assert!(e.starts_with("ai.timeout_ms: "), "{e}");
        let e = from_toml("[ai]\nsecret_value_xyz = 1\n").unwrap_err();
        assert!(e.starts_with("ai: unknown field"), "{e}");
        let e = from_toml("[ai\nkey = \"value_in_file\"").unwrap_err();
        assert!(!e.contains("value_in_file"), "{e}");
        let e = from_toml("[ai]\ntimeout_ms = \"value_in_file\"\n").unwrap_err();
        assert!(e.starts_with("ai: a key has a value of the wrong type"), "{e}");
        let e = from_toml("[ai]\nmodes = { clean = 1 }\n").unwrap_err();
        assert!(!e.contains("clean = 1"), "{e}");
    }
}
