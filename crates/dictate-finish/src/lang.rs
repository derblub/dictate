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

//! Dictation language and region of the local stage (`PLAN-german-commands.md`, sections 4.2 and 4.4).
//!
//! The language decides which phrase table and which context lists the command stage uses: German phrases and German
//! context lists only in German dictation, English ones only in English dictation (decision D1: English phrases of
//! more than one word stay usable in German dictation, English single words do not). Any other language, and
//! `auto`, keeps both tables as before; each context list still applies only to the phrases of its own language.
//!
//! The region selects the extra regional phrases (Austria, Switzerland). The service fills only [`Region::De`] until
//! the region option exists.

/// Language of the dictation as far as the command stage cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    /// German phrases, plus English phrases of more than one word (D1)
    German,
    /// English phrases only
    English,
    /// Both tables (`auto` and every other language)
    #[default]
    Both,
}

impl Language {
    /// From a language code of the configuration: `de`, `de-AT`, `de_CH` → German, `en…` → English, anything else
    /// (`auto`, empty, other languages) → both.
    pub fn from_code(code: &str) -> Language {
        let primary = code.trim().split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
        match primary.as_str() {
            "de" => Language::German,
            "en" => Language::English,
            _ => Language::Both,
        }
    }
}

/// German-speaking region; selects the extra regional phrases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Region {
    /// Germany (default, and the only region the service fills today)
    #[default]
    De,
    /// Austria
    At,
    /// Switzerland
    Ch,
}

/// Language and region together, one field of `FinishOptions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Lang {
    pub language: Language,
    pub region: Region,
}

impl Lang {
    /// Language from a configuration code, region Germany.
    pub fn from_code(code: &str) -> Lang {
        Lang { language: Language::from_code(code), region: Region::De }
    }

    /// The same region with another language (a profile's own `language`).
    pub fn with_language(self, language: Language) -> Lang {
        Lang { language, ..self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_codes() {
        for (code, want) in [
            ("de", Language::German),
            ("DE", Language::German),
            ("de-AT", Language::German),
            ("de_CH", Language::German),
            ("en", Language::English),
            ("en-GB", Language::English),
            ("auto", Language::Both),
            ("", Language::Both),
            ("fr", Language::Both),
        ] {
            assert_eq!(Language::from_code(code), want, "{code:?}");
        }
        assert_eq!(Lang::from_code("de"), Lang { language: Language::German, region: Region::De });
    }
}
