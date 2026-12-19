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

//! The reader of `dictate-actions` (`dictate_actions::config`, the program's own types, plan block 9, proposal 2) against
//! the configuration of dictation (`dictate-config`) on sample files: the same values for every key the program reads,
//! defaults and bounds included, and an error on the same field where dictation refuses a file. A key added to
//! `[actions]` in `dictate-config` without the program fails `the_full_file_reads_the_same` (both deny unknown keys).

use dictate::config::Config as Dictation;
use dictate_actions::config::Config as Actions;

/// Both read `toml` alike: the same values, or both refuse it naming the same field.
fn same(toml: &str) {
    match (Dictation::from_toml(toml), Actions::from_toml(toml)) {
        (Ok(d), Ok(a)) => {
            assert_eq!(a.language, d.language, "{toml}");
            assert_eq!(a.features.actions, d.features.actions, "{toml}");
            assert_eq!((a.palette.enabled, a.palette.model.as_str()), (d.palette.enabled, d.palette.model.as_str()), "{toml}");
            assert_eq!(a.ai, d.ai, "{toml}");
            let (x, y) = (&a.actions, &d.actions);
            assert_eq!(
                (x.model.as_str(), x.timeout_ms, x.max_chars, x.secrets.as_str()),
                (y.model.as_str(), y.timeout_ms, y.max_chars, y.secrets.as_str()),
                "{toml}"
            );
            assert_eq!((x.language.as_str(), x.include_ai_modes), (y.language.as_str(), y.include_ai_modes), "{toml}");
            assert_eq!(x.terminal_classes, y.terminal_classes, "{toml}");
            assert_eq!(x.prompts, y.prompts, "{toml}");
            for mode in [None, Some("clean"), Some("to_de")] {
                assert_eq!(x.model_for(mode, &a.ai), y.model_for(mode, &d.ai), "{toml}");
            }
            assert_eq!(a.palette.model_for(&a.ai), d.palette.model_for(&d.ai), "{toml}");
            for app in ["kitty", "KITTY", "firefox", "org.gnome.Console"] {
                assert_eq!(x.is_terminal(app), y.is_terminal(app), "{toml}: {app}");
            }
        }
        (Err(d), Err(a)) => {
            // the program names the field of a failed check as dictation does; for a value of the wrong type only the
            // section (dictation's message quotes the value)
            let field = d.downcast_ref::<dictate::config::ConfigError>().map(|e| e.field.clone()).unwrap_or_default();
            let section = field.split(['.', '[']).next().unwrap_or_default().to_string();
            assert!(a.starts_with(&format!("{field}: ")) || (!section.is_empty() && a.starts_with(&section)), "{toml}: dictation {d:#}, program {a}");
        }
        (d, a) => panic!("{toml}: dictation {:?}, program {:?}", d.map(|_| ()), a.map(|_| ())),
    }
}

#[test]
fn defaults_and_files_without_the_sections_read_the_same() {
    same("");
    same("threads = 8\n[overlay]\nmax_width = 800\n");
    same("[actions]\n");
    same("[actions.prompts]\n");
}

#[test]
fn the_full_file_reads_the_same() {
    // every key of dictation, as `get_config` gives it (the modes in their old full form)
    let full = toml::to_string(&Dictation::default().to_json()).unwrap();
    same(&full);
    let mut c = Dictation { language: "en".into(), ..Dictation::default() };
    c.features.actions = true;
    c.actions.model = "m-act".into();
    c.actions.language = "fr".into();
    c.actions.secrets = "block".into();
    c.actions.include_ai_modes = false;
    c.actions.terminal_classes = vec!["mine".into()];
    c.actions.prompts.insert("explain".into(), "Short.".into());
    c.palette.enabled = false;
    c.palette.model = "m-pal".into();
    c.ai.model = "m-ai".into();
    c.ai.mode_models.insert("clean".into(), "m-clean".into());
    same(&toml::to_string(&c.to_json()).unwrap());
    // and as the settings window saves it (only what differs from the defaults)
    same(&c.render_toml("").unwrap());
}

#[test]
fn bounds_and_checks_read_the_same() {
    for t in [
        "[actions]\ntimeout_ms = 1000\n",
        "[actions]\ntimeout_ms = 999\n",
        "[actions]\ntimeout_ms = 120000\n",
        "[actions]\ntimeout_ms = 120001\n",
        "[actions]\nmax_chars = 100\n",
        "[actions]\nmax_chars = 99\n",
        "[actions]\nmax_chars = 30000\n",
        "[actions]\nmax_chars = 30001\n",
        "[actions]\nsecrets = \"block\"\n",
        "[actions]\nsecrets = \"allow\"\n",
        "[actions]\nlanguage = \"auto\"\n",
        "[actions]\nlanguage = \"French\"\n",
        "[actions]\nterminal_classes = [\"\"]\n",
        "[actions]\nterminal_classes = []\n",
        "[actions]\nwhat = 1\n",
        "[actions]\ntimeout_ms = \"slow\"\n",
        "[actions.prompts]\nexplain = \"Short.\"\n",
        "[actions.prompts]\nsummarize = \"x\"\n",
        "[actions.prompts]\nexplain = \" \"\n",
        "language = \"auto\"\n",
        "language = \"Deutsch\"\n",
        "[features]\nactions = true\n",
        "[features]\nactions = \"yes\"\n",
        "[palette]\nenabled = false\n",
        "[palette]\nmodel = \"m\\u0007\"\n",
        "[palette]\nmodel = \" m-pal \"\n",
        "[ai]\nremoved_modes = [\"email\"]\n[ai.modes]\nmine = \"Do it.\"\n",
        "[ai]\ntimeout_ms = 5\n",
    ] {
        same(t);
    }
}

/// The fixed texts the program shares with dictation.
#[test]
fn the_switch_texts_are_those_of_dictation() {
    assert_eq!(dictate_actions::server::PALETTE_OFF, dictate::palette::service::DISABLED);
}
