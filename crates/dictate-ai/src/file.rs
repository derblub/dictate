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

//! The locked writer of the shared `ai.toml` (phase 1, block 12, decision D6). Every settings window of a tool may write it;
//! each names only the keys it changes, so two windows lose nothing of each other. The readers of the tools check the
//! section themselves ([`crate::ai_from_value`]); the writer applies the same check before anything reaches the disk.

use crate::AiCfg;
use dictate_config_files::{ConfigSet, File};
use toml_edit::DocumentMut;

/// Changes `ai.toml` of `set` and returns the settings it holds afterwards. `change` gets the file as it is under the lock;
/// a missing file starts with the section `[ai]` of the old one. Settings that a tool would refuse are not written, and
/// neither is a key that is no setting (such as an API key: only the path of its file is one).
pub fn update(set: &ConfigSet, change: impl FnOnce(&mut DocumentMut) -> Result<(), String>) -> Result<AiCfg, String> {
    let mut result = AiCfg::default();
    set.update(File::Ai, change, |text| {
        result = check(text).map_err(|e| format!("{}: {e}", File::Ai.name()))?;
        Ok(())
    })?;
    Ok(result)
}

fn check(text: &str) -> Result<AiCfg, String> {
    let mut doc: toml::Table = toml::from_str(text).map_err(|_| "not a valid TOML file".to_string())?;
    doc.remove("schema_version");
    crate::ai_from_value(Some(serde_json::to_value(doc).map_err(|_| "not a valid TOML file".to_string())?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn writes_what_the_tools_read_and_refuses_the_rest() {
        let dir = TestDir::new("ai-file");
        let base = dir.join("config.toml");
        std::fs::write(&base, "[ai]\nprovider = \"anthropic\"\napi_key_file = \"~/k\"\nremoved_modes = [\"email\"]\n").unwrap();
        let set = ConfigSet::of(&base);
        let text = || std::fs::read_to_string(dir.join("ai.toml"));
        for bad in [("endpoint", "http://user:PRIVATE@host/"), ("api_key", "PRIVATE"), ("provider", "none")] {
            let e = update(&set, |d| {
                d.insert(bad.0, toml_edit::value(bad.1));
                Ok(())
            })
            .unwrap_err();
            assert!(e.starts_with("ai.toml: ai") && !e.contains("PRIVATE"), "{e}");
            assert!(text().is_err(), "{bad:?} was written");
        }
        let c = update(&set, |d| {
            d.insert("model", toml_edit::value("claude-haiku-5-5"));
            Ok(())
        })
        .unwrap();
        assert_eq!((c.provider.as_str(), c.model.as_str(), c.api_key_file.as_str()), ("anthropic", "claude-haiku-5-5", "~/k"));
        assert!(!c.modes.contains_key("email") && text().unwrap().contains("removed_modes"));
    }

    /// An old section that already holds a key by mistake is not taken over.
    #[test]
    fn a_key_in_the_old_section_is_refused_by_name() {
        let dir = TestDir::new("ai-file-key");
        let base = dir.join("config.toml");
        std::fs::write(&base, "[ai]\napi_key = \"PRIVATE\"\n").unwrap();
        let e = update(&ConfigSet::of(&base), |_| Ok(())).unwrap_err();
        assert_eq!(e, "ai.toml: ai: unknown setting, did you mean `api_key_file`?");
        assert!(!dir.join("ai.toml").exists());
    }
}
