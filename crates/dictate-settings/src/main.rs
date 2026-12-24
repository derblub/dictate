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

//! `dictate-settings`: Einstellungsfenster für dictate (egui). Einzelinstanz per Lock-Datei.
//!
//! Die Konfigurationslogik kommt aus dem Crate `dictate-config`, damit das Fenster keine Whisper-/CUDA-Bibliothek
//! mitlinkt.

use dictate_config as config;
mod gui;
// the guard of the test directories, shared by the tests of every crate (only for tests, std only)
#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;
/// Palette von Noctalia und Pixelwelle des Overlays aus derselben Quelle wie `dictate-ui` (Pfad, Parser, Rückfall, Maße;
/// PLAN-wayland.md 6h, Regel 2, Lesart L45): beide Programme benutzen `dictate-gtk-kit`
use dictate_gtk_kit as ui;

use std::io::Write;
use std::path::PathBuf;

/// Lock-Datei, solange der Prozess lebt (Freigabe beim Beenden durch das Betriebssystem). `DICTATE_SETTINGS_LOCK` names
/// it; else it lies in `$XDG_RUNTIME_DIR/dictate`. Either way its directory must be private
/// ([`dictate_protocol::peer::private_dir`]) and the file is no link (`O_NOFOLLOW`): another user could otherwise put a
/// link to a file of yours there, which this function would truncate (review of block 9a, N1).
fn single_instance() -> Result<std::fs::File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let path = match std::env::var_os("DICTATE_SETTINGS_LOCK").filter(|p| !p.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => dictate_protocol::peer::runtime_dir("DICTATE_SETTINGS_LOCK")?.join("settings.lock"),
    };
    dictate_protocol::peer::private_dir(dictate_protocol::peer::parent_dir(&path))?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    match f.try_lock() {
        Ok(()) => {
            let _ = f.set_len(0);
            let _ = writeln!(f, "{}", std::process::id());
            Ok(f)
        }
        Err(_) => Err("dictate-settings is already running".into()),
    }
}

fn icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(include_bytes!("../../../assets/logo/icon-512.png")).ok()?.to_rgba8();
    Some(egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() })
}

fn main() -> eframe::Result<()> {
    // prompts, the history, or a key typed in the wrong field
    dictate_socket::no_core_dump();
    dictate_guard::panic_report::install();
    let lock = match single_instance() {
        Ok(l) => l,
        Err(m) => {
            eprintln!("dictate-settings: {m}");
            std::process::exit(1);
        }
    };
    // Mit `--page NAME` direkt auf eine Seite starten (Tests, Desktop-Aktionen); ohne `--page` auf Model, solange
    // Modell oder Silero-VAD fehlen
    let args: Vec<String> = std::env::args().collect();
    let start = args
        .windows(2)
        .find(|w| w[0] == "--page")
        .and_then(|w| gui::Page::from_arg(&w[1]))
        .unwrap_or_else(|| gui::default_start_page(&gui::store::config_path()));

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Dictate Settings")
        .with_app_id("dictate-settings")
        .with_inner_size([1180.0, 860.0])
        .with_min_inner_size([820.0, 560.0]);
    if let Some(i) = icon() {
        viewport = viewport.with_icon(i);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    // the daemon's socket only in $XDG_RUNTIME_DIR/dictate or at DICTATE_SOCKET; the connections check its uid
    let sock = match dictate_protocol::socket_path() {
        Ok(s) => s,
        Err(m) => {
            eprintln!("dictate-settings: {m}");
            std::process::exit(1);
        }
    };
    let r = eframe::run_native("dictate-settings", options, Box::new(move |cc| Ok(Box::new(gui::App::new(cc, sock, start)))));
    drop(lock);
    r
}
