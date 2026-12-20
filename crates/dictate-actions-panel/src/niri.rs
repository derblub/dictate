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

//! Read the target before showing the window. Only the panel's own floating
//! window can be resized or moved, under the same checks as in the overlay.
use dictate_actions_panel::Target;
use dictate_gtk_panel::{Placement, WindowSizer};
use niri_ipc::{Request, Response};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;
const MAX_WINDOWS_REPLY: u64 = 8 * 1024 * 1024;
pub const TIMEOUT: Duration = Duration::from_millis(1500);
/// Längste Antwortzeile (ein Fenster mit Titel; Titel können lang sein)
const MAX_REPLY: u64 = 256 * 1024;

fn ask(path: &Path, req: &Request, max: u64) -> Result<Response, String> {
    let mut s = UnixStream::connect(path).map_err(|e| format!("{}: {e}", path.display()))?;
    s.set_read_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
    let mut line = serde_json::to_string(req).map_err(|e| e.to_string())?;
    line.push('\n');
    s.write_all(line.as_bytes()).map_err(|e| format!("write: {e}"))?;
    let mut line = String::new();
    BufReader::new((&s).take(max)).read_line(&mut line).map_err(|e| format!("read: {e}"))?;
    let reply: niri_ipc::Reply = serde_json::from_str(line.trim()).map_err(|e| format!("unexpected reply ({:?} at line {})", e.classify(), e.line()))?;
    reply.map_err(|_| "niri answered with an error".to_string())
}

pub fn target() -> Target {
    if let Ok(Response::FocusedWindow(Some(w))) = socket().and_then(|path| ask(&path, &Request::FocusedWindow, MAX_REPLY)) {
        return Target { window: Some(w.id), app_id: w.app_id.filter(|s| !s.is_empty()) };
    }
    Target::default()
}
pub fn socket() -> Result<std::path::PathBuf, String> {
    #[cfg(not(test))]
    return std::env::var_os(niri_ipc::socket::SOCKET_PATH_ENV).map(Into::into).ok_or_else(|| "NIRI_SOCKET is not set".to_string());
    #[cfg(test)]
    Err("no niri session in tests".to_string())
}

/// niri-ID des eigenen Fensters mit `app_id` (und der PID dieses Prozesses); `None`: keins (noch nicht gemappt)
pub fn own_window(app_id: &str) -> Result<Option<u64>, String> {
    own_window_at(&socket()?, app_id, std::process::id())
}

fn own_window_at(path: &Path, app_id: &str, pid: u32) -> Result<Option<u64>, String> {
    match ask(path, &Request::Windows, MAX_WINDOWS_REPLY)? {
        Response::Windows(ws) => {
            Ok(ws.iter().find(|w| w.app_id.as_deref() == Some(app_id) && w.pid.and_then(|p| u32::try_from(p).ok()) == Some(pid)).map(|w| w.id))
        }
        _ => Err("unexpected reply".into()),
    }
}

/// Höhe (logische Pixel) des Fensters `id` setzen; nur für das eigene Panel ([`own_window`])
pub fn set_window_height(id: u64, height: i32) -> Result<(), String> {
    let req = Request::Action(niri_ipc::Action::SetWindowHeight { id: Some(id), change: niri_ipc::SizeChange::SetFixed(height) });
    match ask(&socket()?, &req, MAX_REPLY)? {
        Response::Handled => Ok(()),
        _ => Err("unexpected reply".into()),
    }
}

/// Lage des eigenen Fensters `id` (`app_id` und PID wie bei [`own_window`]); `None`: nicht da, nicht schwebend oder
/// Ausgang unbekannt
pub fn placement(id: u64, app_id: &str) -> Result<Option<Placement>, String> {
    placement_at(&socket()?, id, app_id, std::process::id())
}

fn placement_at(path: &Path, id: u64, app_id: &str, pid: u32) -> Result<Option<Placement>, String> {
    let w = match ask(path, &Request::Windows, MAX_WINDOWS_REPLY)? {
        Response::Windows(ws) => {
            ws.into_iter().find(|w| w.id == id && w.app_id.as_deref() == Some(app_id) && w.pid.and_then(|p| u32::try_from(p).ok()) == Some(pid))
        }
        _ => return Err("unexpected reply".into()),
    };
    let Some(w) = w.filter(|w| w.is_floating) else { return Ok(None) };
    let (Some((_, top)), Some(ws)) = (w.layout.tile_pos_in_workspace_view, w.workspace_id) else { return Ok(None) };
    let output = match ask(path, &Request::Workspaces, MAX_WINDOWS_REPLY)? {
        Response::Workspaces(all) => all.into_iter().find(|x| x.id == ws).and_then(|x| x.output),
        _ => return Err("unexpected reply".into()),
    };
    let Some(output) = output else { return Ok(None) };
    let height = match ask(path, &Request::Outputs, MAX_WINDOWS_REPLY)? {
        Response::Outputs(all) => all.get(&output).and_then(|o| o.logical.as_ref()).map(|l| f64::from(l.height)),
        _ => return Err("unexpected reply".into()),
    };
    Ok(height.map(|output_height| Placement { top, frame: w.layout.tile_size.1 - f64::from(w.layout.window_size.1), output_height }))
}

/// Das schwebende Fenster `id` um `dy` logische Pixel senkrecht verschieben; nur für das eigene Panel ([`placement`])
pub fn move_window_by(id: u64, dy: f64) -> Result<(), String> {
    let req = Request::Action(niri_ipc::Action::MoveFloatingWindow {
        id: Some(id),
        x: niri_ipc::PositionChange::AdjustFixed(0.0),
        y: niri_ipc::PositionChange::AdjustFixed(dy),
    });
    match ask(&socket()?, &req, MAX_REPLY)? {
        Response::Handled => Ok(()),
        _ => Err("unexpected reply".into()),
    }
}

pub(crate) struct NiriSizer;

impl WindowSizer for NiriSizer {
    fn own_window(&self, app_id: &str) -> Result<Option<u64>, String> {
        crate::niri::own_window(app_id)
    }

    fn set_window_height(&self, id: u64, height: i32) -> Result<(), String> {
        crate::niri::set_window_height(id, height)
    }

    fn placement(&self, id: u64, app_id: &str) -> Result<Option<Placement>, String> {
        crate::niri::placement(id, app_id)
    }

    fn move_window_by(&self, id: u64, dy: f64) -> Result<(), String> {
        crate::niri::move_window_by(id, dy)
    }
}
