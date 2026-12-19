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

//! The panel of the overlay: the shared window of `dictate-gtk-panel` ([`Shell`], phase 1, block 9c of
//! `PLAN-phase-1-core-split.md`) plus the parts that only one of the three sources has. [`PanelUi`] derefs to the shell,
//! so the views reach its fields and methods directly; what a source draws is in its view: text actions in
//! `act_view.rs`, the diagnosis in `diag_view.rs`, the command palette in `pal_view.rs`.
//!
//! The parts kept here: the diagnosis field "What is wrong?" (`field`, reading in the head of `diag_view.rs`) and its
//! drawn report, the palette's input line (`pal_entry`, W5) with the parts redrawn without a rebuild and the wait for
//! its vanishing frame, and the answer, hint and "Copied" marks of the text actions. They are reset on the same paths as
//! before the move: [`PanelUi::show`], [`PanelUi::hide`], [`PanelUi::begin_keeping`] and [`PanelUi::update_palette`].
//! The niri calls of the height fit go through [`NiriSizer`] (`niri.rs`).
//!
//! Text der Markierung, des Felds, der Eingabezeile und der Antwort nie loggen.

use crate::link::Msg;
use dictate_gtk_kit::palette::Palette;
use dictate_gtk_kit::panel::{Item, Scroll};
pub(crate) use dictate_gtk_panel::{chip, clear, clickable, field_has_focus, hbox, label, markup, vbox, Source, UiEv, APP_ID, NO_HYPHENS};
use dictate_gtk_panel::{Placement, Shell, WindowSizer};
use dictate_guard::SecretText;
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Deref;
use std::rc::Rc;

/// Tasten, die auch bei fokussiertem Eingabefeld an den Automaten gehen (alle anderen bekommt das Feld)
const FIELD_KEYS: [&str; 5] = ["Escape", "Return", "KP_Enter", "Tab", "ISO_Left_Tab"];

fn field_key(name: &str, _: gdk::ModifierType) -> bool {
    FIELD_KEYS.contains(&name)
}

/// Tasten, die auch bei fokussierter Eingabezeile der Palette an den Automaten gehen (dazu Ctrl+J/M); alle anderen
/// bekommt die Zeile (Cursor, Löschen, Einfügen, Ctrl+C/G nach L24)
const PAL_KEYS: [&str; 7] = ["Escape", "Return", "KP_Enter", "Tab", "ISO_Left_Tab", "Up", "Down"];

fn pal_key(name: &str, state: gdk::ModifierType) -> bool {
    PAL_KEYS.contains(&name) || (state.contains(gdk::ModifierType::CONTROL_MASK) && matches!(name, "j" | "m" | "J" | "M"))
}

impl From<UiEv> for Msg {
    fn from(ev: UiEv) -> Msg {
        Msg::Panel(ev)
    }
}

/// The niri calls of the height fit (`niri.rs`, Entscheidung 13: only on the own window)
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
    /// Eingabefeld „What is wrong?“ der Diagnose: fester Platz zwischen Kopf und Scrollbereich, außerhalb jedes
    /// Neuaufbaus (behält Fokus und Cursor), nur in der Vorschau sichtbar (`diag_view.rs`)
    pub(crate) field_box: gtk::Box,
    pub(crate) field: gtk::Entry,
    field_changed: glib::SignalHandlerId,
    /// Diagnose, Vorschau: der gezeichnete Bericht (bleibt bei ↑/↓ stehen, siehe `diag_view.rs`)
    pub(crate) report: Option<crate::diag_view::Report>,
    /// Eingabezeile der Befehlspalette: fester Platz zwischen Kopf und Scrollbereich, außerhalb jedes Neuaufbaus, nur
    /// bei der Quelle Palette sichtbar (`pal_view.rs`)
    pub(crate) pal_box: gtk::Box,
    pub(crate) pal_entry: gtk::Entry,
    pal_changed: glib::SignalHandlerId,
    /// Teile der Palette, die ohne Neuaufbau nachgezogen werden (Aufnahme, Pegel)
    pub(crate) pal: crate::pal_view::PalParts,
    /// Abgang der Palette: Frame-Uhr und Handler, der auf den durchsichtigen Frame wartet (`pal_view.rs`)
    pub(crate) vanish_wait: Rc<RefCell<Option<(gdk::FrameClock, glib::SignalHandlerId)>>>,
    /// Textaktionen, Antwort (Arbeit, Ergebnis): wird beim Streaming allein neu aufgebaut (`act_view.rs`)
    pub(crate) doc: Option<gtk::Box>,
    /// Hinweis unter den Aktionen (hängt von der Hervorhebung ab)
    pub(crate) hint: Option<gtk::Label>,
    /// Codeblöcke, deren Copy gerade gelang („Copied“ für 1,5 s)
    pub(crate) copied: Rc<RefCell<HashMap<usize, glib::SourceId>>>,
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
        // Eingabefeld der Diagnose (siehe `field_box`)
        let field_box = vbox(6);
        field_box.add_css_class("dp-field-box");
        field_box.append(&label("WHAT IS WRONG?", &["dp-group-plain"]));
        let field = gtk::Entry::new();
        field.add_css_class("dp-field");
        field.set_placeholder_text(Some("Optional: the problem in a few words"));
        // kein Undo: Strg+Z holte sonst nach Schließen oder Sperre (Feld geleert) ein altes Symptom zurück
        field.set_enable_undo(false);
        // Eingabemethoden (fcitx5, ibus) sollen das ungefilterte Symptom nicht lernen (Durchsicht W4, F3)
        field.set_input_hints(gtk::InputHints::PRIVATE);
        field_box.append(&field);
        field_box.append(&label("Tab or click to type. Enter applies it to the report below, Esc discards the change.", &["dp-meta"]));
        field_box.set_visible(false);
        let (t6, fw) = (tx.clone(), field.downgrade());
        let field_changed = field.connect_changed(move |e| {
            // nur echte Eingabe (Fokus im Feld); programmatisches `set_text` blockiert den Handler zusätzlich
            if fw.upgrade().is_some_and(|f| field_has_focus(&f)) {
                let _ = t6.send_blocking(Msg::Panel(UiEv::FieldText(SecretText::new(e.text().to_string()))));
            }
        });
        let focus = gtk::EventControllerFocus::new();
        let t7 = tx.clone();
        focus.connect_enter(move |_| {
            let _ = t7.send_blocking(Msg::Panel(UiEv::FieldFocus));
        });
        field.add_controller(focus);
        // Eingabezeile der Palette (siehe `pal_box`): wie das Feld der Diagnose ohne Undo, privat für Eingabemethoden,
        // höchstens so lang wie die Eingabe im Daemon
        let pal_box = vbox(6);
        pal_box.add_css_class("dp-field-box");
        let pal_entry = gtk::Entry::new();
        pal_entry.add_css_class("dp-field");
        pal_entry.set_placeholder_text(Some("Search windows, apps and projects, or type a command"));
        pal_entry.set_max_length(i32::try_from(crate::ui::cmdpal::MAX_INPUT).unwrap_or(i32::MAX));
        pal_entry.set_enable_undo(false);
        pal_entry.set_input_hints(gtk::InputHints::PRIVATE);
        pal_box.append(&pal_entry);
        pal_box.set_visible(false);
        let t8 = tx.clone();
        let pal_changed = pal_entry.connect_changed(move |_| {
            // programmatisches Setzen blockiert den Handler (`set_pal_text`)
            let _ = t8.send_blocking(Msg::Panel(UiEv::PalChanged));
        });
        // Reihenfolge im Fenster: Kopf, Eingabezeile der Palette, Feld der Diagnose, Scrollbereich. Das Loslassen von
        // Tasten, die das Feld der Diagnose behält, geht nicht an den Automaten; bei der Palette schon (Totzeit)
        shell.add_entry(&pal_box, &pal_entry, pal_key, false);
        shell.add_entry(&field_box, &field, field_key, true);
        PanelUi {
            shell,
            field_box,
            field,
            field_changed,
            report: None,
            pal_box,
            pal_entry,
            pal_changed,
            pal: Default::default(),
            vanish_wait: Rc::new(RefCell::new(None)),
            doc: None,
            hint: None,
            copied: Rc::new(RefCell::new(HashMap::new())),
        }
    }

    pub fn update_palette(&mut self, p: Palette) {
        // der Bericht trägt Farben im Markup: beim nächsten Zeichnen neu
        self.report = None;
        self.shell.update_palette(p);
    }

    pub fn show(&mut self, source: Source) {
        // nach einem Abgang der Palette wieder deckend (vor dem Zeigen, nie in `hide`: ein deckender Frame vor dem
        // Verbergen wäre wieder im Bild)
        self.stop_vanish();
        self.window.set_opacity(1.0);
        // die Eingabezeile nur bei der Palette (vor dem Zeigen: sonst misst niri die erste Höhe ohne sie)
        self.pal_box.set_visible(source == Source::Palette);
        self.shell.show(source);
    }

    pub fn hide(&mut self) {
        self.stop_vanish();
        self.shell.hide();
        self.set_field_text("");
        self.field_box.set_visible(false);
        self.set_pal_text("");
        self.pal_entry.set_editable(true);
        self.pal_box.set_visible(false);
        self.pal = Default::default();
        self.doc = None;
        self.hint = None;
        self.report = None;
        for (_, id) in self.copied.borrow_mut().drain() {
            id.remove();
        }
    }

    /// Text des Eingabefelds setzen, ohne dass `changed` ihn als Eingabe meldet
    pub(crate) fn set_field_text(&self, t: &str) {
        if self.field.text() == t {
            return;
        }
        self.field.block_signal(&self.field_changed);
        self.field.set_text(t);
        self.field.unblock_signal(&self.field_changed);
    }

    /// Text der Eingabezeile der Palette setzen (Verlauf, Stimme, Leeren), ohne dass `changed` ihn als Eingabe meldet;
    /// der Cursor steht danach am Ende
    pub(crate) fn set_pal_text(&self, t: &str) {
        if self.pal_entry.text() != t {
            self.pal_entry.block_signal(&self.pal_changed);
            self.pal_entry.set_text(t);
            self.pal_entry.unblock_signal(&self.pal_changed);
        }
        self.pal_entry.set_position(-1);
    }

    /// Fokus ins Eingabefeld (Cursor ans Ende) bzw. heraus (`Effect::Field`)
    pub fn field_focus(&self, on: bool) {
        if on {
            if !field_has_focus(&self.field) {
                // ohne Markieren: `grab_focus` markierte den ganzen Inhalt (`gtk-entry-select-on-focus`), und die
                // Markierung böte das ungefilterte Symptom als PRIMARY an (Durchsicht W4, F1)
                self.field.grab_focus_without_selecting();
            }
            self.field.set_position(-1);
        } else if field_has_focus(&self.field) {
            gtk::prelude::GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
        }
    }

    /// Neuaufbau beginnen: Inhalt, Knöpfe und Bedienflächen leeren (✕ bleibt). `true`: Quelle oder Ansicht hat
    /// gewechselt
    pub(crate) fn begin(&mut self, source: Source, view: String) -> bool {
        self.begin_keeping(source, view, None)
    }

    /// Wie [`Self::begin`], aber `keep` (ein Kind des Inhalts) bleibt stehen, samt seiner gemessenen Größe (Bericht der
    /// Diagnose bei ↑/↓)
    pub(crate) fn begin_keeping(&mut self, source: Source, view: String, keep: Option<&gtk::Widget>) -> bool {
        let changed = self.shell.begin_keeping(source, view, keep);
        if keep.is_none() {
            self.report = None;
        }
        self.doc = None;
        self.hint = None;
        changed
    }

    // Forwarders to the shell for what the views change (no resets of the parts above are involved)

    pub(crate) fn finish(&mut self, active: Option<&str>, changed: bool, shrink: bool) {
        self.shell.finish(active, changed, shrink);
    }

    pub(crate) fn fit(&mut self, shrink: bool) {
        self.shell.fit(shrink);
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

    pub fn scroll(&mut self, s: Scroll) {
        self.shell.scroll(s);
    }
}
