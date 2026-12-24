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

//! The AI settings, read-only: `ai.toml`, or the section `[ai]` of the old `config.toml` while that file is missing, and the
//! model override of `text.toml` ([`dictate_config_files::ConfigSet`], block 12). The file form of the modes (`[ai.modes]`
//! as changes to the built-in modes, `ai.removed_modes`, superseded built-in prompts) is read by the same function as in `dictate-config`
//! ([`dictate_ai::expand_modes`]), and the same checks apply ([`dictate_ai::AiCfg::check`]), so both programs see the
//! same modes; [`dictate_ai::ai_from_value`] does both and is shared with `dictate-actions`. The other sections of the
//! file are not read.

use dictate_ai::AiCfg;
use dictate_config_files::{ConfigSet, Reader};
use std::path::Path;

/// Reads the AI settings of the set that `path` names. Without a file or a section the defaults apply, as in the daemon.
/// The model of `text.toml` takes the place of the default model; a model of a mode (`mode_models`) still wins. Errors name
/// the file and the field. They may quote a mode name or a value (as `Config::validate` did before the split), but never a key, and never an endpoint: the endpoint checks give fixed texts, so credentials in an
/// endpoint are not repeated. TOML syntax errors and type errors quote nothing of the file.
pub fn load(path: &Path) -> Result<AiCfg, String> {
    let set = ConfigSet::of(path);
    let c = set.compose(Reader::Text)?;
    let mut ai = from_table(&c.doc).map_err(|e| format!("{}: {e}", set.home_of(&e).display()))?;
    if !c.text_model.trim().is_empty() {
        ai.model = c.text_model;
    }
    Ok(ai)
}

/// [`load`] on the text of a file: the section `[ai]` through [`dictate_ai::ai_from_value`], the one reader of the
/// section for the separate programs (phase 1, block 9).
pub fn from_toml(text: &str) -> Result<AiCfg, String> {
    // `message()` instead of `Display`: the latter quotes the line of the file
    let doc: toml::Table = toml::from_str(text).map_err(|e| format!("not a valid TOML file ({})", e.message().trim()))?;
    from_table(&doc)
}

fn from_table(doc: &toml::Table) -> Result<AiCfg, String> {
    let section = doc.get("ai").map(serde_json::to_value).transpose().map_err(|e| format!("ai: {e}"))?;
    dictate_ai::ai_from_value(section)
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
