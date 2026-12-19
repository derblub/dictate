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

//! Teile von `dictate-ui` (Wayland-Oberfläche, PLAN-wayland.md) ohne GTK und ohne Wayland: Haltelogik, Tastenzustand,
//! das Modell des Overlays und die Logik der Textausgabe (Warteschlange, Wege, Belegung der virtuellen Tastatur). Die
//! Bibliothek enthält sie für die Unit-Tests; das Binary `dictate-ui` (`src/bin/dictate-ui/`) benutzt sie. Darum nur
//! `std`, `libc`, `serde_json`, `dictate-config`, `dictate-protocol` und `dictate-guard` (Überschreiben von Text,
//! Codeblöcke) als Abhängigkeiten. Dazu ab W3 der Automat und das Markdown des Panels der Textaktionen (`panel`,
//! `markdown`) und die Sperr-Erkennung über logind (`lock`, ohne D-Bus). Ab W5 die Befehlspalette ohne GTK und ohne
//! niri-Typen: Kontext aus niri (`pal_context`), Ausführer mit Suchpfad und Wirt (`pal_exec`), Prüfung der Adressen
//! (`pal_url`), dazu der Automat ihres Panels (`cmdpal`) und der Besitz der Aufnahme zwischen Fenster und Palette
//! (`voice_owner`).
//!
//! Geteilt mit anderen Programmen (Phase 1, Block 7 von `PLAN-phase-1-core-split.md`): Palette, Pixelwelle und
//! Dateihelfer liegen in `dictate-gtk-kit`, der Steuer-Socket der Kürzel in `dictate-protocol` (`ctl`); sie stehen hier
//! unter den alten Namen weiter zur Verfügung. Since block 9c the input gate (`gate`), the markdown of the panels
//! (`markdown`) and the items, keys and placement math the panels share (`dictate_gtk_kit::panel`, re-exported by
//! `panel`) live in `dictate-gtk-kit` too, and the GTK window of the panels in `dictate-gtk-panel`. Since block 9c-2b the
//! automaton of the panel session on `ui.sock` (`panel_link`, wire types in `dictate-socket`).

pub use dictate_gtk_kit::{fsutil, gate, markdown, palette, wave};
pub use dictate_protocol::ctl;

pub mod boot_hint;
pub mod cmdpal;
pub mod diag_notes;
pub mod diag_panel;
pub mod fake_keys;
pub mod hold;
pub mod keymap;
pub mod keys;
pub mod last_text;
pub mod lock;
pub mod media;
pub mod output;
pub mod pal_context;
pub mod pal_exec;
pub mod pal_url;
pub mod panel;
pub mod panel_link;
pub mod selection;
pub mod sysfs;
#[cfg(test)]
mod test_dir;
pub mod view;
pub mod voice_owner;
