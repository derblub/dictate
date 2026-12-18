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

//! `dictate_finish::vocabulary::tail_chars` is a copy of `dictate_core::stream::tail_chars` (the finish crate does not
//! link the core). Both run with the same input and must give the same text. The inputs cover multibyte text, grapheme
//! clusters (a base letter with a combining mark, an emoji sequence with a joiner, a flag), the empty string, a count
//! larger than the text, a count of zero, and a cut that falls on, before and after a space.

fn inputs() -> Vec<String> {
    vec![
        String::new(),
        " ".into(),
        "word".into(),
        "two words".into(),
        "one two three four five".into(),
        "  leading and trailing  ".into(),
        "Grüße aus Wien, schöne Öltanks überall".into(),
        // a base letter with a combining acute accent is two chars, one grapheme
        "re\u{301}sume\u{301} of the e\u{301}te\u{301} season".into(),
        // an emoji sequence with a zero-width joiner (five chars) and a flag (two chars)
        "family \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} and flag \u{1F1E6}\u{1F1F9} at home".into(),
        "日本語 のテキスト と mixed English".into(),
        "no-space-at-all-in-this-very-long-token-without-any-break".into(),
    ]
}

#[test]
fn both_copies_agree_on_every_input_and_count() {
    for text in inputs() {
        let len = text.chars().count();
        // 0, every count up to the length, the length itself and counts larger than the text
        for max in (0..=len + 3).chain([len * 2, 1000, usize::MAX]) {
            let core = dictate_core::stream::tail_chars(&text, max);
            let finish = dictate_finish::vocabulary::tail_chars(&text, max);
            assert_eq!(core, finish, "text of {len} chars, max {max}");
            assert!(core.chars().count() <= max, "never longer than asked, text of {len} chars, max {max}");
        }
    }
}

#[test]
fn an_empty_string_and_a_count_larger_than_the_text_come_back_whole() {
    for tail in [dictate_core::stream::tail_chars as fn(&str, usize) -> String, dictate_finish::vocabulary::tail_chars] {
        assert_eq!(tail("", 10), "");
        assert_eq!(tail("", 0), "");
        assert_eq!(tail("Grüße", 100), "Grüße");
        assert_eq!(tail("Grüße", 5), "Grüße");
    }
}
