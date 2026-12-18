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

//! The built-in text actions as data: name, key, label, what happens with the answer and the default prompt. The
//! catalogue is configuration-shaped (the default of `actions.prompts` comes from [`crate::ACTION_PROMPTS`]) and read by
//! the settings window, the overlay and the daemon; the daemon's menu and prompt building stay in the root package
//! (`actions::catalog`) until the tool block of the text actions.

use crate::ACTION_PROMPTS;
use dictate_ai_config::{builtin_mode, REFINE_MODE};
use serde::Serialize;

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
    /// Die Antwort ist ein ausgearbeiteter, deutlich längerer Text ([`refine_max_chars`] statt etwa Eingabelänge)
    pub grows: bool,
    /// Eingebauter KI-Modus mit derselben Aufgabe und demselben Vorgabe-Prompt; solange der Modus unverändert ist,
    /// steht er nicht ein zweites Mal als `mode:<name>` im Menü
    pub mode: Option<&'static str>,
    /// Änderungen gegenüber der Markierung standardmäßig markieren ([`diff::words`]); nur bei [`Output::Replace`]
    /// sinnvoll. Aus bei Übersetzungen (jedes Wort ist neu) und bei Refine prompt (der Text wird neu geschrieben).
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
