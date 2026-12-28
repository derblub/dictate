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

//! A settings window without a screen, for the tests of the programs that bring a page.

use crate::form::Unit;
use crate::window::{State, Status};
use crate::Tool;
use dictate_ai_config::AiCfg;
use dictate_config_files::ConfigSet;
use dictate_egui_kit::theme;
use egui::{pos2, vec2, Rect};
use serde_json::Value;
use std::path::Path;

pub struct Window(State);

impl Window {
    pub fn open(tool: Tool, config: &Path) -> Window {
        Window(State::new(tool, ConfigSet::of(config)))
    }

    /// As the user enters it on the page of the tool.
    pub fn set(&mut self, key: &str, v: Value) {
        self.0.form.own.insert(key.into(), v);
    }

    /// The timeout on the page AI, which stands in `ai.toml`.
    pub fn set_ai_timeout(&mut self, ms: u64) {
        self.0.form.timeout_ms = ms;
    }

    /// The address on the page AI.
    pub fn set_ai_address(&mut self, address: &str) {
        self.0.form.endpoint = address.into();
    }

    /// Everything on the page AI, as [`Window::drawn`].
    pub fn drawn_ai(&mut self) -> String {
        let tab = std::mem::replace(&mut self.0.tab, crate::window::Tab::Ai);
        let out = drawn(&mut self.0);
        self.0.tab = tab;
        out
    }

    /// What the window says about the files in the bar at the bottom.
    pub fn notices(&self) -> Vec<String> {
        self.0.notices()
    }

    pub fn dirty(&self) -> bool {
        self.0.dirty()
    }

    /// Reads the files again, as after a change on disk.
    pub fn read(&mut self) {
        self.0.read();
    }

    /// Saves and returns the names of the written files, or what the user reads.
    pub fn save(&mut self) -> Result<Vec<&'static str>, String> {
        let written = self.0.save().into_iter().map(|f| f.name()).collect();
        match &self.0.status {
            Status::Ok(_) => Ok(written),
            Status::Err(m) => Err(m.clone()),
            Status::None => Err("nothing to save, or it is not possible now".into()),
        }
    }

    /// The names of the settings that wait for a decision.
    pub fn conflicts(&self) -> Vec<String> {
        self.0.conflicts.iter().map(|u: &Unit| self.0.label(u)).collect()
    }

    pub fn unreadable(&self) -> Option<&str> {
        self.0.unreadable.as_deref()
    }

    /// Everything that the page in view writes on the screen, in a window that is high enough to show all of it.
    pub fn drawn(&mut self) -> String {
        drawn(&mut self.0)
    }
}

/// Every number of `tool` at the lowest and at the highest value that its program takes, in a `config.toml` in `dir`: looking at the
/// pages changes none, and neither does saving another setting on each page (on the page of the tool its switch).
pub fn numbers_at_their_limits_stay(tool: Tool, dir: &Path) {
    /// The last value that is valid on the way from `v`, which is valid, to `end`.
    fn limit(mut v: u64, end: u64, valid: &dyn Fn(u64) -> bool) -> u64 {
        if valid(end) {
            return end;
        }
        let mut refused = end;
        while v.abs_diff(refused) > 1 {
            let mid = v.min(refused) + v.abs_diff(refused) / 2;
            *(if valid(mid) { &mut v } else { &mut refused }) = mid;
        }
        v
    }
    let section = tool.file.name().trim_end_matches(".toml");
    for end in [0, u64::from(u32::MAX)] {
        let timeout = limit(AiCfg::default().timeout_ms, end, &|v| AiCfg { timeout_ms: v, ..Default::default() }.check().is_ok());
        let mut numbers = Vec::new();
        if let Some(own) = tool.own.map(|page| page()) {
            let all = own.defaults();
            for (key, v) in all.iter().filter_map(|(k, v)| Some((k, v.as_u64()?))) {
                let valid = |v: u64| own.check(&all.iter().map(|(k, x)| (k.clone(), if k == key { v.into() } else { x.clone() })).collect()).is_ok();
                numbers.push((key.clone(), limit(v, end, &valid)));
            }
            assert!(!numbers.is_empty());
        }
        let lines: String = numbers.iter().map(|(k, v)| format!("{k} = {v}\n")).collect();
        // a directory of its own: the lock files of the first run would mark the new files as lost
        let config = dir.join(end.to_string()).join("config.toml");
        std::fs::create_dir(config.parent().unwrap()).unwrap();
        std::fs::write(&config, format!("[ai]\ntimeout_ms = {timeout}\n[{section}]\n{lines}")).unwrap();
        // once with the values in the old file, once with them in the new files
        for formality in ["formal", "informal"] {
            let mut w = Window::open(tool, &config);
            w.drawn();
            w.drawn_ai();
            assert!(!w.dirty(), "looking at the pages changed a number: {numbers:?}, {timeout} became {:?}", w.0.form);
            w.0.form.formality = formality.into();
            let on = w.0.form.own.get("enabled").and_then(Value::as_bool);
            if let Some(on) = on {
                w.set("enabled", (!on).into());
            }
            w.save().unwrap();
            let now = Window::open(tool, &config).0.form;
            assert_eq!((now.timeout_ms, now.formality.as_str()), (timeout, formality));
            assert_eq!(now.own.get("enabled").and_then(Value::as_bool), on.map(|on| !on));
            for (key, v) in &numbers {
                assert_eq!(now.own[key].as_u64(), Some(*v), "{key}");
            }
        }
    }
}

pub(crate) fn drawn(s: &mut State) -> String {
    fn collect(shape: &egui::Shape, out: &mut String) {
        match shape {
            egui::Shape::Text(t) => *out += &format!("{}\n", t.galley.text()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }
    let ctx = egui::Context::default();
    let _theme = theme::Live::start(&ctx);
    let mut out = String::new();
    for _ in 0..2 {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(860.0, 6000.0))), ..Default::default() };
        let mut full = ctx.run_ui(input, |ui| s.page(ui, &mut Default::default()));
        // nothing is painted here; egui insists on it in a debug build
        full.textures_delta.clear();
        out.clear();
        full.shapes.iter().for_each(|c| collect(&c.shape, &mut out));
    }
    out
}
