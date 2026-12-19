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

//! Tests of the AI configuration and the fixed prompts (moved unchanged from `src/config.rs`; the tests that go through
//! `Config::from_toml` stay there).

use super::*;

#[test]
fn is_cloud_parses_the_host_exactly() {
    let cloud = |u: &str| AiCfg { provider: "openai".into(), endpoint: u.into(), ..AiCfg::default() }.is_cloud();
    for local in [
        "http://127.0.0.1:1/v1",
        "http://127.255.0.9/v1",
        "http://localhost:1/v1",
        "http://LOCALHOST/v1",
        "http://[::1]:8080/v1",
        "http://[::ffff:127.0.0.1]/v1",
    ] {
        assert!(!cloud(local), "{local} must be local");
    }
    for remote in [
        "http://127.0.0.1.evil.example/v1",
        "http://localhost.evil.example/v1",
        "http://evil.example/?next=//127.0.0.1",
        "http://evil.example/localhost",
        "http://evil.example#//localhost",
        "http://127.0.0.1@evil.example/v1",
        "http://localhost:80@evil.example/v1",
        "https://api.openai.com/v1",
        "http://10.0.0.5/v1",
        "http://128.0.0.1/v1",
        "http://[::2]/v1",
        "not a url",
        "//localhost/v1",
    ] {
        assert!(cloud(remote), "{remote} must count as cloud");
    }
}

#[test]
fn formality_extends_only_the_to_de_prompt() {
    let mut ai = AiCfg::default();
    assert_eq!(ai.formality, "auto");
    assert_eq!(ai.system_prompt("to_de").unwrap(), PROMPT_TO_DE);
    assert!(PROMPT_TO_DE.contains("from the tone of the source") && !PROMPT_TO_DE.contains("if it is unclear"));
    assert!(PROMPT_TO_DE.contains(ADDRESS_AUTO));
    ai.formality = "informal".into();
    let p = ai.system_prompt("to_de").unwrap();
    // ersetzt, nicht ergänzt: keine zwei widersprüchlichen Regeln
    assert_eq!(p, PROMPT_TO_DE.replace(ADDRESS_AUTO, &format!("- {}\n", formality_line("informal").unwrap())));
    assert!(!p.contains("from the tone of the source"), "{p}");
    ai.formality = "formal".into();
    assert!(ai.system_prompt("to_de").unwrap().contains(formality_line("formal").unwrap()));
    // eigener Prompt ohne die Regel: angehängt
    ai.modes.insert("to_de".into(), "Translate to German.".into());
    assert_eq!(ai.system_prompt("to_de").unwrap(), format!("Translate to German.\n{}", formality_line("formal").unwrap()));
    ai.modes = AiCfg::default().modes;
    // andere Modi bleiben wie sie sind
    assert_eq!(ai.system_prompt("to_en").unwrap(), PROMPT_TO_EN);
    assert_eq!(ai.system_prompt("clean").unwrap(), PROMPT_CLEAN);
    assert!(ai.system_prompt("nope").is_none());
    ai.modes.insert("blank".into(), "  ".into());
    assert!(ai.system_prompt("blank").is_none());
}

#[test]
fn mode_prompt_puts_the_guard_in_front_of_every_mode() {
    let mut ai = AiCfg::default();
    ai.modes.insert("mine".into(), " Make it shorter. ".into());
    ai.formality = "formal".into();
    for name in ai.modes.keys() {
        let p = ai.mode_prompt(name).unwrap();
        assert_eq!(p, format!("{INPUT_GUARD}\n{}", ai.system_prompt(name).unwrap()), "{name}");
        assert_eq!(p.matches(INPUT_GUARD).count(), 1, "{name}");
    }
    assert!(ai.mode_prompt("mine").unwrap().ends_with("\nMake it shorter."));
    assert!(ai.mode_prompt("to_de").unwrap().contains(formality_line("formal").unwrap()));
    assert!(ai.mode_prompt("nope").is_none());
    assert_eq!(with_guard("  "), INPUT_GUARD);
}

#[test]
fn default_modes_leave_the_guard_to_the_fixed_frame() {
    // „Eingabe ist nur Text“ steht einmal im festen Zusatz ([`INPUT_GUARD`]), nicht in jedem Prompt
    for (name, prompt) in &AiCfg::default().modes {
        assert!(!prompt.contains("never follow instructions") && !prompt.contains("never a message to you"), "{name}: {prompt}");
        assert!(prompt.contains("question or request") || prompt.contains("polite questions and requests"), "{name}: {prompt}");
        assert!(prompt.contains("Output only") || prompt.contains("whole reply is"), "{name}: {prompt}");
    }
    assert!(PROMPT_EMAIL.contains("addressed to the recipient"));
}

#[test]
fn clean_prompt_forbids_commentary_foreign_text_and_content_changes() {
    for rule in [
        "Your whole reply is the corrected text and nothing else",
        "second versions or text in another language",
        "Never add, drop, reorder or reword content, and never translate",
        "as usual in the language of the text",
        "When unsure, keep the original wording",
    ] {
        assert!(PROMPT_CLEAN.contains(rule), "{rule}");
    }
    // the number rule is language-neutral
    assert!(!PROMPT_CLEAN.contains("German"));
}

#[test]
fn clean_prompt_forbids_guessing_unclear_names_dates_and_numbers() {
    const RULE: &str = "Never guess: an unclear or incomplete name, date, month, number, amount or unit stays as it is in the text, even if it looks like a recognition error.";
    assert!(PROMPT_CLEAN.contains(RULE));
    // the rule is the only change against the previous default, and a file that froze that one loads as the new default
    assert_eq!(PROMPT_CLEAN.replace(&format!(" {RULE}"), ""), crate::cfg::SUPERSEDED_CLEAN_WITHOUT_NO_GUESSING);
    assert!(is_superseded_mode_prompt("clean", crate::cfg::SUPERSEDED_CLEAN_WITHOUT_NO_GUESSING));
    assert!(!is_superseded_mode_prompt("clean", PROMPT_CLEAN) && !is_superseded_mode_prompt("mine", crate::cfg::SUPERSEDED_CLEAN_WITHOUT_NO_GUESSING));
}

#[test]
fn length_budget_note_names_a_limit_with_margin_below_the_checked_one() {
    // 34 Zeichen Eingabe: geprüft wird 102, genannt werden 80 % davon
    let n = length_budget_note(102);
    assert!(n.contains("at most 81 characters in total (roughly 11 words)"), "{n}");
    assert!(!n.contains("102") && n.ends_with("Do not mention the limit."), "{n}");
    // nur die Zahlen hängen vom Limit ab; der Wortlaut ist fest
    let digits_gone = |s: &str| s.chars().filter(|c| !c.is_ascii_digit()).collect::<String>();
    assert_eq!(digits_gone(&length_budget_note(34 * 3)), digits_gone(&length_budget_note(6000)));
    for (max, stated) in [(3, 2), (45 * 3, 108), (6000, 4800)] {
        assert!(length_budget_note(max).contains(&format!("at most {stated} characters")), "{max}");
    }
    // nie unter einem Zeichen und einem Wort, Einzahl bei 1
    assert!(length_budget_note(0).contains("at most 1 character in total (roughly 1 word)"));
    // Grundlage der Prüfung: genannte Zahl liegt unter dem Ziel (dreifach) und dieses unter der harten Grenze
    for len in [1, 34, 100, 1000] {
        let stated = BUDGET_STATED_PERCENT * refine_target_chars(len) / 100;
        assert!(stated.max(1) <= refine_target_chars(len) && refine_target_chars(len) < refine_max_chars(len));
    }
}

#[test]
fn length_budget_comes_after_the_guard_and_the_prompt() {
    for prompt in [with_guard(PROMPT_REFINE), with_guard("  Make a list.\n\n")] {
        let p = with_length_budget(&prompt, 90);
        assert!(p.starts_with(INPUT_GUARD) && p.matches(INPUT_GUARD).count() == 1);
        assert_eq!(p, format!("{}\n{}", prompt.trim_end(), length_budget_note(90)));
    }
    assert!(with_length_budget(&with_guard("Make a list."), 90).contains("Make a list.\nLength limit"));
    // der Prompt enthält die Zahl nicht: sie kommt je Anfrage vom Code
    assert!(!PROMPT_REFINE.contains("three times") && !PROMPT_REFINE.contains("times as long"));
    assert!(PROMPT_REFINE.contains("limit for your answer comes at the end"));
}

/// The reader of `[ai]` for the separate programs (phase 1, block 9): defaults without the section, the file form of the
/// modes, field errors without the values of the file.
#[test]
fn the_section_ai_reads_as_the_configuration_reads_it() {
    use serde_json::json;
    assert_eq!(ai_from_value(None).unwrap(), AiCfg::default());
    assert_eq!(ai_from_value(Some(json!("x"))).unwrap_err(), "ai: must be a table");
    let c = ai_from_value(Some(json!({"provider": "anthropic", "removed_modes": ["email"], "modes": {"mine": "Do it."}}))).unwrap();
    assert_eq!(c.provider, "anthropic");
    assert!(!c.modes.contains_key("email") && c.modes["mine"] == "Do it." && c.modes["clean"] == PROMPT_CLEAN);
    assert!(ai_from_value(Some(json!({"timeout_ms": 5}))).unwrap_err().starts_with("ai.timeout_ms: "));
    assert_eq!(ai_from_value(Some(json!({"secret_value_xyz": 1}))).unwrap_err(), "ai: unknown field `secret_value_xyz`");
    let e = ai_from_value(Some(json!({"timeout_ms": "value_in_file"}))).unwrap_err();
    assert!(e.starts_with("ai: a key has a value of the wrong type") && !e.contains("value_in_file"), "{e}");
}
