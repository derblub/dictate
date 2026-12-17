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

//! Replacements and the prompt rule live in `dictate-finish` (phase 1, block 5); `prompt_base` reads the configuration.

use crate::config::Config;
pub use dictate_finish::vocabulary::{replace, PROMPT_MAX_CHARS};

/// Fester Prompt-Teil für Whisper: `initial_prompt` und (bei eingeschaltetem Vokabular) die Begriffe, durch Kommas
/// getrennt, gekürzt auf [`PROMPT_MAX_CHARS`] an einer Begriffsgrenze.
pub fn prompt_base(cfg: &Config) -> String {
    dictate_finish::vocabulary::prompt_base(&cfg.initial_prompt, cfg.features.vocabulary, &cfg.vocabulary.terms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_base_appends_and_truncates_terms() {
        let mut c = Config { initial_prompt: "Diktat.".into(), ..Config::default() };
        c.vocabulary.terms = vec!["PostgreSQL".into(), "AwesomeWM".into(), "chezmoi".into()];
        assert_eq!(prompt_base(&c), "Diktat. PostgreSQL, AwesomeWM, chezmoi");
        c.initial_prompt.clear();
        assert_eq!(prompt_base(&c), "PostgreSQL, AwesomeWM, chezmoi");
        c.vocabulary.terms = (0..100).map(|i| format!("Begriff{i}")).collect();
        let p = prompt_base(&c);
        assert!(p.chars().count() <= PROMPT_MAX_CHARS, "{}", p.len());
        assert!(p.ends_with(|c: char| c.is_ascii_digit()), "{p}");
        c.vocabulary.terms.clear();
        c.initial_prompt = "wort ".repeat(100);
        assert!(prompt_base(&c).chars().count() <= PROMPT_MAX_CHARS);
        assert!(prompt_base(&c).starts_with("wort"));
        c.features.vocabulary = false;
        c.initial_prompt = "Nur das.".into();
        assert_eq!(prompt_base(&c), "Nur das.");
    }
}
