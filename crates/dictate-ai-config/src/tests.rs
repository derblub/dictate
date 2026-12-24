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

/// Invented keys in the forms of the providers: Anthropic, OpenAI (old and new), OpenRouter, DeepSeek, Google (old and new), Groq, xAI, Hugging Face
const KEYS: [&str; 10] = [
    concat!("sk", "-ant-api03-Zz9xW8vU7tS6rQ5pO4nM3lK2jI1h-G0fE9dC8bA7_zY6xW5vU4tS3-AA"),
    concat!("sk", "-PRIVATEa1B2c3D4e5F6g7H8i9J0kKlLmMnNoOpPqQrRsS"),
    concat!("sk", "-proj-Zz9xW8vU7tS6rQ5pO4nM3lK2_jI1hG0fE9dC8bA7zY6xW5-vU4tS3"),
    concat!("sk", "-or-v1-0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"),
    concat!("sk", "-0123456789abcdef0123456789abcdef"),
    concat!("AI", "zaSyZz9xW8vU7tS6rQ5pO4nM3lK2jI1hG0fE9"),
    concat!("A", "Q.Zz9xW8vU7tS6rQ5pO4nM3lK2_jI1hG0fE9dC8bA7zY6xW5-vU4tS3"),
    concat!("gs", "k_Zz9xW8vU7tS6rQ5pO4nM3lK2jI1hG0fE9dC8bA7zY6xW5vU4tS3r"),
    concat!("xa", "i-Zz9xW8vU7tS6rQ5pO4nM3lK2jI1hG0fE9dC8bA7zY6xW5vU4tS3r"),
    concat!("h", "f_ZzYyXxWwVvUuTtSsRrQqPpOoNnMmLlKkJj"),
];

/// Pasted without selecting the old content first, a key stands behind, before or in the middle of a path.
#[test]
fn a_key_next_to_a_path_is_no_path() {
    let mut missed = vec![];
    for key in KEYS {
        for with in [
            format!("/run/openai{key}"),
            format!("~/.config/openai/key{key}"),
            format!("~/keys/claude{key}"),
            format!("~/secrets/data{key}"),
            format!("/run/openai {key}"),
            format!("/run/secrets/{key}"),
            format!("~/{key}"),
            format!("/{key}"),
            format!("/run/{key}openai"),
            format!("/run/{key}/openai.txt"),
            format!(" /run/openai.key{key} "),
        ] {
            if is_key_path(&with) || !hides_key(&with) {
                missed.push(with);
            }
        }
    }
    // behind a word that makes "disk-", "task-" or "desk-" of it, the capital letters of a key still tell it from a name
    for path in ["/mnt/di", "/home/x/ta", "/home/x/de"] {
        missed.extend([KEYS[0], KEYS[1], KEYS[2]].map(|k| format!("{path}{k}")).into_iter().filter(|p| is_key_path(p)));
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

#[test]
fn names_that_only_resemble_a_key_are_paths() {
    let refused: Vec<&str> = [
        "",
        "/",
        "~/k",
        "/run/openai",
        "~/.config/anthropic/api-key",
        "~/.config/sk-ant-key",
        "~/.config/sk-ant-api03-key.txt",
        "~/keys/sk-ant-production-2026-workspace-key",
        "~/keys/sk-ant-backup20261224.txt",
        "~/keys/sk-openai-2026-12-24-backup.txt",
        "~/keys/sk-proj-dictate-desktop-2026.key",
        "~/keys/hf_token_for_dictate_2026",
        "~/keys/gsk_dictate_desktop_2026",
        "~/keys/xai-dictate-desktop-2026",
        "/run/secrets/risk-assessment-2026-q4-final",
        "/var/backups/disk-backup-2026-12-24-full/key",
        "/etc/desk-lamp-2/key",
        "/tmp/task-3f2504e0-4f89-11d3-9a0c-0305e82c3301/key",
        "/tmp/task-0123456789abcdef0123456789abcdef/key",
        "/mnt/disk-WD40EFRX68N32N0WCC7K0AB1234/key",
        "/run/media/x/0f3b5c1e-7a2d-4d7b-9f63-2b1c0d9e8f7a/key",
        "/nix/store/0c1b2a3d4f5g6h7i8j9k0l1m2n3p4q5r-openai-key",
        "/home/x/FAQ.md",
        "/home/x/FAQ.iPhone15ProMax-Handbuch-2026.pdf",
        "/home/x/NASDAQ.Report2026Q4Final-Entwurf.xlsx",
        "/home/x/AQ.Backup20261224.key",
        "/home/x/AQ.0123456789abcdef0123456789abcdef.key",
        "/home/x/.ssh/id_ed25519_sk-laptop-2026-12-24",
        "/home/x/Schlüssel für die KI/anthropic.key",
    ]
    .into_iter()
    .filter(|p| !is_key_path(p) || hides_key(p))
    .collect();
    assert!(refused.is_empty(), "{refused:#?}");
}

/// Whatever the server is: also one that may name its models as it likes.
#[test]
fn a_key_is_no_model() {
    let mut wrong = vec![];
    for (preset, provider, endpoint) in [
        ("anthropic", "anthropic", ""),
        ("openai", "openai", ""),
        ("ollama", "ollama", ""),
        ("custom", "openai", "https://llm.example/v1"),
        ("custom", "anthropic", "http://127.0.0.1:4000"),
    ] {
        let cfg = AiCfg { preset: preset.into(), provider: provider.into(), endpoint: endpoint.into(), ..AiCfg::default() };
        // the beginning alone is enough, no model begins like that
        let mut keys: Vec<String> = KEYS.map(String::from).to_vec();
        keys.extend([concat!("sk", "-ant-PRIVATE").into(), concat!("sk", "-PRIVATE").into(), format!("  {} ", KEYS[1]), format!("gpt-4o{}", KEYS[1])]);
        for key in keys {
            match cfg.check_model(&key) {
                Err(m) if m.contains("API key") && !m.contains("PRIVATE") && !m.contains(key.trim()) => {}
                other => wrong.push(format!("{preset}/{provider}, {key:?}: {other:?}")),
            }
        }
        for model in [
            "",
            "gpt-4o-2024-11-20",
            "qwen2.5:7b-instruct-q4_K_M",
            "xai-org/grok-2",
            "openrouter/risk-model-2026-12-24-large",
            "hf.co/x/multitask-bert-base-uncased-2024",
            "meta-llama/llama-4-scout-17b-16e-instruct",
            "accounts/x/models/disk-0123456789abcdef0123",
            "hf.co/x/FAQ.iPhone15ProMax-7b-instruct-2026",
            "ft:gpt-4o-mini-2024-07-18:x::AbCdEfGh12",
        ] {
            if matches!(cfg.check_model(model), Err(m) | Ok(Some(m)) if m.contains("API key")) {
                wrong.push(format!("{preset}/{provider}: {model:?} is refused"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
