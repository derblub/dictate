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
