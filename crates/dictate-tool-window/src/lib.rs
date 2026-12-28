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

//! `dictate-tool-window`: the frame of the settings windows of the tools and the AI page that they share (phase 1, block
//! 12b-2 of `PLAN-phase-1-core-split.md`, decision D6). A tool brings a small program of its own that calls [`run`]
//! (`dictate-text-settings`), so the services stay free of any window library.
//!
//! - [`own`]: the settings that only one tool has, which its program brings along with their page; [`parts`]: what pages are
//!   built from.
//! - `form`: the values, the merge with a file that changes meanwhile, the checks before saving.
//! - `file`: reading, and saving through the locked writer of `dictate-config-files`.
//! - `net`: the requests to `dictate-text` and to the daemon.
//! - `window`, `ai_page`: what is drawn.
//!
//! `dictate-settings` must not link this crate: it knows the AI types, and from block 12e on the window of dictation links
//! none of them (`scripts/deps-policy.txt`). A window reads no API key and shows none, only whether one is set.

mod ai_page;
mod file;
mod form;
mod net;
pub mod own;
pub mod parts;
#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod window;

use dictate_config_files::File;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

/// The tool whose window this is.
#[derive(Clone, Copy, Debug)]
pub struct Tool {
    /// Name of the tool, as in `dictate-text`
    pub program: &'static str,
    /// Name of the window program, which is also its `app_id`
    pub program_window: &'static str,
    pub title: &'static str,
    /// The file of the tool, with the model of its own
    pub file: File,
    /// What the AI page says about that model. A tool with a page of its own has it there.
    pub own_model_hint: &'static str,
    /// The page for the other settings of that file
    pub own: Option<fn() -> Box<dyn own::Own>>,
}

/// The lock that keeps a second window of the same tool away, held while the process lives.
fn single_instance(tool: &Tool) -> Result<std::fs::File, String> {
    let run = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute()).ok_or("XDG_RUNTIME_DIR is not set")?;
    let path = run.join("dictate").join(format!("{}.lock", tool.program_window));
    dictate_socket::private_dir(dictate_socket::parent_dir(&path))?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    f.try_lock().map_err(|e| match e {
        std::fs::TryLockError::WouldBlock => "the window is already open, perhaps with another --config; there is one at a time".to_string(),
        std::fs::TryLockError::Error(e) => format!("{}: {e}", path.display()),
    })?;
    let _ = f.set_len(0).and_then(|()| writeln!(f, "{}", std::process::id()));
    Ok(f)
}

/// Opens the settings window of `tool` and returns when it is closed. `args` are the arguments of the program: nothing, or
/// `--config PATH`.
pub fn run(tool: Tool, args: &[std::ffi::OsString]) -> Result<(), String> {
    let config = match args {
        [] => None,
        [flag, path] if flag == "--config" => Some(PathBuf::from(path)),
        _ => return Err(format!("usage: {} [--config PATH]", tool.program_window)),
    };
    let set = window::set_from(config)?;
    let _lock = single_instance(&tool)?;
    dictate_egui_kit::layout_log::set_program(tool.program_window);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(tool.title)
        .with_app_id(tool.program_window)
        .with_inner_size([860.0, 860.0])
        .with_min_inner_size([420.0, 420.0]);
    if let Ok(img) = image::load_from_memory(include_bytes!("../../../assets/logo/icon-512.png")) {
        let img = img.to_rgba8();
        viewport = viewport.with_icon(egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() });
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let app: eframe::AppCreator<'_> = Box::new(move |cc| Ok(Box::new(window::App::new(&cc.egui_ctx, tool, set))));
    eframe::run_native(tool.program_window, options, app).map_err(|e| e.to_string())
}
