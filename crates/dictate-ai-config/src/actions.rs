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

//! The built-in text actions as data: name, key, label, what happens with the answer and the default prompt, and the
//! bounds of the section `[actions]`. The catalogue is configuration-shaped (the default of `actions.prompts` is
//! [`ACTION_PROMPTS`]) and read by the settings window, the overlay and the program `dictate-actions`, which builds the
//! menu and the prompts from it. It moved here from `dictate-config` in phase 1, block 9, so that program reaches it
//! through `dictate-ai` without linking the configuration of dictation; `dictate-config` re-exports it under the old
//! paths.

use crate::{builtin_mode, PROMPT_REFINE, REFINE_MODE};
use serde::Serialize;

/// Upper bound of `actions.max_chars`; the CLI reads the selection at most up to the matching number of bytes
pub const ACTIONS_MAX_CHARS: usize = crate::limits::ACTIONS_CHARS.1;
/// Upper bound of `actions.timeout_ms`
pub const ACTIONS_MAX_TIMEOUT_MS: u64 = crate::limits::ACTIONS_TIMEOUT_MS.1;

/// Default system prompts of the built-in text actions (name, prompt), the default of `actions.prompts` in the
/// configuration (`ActionsCfg::prompts` of `dictate-config`). The catalogue [`BUILTIN`] (key, label, output) takes name
/// and prompt from here, in this order.
pub const ACTION_PROMPTS: [(&str, &str); 6] = [
    ("explain", "Explain the text clearly and concisely for a technically literate reader. Start with a one-sentence summary, then add only what is needed to understand it: key terms, context and implications. Use short paragraphs or a short list, no preamble."),
    ("translate", "Translate the text: if it is German, into English; otherwise into German. Write idiomatic, grammatically flawless text as a native speaker would, and keep the meaning, tone and register; in German, choose \"du\" or \"Sie\" from the tone of the source and use it throughout. Keep names, product names, code, URLs, file names and numbers unchanged, and keep the line breaks. Output only the translation: no quotes, notes or explanations."),
    ("rephrase", "Rephrase the text so it reads clearer and more natural. Keep the meaning, language, tone and roughly the length; fix grammar, spelling and punctuation. Keep names, code, URLs and numbers unchanged, and keep the line breaks. Output only the rephrased text: no quotes, notes or explanations."),
    ("refine_prompt", PROMPT_REFINE),
    ("analyze_error", "Analyze the error message or log output. Say briefly what went wrong, the most likely cause and how to fix it. To gather more information, suggest only read-only commands that inspect the system (status, logs, versions, listing files or settings); never suggest commands that change, delete, install or restart anything, describe such fixes in words instead. Be concise and use a short list."),
    ("explain_code", "Explain what the code does, for a developer. Start with a one-sentence summary, then walk through the important parts in order and point out bugs, pitfalls and side effects. Quote identifiers exactly and do not rewrite the code. Be concise."),
];

/// Was mit dem Ergebnis geschieht.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Output {
    /// Anzeigen (kopierbar)
    Answer,
    /// Darf die Markierung ersetzen (außer in Terminals)
    Replace,
}

impl Output {
    pub fn as_str(self) -> &'static str {
        match self {
            Output::Answer => "answer",
            Output::Replace => "replace",
        }
    }
}

/// Eingebaute Aktion mit Vorgabe-Prompt.
pub struct Builtin {
    pub key: char,
    pub name: &'static str,
    pub label: &'static str,
    pub output: Output,
    pub prompt: &'static str,
    /// Die Antwort ist ein ausgearbeiteter, deutlich längerer Text ([`crate::refine_max_chars`] statt etwa Eingabelänge)
    pub grows: bool,
    /// Eingebauter KI-Modus mit derselben Aufgabe und demselben Vorgabe-Prompt; solange der Modus unverändert ist,
    /// steht er nicht ein zweites Mal als `mode:<name>` im Menü
    pub mode: Option<&'static str>,
    /// Änderungen gegenüber der Markierung standardmäßig markieren (Wortdiff `diff::words` von `dictate-actions`); nur
    /// bei [`Output::Replace`] sinnvoll. Aus bei Übersetzungen (jedes Wort ist neu) und bei Refine prompt (der Text wird neu geschrieben).
    pub marks: bool,
}

/// Catalog of the built-in actions. Name and default prompt come from [`ACTION_PROMPTS`], the default of
/// `actions.prompts` in the configuration, in the same order.
pub const BUILTIN: [Builtin; 6] = [
    Builtin {
        key: 'e',
        name: ACTION_PROMPTS[0].0,
        label: "Explain",
        output: Output::Answer,
        grows: false,
        mode: None,
        marks: false,
        prompt: ACTION_PROMPTS[0].1,
    },
    Builtin {
        key: 't',
        name: ACTION_PROMPTS[1].0,
        label: "Translate DE ↔ EN",
        output: Output::Replace,
        grows: false,
        mode: None,
        marks: false,
        prompt: ACTION_PROMPTS[1].1,
    },
    Builtin {
        key: 'r',
        name: ACTION_PROMPTS[2].0,
        label: "Rephrase",
        output: Output::Replace,
        grows: false,
        mode: None,
        marks: true,
        prompt: ACTION_PROMPTS[2].1,
    },
    Builtin {
        key: 'p',
        name: ACTION_PROMPTS[3].0,
        label: "Refine prompt",
        output: Output::Replace,
        grows: true,
        mode: Some(REFINE_MODE),
        marks: false,
        prompt: ACTION_PROMPTS[3].1,
    },
    Builtin {
        key: 'a',
        name: ACTION_PROMPTS[4].0,
        label: "Analyze error",
        output: Output::Answer,
        grows: false,
        mode: None,
        marks: false,
        prompt: ACTION_PROMPTS[4].1,
    },
    Builtin {
        key: 'c',
        name: ACTION_PROMPTS[5].0,
        label: "Explain code",
        output: Output::Answer,
        grows: false,
        mode: None,
        marks: false,
        prompt: ACTION_PROMPTS[5].1,
    },
];

/// Steht der KI-Modus `name` mit dem Prompt `prompt` schon als eingebaute Aktion im Menü? Ja, wenn eine Aktion ihn
/// abdeckt ([`Builtin::mode`]) und sein Prompt wortgleich die Vorgabe ist; ein geänderter Modus ist eine eigene Aufgabe
/// und erscheint als `mode:<name>`. So bleiben die Tasten der übrigen Modi gleich und nichts steht doppelt im Menü.
pub fn covered_mode(name: &str, prompt: &str) -> bool {
    BUILTIN.iter().any(|b| b.mode == Some(name)) && builtin_mode(name).is_some_and(|p| p.trim() == prompt.trim())
}
