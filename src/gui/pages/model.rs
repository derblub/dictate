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

use crate::gui::{downloads, downloads::DlState, layout_log, theme::*, widgets::*, App, CatalogItem};
use egui::Ui;

use dictate::config::expand_tilde;
use dictate::models::{CatalogEntry, Engine, Languages};

fn metadata(entry: &CatalogEntry) -> [String; 3] {
    let engine = match entry.engine {
        Engine::Whisper => "Whisper",
        Engine::Parakeet => "Parakeet (requires ONNX support)",
        Engine::SileroVad => "Silero VAD",
    };
    let memory = |value: Option<u32>| value.map_or_else(|| "unknown".into(), |mib| format!("{mib} MiB"));
    let languages = match entry.languages {
        Languages::Multilingual => "Multilingual".into(),
        Languages::Listed(codes) => codes.join(", "),
        Languages::Independent => "Language-independent".into(),
    };
    [
        format!("{engine}  ·  Disk {}  ·  RAM {}  ·  VRAM {}", human(entry.disk_bytes()), memory(entry.ram_mib), memory(entry.vram_mib)),
        format!("Languages: {languages}"),
        format!("{}  ·  {}", entry.license, entry.attribution),
    ]
}

fn verification_label(path: &std::path::Path) -> &'static str {
    if path.symlink_metadata().is_err() {
        "Not installed"
    } else if super::super::model_verification::is_verified(path) {
        "Verified"
    } else {
        "Unverified"
    }
}

fn same_model_path(configured: &str, installed: &str) -> bool {
    expand_tilde(configured) == downloads::models_dir().join(installed)
}

fn is_voice_activity_model(file: &str) -> bool {
    dictate::models::CATALOG.iter().any(|entry| entry.engine == Engine::SileroVad && entry.files.iter().any(|component| component.name == file))
}

fn installed_model_field(settings: &mut super::super::dto::Settings, voice_activity: bool) -> &mut String {
    if voice_activity {
        &mut settings.vad_model
    } else {
        &mut settings.model
    }
}

fn human(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.1} GiB", n as f64 / (1u64 << 30) as f64)
    } else if n >= 1 << 20 {
        format!("{:.0} MiB", n as f64 / (1u64 << 20) as f64)
    } else {
        format!("{} KiB", n / 1024)
    }
}

/// Pfad eines Modells in der Config: `~/...` wenn es im Home liegt.
fn config_path_for(file: &str) -> String {
    let p = downloads::models_dir().join(file);
    match dirs::home_dir().and_then(|h| p.strip_prefix(h).ok().map(|r| r.to_path_buf())) {
        Some(rel) => format!("~/{}", rel.display()),
        None => p.display().to_string(),
    }
}

fn default_model_banner(app: &mut App, ui: &mut Ui) {
    let dir = downloads::models_dir();
    let default = dictate::models::default_entry();
    let vad = dictate::models::default_vad_entry();
    let defaults = [default, vad];
    let missing = dictate::models::missing_default_entries_in(&dir);

    let running = defaults.iter().any(|e| app.downloads.get(e.id).is_some_and(|d| d.job.is_some()));
    let failed = (!running)
        .then(|| {
            defaults.iter().find_map(|e| match app.downloads.get(e.id).map(|d| &d.progress.state) {
                Some(DlState::Failed(msg)) => Some(format!("{}: {msg}", e.id)),
                _ => None,
            })
        })
        .flatten();
    if missing.is_empty() && !running && failed.is_none() {
        return;
    }

    let (done, total) = defaults.iter().fold((0u64, 0u64), |(d_sum, t_sum), entry| {
        if let Some(dl) = app.downloads.get(entry.id) {
            let total = dl.progress.total.max(entry.disk_bytes());
            let done = match dl.progress.state {
                DlState::Done => total,
                _ => dl.progress.done.min(total),
            };
            (d_sum + done, t_sum + total)
        } else {
            (d_sum, t_sum)
        }
    });
    let missing_bytes: u64 = missing.iter().map(|e| e.disk_bytes()).sum();

    egui::Frame::new().fill(th().raised).corner_radius(CONTROL).inner_margin(egui::Margin::symmetric(20, 16)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let text_w = (ui.available_width() - 220.0).max(240.0);
            ui.vertical(|ui| {
                ui.set_max_width(text_w);
                ui.label(body(if running { "Downloading default model…" } else { "Default model required for dictation" }));
                let summary = if running {
                    format!("{} and {} · verified with SHA-256.", default.id, vad.id)
                } else {
                    format!("{} and {} ({}) · verified with SHA-256.", default.id, vad.id, human(missing_bytes))
                };
                ui.add(egui::Label::new(small(summary)).wrap());
                if let Some(err) = &failed {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(text(err, Size::Small, egui::FontFamily::Proportional, th().error)).wrap());
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if running {
                    if link_button(ui, "Cancel").clicked() {
                        for entry in defaults {
                            if let Some(d) = app.downloads.get(entry.id) {
                                if let Some(j) = &d.job {
                                    j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                                }
                            }
                        }
                    }
                    let frac = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                    ui.label(small(format!("{:.0}%", frac * 100.0)));
                    pixel_meter(ui, frac);
                } else {
                    let btn = primary_button(ui, "Download default model", true);
                    layout_log::note(ui, || "model.download_default".into(), &btn);
                    if btn.clicked() {
                        app.start_default_downloads();
                    }
                }
            });
        });
    });
    ui.add_space(24.0);
}

pub fn show(app: &mut App, ui: &mut Ui) {
    page_header(ui, "Model", "Which recognition model runs, and how long it stays in memory.");
    default_model_banner(app, ui);
    let errs: Vec<Option<String>> = ["model", "vad_model", "threads", "idle_unload_s"].iter().map(|k| app.err(k)).collect();

    group(ui, "Active model", |ui| {
        let s = &mut app.edited;
        let local_status = |path: &str| (!path.trim().is_empty()).then(|| verification_label(&expand_tilde(path.trim())));
        let model_status = local_status(&s.model);
        let vad_status = local_status(&s.vad_model);
        field(ui, "Model file or folder", model_status, errs[0].as_deref(), |ui, e| {
            mono_edit(ui, &mut s.model, e, 520.0);
        });
        field(ui, "Voice activity model", vad_status, errs[1].as_deref(), |ui, e| {
            mono_edit(ui, &mut s.vad_model, e, 520.0);
        });
        field(ui, "CPU threads", None, errs[2].as_deref(), |ui, e| {
            number(ui, &mut s.threads, 1, 64, "", e);
        });
        field(ui, "Unload when idle", Some("Frees GPU memory after this long without use. 0 keeps it loaded."), errs[3].as_deref(), |ui, e| {
            number(ui, &mut s.idle_unload_s, 0, 86400, " s", e);
        });
    });

    group(ui, "Installed", |ui| {
        if app.installed.is_empty() {
            ui.label(secondary("No models found in ~/.local/share/dictate/models."));
        }
        for m in &app.installed {
            let voice_activity = is_voice_activity_model(&m.file);
            hairline(ui);
            ui.horizontal(|ui| {
                cell(ui, egui::vec2(380.0, 40.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.vertical(|ui| {
                        ui.label(mono(&m.file));
                        if voice_activity {
                            ui.label(small("Voice activity model"));
                        }
                    });
                });
                cell(ui, egui::vec2(80.0, 40.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.label(small(human(m.size)));
                });
                ui.label(small(verification_label(&downloads::models_dir().join(&m.file))));
                let field = installed_model_field(&mut app.edited, voice_activity);
                let active = same_model_path(field, &m.file);
                if chip(ui, if active { "In use" } else { "Use" }, active).clicked() && !active {
                    *field = config_path_for(&m.file);
                }
            });
        }
        if !app.installed.is_empty() {
            hairline(ui);
        }
    });

    group(ui, "Download", |ui| {
        if app.catalog.is_empty() {
            ui.add(egui::Label::new(secondary("No models in catalog.")).wrap());
            return;
        }
        let catalog: Vec<CatalogItem> = app.catalog.clone();
        let mut start = None;
        let mut cancel = None;
        for c in &catalog {
            hairline(ui);
            let have = c.target_name().is_some_and(|target| app.installed.iter().any(|i| i.file == target));
            ui.horizontal(|ui| {
                let details_width = (ui.available_width() - 208.0).clamp(240.0, 570.0);
                cell(ui, egui::vec2(details_width, 56.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    ui.set_max_width(details_width);
                    ui.add_space(8.0);
                    ui.label(body(&c.id));
                    match app.downloads.get(&c.id).map(|d| &d.progress.state) {
                        Some(DlState::Failed(m)) => {
                            ui.add(egui::Label::new(text(m.clone(), Size::Small, egui::FontFamily::Proportional, th().error)).wrap());
                        }
                        _ => {
                            if let Some(entry) = c.spec {
                                ui.add(egui::Label::new(small(entry.note)).wrap());
                                for line in metadata(entry) {
                                    ui.add(egui::Label::new(small(line)).wrap());
                                }
                            } else {
                                ui.add(egui::Label::new(small(format!("{}  ·  {}", human(c.size), c.note))).wrap());
                            }
                            if !c.has_checksum() {
                                ui.label(small("Unverified · no catalog checksum"));
                            }
                        }
                    }
                });
                cell(ui, egui::vec2(188.0, 56.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    match app.downloads.get(&c.id).map(|d| (d.progress.clone(), d.job.is_some())) {
                        Some((p, true)) => {
                            let frac = if p.total > 0 { p.done as f32 / p.total as f32 } else { 0.0 };
                            pixel_meter(ui, frac);
                            ui.label(small(format!("{:.0}%", frac * 100.0)));
                            if link_button(ui, "Cancel").clicked() {
                                cancel = Some(c.id.clone());
                            }
                        }
                        _ => {
                            if have {
                                chip(ui, "Installed", true);
                            } else if c.has_checksum() && secondary_button(ui, "Download").clicked() {
                                start = Some(c.clone());
                            }
                        }
                    }
                });
            });
        }
        hairline(ui);
        if let Some(c) = start {
            app.start_download(&c);
        }
        if let Some(id) = cancel {
            if let Some(d) = app.downloads.get(&id) {
                if let Some(j) = &d.job {
                    j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
        ui.add_space(8.0);
        ui.label(small("Verified means the files still match the size and modification time recorded after a SHA-256 check."));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_model_selection_uses_the_matching_config_field() {
        let mut settings = super::super::super::dto::Settings::default();
        let original_model = settings.model.clone();
        let vad = "ggml-silero-v5.1.2.bin";
        assert!(is_voice_activity_model(vad));
        *installed_model_field(&mut settings, is_voice_activity_model(vad)) = vad.into();
        assert_eq!(settings.vad_model, vad);
        assert_eq!(settings.model, original_model);

        for model in ["ggml-small.bin", "parakeet-tdt-0.6b-v3-int8", "custom.bin"] {
            assert!(!is_voice_activity_model(model));
            *installed_model_field(&mut settings, is_voice_activity_model(model)) = model.into();
            assert_eq!(settings.model, model);
            assert_eq!(settings.vad_model, vad);
        }
    }

    #[test]
    fn metadata_shows_parakeet_license_languages_and_memory() {
        let entry = dictate::models::find("parakeet-tdt-0.6b-v3-int8").unwrap();
        let [resources, languages, license] = metadata(entry);
        assert!(resources.contains("ONNX") && resources.contains("Disk") && resources.contains("VRAM 0 MiB"));
        assert!(languages.contains("de,") && languages.ends_with("uk"));
        assert!(license.contains("CC-BY-4.0") && license.contains("NVIDIA") && license.contains("istupakov"));
    }

    #[test]
    fn missing_model_shows_not_installed_instead_of_unverified() {
        let dir = std::env::temp_dir().join(format!("dictate-model-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let entry = dictate::models::find("silero-v5.1.2").unwrap();
        let file = &entry.files[0];
        let path = dir.join(file.name);
        assert_eq!(verification_label(&path), "Not installed");

        let created = std::fs::File::create(&path).unwrap();
        created.set_len(file.size).unwrap();
        assert_eq!(verification_label(&path), "Unverified");

        let stamp = crate::gui::model_verification::VerifiedFile::new(&path, file.sha256, &created.metadata().unwrap());
        crate::gui::model_verification::write_receipt(&path, entry.id, vec![stamp]).unwrap();
        assert_eq!(verification_label(&path), "Verified");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
