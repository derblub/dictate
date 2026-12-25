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

//! The page of the Linux diagnosis: everything in `diagnose.toml`. It says what is collected and what happens before anything is sent
//! also while the diagnosis is off, because that is read before switching it on, and every field can be used then, so that a
//! mistake in a file written by hand is seen. What the user types is checked at once with the functions of the program itself.

use dictate_config_files::ConfigSet;
use dictate_egui_kit::{layout_log, theme::*, widgets::*};
use dictate_tool_config::diagnose::{Config, DiagnoseCfg, PingTargetEntry, MAX_PING_TARGETS, PROFILES, REPORT_KIB_RANGE, ROUNDS_RANGE, TIMEOUT_RANGE};
use dictate_tool_window::own::{flat, nested, Own, Page, Values};
use dictate_tool_window::parts::{at, bullets, hint, key_row, note, shown_model, WIDE};
use egui::{FontFamily, Ui};

#[derive(Default)]
pub struct Diagnose;

/// The settings of the page. The model is the business of the window.
fn values(cfg: &DiagnoseCfg) -> Values {
    let mut v = flat(serde_json::to_value(cfg).unwrap_or_default(), &[]);
    v.remove("model");
    v
}

fn settings(values: &Values) -> Result<DiagnoseCfg, String> {
    serde_json::from_value(nested(values)).map_err(|_| "diagnose: a value of the wrong type".into())
}

impl Own for Diagnose {
    fn label(&self) -> &'static str {
        "Diagnose"
    }

    fn read(&mut self, set: &ConfigSet, text: Option<&str>) -> Result<Values, String> {
        Ok(values(&Config::read(set, text)?.diagnose))
    }

    fn defaults(&self) -> Values {
        values(&DiagnoseCfg::default())
    }

    fn check(&self, values: &Values) -> Result<(), String> {
        Config { diagnose: settings(values)?, ..Config::default() }.check()
    }

    fn name(&self, key: &str) -> String {
        match key {
            "enabled" => "Diagnose",
            "timeout_ms" => "Timeout",
            "report_kib" => "Report size",
            "rounds" => "Rounds",
            "temp_log_dir" => "Temperature log folder",
            "ping_targets" => "Ping targets",
            "pseudonymize" => "Placeholders",
            "boot_hint" => "After an unclean shutdown",
            _ => key,
        }
        .into()
    }

    fn show(&mut self, ui: &mut Ui, page: &mut Page) {
        let Ok(mut d) = settings(page.values) else { return };
        page_header(
            ui,
            "Diagnose",
            "Find out why something broke. It reads the state and the logs of this computer, shows you the report and asks the AI for likely causes. Open it with Mod+Shift+I.",
        );
        feature_switch(ui, &mut d.enabled, "Enabled", "Disabled");
        if !d.enabled {
            ui.add(egui::Label::new(secondary("Diagnose is off and nothing is collected. Turn it on and press Apply.")).wrap());
            ui.add_space(24.0);
        }
        group(ui, "What it does", what_it_does);
        group(ui, "AI", |ui| ai(ui, page, &mut d));
        group(ui, "Sources", |ui| sources(ui, page, &mut d));
        group(ui, "Personal data", |ui| personal(ui, page, &mut d));
        group(ui, "Notice", |ui| {
            let about = "When the previous boot ended without a normal shutdown (crash, freeze, power loss), the overlay says so once after login: \"Last boot ended uncleanly · Mod+Shift+I to diagnose\". While it shows, a click on it opens the diagnosis, like Mod+Shift+I. Nothing is collected or sent; only the end of the previous boot's journal is looked at, once per boot. Needs Diagnose to be enabled.";
            field(ui, "After an unclean shutdown", Some(about), page.err("diagnose.boot_hint").as_deref(), |ui, _| {
                let r = at(ui, "boot_hint", |ui| toggle_chip(ui, &mut d.boot_hint, "Show the notice", "Do not show"));
                note(ui, "boot_hint", &r);
            });
        });
        group(ui, "Keys", keys);
        *page.values = values(&d);
    }
}

fn what_it_does(ui: &mut Ui) {
    ui.add(egui::Label::new(secondary("In the panel you pick what to look at. Each choice is a set of read-only checks:")).wrap());
    ui.add_space(8.0);
    for p in &PROFILES {
        hairline(ui);
        ui.horizontal(|ui| {
            let width = if ui.available_width() < 480.0 { 104.0 } else { 160.0 };
            cell(ui, egui::vec2(width, 32.0), egui::Layout::left_to_right(egui::Align::Center), |ui| ui.label(body(p.label)));
            ui.add(egui::Label::new(secondary(p.description)).wrap());
        });
    }
    hairline(ui);
    ui.add_space(16.0);
    bullets(
        ui,
        &[
            "Read only. Every check is a fixed command with fixed options. Neither you nor the AI types a command, and sudo is never used.",
            "The panel shows the whole report before anything is sent. Only that text goes out, and only after you press Enter. You can leave sections out.",
            "Passwords, keys and tokens in the report are blacked out first, also for a local server.",
            "The AI can suggest more checks from the same fixed list. Each one runs only after you confirm it.",
            "Nothing is stored. The report and the answer stay in memory for at most 30 minutes and are never written to a log or to the history. Copy report puts the report on the clipboard when you ask.",
        ],
    );
}

fn ai(ui: &mut Ui, page: &mut Page, d: &mut DiagnoseCfg) {
    page.server(
        ui,
        "The report goes to this provider, after you have seen it in the panel. The panel names the host and the model first.",
        "The server is local, but the panel still shows the report first, and only that text is sent.",
    );
    // the default as the program chooses it: on a Claude server not the model of the AI settings
    let default = DiagnoseCfg::default().model_for(&page.ai).to_string();
    let about = if default.is_empty() {
        "Empty uses the model of the AI settings, which is not set yet.".into()
    } else if shown_model(&default, "") != default {
        format!("Empty uses the model of the AI settings ({}).", shown_model(&default, ""))
    } else if default == page.ai.effective_model() {
        format!("Empty uses {default}, the model of the AI settings.")
    } else {
        format!("Empty uses {default}: the default for a Claude server, because the report is long.")
    };
    page.model(ui, &about);
    field(ui, "Timeout", Some("How long the AI may take for one round."), page.err("diagnose.timeout_ms").as_deref(), |ui, e| {
        let r = at(ui, "timeout_ms", |ui| number(ui, &mut d.timeout_ms, TIMEOUT_RANGE.0, TIMEOUT_RANGE.1, " ms", e));
        note(ui, "timeout_ms", &r);
    });
    let about = "The most the AI gets of the report. Every check has its own share, long logs are cut at the start and repeated lines are merged. A bigger report costs more and takes longer.";
    field(ui, "Report size", Some(about), page.err("diagnose.report_kib").as_deref(), |ui, e| {
        let r = at(ui, "report_kib", |ui| number(ui, &mut d.report_kib, REPORT_KIB_RANGE.0, REPORT_KIB_RANGE.1, " KiB", e));
        note(ui, "report_kib", &r);
    });
    let about = "The first answer, plus one more round each time you confirm checks the AI suggests. With 1 the AI answers once and suggests no checks.";
    field(ui, "Rounds", Some(about), page.err("diagnose.rounds").as_deref(), |ui, _| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for rounds in ROUNDS_RANGE.0..=ROUNDS_RANGE.1 {
                let r = chip(ui, &rounds.to_string(), d.rounds == rounds);
                layout_log::note(ui, || format!("rounds.{rounds}"), &r);
                if r.clicked() {
                    d.rounds = rounds;
                }
            }
        });
    });
}

fn sources(ui: &mut Ui, page: &Page, d: &mut DiagnoseCfg) {
    let error = DiagnoseCfg::check_temp_log_dir(&d.temp_log_dir).err().or_else(|| page.err("diagnose.temp_log_dir"));
    let about = "If you run a temperature logger: the folder of its CSV files (temps-YYYY-MM-DD.csv, first column the local time). Only files with that name are read. Empty = no temperature log. A leading ~ is your home folder.";
    field(ui, "Temperature log folder", Some(about), error.as_deref(), |ui, e| {
        let r = at(ui, "temp_log_dir", |ui| mono_edit(ui, &mut d.temp_log_dir, e, WIDE));
        note(ui, "temp_log_dir", &r);
    });

    // an empty field has just been added and is a mistake only when it is saved
    let errors: Vec<[Option<String>; 2]> = (0..d.ping_targets.len())
        .map(|i| {
            let (t, refused) = (&d.ping_targets[i], |field: &str| page.err(&format!("diagnose.ping_targets[{i}].{field}")));
            let name = if t.name.is_empty() { None } else { d.check_ping_target_name(i).err() };
            let address = if t.address.is_empty() { None } else { PingTargetEntry::check_address(&t.address).err() };
            [name.or_else(|| refused("name")), address.or_else(|| refused("address"))]
        })
        .collect();
    let count = d.ping_targets.len();
    let too_many = (count > MAX_PING_TARGETS).then(|| format!("at most {MAX_PING_TARGETS} targets, got {count}"));
    let first = errors.iter().zip(1..).find_map(|([name, address], i)| {
        let said = |what: &str, m: &Option<String>| m.as_ref().map(|m| format!("Target {i}, {what}: {m}"));
        said("name", name).or_else(|| said("address", address))
    });
    let error = too_many.or(first).or_else(|| page.err("diagnose.ping_targets"));
    let about = "The name is sent to the AI; the address is not. Only these targets are ever pinged, and only after you confirm a check that names one. With none, the AI cannot suggest a ping.";
    field(ui, "Ping targets", Some(about), error.as_deref(), |ui, _| ping_targets(ui, &mut d.ping_targets, &errors));
}

/// The table of the targets. In a narrow window each one has two rows, with the address and the button in the second one.
fn ping_targets(ui: &mut Ui, targets: &mut Vec<PingTargetEntry>, errors: &[[Option<String>; 2]]) {
    const NAME: f32 = 180.0;
    let stacked = ui.available_width() < 600.0;
    let mut remove = None;
    at(ui, "ping_targets", |ui| {
        if !targets.is_empty() {
            if stacked {
                hint(ui, "Above the name, sent to the AI; below the address, stays here");
            } else {
                ui.horizontal(|ui| {
                    cell(ui, egui::vec2(NAME, 16.0), egui::Layout::left_to_right(egui::Align::Center), |ui| ui.label(small("Name, sent to the AI")));
                    ui.label(small("Address, stays here"));
                });
            }
        }
        for (i, t) in targets.iter_mut().enumerate() {
            let [bad_name, bad_address] = [0, 1].map(|n| errors.get(i).is_some_and(|e| e[n].is_some()));
            let name = |ui: &mut Ui, t: &mut PingTargetEntry| {
                let r = mono_edit_hint(ui, &mut t.name, "nas", bad_name, NAME);
                layout_log::note(ui, || format!("ping_targets[{i}].name"), &r);
            };
            let mut address = |ui: &mut Ui, t: &mut PingTargetEntry| {
                let width = (ui.available_width() - 100.0).clamp(120.0, 300.0);
                let r = mono_edit_hint(ui, &mut t.address, "192.0.2.10 or nas.example.org", bad_address, width);
                layout_log::note(ui, || format!("ping_targets[{i}].address"), &r);
                let r = link_button(ui, "Remove");
                layout_log::note(ui, || format!("ping_targets[{i}].remove"), &r);
                if r.clicked() {
                    remove = Some(i);
                }
            };
            if stacked {
                name(ui, t);
                ui.horizontal(|ui| address(ui, t));
                ui.add_space(8.0);
            } else {
                ui.horizontal(|ui| {
                    name(ui, t);
                    address(ui, t);
                });
            }
        }
        if let Some(i) = remove {
            targets.remove(i);
        }
        ui.add_enabled_ui(targets.len() < MAX_PING_TARGETS, |ui| {
            let r = secondary_button(ui, "Add target");
            note(ui, "ping_targets.add", &r);
            if r.clicked() {
                targets.push(PingTargetEntry { name: String::new(), address: String::new() });
            }
        });
    });
}

fn personal(ui: &mut Ui, page: &Page, d: &mut DiagnoseCfg) {
    let about = "Your user name, host name, IP and MAC addresses, Wi-Fi names, e-mail addresses and home folders become placeholders such as user-1 or ip-3, the same value always the same placeholder. The answer is shown with the placeholders; press p in the panel to see the real values. Names in free text can slip through, so look at the preview.";
    field(ui, "Placeholders", Some(about), page.err("diagnose.pseudonymize").as_deref(), |ui, _| {
        let r = at(ui, "pseudonymize", |ui| toggle_chip(ui, &mut d.pseudonymize, "Replace with placeholders", "Send as is"));
        note(ui, "pseudonymize", &r);
    });
    if !d.pseudonymize {
        let to = if page.ai.is_cloud() { page.host() } else { "the local server".into() };
        let what = format!("Off: these values go to {to} as they are. Passwords, keys and tokens are still blacked out.");
        ui.add(egui::Label::new(text(what, Size::Small, FontFamily::Proportional, th().text)).wrap());
    }
}

fn keys(ui: &mut Ui) {
    ui.label(secondary("Mod+Shift+I opens and closes the panel. Keys in the panel:"));
    ui.add_space(8.0);
    key_row(ui, "Enter", "Collect, then send the report as shown");
    key_row(ui, "Space", "Tick an entry, leave a section out, pick a check");
    key_row(ui, "Tab", "Type what is wrong (in the preview); Enter applies it");
    key_row(ui, "c", "Copy the report, without sending it");
    key_row(ui, "p", "Show real values instead of placeholders in the answer");
    key_row(ui, "Esc", "Stop and go back, or close without sending");
    hairline(ui);
}

#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;
#[cfg(test)]
mod tests;
