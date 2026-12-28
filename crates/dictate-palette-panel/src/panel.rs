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

//! The window of the command palette: the shared shell of the panels ([`dictate_gtk_panel::Shell`]) with the input line of
//! the palette in a fixed place, outside every rebuild (it keeps focus and cursor). Only program-specific widgets and
//! events live here; the shell is private and reached read-only (`Deref` without `DerefMut`, compile-time guard).
//! The niri calls of the height fit go through [`NiriSizer`] (`niri.rs`).
//!
//! Text of the input line and the answers never in a log.

use crate::Msg;
use dictate_gtk_kit::palette::Palette;
use dictate_gtk_kit::panel::Item;
pub(crate) use dictate_gtk_panel::{chip, clear, clickable, field_has_focus, hbox, label, markup, vbox, Source, UiEv};
use dictate_gtk_panel::{Placement, Shell, WindowSizer};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::ops::Deref;
use std::rc::Rc;

/// Keys that go to the automaton even when the input line has the focus (Ctrl+J/M besides); the line gets all others
/// (cursor, delete, paste, Ctrl+C/G after L24)
const PAL_KEYS: [&str; 7] = ["Escape", "Return", "KP_Enter", "Tab", "ISO_Left_Tab", "Up", "Down"];

fn pal_key(name: &str, state: gdk::ModifierType) -> bool {
    PAL_KEYS.contains(&name) || (state.contains(gdk::ModifierType::CONTROL_MASK) && matches!(name, "j" | "m" | "J" | "M"))
}

impl From<UiEv> for Msg {
    fn from(ev: UiEv) -> Msg {
        Msg::Panel(ev)
    }
}

/// The niri calls of the height fit (`niri.rs`, decision 13: only on the own window)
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

pub struct PanelUi {
    /// The shared window. Private and without `DerefMut`: outside this file nobody gets a `&mut Shell`, so `show`,
    /// `hide`, `begin`, `begin_keeping` and `update_palette` run only through the methods below, with their resets
    shell: Shell<Msg>,
    /// The input line of the palette: a fixed place between the header and the scroll area, outside every rebuild
    pub(crate) pal_box: gtk::Box,
    pub(crate) pal_entry: gtk::Entry,
    pal_changed: glib::SignalHandlerId,
    /// Parts of the palette that are updated without a rebuild (recording, level)
    pub(crate) pal: crate::pal_view::PalParts,
    /// The vanish of the palette: the frame clock and the handler that waits for the transparent frame (`pal_view.rs`)
    pub(crate) vanish_wait: Rc<RefCell<Option<(gdk::FrameClock, glib::SignalHandlerId)>>>,
}

/// Read access for the views: the widgets they draw into and the getters of the shell (`lock_off`, `look`, `shown`,
/// `secs`). Every method of the shell that changes its state takes `&mut self` and is not reachable through this; the
/// views use the forwarders of [`PanelUi`]
impl Deref for PanelUi {
    type Target = Shell<Msg>;

    fn deref(&self) -> &Shell<Msg> {
        &self.shell
    }
}

/// Compile-time guard (review of 9c-2a, S1): `PanelUi` must never implement `DerefMut`, or `&mut Shell` would be
/// reachable past the resets. With `DerefMut` both impls below apply and the call in the constant is ambiguous.
trait NoDerefMut<A> {
    fn check() {}
}
impl<T: ?Sized> NoDerefMut<()> for T {}
impl<T: ?Sized + std::ops::DerefMut> NoDerefMut<u8> for T {}
const _: fn() = || <PanelUi as NoDerefMut<_>>::check();

impl PanelUi {
    pub fn new(tx: async_channel::Sender<Msg>, palette: Palette) -> PanelUi {
        let mut shell = Shell::new(tx.clone(), palette, NiriSizer);
        // The input line of the palette: no undo, private for input methods, at most as long as the input of the program
        let pal_box = vbox(6);
        pal_box.add_css_class("dp-field-box");
        let pal_entry = gtk::Entry::new();
        pal_entry.add_css_class("dp-field");
        pal_entry.set_placeholder_text(Some("Search windows, apps and projects, or type a command"));
        pal_entry.set_max_length(i32::try_from(crate::cmdpal::MAX_INPUT).unwrap_or(i32::MAX));
        pal_entry.set_enable_undo(false);
        pal_entry.set_input_hints(gtk::InputHints::PRIVATE);
        pal_box.append(&pal_entry);
        pal_box.set_visible(false);
        let t8 = tx;
        let pal_changed = pal_entry.connect_changed(move |_| {
            // setting it by code blocks the handler (`set_pal_text`)
            let _ = t8.send_blocking(Msg::PalChanged);
        });
        // The release of keys goes to the automaton too (dead time)
        shell.add_entry(&pal_box, &pal_entry, pal_key, false);
        PanelUi { shell, pal_box, pal_entry, pal_changed, pal: Default::default(), vanish_wait: Rc::new(RefCell::new(None)) }
    }

    pub fn show(&mut self) {
        // opaque again after a vanish (before showing, never in `hide`: an opaque frame before hiding would be in the picture)
        self.stop_vanish();
        self.window.set_opacity(1.0);
        // the input line before showing: else niri measures the first height without it
        self.pal_box.set_visible(true);
        self.shell.show(Source::Palette);
    }

    pub fn hide(&mut self) {
        self.stop_vanish();
        self.shell.hide();
        self.set_pal_text("");
        self.pal_entry.set_editable(true);
        self.pal_box.set_visible(false);
        self.pal = Default::default();
    }

    /// Set the text of the input line (history, voice, clearing) without `changed` reporting it as input; the cursor
    /// is at the end afterwards
    pub(crate) fn set_pal_text(&self, t: &str) {
        if self.pal_entry.text() != t {
            self.pal_entry.block_signal(&self.pal_changed);
            self.pal_entry.set_text(t);
            self.pal_entry.unblock_signal(&self.pal_changed);
        }
        self.pal_entry.set_position(-1);
    }

    /// Start a rebuild: clear content, buttons and click areas (✕ stays). `true`: the source or the view changed
    pub(crate) fn begin(&mut self, source: Source, view: String) -> bool {
        self.shell.begin(source, view)
    }

    // Forwarders to the shell for what the views change (no resets of the parts above are involved)

    pub(crate) fn finish(&mut self, active: Option<&str>, changed: bool, shrink: bool) {
        self.shell.finish(active, changed, shrink);
    }

    pub fn fit_pending(&mut self) {
        self.shell.fit_pending();
    }

    pub(crate) fn button(&mut self, it: &Item) -> gtk::Box {
        self.shell.button(it)
    }

    pub(crate) fn start_secs(&mut self) {
        self.shell.start_secs();
    }

    pub(crate) fn stop_secs(&mut self) {
        self.shell.stop_secs();
    }

    pub(crate) fn set_secs(&mut self, l: gtk::Label) {
        self.shell.set_secs(l);
    }

    pub fn set_lock_off(&mut self, off: bool) -> bool {
        self.shell.set_lock_off(off)
    }

    pub(crate) fn insert_item(&mut self, id: String, w: gtk::Widget) {
        self.shell.insert_item(id, w);
    }

    pub(crate) fn set_title(&mut self, t: &str) {
        self.shell.set_title(t);
    }

    pub fn highlight_active(&mut self, active: Option<&str>) {
        self.shell.highlight_active(active);
    }
}
