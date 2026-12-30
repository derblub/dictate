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

use crate::config::limits;
use crate::gui::model_verification::Verdict;
use crate::gui::{downloads, downloads::DlState, layout_log, theme::*, widgets::*, App, CatalogItem, DaemonEngine, Verify};
use egui::Ui;

use dictate_models::expand_tilde;
use dictate_models::{self as models, CatalogEntry, Engine, Languages};

/// One-line summary of the speech engine and its capabilities for a configured model path.
pub(crate) fn capabilities_summary(raw_model: &str) -> String {
    let path = expand_tilde(raw_model.trim());
    let engine_kind = models::engine_for_path(&path);
    let caps = models::accepts_for_engine(engine_kind);
    let engine_label = match engine_kind {
        Engine::Parakeet => "Parakeet",
        Engine::Whisper | Engine::SileroVad => "Whisper",
    };
    let lang = if caps.language_hint { "fixed or auto" } else { "detected automatically" };
    let vocab = if caps.vocabulary_prompt { "supported" } else { "not used by this model" };
    format!("{engine_label}  ·  Language: {lang}  ·  Vocabulary hints: {vocab}")
}

/// Whether any profile (when profiles are enabled) overrides its model to one backed by `engine_kind`.
pub(crate) fn any_profile_uses_engine(settings: &super::super::dto::Settings, engine_kind: Engine) -> bool {
    settings.features.profiles
        && settings.profiles.iter().any(|p| !p.model.trim().is_empty() && models::engine_for_path(&expand_tilde(p.model.trim())) == engine_kind)
}

/// Hint for General › Language, reflecting whether the global model uses a fixed language hint.
pub(crate) fn global_language_hint(global_model: &str, profile_uses_whisper: bool) -> &'static str {
    if models::accepts_for_path(&expand_tilde(global_model.trim())).language_hint {
        "Used by the recognizer and for voice commands. A profile can override it per app."
    } else if profile_uses_whisper {
        "Detected automatically by this model. Used for voice commands, and by the recognizer of profiles using Whisper."
    } else {
        "Detected automatically by this model. Used for voice commands."
    }
}

/// Hint for Profiles › Language, reflecting the profile's effective model (profile override or global).
pub(crate) fn profile_language_hint(effective_model: &str) -> &'static str {
    if models::accepts_for_path(&expand_tilde(effective_model.trim())).language_hint {
        "Empty uses the global language."
    } else {
        "Detected automatically by this model. Used for voice commands; empty uses the global language."
    }
}

/// Hint for Vocabulary › Terms, reflecting whether vocabulary prompts are used by the selected model(s).
pub(crate) fn vocabulary_terms_hint(global_model: &str, profile_uses_whisper: bool, profile_uses_parakeet: bool) -> &'static str {
    if models::accepts_for_path(&expand_tilde(global_model.trim())).vocabulary_prompt {
        if profile_uses_parakeet {
            "Names and jargon. They go to the recognizer as a hint (not used by profiles with Parakeet)."
        } else {
            "Names and jargon. They go to the recognizer as a hint."
        }
    } else if profile_uses_whisper {
        "Not used by this model (applies only to profiles using Whisper). Replacements below still apply."
    } else {
        "Not used by this model. Replacements below still apply."
    }
}

/// Hint for Recognition › Quality › Initial prompt.
pub(crate) fn initial_prompt_hint(global_model: &str) -> &'static str {
    if models::accepts_for_path(&expand_tilde(global_model.trim())).vocabulary_prompt {
        "A hint for the recognizer, for example names or jargon."
    } else {
        "A hint for the recognizer, for example names or jargon. Not used by this model."
    }
}

/// Hint for Recognition › Quality › German command words as a hint (`command_prompt`, decision D12).
pub(crate) fn command_prompt_hint(global_model: &str) -> &'static str {
    if models::accepts_for_path(&expand_tilde(global_model.trim())).vocabulary_prompt {
        "Gives the recognizer an example sentence with the German command words (Komma, Punkt, neuer Absatz, Klammer auf) before every dictation. In measurements it wrote more of them as commands (90 to 96 % of the items right), but it made plain read-aloud text slightly worse and sometimes changed the first word. Off by default. German dictation only."
    } else {
        "Gives the recognizer an example sentence with the German command words before every dictation. Off by default. Not used by this model."
    }
}

/// Hint for Recognition › Quality › Final pass beam size.
pub(crate) fn beam_size_hint(global_model: &str) -> &'static str {
    if models::accepts_for_path(&expand_tilde(global_model.trim())).vocabulary_prompt {
        "1 is fastest. Higher values are slower and slightly more exact."
    } else {
        "1 is fastest. Higher values are slower and slightly more exact. Not used by this model."
    }
}

fn metadata(entry: &CatalogEntry, cpu_fp32: bool, cuda: bool) -> [String; 3] {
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
        format!(
            "{engine}  ·  Disk {}  ·  RAM {}  ·  VRAM {}",
            human(entry.disk_bytes_for(cpu_fp32, cuda)),
            memory(entry.expected_ram_mib()),
            if entry.engine == Engine::Parakeet { format!("0 MiB (CPU) / {} (NVIDIA)", memory(entry.vram_mib)) } else { memory(entry.vram_mib) }
        ),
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

/// Der Katalogeintrag zu einem Dateinamen im Modellordner: bei einer Datei ihr Name, bei einem Ordner die Kennung.
fn catalog_entry_named(name: &str) -> Option<&'static CatalogEntry> {
    models::CATALOG.iter().find(|entry| match entry.files {
        [file] => file.name == name,
        _ => entry.id == name,
    })
}

/// Prüfstand einer Datei, die nicht zum Katalog passt
const CHECKSUM_MISMATCH: &str = "Checksum mismatch";

/// Prüfstand eines Modells einschließlich der Selbstprüfung: „Unverified“ heißt „wird geprüft“, solange sie läuft,
/// und „Checksum mismatch“, wenn die Datei nicht zum Katalog passt.
fn verification_status(path: &std::path::Path, verify: &std::collections::HashMap<&'static str, Verify>) -> &'static str {
    let base = verification_label(path);
    if base != "Unverified" {
        return base;
    }
    match path.file_name().and_then(|name| name.to_str()).and_then(catalog_entry_named).and_then(|entry| verify.get(entry.id)) {
        Some(Verify::Pending) => "Verifying…",
        Some(Verify::Done(Verdict::Mismatch)) => CHECKSUM_MISMATCH,
        _ => base,
    }
}

/// Zeile unter einem Modellfeld. Läuft das Modell in dieser Fassung nicht (`engine_problem`), steht das statt
/// „Verified“ da, eine Abweichung von der Prüfsumme bleibt daneben sichtbar; ein Wert gleich dem eingebauten Standard
/// (`is_default`) steht nicht in der Config und wird so benannt.
fn field_status(status: &str, engine_problem: Option<&str>, is_default: bool) -> String {
    let mut line = match engine_problem {
        Some(reason) if status == CHECKSUM_MISMATCH => format!("Not available: {reason}  ·  {status}"),
        Some(reason) => format!("Not available: {reason}"),
        None => status.to_string(),
    };
    if is_default {
        line.push_str("  ·  built-in default (not set in the config)");
    }
    line
}

/// Die Zeile unter einem Modellfeld für den Wert `value` aus den Einstellungen; `None` bei leerem Wert. `engine`: das
/// Feld nimmt ein Modell mit eigener Engine (Parakeet); `default` ist der eingebaute Standard des Felds.
pub(crate) fn model_field_line(
    value: &str,
    default: &str,
    engine: bool,
    onnx: bool,
    verify: &std::collections::HashMap<&'static str, Verify>,
) -> Option<String> {
    if value.trim().is_empty() {
        return None;
    }
    let path = expand_tilde(value.trim());
    let reason = match engine.then(|| models::model_engine_problem(&path, onnx)).flatten() {
        Some(models::ModelProblem::EngineUnavailable(reason)) => Some(reason),
        _ => None,
    };
    // Roher Vergleich: nur der Wert selbst ist der Standard, den `Config::render_toml` weglässt (kein Pfad, der ihm gleicht)
    Some(field_status(verification_status(&path, verify), reason, value.trim() == default))
}

/// Was die Liste „Installed“ in der Spalte rechts zeigt.
#[derive(Debug, PartialEq, Eq)]
enum UseChip {
    Use,
    InUse,
    /// Das Modell läuft in dieser Fassung nicht (Grund wie `models::NO_ONNX`): kein Knopf, der in einen Fehlstart führt
    Unavailable(&'static str),
}

fn use_chip(file: &str, active: bool, onnx: bool) -> UseChip {
    match catalog_entry_named(file).and_then(|entry| models::engine_unavailable(entry.engine, onnx)) {
        Some(reason) => UseChip::Unavailable(reason),
        None if active => UseChip::InUse,
        None => UseChip::Use,
    }
}

/// Was die Liste „Download“ in der Spalte rechts zeigt.
#[derive(Debug, PartialEq, Eq)]
enum RowAction {
    Installed,
    DownloadFp32,
    Download,
    /// Die Datei ist da, passt aber nicht zur Prüfsumme des Katalogs: derselbe Download wie bei einer fehlenden Datei,
    /// er ersetzt sie erst nach bestandener Prüfung (`downloads::download_file`: `.part`, dann umbenennen), gelöscht wird
    /// nichts
    Redownload,
    /// Wie `Redownload`, aber der Download ersetzt nichts (ein Ordner aus mehreren Dateien, `downloads::download_bundle`
    /// verweigert einen vorhandenen): kein Knopf, nur der Hinweis
    FailedVerification,
    /// Das Modell läuft in dieser Fassung nicht: kein Download, auch nicht „Installed“
    Unavailable(&'static str),
    /// Kein Knopf (keine Prüfsumme im Katalog)
    None,
}

/// `status`: der Prüfstand der vorhandenen Datei (`verification_status`); nur bei `have` von Belang.
fn row_action(item: &CatalogItem, have: bool, onnx: bool, status: &str, missing_fp32: bool) -> RowAction {
    // Zuerst die Engine: ein vorhandenes Modell, das diese Fassung nicht ausführen kann, ist nicht „Installed“ (die Liste
    // „Installed“ darüber sagt dasselbe)
    if let Some(reason) = item.spec.and_then(|entry| models::engine_unavailable(entry.engine, onnx)) {
        RowAction::Unavailable(reason)
    } else if have && status == CHECKSUM_MISMATCH {
        if item.has_checksum() && item.spec.is_none_or(|entry| entry.files.len() == 1) {
            RowAction::Redownload
        } else {
            RowAction::FailedVerification
        }
    } else if have && missing_fp32 {
        RowAction::DownloadFp32
    } else if have {
        RowAction::Installed
    } else if item.has_checksum() {
        RowAction::Download
    } else {
        RowAction::None
    }
}

/// Hinweis unter einem Modell der Liste „Download“, dessen Dateien nicht zur Prüfsumme des Katalogs passen.
fn failed_verification_note(action: &RowAction) -> &'static str {
    match action {
        RowAction::Redownload => "Failed verification: the file does not match the catalog checksum. Download it again to replace it; nothing is deleted before the new file is verified.",
        _ => "Failed verification: the files do not match the catalog checksum. Move or remove the folder, then download again.",
    }
}

fn same_model_path(configured: &str, installed: &str) -> bool {
    expand_tilde(configured) == downloads::models_dir().join(installed)
}

pub(crate) fn is_voice_activity_model(file: &str) -> bool {
    dictate_models::CATALOG.iter().any(|entry| entry.engine == Engine::SileroVad && entry.files.iter().any(|component| component.name == file))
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
pub(crate) fn config_path_for(file: &str) -> String {
    let p = downloads::models_dir().join(file);
    match dirs::home_dir().and_then(|h| p.strip_prefix(h).ok().map(|r| r.to_path_buf())) {
        Some(rel) => format!("~/{}", rel.display()),
        None => p.display().to_string(),
    }
}

/// Formatted summary line for Settings › Model › Active engine (E6).
pub(crate) fn runtime_engine_line(engine: &DaemonEngine) -> String {
    if engine.reason.trim().is_empty() {
        engine.engine.clone()
    } else {
        format!("{}  ·  {}", engine.engine, engine.reason)
    }
}

/// Which primary model entry the top banner should offer to download.
/// When CUDA is unavailable in a CUDA build (`cuda_unavailable == true`), never suggest downloading Whisper: offer
/// Parakeet int8 (CPU) if this build has ONNX support, or hide the banner when ONNX is unavailable (the E6 status card
/// already points to `dictate-cpu`).
pub(crate) fn banner_default_entry(daemon_engine: Option<&DaemonEngine>, onnx: bool) -> Option<&'static CatalogEntry> {
    if daemon_engine.is_some_and(|e| e.cuda_unavailable) {
        if onnx {
            models::find(models::PARAKEET_INT8_ID)
        } else {
            None
        }
    } else {
        Some(models::default_entry())
    }
}

fn cuda_status_banner(engine: &DaemonEngine, ui: &mut Ui) {
    if !engine.fallback && !engine.cuda_unavailable {
        return;
    }
    let (heading, is_error) = if engine.fallback {
        (format!("Running on {} (automatic CUDA fallback)", engine.engine), false)
    } else {
        ("CUDA unavailable — Whisper will not run on the CPU".to_string(), true)
    };
    egui::Frame::new().fill(th().raised).corner_radius(CONTROL).inner_margin(egui::Margin::symmetric(20, 16)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            let color = if is_error { th().error } else { th().text };
            ui.add(egui::Label::new(text(heading, Size::Body, egui::FontFamily::Proportional, color)).wrap());
            if !engine.reason.is_empty() {
                ui.add_space(4.0);
                ui.add(egui::Label::new(small(&engine.reason)).wrap());
            }
            if engine.fallback {
                ui.add_space(4.0);
                ui.add(egui::Label::new(small("Your configured Whisper model stays in the settings and will be used again when CUDA is available.")).wrap());
                if !engine.model.is_empty() {
                    ui.add(egui::Label::new(small(capabilities_summary(&engine.model))).wrap());
                }
            }
        });
    });
    ui.add_space(24.0);
}

fn default_model_banner(app: &mut App, ui: &mut Ui) {
    let onnx = models::onnx_available();
    if models::is_parakeet_path(&expand_tilde(app.saved.model.trim())) && app.daemon_engine.as_ref().is_some_and(|e| e.engine.starts_with("Parakeet")) {
        return;
    }
    let Some(default) = banner_default_entry(app.daemon_engine.as_ref(), onnx) else {
        return;
    };
    let dir = downloads::models_dir();
    let vad = dictate_models::default_vad_entry();
    let defaults = [default, vad];
    let missing: Vec<&'static CatalogEntry> = defaults.into_iter().filter(|entry| !models::is_entry_installed_in(entry, &dir)).collect();
    let is_cuda_parakeet = app.daemon_engine.as_ref().is_some_and(|e| e.cuda_unavailable);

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
    let missing_bytes: u64 = missing.iter().map(|e| e.disk_bytes_for(models::Memory::system().prefers_fp32(), app.edited.parakeet_device == "cuda")).sum();

    egui::Frame::new().fill(th().raised).corner_radius(CONTROL).inner_margin(egui::Margin::symmetric(20, 16)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let text_w = (ui.available_width() - 220.0).max(240.0);
            ui.vertical(|ui| {
                ui.set_max_width(text_w);
                let title = match (running, is_cuda_parakeet) {
                    (true, true) => "Downloading Parakeet (CPU)…",
                    (true, false) => "Downloading default model…",
                    (false, true) => "Download Parakeet (CPU) for CUDA fallback",
                    (false, false) => "Default model required for dictation",
                };
                ui.label(body(title));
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
                    if link_button(ui, "Cancel").accessible_name("Cancel default model download").clicked() {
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
                    pixel_meter(ui, "Default model download", frac);
                } else {
                    let label = if is_cuda_parakeet { "Download Parakeet (CPU)" } else { "Download default model" };
                    let btn = primary_button(ui, label, true);
                    layout_log::note(ui, || "model.download_default".into(), &btn);
                    if btn.clicked() {
                        if is_cuda_parakeet {
                            app.start_entries_in(&missing, &dir);
                        } else {
                            app.start_default_downloads();
                        }
                    }
                }
            });
        });
    });
    ui.add_space(24.0);
}

fn save_automatic_download(root: &std::path::Path, requested: bool) -> (bool, Option<&'static str>) {
    use dictate_model_download::helper;
    let result = helper::set_automatic(root, requested);
    let enabled = helper::automatic(root);
    let error = if result.is_ok() && enabled == requested {
        None
    } else if root.is_symlink() {
        Some("Automatic downloads are unavailable because the models folder is a symbolic link.")
    } else {
        Some("Could not save this setting. Check that the models folder is writable.")
    };
    (enabled, error)
}

fn automatic_download(app: &mut App, ui: &mut Ui) {
    let hint = "At startup, add the more accurate encoder (2.3 GiB) to an installed Parakeet model on systems with at least 16 GiB of RAM. Changes are saved immediately. Turning this off keeps installed files and lets current downloads finish.";
    field(ui, "Download the larger model automatically", Some(hint), app.automatic_download_error, |ui, _| {
        let response = toggle_chip(ui, &mut app.automatic_download, "On", "Off");
        layout_log::note(ui, || "model.automatic".into(), &response);
        if response.clicked() {
            (app.automatic_download, app.automatic_download_error) = save_automatic_download(&models::models_dir(), app.automatic_download);
        }
    });
}

pub fn show(app: &mut App, ui: &mut Ui) {
    page_header(ui, "Model", "Which recognition model runs, and how long it stays in memory.");
    if let Some(engine) = app.daemon_engine.clone().filter(|_| !models::is_parakeet_path(&expand_tilde(app.saved.model.trim()))) {
        cuda_status_banner(&engine, ui);
    }
    if let Some(message) = &app.encoder_upgrade {
        ui.add(egui::Label::new(small(message)).wrap());
    }
    default_model_banner(app, ui);
    let errs: Vec<Option<String>> = ["model", "vad_model", "threads", "idle_unload_s"].iter().map(|k| app.err(k)).collect();

    group(ui, "Active model", |ui| {
        let daemon_engine = app.daemon_engine.clone();
        let s = &mut app.edited;
        let onnx = models::onnx_available();
        if let Some(engine) = &daemon_engine {
            let line = runtime_engine_line(engine);
            field(ui, "Active engine", None, None, |ui, _| {
                let color = if engine.cuda_unavailable && !engine.fallback { th().error } else { th().text };
                ui.add(egui::Label::new(text(line, Size::Body, egui::FontFamily::Proportional, color)).wrap());
            });
        }
        let model_status = model_field_line(&s.model, &dictate_models::default_model(), true, onnx, &app.verify);
        let vad_status = model_field_line(&s.vad_model, &dictate_models::default_vad_model(), false, onnx, &app.verify);
        let caps_line = capabilities_summary(&s.model);
        field(ui, "Model file or folder", model_status.as_deref(), errs[0].as_deref(), |ui, e| {
            mono_edit(ui, &mut s.model, e, 520.0);
            ui.add(egui::Label::new(small(&caps_line)).wrap());
        });
        if onnx && models::is_parakeet_path(&expand_tilde(s.model.trim())) {
            let hint = if s.parakeet_device == "cuda" {
                "Uses the same fp32 encoder on NVIDIA with onnxruntime-cuda. The processor takes over if needed."
            } else {
                "Automatic uses the processor with fp32 from 16 GiB of RAM when available, otherwise int8."
            };
            field(ui, "Parakeet device", Some(hint), None, |ui, _| {
                ui.horizontal_wrapped(|ui| {
                    for (key, name) in [("auto", "Automatic"), ("cpu", "Processor"), ("cuda", "Graphics card (NVIDIA)")] {
                        let response = chip(ui, name, s.parakeet_device == key);
                        layout_log::note(ui, || format!("model.device.{key}"), &response);
                        if response.clicked() {
                            s.parakeet_device = key.into();
                        }
                    }
                });
            });
        }
        field(ui, "Voice activity model", vad_status.as_deref(), errs[1].as_deref(), |ui, e| {
            mono_edit(ui, &mut s.vad_model, e, 520.0);
        });
        field(ui, "CPU threads", None, errs[2].as_deref(), |ui, e| {
            number(ui, &mut s.threads, limits::THREADS, "", e);
        });
        field(
            ui,
            "Unload when idle",
            Some("Frees model memory (RAM and VRAM) after this long without use. 0 keeps it loaded."),
            errs[3].as_deref(),
            |ui, e| {
                number(ui, &mut s.idle_unload_s, limits::IDLE_UNLOAD_S, " s", e);
            },
        );
    });

    group(ui, "Automatic downloads", |ui| automatic_download(app, ui));

    group(ui, "Installed", |ui| {
        if app.installed.is_empty() {
            ui.label(secondary("No models found in ~/.local/share/dictate/models."));
        }
        for m in &app.installed {
            let voice_activity = is_voice_activity_model(&m.file);
            hairline(ui);
            let state = {
                let active = same_model_path(installed_model_field(&mut app.edited, voice_activity), &m.file);
                use_chip(&m.file, active, models::onnx_available())
            };
            let status = verification_status(&downloads::models_dir().join(&m.file), &app.verify);
            ui.horizontal(|ui| {
                // Immer zwei Zeilen links (Name und Art oder Grund), damit Größe, Prüfstand und Knopf auf der Mitte der Zeile
                // liegen; der Grund steht hier und bricht um, statt über die Spalte hinauszuragen
                cell(ui, egui::vec2(380.0, 40.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.vertical(|ui| {
                        ui.label(mono(&m.file));
                        match &state {
                            UseChip::Unavailable(reason) => {
                                ui.add(egui::Label::new(small(format!("Not available: {reason}"))).wrap());
                            }
                            _ if voice_activity => {
                                ui.label(small("Voice activity model"));
                            }
                            _ => {
                                ui.label(small("Speech model"));
                            }
                        }
                    });
                });
                cell(ui, egui::vec2(80.0, 40.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.label(small(human(m.size)));
                });
                // Feste Breite mit Luft zum Knopf, damit dessen Zeilen auch bei „Checksum mismatch“ untereinander stehen;
                // eine Abweichung von der Prüfsumme steht in der Fehlerfarbe, nicht wie „Verified“
                cell(ui, egui::vec2(150.0, 40.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if status == CHECKSUM_MISMATCH {
                        ui.label(text(status, Size::Small, egui::FontFamily::Proportional, th().error));
                    } else {
                        ui.label(small(status));
                    }
                });
                match state {
                    UseChip::Unavailable(_) => {
                        ui.label(small("Not available"));
                    }
                    state => {
                        let active = state == UseChip::InUse;
                        let label = if active { "In use" } else { "Use" };
                        if chip(ui, label, active).accessible_name(format!("{label} {}", m.file)).clicked() && !active {
                            *installed_model_field(&mut app.edited, voice_activity) = config_path_for(&m.file);
                        }
                    }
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
            let status = match c.target_name() {
                Some(target) if have => verification_status(&downloads::models_dir().join(target), &app.verify),
                _ => "Not installed",
            };
            let missing_fp32 = have
                && c.spec.is_some_and(|entry| entry.includes_fp32_for(models::Memory::system().prefers_fp32(), app.edited.parakeet_device == "cuda"))
                && models::verification::encoder_records(&models::parakeet_int8_path()).is_none();
            let action = row_action(c, have, models::onnx_available(), status, missing_fp32);
            ui.horizontal(|ui| {
                let details_width = (ui.available_width() - 208.0).clamp(240.0, 570.0);
                cell(ui, egui::vec2(details_width, 56.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    ui.set_max_width(details_width);
                    ui.add_space(8.0);
                    ui.label(body(&c.id));
                    match app.downloads.get(&c.id).map(|d| &d.progress.state) {
                        Some(DlState::Waiting) => {
                            ui.label(small("Waiting for another download…"));
                        }
                        Some(DlState::Deferred) => {
                            ui.label(small("int8 installed. Try downloading fp32 again in 15 minutes."));
                        }
                        Some(DlState::Failed(m)) => {
                            let message = ui.add(egui::Label::new(text(m.clone(), Size::Small, egui::FontFamily::Proportional, th().error)).wrap());
                            // The default banner can repeat this error. Announce it only here.
                            announce(&message);
                        }
                        _ => {
                            if let Some(entry) = c.spec {
                                ui.add(egui::Label::new(small(entry.note)).wrap());
                                for line in metadata(entry, models::Memory::system().prefers_fp32(), app.edited.parakeet_device == "cuda") {
                                    ui.add(egui::Label::new(small(line)).wrap());
                                }
                            } else {
                                ui.add(egui::Label::new(small(format!("{}  ·  {}", human(c.size), c.note))).wrap());
                            }
                            if !c.has_checksum() {
                                ui.label(small("Unverified · no catalog checksum"));
                            }
                            match &action {
                                RowAction::Unavailable(reason) => {
                                    ui.add(egui::Label::new(small(format!("Not available: {reason}"))).wrap());
                                }
                                RowAction::Redownload | RowAction::FailedVerification => {
                                    ui.add(
                                        egui::Label::new(text(failed_verification_note(&action), Size::Small, egui::FontFamily::Proportional, th().error))
                                            .wrap(),
                                    );
                                }
                                _ => {}
                            }
                        }
                    }
                });
                cell(ui, egui::vec2(188.0, 56.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    match app.downloads.get(&c.id).map(|d| (d.progress.clone(), d.job.is_some())) {
                        Some((p, true)) => {
                            let frac = if p.total > 0 { p.done as f32 / p.total as f32 } else { 0.0 };
                            pixel_meter(ui, &format!("Download {}", c.id), frac);
                            ui.label(small(format!("{:.0}%", frac * 100.0)));
                            if link_button(ui, "Cancel").accessible_name(format!("Cancel download of {}", c.id)).clicked() {
                                cancel = Some(c.id.clone());
                            }
                        }
                        _ => match action {
                            RowAction::Installed => {
                                status_chip(ui, "Installed");
                            }
                            RowAction::Download | RowAction::Redownload | RowAction::DownloadFp32 => {
                                let label = match action {
                                    RowAction::Redownload => "Download again",
                                    RowAction::DownloadFp32 => "Download fp32",
                                    _ => "Download",
                                };
                                let button = secondary_button(ui, label).accessible_name(format!("{label} {}", c.id));
                                layout_log::note(ui, || format!("model.download.{}", c.id), &button);
                                if button.clicked() {
                                    start = Some(c.clone());
                                }
                            }
                            RowAction::FailedVerification => {
                                ui.label(text("Failed verification", Size::Small, egui::FontFamily::Proportional, th().error));
                            }
                            RowAction::Unavailable(_) => {
                                ui.label(small("Not available"));
                            }
                            RowAction::None => {}
                        },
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
    use crate::test_dir::TestDir;

    #[test]
    fn automatic_download_explains_a_linked_models_folder_without_writing_through_it() {
        let dir = TestDir::new("linked-models");
        let target = dir.join("target");
        let link = dir.join("models");
        std::fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let (enabled, error) = save_automatic_download(&link, true);
        assert!(!enabled);
        assert!(error.unwrap().contains("symbolic link"));
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
        assert_eq!(save_automatic_download(&target, true), (true, None));
        assert_eq!(save_automatic_download(&target, false), (false, None));
    }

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
    fn review_cuda_disk_size_includes_fp32_on_low_ram_hosts() {
        let entry = models::find(models::PARAKEET_INT8_ID).unwrap();
        assert!(metadata(entry, false, false)[0].contains(&human(entry.base_bytes())));
        assert!(metadata(entry, false, true)[0].contains(&human(entry.base_bytes() + models::FP32_BYTES)));
    }

    #[test]
    fn metadata_shows_parakeet_license_languages_and_memory() {
        let entry = dictate_models::find("parakeet-tdt-0.6b-v3-int8").unwrap();
        let [resources, languages, license] = metadata(entry, entry.includes_fp32(), false);
        assert!(resources.contains("ONNX") && resources.contains("Disk") && resources.contains("VRAM 0 MiB (CPU) / 4096 MiB (NVIDIA)"));
        assert!(languages.contains("de,") && languages.ends_with("uk"));
        assert!(license.contains("CC-BY-4.0") && license.contains("NVIDIA") && license.contains("istupakov"));
    }

    #[test]
    fn missing_model_shows_not_installed_instead_of_unverified() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-model-status-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        let entry = dictate_models::find("silero-v5.1.2").unwrap();
        let file = &entry.files[0];
        let path = dir.join(file.name);
        assert_eq!(verification_label(&path), "Not installed");

        let created = std::fs::File::create(&path).unwrap();
        created.set_len(file.size).unwrap();
        assert_eq!(verification_label(&path), "Unverified");

        let stamp = crate::gui::model_verification::VerifiedFile::new(&path, file.sha256, &created.metadata().unwrap());
        crate::gui::model_verification::write_receipt(&path, entry.id, vec![stamp]).unwrap();
        assert_eq!(verification_label(&path), "Verified");
    }

    fn item(id: &str) -> CatalogItem {
        CatalogItem::from_entry(models::find(id).unwrap())
    }

    #[test]
    fn parakeet_is_offered_only_in_a_build_that_can_run_it() {
        let parakeet = item("parakeet-tdt-0.6b-v3-int8");
        // Ohne ONNX: kein Download, auch wenn die Prüfsummen stimmen
        assert_eq!(row_action(&parakeet, false, false, "Not installed", false), RowAction::Unavailable(models::NO_ONNX));
        assert_eq!(row_action(&parakeet, false, true, "Not installed", false), RowAction::Download);
        // Whisper und VAD hängen nie an ONNX
        for id in ["large-v3-turbo-q5_0", "silero-v5.1.2"] {
            assert_eq!(row_action(&item(id), false, false, "Not installed", false), RowAction::Download, "{id}");
        }
        // The manual upgrade is available independently of the automatic download preference.
        assert_eq!(row_action(&parakeet, true, true, "Verified", true), RowAction::DownloadFp32);
        assert_eq!(row_action(&parakeet, true, false, "Verified", true), RowAction::Unavailable(models::NO_ONNX));
        assert_eq!(row_action(&parakeet, true, true, "Verified", false), RowAction::Installed);
        // Ohne ONNX ist es nicht „Installed“, sondern nicht verfügbar, mit demselben Grund wie in der Liste darüber und in
        // der Modellauswahl, auch wenn zugleich die Prüfsumme nicht stimmt
        for status in ["Verified", "Unverified", "Verifying…", CHECKSUM_MISMATCH] {
            assert_eq!(row_action(&parakeet, true, false, status, false), RowAction::Unavailable(models::NO_ONNX), "{status}");
        }
        // Ohne Prüfsumme gibt es keinen Knopf
        let unchecked = CatalogItem { sha256: String::new(), spec: None, ..item("silero-v5.1.2") };
        assert_eq!(row_action(&unchecked, false, true, "Not installed", false), RowAction::None);
    }

    #[test]
    fn file_that_fails_verification_is_not_shown_as_installed_and_can_be_downloaded_again() {
        let vad = item("silero-v5.1.2");
        for onnx in [false, true] {
            // Ein Nachweis oder eine laufende Prüfung ändert nichts an „Installed“
            for status in ["Verified", "Unverified", "Verifying…"] {
                assert_eq!(row_action(&vad, true, onnx, status, false), RowAction::Installed, "{status}");
            }
            // Eine Datei, die nicht zur Prüfsumme passt: derselbe Download wie bei einer fehlenden Datei
            assert_eq!(row_action(&vad, true, onnx, CHECKSUM_MISMATCH, false), RowAction::Redownload);
            assert_eq!(row_action(&item("large-v3-turbo-q5_0"), true, onnx, CHECKSUM_MISMATCH, false), RowAction::Redownload);
        }
        assert!(failed_verification_note(&RowAction::Redownload).starts_with("Failed verification"));
        // Ein Ordner aus mehreren Dateien wird nicht ersetzt (der Download verweigert einen vorhandenen): nur der Hinweis
        let parakeet = item("parakeet-tdt-0.6b-v3-int8");
        assert_eq!(row_action(&parakeet, true, true, CHECKSUM_MISMATCH, false), RowAction::FailedVerification);
        assert!(failed_verification_note(&RowAction::FailedVerification).contains("Move or remove the folder"));
        // Ohne Prüfsumme im Katalog ließe sich nichts herunterladen
        let unchecked = CatalogItem { sha256: String::new(), spec: None, ..item("silero-v5.1.2") };
        assert_eq!(row_action(&unchecked, true, true, CHECKSUM_MISMATCH, false), RowAction::FailedVerification);
    }

    #[test]
    fn installed_parakeet_gets_no_use_button_without_onnx() {
        assert_eq!(use_chip("parakeet-tdt-0.6b-v3-int8", false, false), UseChip::Unavailable(models::NO_ONNX));
        // Auch ein bereits gewähltes Parakeet-Modell ist nicht „In use“, wenn es nicht läuft
        assert_eq!(use_chip("parakeet-tdt-0.6b-v3-int8", true, false), UseChip::Unavailable(models::NO_ONNX));
        assert_eq!(use_chip("parakeet-tdt-0.6b-v3-int8", false, true), UseChip::Use);
        assert_eq!(use_chip("parakeet-tdt-0.6b-v3-int8", true, true), UseChip::InUse);
        for onnx in [false, true] {
            assert_eq!(use_chip("ggml-small.bin", false, onnx), UseChip::Use);
            assert_eq!(use_chip("ggml-silero-v5.1.2.bin", true, onnx), UseChip::InUse);
            assert_eq!(use_chip("my-own.bin", false, onnx), UseChip::Use, "files outside the catalog are Whisper models");
        }
    }

    #[test]
    fn field_status_shows_the_engine_problem_instead_of_verified() {
        assert_eq!(field_status("Verified", None, false), "Verified");
        let line = field_status("Verified", Some(models::NO_ONNX), false);
        assert!(line.starts_with("Not available:") && line.contains("no ONNX support") && !line.contains("Verified"), "{line}");
        // Eine Abweichung von der Prüfsumme geht neben dem Grund nicht verloren
        let line = field_status(CHECKSUM_MISMATCH, Some(models::NO_ONNX), false);
        assert!(line.starts_with("Not available:") && line.ends_with("Checksum mismatch"), "{line}");
        // Der eingebaute Standard steht nicht in der Config und wird so benannt
        let line = field_status("Verified", None, true);
        assert!(line.starts_with("Verified") && line.contains("built-in default") && line.contains("not set in the config"), "{line}");
    }

    #[test]
    fn unverified_file_shows_the_state_of_the_self_check() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-status-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        let vad = dir.join("ggml-silero-v5.1.2.bin");
        std::fs::File::create(&vad).unwrap().set_len(models::find("silero-v5.1.2").unwrap().files[0].size).unwrap();
        let mut verify = std::collections::HashMap::new();
        assert_eq!(verification_status(&vad, &verify), "Unverified");
        verify.insert("silero-v5.1.2", Verify::Pending);
        assert_eq!(verification_status(&vad, &verify), "Verifying…");
        verify.insert("silero-v5.1.2", Verify::Done(Verdict::Mismatch));
        assert_eq!(verification_status(&vad, &verify), "Checksum mismatch");
        verify.insert("silero-v5.1.2", Verify::Done(Verdict::Failed));
        assert_eq!(verification_status(&vad, &verify), "Unverified");
        // Eine fehlende Datei bleibt „Not installed“, was der Stand auch sagt
        verify.insert("silero-v5.1.2", Verify::Pending);
        assert_eq!(verification_status(&dir.join("gone.bin"), &verify), "Not installed");
    }

    #[test]
    fn model_fields_show_the_real_state_of_the_configured_value() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-field-line-{}", std::process::id())));
        let parakeet = dir.join("parakeet-folder");
        std::fs::create_dir_all(&parakeet).unwrap();
        let vad = dir.join("ggml-silero-v5.1.2.bin");
        let entry = models::find("silero-v5.1.2").unwrap();
        let created = std::fs::File::create(&vad).unwrap();
        created.set_len(entry.files[0].size).unwrap();
        let stamp = crate::gui::model_verification::VerifiedFile::new(&vad, entry.files[0].sha256, &created.metadata().unwrap());
        crate::gui::model_verification::write_receipt(&vad, entry.id, vec![stamp]).unwrap();
        let none = std::collections::HashMap::new();
        let (parakeet, vad) = (parakeet.display().to_string(), vad.display().to_string());

        // Daniels Fall: Parakeet ist gewählt, die Fassung hat kein ONNX: nicht „Verified“, sondern der Grund
        let line = model_field_line(&parakeet, "/else", true, false, &none).unwrap();
        assert!(line.starts_with("Not available:") && line.contains("no ONNX support"), "{line}");
        // Mit ONNX bleibt es bei der Prüfzeile; das VAD-Feld kennt keine Engine-Frage
        assert!(!model_field_line(&parakeet, "/else", true, true, &none).unwrap().contains("Not available"));
        assert!(!model_field_line(&parakeet, "/else", false, false, &none).unwrap().contains("Not available"));
        // Das VAD aus dem Standard: geprüft und als eingebauter Standard benannt
        let line = model_field_line(&vad, &vad, false, false, &none).unwrap();
        assert!(line.starts_with("Verified") && line.contains("built-in default"), "{line}");
        assert!(!model_field_line(&vad, "/else", false, false, &none).unwrap().contains("built-in default"));
        // Derselbe Pfad, anders geschrieben, steht ausdrücklich in der Datei: nicht „not set“
        let tilde = std::path::Path::new(&vad).strip_prefix(dirs::home_dir().unwrap_or_default()).ok().map(|rel| format!("~/{}", rel.display()));
        if let Some(tilde) = tilde {
            assert!(!model_field_line(&tilde, &vad, false, false, &none).unwrap().contains("built-in default"));
        }
        assert_eq!(model_field_line("  ", &vad, false, false, &none), None);
    }

    #[test]
    fn capability_hints_reflect_whisper_and_parakeet() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-caps-ui-{}", std::process::id())));
        let parakeet = dir.join("parakeet-folder");
        std::fs::create_dir_all(&parakeet).unwrap();
        let whisper = dir.join("ggml-large-v3-turbo-q5_0.bin");
        std::fs::write(&whisper, b"w").unwrap();
        let (w, p) = (whisper.display().to_string(), parakeet.display().to_string());

        // Whisper: full support, default hints unchanged.
        let ws = capabilities_summary(&w);
        assert!(ws.contains("Whisper") && ws.contains("fixed or auto") && ws.contains("supported"), "{ws}");
        assert_eq!(global_language_hint(&w, false), "Used by the recognizer and for voice commands. A profile can override it per app.");
        assert_eq!(profile_language_hint(&w), "Empty uses the global language.");
        assert_eq!(vocabulary_terms_hint(&w, false, false), "Names and jargon. They go to the recognizer as a hint.");
        assert!(vocabulary_terms_hint(&w, false, true).contains("not used by profiles with Parakeet"));
        assert!(!initial_prompt_hint(&w).contains("Not used"));
        assert!(!command_prompt_hint(&w).contains("Not used"));
        assert!(!beam_size_hint(&w).contains("Not used"));

        // Parakeet: surfaces "detected automatically" and "not used by this model".
        let ps = capabilities_summary(&p);
        assert!(ps.contains("Parakeet") && ps.contains("detected automatically") && ps.contains("not used by this model"), "{ps}");
        assert!(global_language_hint(&p, false).to_ascii_lowercase().contains("detected automatically"));
        assert!(global_language_hint(&p, true).contains("Whisper"));
        assert!(profile_language_hint(&p).to_ascii_lowercase().contains("detected automatically"));
        // B1 (PR #79): the language also selects the voice commands on models without a language hint
        for hint in [global_language_hint(&p, false), global_language_hint(&p, true), profile_language_hint(&p)] {
            assert!(hint.contains("voice commands"), "{hint}");
        }
        assert!(vocabulary_terms_hint(&p, false, false).to_ascii_lowercase().contains("not used by this model"));
        assert!(vocabulary_terms_hint(&p, true, false).contains("Whisper"));
        assert!(initial_prompt_hint(&p).to_ascii_lowercase().contains("not used by this model"));
        assert!(command_prompt_hint(&p).to_ascii_lowercase().contains("not used by this model"));
        assert!(beam_size_hint(&p).to_ascii_lowercase().contains("not used by this model"));
    }

    #[test]
    fn runtime_engine_display_and_banner_follow_cuda_fallback() {
        let normal = DaemonEngine {
            engine: "Whisper (CUDA)".into(),
            fallback: false,
            cuda_unavailable: false,
            reason: "Configured Whisper model on CUDA.".into(),
            model: "/models/ggml-large-v3-turbo-q5_0.bin".into(),
        };
        assert_eq!(runtime_engine_line(&normal), "Whisper (CUDA)  ·  Configured Whisper model on CUDA.");
        assert_eq!(banner_default_entry(Some(&normal), false).map(|e| e.id), Some(models::default_model_id()));
        assert_eq!(banner_default_entry(None, false).map(|e| e.id), Some(models::default_model_id()));

        let no_cuda = DaemonEngine {
            engine: "Unavailable".into(),
            fallback: false,
            cuda_unavailable: true,
            reason: "No CUDA GPU found (Whisper will not run on the CPU). Download parakeet-tdt-0.6b-v3-int8 on this page, or install dictate-cpu.".into(),
            model: "/models/ggml-large-v3-turbo-q5_0.bin".into(),
        };
        assert!(runtime_engine_line(&no_cuda).contains("Unavailable") && runtime_engine_line(&no_cuda).contains("No CUDA GPU found"));
        // With ONNX, suggest Parakeet int8 instead of Whisper; without ONNX, hide the Whisper download banner.
        assert_eq!(banner_default_entry(Some(&no_cuda), true).map(|e| e.id), Some(models::PARAKEET_INT8_ID));
        assert_eq!(banner_default_entry(Some(&no_cuda), false), None);

        let fallback = DaemonEngine {
            engine: "Parakeet (CPU)".into(),
            fallback: true,
            cuda_unavailable: true,
            reason: "No CUDA GPU found; fell back to Parakeet (CPU).".into(),
            model: "/models/parakeet-tdt-0.6b-v3-int8".into(),
        };
        assert_eq!(runtime_engine_line(&fallback), "Parakeet (CPU)  ·  No CUDA GPU found; fell back to Parakeet (CPU).");
    }
}
