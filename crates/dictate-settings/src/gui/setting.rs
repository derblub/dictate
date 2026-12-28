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

//! Where a setting that dictation refuses stands in this window, and what the user calls it there. Dictation names the keys of its
//! file.

use super::Page;

/// The page that shows the setting `key` ([`super::normalize_path`]) and its name there, with the numbers of the profile and of the entry of a
/// list as a user counts them. The AI settings and those of the tools have windows of their own: the page AI repeats what is wrong
/// with the former, the latter have no page here. `None`: this window does not know the key.
pub fn place(key: &str) -> Option<(Option<Page>, String)> {
    if let Some(field) = key.strip_prefix("ai.") {
        return Some((Some(Page::Ai), format!("AI settings, {}", crate::config::field_label(field))));
    }
    if let Some((profile, field)) = key.strip_prefix("profiles.").and_then(|k| k.split_once('.')) {
        let (field, entry) = entry(field);
        let name = match field {
            "name" => "Name",
            "match_class" => "App IDs",
            "model" => "Speech model",
            "language" => "Language",
            "punctuation" => "Punctuation",
            "ai_mode" => "AI mode",
            _ => return None,
        };
        return Some((Some(Page::Profiles), format!("Profile {}, {name}{entry}", profile.parse::<usize>().ok()? + 1)));
    }
    let (key, entry) = entry(key);
    let (page, name) = match key {
        "profiles" => (Page::Profiles, "Profiles"),
        "language" => (Page::General, "Spoken language"),
        "region" => (Page::General, "Region"),
        "typing.delay_ms" => (Page::General, "Delay between keystrokes"),
        "typing.output" => (Page::General, "Without an input method (Wayland)"),
        "typing.keyboard_only_app_ids" => (Page::General, "Apps that never get the input method (Wayland)"),
        "support_url" => (Page::General, "Link shown on the About page"),
        "source" => (Page::Audio, "Microphone"),
        "max_gain_db" => (Page::Audio, "Boost quiet input up to"),
        "model" => (Page::Model, "Model file or folder"),
        "parakeet_device" => (Page::Model, "Parakeet device"),
        "vad_model" => (Page::Model, "Voice activity model"),
        "threads" => (Page::Model, "CPU threads"),
        "idle_unload_s" => (Page::Model, "Unload when idle"),
        "commit_silence_ms" => (Page::Recognition, "Pause that ends a phrase"),
        "max_phrase_ms" => (Page::Recognition, "Longest phrase"),
        "step_ms" => (Page::Recognition, "Update interval"),
        "max_listen_s" => (Page::Recognition, "Longest recording"),
        "final_beam_size" => (Page::Recognition, "Final pass beam size"),
        "initial_prompt" => (Page::Recognition, "Initial prompt"),
        "blocklist" => (Page::Recognition, "Blocklist"),
        "overlay.position" => (Page::Overlay, "Position"),
        "overlay.bottom_margin" => (Page::Overlay, "Distance from the screen edge"),
        "overlay.max_width" => (Page::Overlay, "Widest the text may grow"),
        "overlay.transparency" => (Page::Overlay, "Background"),
        "overlay.opacity" => (Page::Overlay, "Opacity"),
        "vocabulary.terms" => (Page::Vocabulary, "Terms"),
        "vocabulary.replacements" => (Page::Vocabulary, "Replacements"),
        "history.max_entries" => (Page::History, "Entries to keep"),
        "history.retention_days" => (Page::History, "Days to keep"),
        "actions.terminal_classes" => (Page::Tools, "Terminal classes"),
        // the old sections of the tools: dictation still refuses a model there that does not fit the AI server
        "actions.model" => return Some((None, "Text action settings, Model".into())),
        "palette.model" => return Some((None, "Palette settings, Model".into())),
        "diagnose.model" => return Some((None, "Diagnosis settings, Model".into())),
        _ => return None,
    };
    Some((Some(page), format!("{name}{entry}")))
}

/// `blocklist.2` is entry 3 of `blocklist`.
fn entry(key: &str) -> (&str, String) {
    match key.rsplit_once('.').and_then(|(list, i)| Some((list, i.parse::<usize>().ok()?))) {
        Some((list, i)) => (list, format!(", entry {}", i + 1)),
        None => (key, String::new()),
    }
}
