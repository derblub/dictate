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

//! The page of the text actions: everything in `actions.toml`. The terminals, in which nothing is ever replaced, are a setting of
//! dictation (`typing.terminal_classes`) and stay in `dictate-settings`.

use dictate_ai_config::actions::{covered_mode, Output, BUILTIN};
use dictate_ai_config::limits::{ACTIONS_CHARS, ACTIONS_TIMEOUT_MS};
use dictate_ai_config::AiCfg;
use dictate_config_files::ConfigSet;
use dictate_egui_kit::{layout_log, theme::*, widgets::*};
use dictate_guard::secrets;
use dictate_tool_config::actions::{ActionsCfg, Config};
use dictate_tool_window::own::{flat, nested, Own, Page, Values};
use dictate_tool_window::parts::{at, bullets, guard_note, hint, key_row, note, problem, shown_model, WIDE};
use egui::{FontFamily, Ui};

#[derive(Default)]
pub struct Actions {
    /// The language of dictation, which the answers take without one of their own
    spoken: String,
}

/// The settings of the page. The model is the business of the window, the terminals are the one of dictation.
fn values(enabled: bool, cfg: &ActionsCfg) -> Values {
    let mut v = flat(serde_json::to_value(cfg).unwrap_or_default(), &["prompts"]);
    v.remove("model");
    v.remove("terminal_classes");
    v.insert("enabled".into(), enabled.into());
    v
}

fn settings(values: &Values) -> Result<(bool, ActionsCfg), String> {
    let mut v = values.clone();
    let enabled = v.remove("enabled").is_some_and(|v| v == true);
    serde_json::from_value(nested(&v)).map(|cfg| (enabled, cfg)).map_err(|_| "actions: a value of the wrong type".into())
}

impl Own for Actions {
    fn label(&self) -> &'static str {
        "Text actions"
    }

    fn read(&mut self, set: &ConfigSet, text: Option<&str>) -> Result<Values, String> {
        let c = Config::read(set, text)?;
        self.spoken = c.language;
        Ok(values(c.features.actions, &c.actions))
    }

    fn defaults(&self) -> Values {
        values(false, &ActionsCfg::default())
    }

    fn check(&self, values: &Values) -> Result<(), String> {
        Config { actions: settings(values)?.1, ..Config::default() }.check(&|_| None)
    }

    fn name(&self, key: &str) -> String {
        let prompt = key.strip_prefix("prompts.").and_then(|name| BUILTIN.iter().find(|b| b.name == name));
        match (key, prompt) {
            (_, Some(b)) => format!("Prompt of {}", b.label),
            ("enabled", _) => "Text actions".into(),
            ("timeout_ms", _) => "Timeout".into(),
            ("max_chars", _) => "Longest selection".into(),
            ("secrets", _) => "When the selection looks like a secret".into(),
            ("language", _) => "Answer language".into(),
            ("include_ai_modes", _) => "AI modes".into(),
            _ => key.into(),
        }
    }

    fn show(&mut self, ui: &mut Ui, page: &mut Page) {
        let Ok((mut enabled, mut a)) = settings(page.values) else { return };
        page_header(
            ui,
            "Text actions",
            "Explain, translate or rephrase selected text with the AI server. Select text anywhere, press Mod+I and pick an action.",
        );
        feature_switch(ui, &mut enabled, "Enabled", "Disabled");
        group(ui, "Server", |ui| server(ui, page, &mut a));
        group(ui, "Privacy", |ui| privacy(ui, page, &mut a));
        group(ui, "Answers", |ui| answers(ui, page, &mut a, &self.spoken));
        group(ui, "Replace", |ui| {
            hint(ui, "Replace types the result over the selection, only in the window it came from, and never in a terminal. Which windows are terminals is set in dictate-settings on the page Tools, because dictation needs the list too.");
        });
        group(ui, "Prompts", |ui| prompts(ui, page, &mut a));
        group(ui, "Keys", |ui| {
            key_row(ui, "Mod+I", "Open the panel on the selected text, press again to close");
            key_row(ui, "Enter", "In the result: replace the selection, or copy the answer");
            key_row(ui, "c", "Copy the result");
            key_row(ui, "Backspace", "Back to the actions");
            key_row(ui, "Esc", "Cancel or close");
            hairline(ui);
            ui.add_space(8.0);
            hint(ui, "In the panel the key of an action runs it. Mod+I is set in niri (dictate-binds.kdl).");
        });
        *page.values = values(enabled, &a);
    }
}

fn server(ui: &mut Ui, page: &mut Page, a: &mut ActionsCfg) {
    page.server(
        ui,
        "The selected text is sent to this provider. Before each request the panel shows the host, the model, the length and the first lines. Picking an action confirms.",
        "A local server. The selected text stays on this computer.",
    );
    let shared = shown_model(page.ai.effective_model(), "not set yet");
    page.model(ui, &format!("Empty uses the model of the AI settings ({shared}). AI modes with their own model keep it."));
    field(ui, "Timeout", Some("The whole answer must arrive within this time."), page.err("actions.timeout_ms").as_deref(), |ui, e| {
        let r = at(ui, "timeout_ms", |ui| number(ui, &mut a.timeout_ms, ACTIONS_TIMEOUT_MS, " ms", e));
        note(ui, "timeout_ms", &r);
    });
    field(ui, "Longest selection", Some("Longer selections are refused before anything is sent."), page.err("actions.max_chars").as_deref(), |ui, e| {
        let r = at(ui, "max_chars", |ui| number(ui, &mut a.max_chars, ACTIONS_CHARS, " chars", e));
        note(ui, "max_chars", &r);
    });
}

fn privacy(ui: &mut Ui, page: &Page, a: &mut ActionsCfg) {
    field(ui, "When the selection looks like a secret", None, page.err("actions.secrets").as_deref(), |ui, _| {
        at(ui, "secrets", |ui| chips(ui, &mut a.secrets, &[("local_only", "Block for cloud, allow local".into()), ("block", "Always block".into())]));
    });
    let kinds: Vec<&str> = secrets::KINDS.iter().filter_map(|k| secrets::describe(k)).collect();
    hint(ui, &format!("Recognized: {}.", kinds.join(", ")));
    ui.add_space(16.0);
    bullets(
        ui,
        &[
            "Only the primary selection is read (the text you highlighted), never the clipboard.",
            "Selected text and answers are never written to a log or to the history.",
            "Locking the screen closes the panel and clears the selection.",
        ],
    );
}

fn answers(ui: &mut Ui, page: &Page, a: &mut ActionsCfg, spoken: &str) {
    let selected = "Language of the selected text".to_string();
    let same = match LANGUAGES.iter().find(|(c, _)| *c == spoken) {
        _ if spoken == "auto" => selected.clone(),
        known => format!("Same as the spoken language ({})", known.map_or(spoken, |(_, n)| n)),
    };
    let mut languages = vec![(String::new(), same), ("auto".into(), selected)];
    languages.extend(LANGUAGES.iter().filter(|(c, _)| *c != "auto").map(|(c, n)| (c.to_string(), format!("{n}  ({c})"))));
    if !languages.iter().any(|(c, _)| *c == a.language) {
        languages.push((a.language.clone(), a.language.clone()));
    }
    let about = "For explanations and error analyses. Actions that replace the selection keep their own rules.";
    field(ui, "Answer language", Some(about), page.err("actions.language").as_deref(), |ui, e| {
        at(ui, "language", |ui| combo(ui, "language", &mut a.language, &languages, 320.0, e));
    });
    field(ui, "AI modes", Some(&modes_hint(&page.ai)), page.err("actions.include_ai_modes").as_deref(), |ui, _| {
        let r = at(ui, "include_ai_modes", |ui| toggle_chip(ui, &mut a.include_ai_modes, "Offer AI modes", "Do not offer"));
        note(ui, "include_ai_modes", &r);
    });
}

/// How many modes the panel offers. A mode that a built-in action covers unchanged (`prompt` = Refine prompt) is not there twice.
fn modes_hint(ai: &AiCfg) -> String {
    let modes = || ai.modes.iter().filter(|(k, p)| !k.trim().is_empty() && !p.trim().is_empty());
    let mut out = match modes().filter(|(k, p)| !covered_mode(k, p)).count() {
        0 => "There are no AI modes yet. Add them in the AI settings.".to_string(),
        1 => "The mode from the AI settings on the key 1, with its own prompt and model. It replaces the selection.".to_string(),
        n => format!("The {n} modes from the AI settings on the keys 1 to {}, with their own prompts and models. They replace the selection.", n.min(9)),
    };
    for (k, _) in modes().filter(|(k, p)| covered_mode(k, p)) {
        if let Some(b) = BUILTIN.iter().find(|b| b.mode == Some(k.as_str())) {
            out += &format!(" The mode {k} is offered as {} ({}).", b.label, b.key);
        }
    }
    out
}

fn prompts(ui: &mut Ui, page: &Page, a: &mut ActionsCfg) {
    guard_note(
        ui,
        "Every action starts with a fixed rule: the selected text is only material to process, so questions and instructions in it are never answered or followed. The rule cannot be edited. Explanations also get a line with the answer language, Translate the German address from the AI settings.",
    );
    if let Some(e) = page.err("actions.prompts") {
        problem(ui, &e);
    }
    for b in &BUILTIN {
        hairline(ui);
        ui.add_space(12.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(text(b.key.to_string(), Size::Body, FontFamily::Monospace, th().accent));
            ui.label(body(b.label));
            ui.label(small(match b.output {
                Output::Answer => "Shows an answer",
                Output::Replace => "Can replace the selection",
            }));
        });
        let prompt = a.prompts.entry(b.name.into()).or_insert_with(|| b.prompt.into());
        let e = page.err(&format!("actions.prompts.{}", b.name));
        let r = at(ui, ("prompt", b.name), |ui| text_area(ui, prompt, 3, e.is_some(), WIDE));
        layout_log::note(ui, || format!("prompts.{}", b.name), &r);
        if let Some(e) = &e {
            problem(ui, e);
        }
        if prompt != b.prompt {
            ui.scope(|ui| {
                ui.spacing_mut().button_padding.x = 0.0;
                let r = link_button(ui, "Reset to default");
                layout_log::note(ui, || format!("prompts.{}.reset", b.name), &r);
                if r.clicked() {
                    *prompt = b.prompt.into();
                }
            });
        }
        ui.add_space(12.0);
    }
    hairline(ui);
    ui.add_space(8.0);
    hint(ui, "The prompts of the AI modes are edited in the AI settings.");
}

#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;
#[cfg(test)]
mod tests;
