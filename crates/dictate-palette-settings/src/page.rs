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

//! The page of the command palette: everything in `palette.toml`. What the user types is checked at once with the functions of the
//! program itself ([`PaletteCfg::check_root`], [`PaletteCfg::check_argv`], [`PaletteCfg::check_search_url`]).

use dictate_config_files::{ConfigSet, File};
use dictate_egui_kit::{layout_log, theme::*, widgets::*};
use dictate_tool_config::palette::{Config, PaletteCfg, DEFAULT_SEARCH_URL, DEPTH_RANGE, MAX_ROOTS, TIMEOUT_RANGE};
use dictate_tool_window::own::{flat, nested, Own, Page, Values};
use dictate_tool_window::parts::{at, bullets, hint, key_row, list, note, shown_model, WIDE};
use egui::Ui;

const RESCAN: &str = "pal_sources_refresh";
const CLEAR: &str = "pal_frecency_clear";

#[derive(Default)]
pub struct Palette {
    /// `palette.toml` is there. Before that, questions use the model of the palette, afterwards the one of the text actions (D7).
    split: bool,
    /// It was there and is gone: the palette and what the text actions do for it are off
    lost: bool,
    /// "Clear history" waits for the confirmation
    confirm: bool,
}

/// The settings of the page. The model is the business of the window.
fn values(cfg: &PaletteCfg) -> Values {
    let mut v = flat(serde_json::to_value(cfg).unwrap_or_default(), &[]);
    v.remove("model");
    v
}

fn settings(values: &Values) -> Result<PaletteCfg, String> {
    serde_json::from_value(nested(values)).map_err(|_| "palette: a value of the wrong type".into())
}

impl Own for Palette {
    fn label(&self) -> &'static str {
        "Palette"
    }

    fn read(&mut self, set: &ConfigSet, text: Option<&str>) -> Result<Values, String> {
        self.split = set.has(File::Palette);
        self.lost = set.lost(File::Palette);
        Ok(values(&Config::read(set, text)?.palette))
    }

    fn defaults(&self) -> Values {
        values(&PaletteCfg::default())
    }

    fn check(&self, values: &Values) -> Result<(), String> {
        Config { palette: settings(values)?, ..Config::default() }.check()
    }

    fn name(&self, key: &str) -> String {
        match key {
            "enabled" => "Command palette",
            "timeout_ms" => "Timeout",
            "project_roots" => "Project roots",
            "project_depth" => "Search depth",
            "terminal" => "Terminal",
            "project_command" => "Command in projects",
            "clipboard_command" => "Clipboard history",
            "emoji_command" => "Emoji picker",
            "web_search_url" => "Search engine address",
            "frecency" => "Remember what you pick",
            _ => key,
        }
        .into()
    }

    fn show(&mut self, ui: &mut Ui, page: &mut Page) {
        let Ok(mut p) = settings(page.values) else { return };
        page_header(ui, "Palette", "One input line for windows and workspaces, apps and projects, web searches and questions. Mod+Alt+Space opens it.");
        feature_switch(ui, &mut p.enabled, "Enabled", "Disabled");
        if p.enabled {
            group(ui, "AI", |ui| self.ai(ui, page, &mut p));
            group(ui, "Projects", |ui| projects(ui, page, &mut p));
            group(ui, "Terminal", |ui| terminal(ui, page, &mut p));
            group(ui, "Clipboard and emoji", |ui| widgets(ui, page, &mut p));
            group(ui, "Web search", |ui| web_search(ui, page, &mut p));
            group(ui, "Frequent picks", |ui| self.picks(ui, page, &mut p));
            group(ui, "Privacy", privacy);
            group(ui, "Keys", keys);
        } else {
            ui.add(egui::Label::new(secondary("The palette is off. Turn it on and press Apply.")).wrap());
        }
        *page.values = values(&p);
    }
}

impl Palette {
    fn ai(&self, ui: &mut Ui, page: &mut Page, p: &mut PaletteCfg) {
        page.server(
            ui,
            "The AI turns a line that no entry matches clearly into a command. The line goes to this provider, see Privacy below.",
            "The AI turns a line that no entry matches clearly into a command. The server is local, so the line stays on this computer.",
        );
        let shared = shown_model(page.ai.effective_model(), "not set yet");
        page.model(ui, &format!("Empty uses the model of the AI settings ({shared})."));
        let about = "How long the AI may take to turn a line into a command.";
        field(ui, "Timeout", Some(about), page.err("palette.timeout_ms").as_deref(), |ui, e| {
            let r = at(ui, "timeout_ms", |ui| number(ui, &mut p.timeout_ms, TIMEOUT_RANGE.0, TIMEOUT_RANGE.1, " ms", e));
            note(ui, "timeout_ms", &r);
        });
        hint(ui, "Questions (?) and Explain clipboard are text actions: they keep the timeout and the length limit set there (dictate-actions settings).");
        hint(
            ui,
            if self.lost {
                "They are off while palette.toml is missing. Once you click Apply they use the model of the text actions."
            } else if self.split {
                "They use the model of the text actions, too."
            } else {
                "Until you save here for the first time they use the model above, afterwards the one of the text actions."
            },
        );
    }

    fn picks(&mut self, ui: &mut Ui, page: &mut Page, p: &mut PaletteCfg) {
        let about = "Entries you pick often move up. Only the target is counted (an app, a project, a command), never what you typed. Kept in ~/.local/state/dictate-palette/frecency.json, readable only by you.";
        field(ui, "Remember what you pick", Some(about), page.err("palette.frecency").as_deref(), |ui, _| {
            let r = at(ui, "frecency", |ui| toggle_chip(ui, &mut p.frecency, "Remember", "Do not remember"));
            note(ui, "frecency", &r);
        });
        let on = is_on(page.saved);
        ui.add_enabled_ui(on, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                if self.confirm {
                    let r = secondary_button(ui, "Really delete");
                    note(ui, "clear.yes", &r);
                    if r.clicked() {
                        self.confirm = false;
                        page.call(CLEAR);
                    }
                    self.confirm &= !link_button(ui, "Keep").clicked();
                } else {
                    let r = secondary_button(ui, "Clear history");
                    note(ui, "clear", &r);
                    self.confirm = r.clicked();
                }
            });
        });
        page.answer(ui, CLEAR, "History cleared.");
        if !on {
            hint(ui, "Press Apply first: the palette is still off.");
        }
    }
}

fn is_on(saved: &Values) -> bool {
    saved.get("enabled").is_some_and(|v| v == true)
}

fn projects(ui: &mut Ui, page: &mut Page, p: &mut PaletteCfg) {
    let bad: Vec<Option<String>> = p.project_roots.iter().map(|r| if r.trim().is_empty() { None } else { PaletteCfg::check_root(r).err() }).collect();
    let too_many = (p.project_roots.len() > MAX_ROOTS).then(|| format!("at most {MAX_ROOTS} roots, got {}", p.project_roots.len()));
    let (refused, at_entry) = page.err_in("palette.project_roots");
    let error = too_many.or_else(|| bad.iter().flatten().next().cloned()).or(refused);
    let about = "Git repositories under these folders show up as projects; starting one opens a terminal in its folder (see Terminal below). A leading ~ is your home folder.";
    field(ui, "Project roots", Some(about), error.as_deref(), |ui, _| {
        list(ui, "project_roots", &mut p.project_roots, "Add root", |i| bad.get(i).is_some_and(Option::is_some) || at_entry == Some(i));
    });
    let about = "1 looks directly inside each root, 2 one folder deeper. Worktrees under .claude/worktrees are skipped.";
    field(ui, "Search depth", Some(about), page.err("palette.project_depth").as_deref(), |ui, _| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for depth in DEPTH_RANGE.0..=DEPTH_RANGE.1 {
                let r = chip(ui, &depth.to_string(), p.project_depth == depth);
                layout_log::note(ui, || format!("project_depth.{depth}"), &r);
                if r.clicked() {
                    p.project_depth = depth;
                }
            }
        });
    });
    ui.add_enabled_ui(is_on(page.saved), |ui| {
        let r = secondary_button(ui, "Rescan apps and projects");
        note(ui, "rescan", &r);
        if r.clicked() {
            page.call(RESCAN);
        }
    });
    page.answer(ui, RESCAN, "Apps and projects will be read again.");
    hint(ui, "Apps and projects update on their own. Rescan reads them again right away.");
}

/// A command as a list of its arguments. An empty entry has just been added and counts only when it is saved.
fn command(ui: &mut Ui, page: &Page, key: &'static str, label: &str, about: &str, argv: &mut Vec<String>) {
    let filled: Vec<String> = argv.iter().map(|a| if a.is_empty() { "x".into() } else { a.clone() }).collect();
    let (error, bad) = match PaletteCfg::check_argv(&filled) {
        Err((i, m)) => (Some(m), i),
        Ok(()) => page.err_in(&format!("palette.{key}")),
    };
    field(ui, label, Some(about), error.as_deref(), |ui, _| list(ui, key, argv, "Add argument", |i| bad == Some(i)));
}

fn terminal(ui: &mut Ui, page: &Page, p: &mut PaletteCfg) {
    let about = "The terminal program, then its arguments up to the command it runs, one per row (for example alacritty, then -e; or kitty alone). Used for projects and for apps that need a terminal. Empty picks the first installed of xdg-terminal-exec, alacritty, kitty, foot, ghostty, wezterm, konsole, gnome-terminal and xterm.";
    command(ui, page, "terminal", "Terminal", about, &mut p.terminal);
    let about = "What opening a project runs in the terminal, in the project folder, one argument per row (for example claude). Empty opens your shell.";
    command(ui, page, "project_command", "Command in projects", about, &mut p.project_command);
}

fn widgets(ui: &mut Ui, page: &Page, p: &mut PaletteCfg) {
    let about = "The program that shows your clipboard history, then its arguments, one per row (for example copyq, then toggle). Empty uses the clipboard panel of Noctalia. The palette offers the clipboard history only if the program is installed.";
    command(ui, page, "clipboard_command", "Clipboard history", about, &mut p.clipboard_command);
    let about = "The program that lets you pick an emoji, then its arguments, one per row (for example bemoji). Empty uses rofi with the rofi-emoji plugin. The palette offers the emoji picker only if the program is installed.";
    command(ui, page, "emoji_command", "Emoji picker", about, &mut p.emoji_command);
}

fn web_search(ui: &mut Ui, page: &Page, p: &mut PaletteCfg) {
    let error = PaletteCfg::check_search_url(&p.web_search_url).err().or_else(|| page.err("palette.web_search_url"));
    let about = "Used by \"g words\" and by searches the AI suggests. {query} marks where the words go: exactly once, in the path, the query or the fragment.";
    field(ui, "Search engine address", Some(about), error.as_deref(), |ui, e| {
        let r = at(ui, "web_search_url", |ui| mono_edit(ui, &mut p.web_search_url, e, WIDE));
        note(ui, "web_search_url", &r);
    });
    if p.web_search_url != DEFAULT_SEARCH_URL {
        ui.scope(|ui| {
            ui.spacing_mut().button_padding.x = 0.0;
            if link_button(ui, "Reset to default").clicked() {
                p.web_search_url = DEFAULT_SEARCH_URL.into();
            }
        });
    }
}

fn privacy(ui: &mut Ui) {
    bullets(
        ui,
        &[
            "To the AI go only the line you type or say and the list of commands, never window titles or the names of your apps and projects.",
            "A line that looks like a secret is never sent to a cloud server.",
            "The AI only picks a command from a fixed list. What runs is decided on this computer, never text the AI makes up.",
            "Explain clipboard is the only command that reads the clipboard. It shows the text first and sends it only after you confirm.",
        ],
    );
}

fn keys(ui: &mut Ui) {
    ui.label(secondary("Mod+Alt+Space opens the panel. Keys in the panel:"));
    ui.add_space(8.0);
    key_row(ui, "Enter", "Run the selected entry, or ask the AI when nothing matches clearly");
    key_row(ui, "Ctrl+Enter", "Ask the AI, even when an entry matches");
    key_row(ui, "Hold Mod+E", "Speak a command, release to put it in the line");
    key_row(ui, "Esc", "Cancel the AI or the recording, then close");
    hairline(ui);
    ui.add_space(8.0);
    hint(ui, "A spoken command only fills the line. Enter runs it, as if you had typed it.");
}

#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;
#[cfg(test)]
mod tests;
