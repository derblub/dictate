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

//! The window of the panels of the overlay (text actions, diagnosis, command palette) as a floating GTK window: `app_id`
//! `dictate-panel` (window rule in `niri/dictate-binds.kdl`: floating, focused), no decoration. Phase 1, block 9c of
//! `PLAN-phase-1-core-split.md` moved the shared shell here from `dictate-ui` (`bin/dictate-ui/panel.rs`), so that the
//! tools can show the same panel later. It is a crate of its own and not a feature of `dictate-gtk-kit`: with resolver 2
//! a feature that `dictate-ui` turns on would hold for the whole workspace build, and `dictate-settings` and
//! `dictate-egui-kit` link the kit and deny `gtk4*` in that build too (decision of 19.12.2026, plan block 9). Only
//! `dictate-ui` links this crate; it links no compositor client and no protocol crate: the program passes the niri calls
//! of the height fit in as a [`WindowSizer`] and its message type as `M` (`M: From<UiEv>`, one channel for everything).
//!
//! What a panel draws stays with its program: the text actions, the diagnosis (with its field "What is wrong?") and the
//! command palette (with its input line) live in `dictate-ui`; their entries join the shell through [`Shell::add_entry`].
//!
//! Gezeichnet wird nur; jede Eingabe (Tasten, Klick, Hover, Fokusverlust, Schließen über niri) geht als [`UiEv`] über
//! den Kanal an den Hauptthread, nie direkt in einen Automaten (keine Wiedereintritte, wenn GTK beim Neuaufbau Signale
//! schickt).
//!
//! Bedienelemente sind keine GTK-Knöpfe, sondern nicht fokussierbare Flächen: alle Tasten gehen an den Automaten
//! (Totzeit, `stale`-Tasten), Maus und Tastatur teilen eine Hervorhebung, ein Klick löst beim Loslassen auf demselben
//! Element aus. Kein Text ist auswählbar (eine eigene Auswahl übernähme PRIMARY); einzige Ausnahme sind die Eingabefelder
//! der Programme ([`Shell::add_entry`]).
//!
//! Größe (Entscheidung 13): Breite je [`Source`], Höhe passend zum Inhalt bis [`MAX_HEIGHT`] (darüber scrollt der
//! Inhalt), gesetzt über niri-IPC (`SetWindowHeight` nur auf das eigene Fenster, [`WindowSizer::own_window`]), damit
//! niris Resize-Shader wirkt. Während des Streamings wächst das Panel nur (kein Springen), beim Zustandswechsel passt es
//! sich an. Ragt es danach unten aus dem Ausgang, schiebt der Resizer es um den Überstand hoch
//! ([`dictate_gtk_kit::panel::shift_into_view`]). Farben aus der Noctalia-Palette (`dictate_gtk_kit::palette`), Schrift
//! aus GTK, Ecken 12.
//!
//! Gemeinsame Hülle (PLAN-wayland.md 6e Punkt 3, Entscheidung Daniel 21.11.: dasselbe Fenster `dictate-panel`, ein
//! Panel zur Zeit): Kopf mit ✕, Zeilen und Knöpfe als [`clickable`] Flächen, Hervorhebung ohne Neuaufbau
//! ([`Shell::highlight_active`]), Lage-Log für Klicktests, Höhe über niri.
//!
//! Text der Markierung und der Antwort nie loggen.

use dictate_gtk_kit::markdown::Look;
use dictate_gtk_kit::palette::{Palette, RADIUS, RADIUS_CHIP, RADIUS_CONTROL};
pub use dictate_gtk_kit::panel::Placement;
use dictate_gtk_kit::panel::{shift_into_view, Item, ItemKind, Mods, Scroll};
use dictate_guard::SecretText;
use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

/// `app_id` des Panels (Fensterregel)
pub const APP_ID: &str = "dictate-panel";
/// Breite (wie `default-column-width` der Fensterregel)
const WIDTH: i32 = 720;
/// Breite der Diagnose: der Bericht steht in Mono mit Zeilennummern (unter Awesome ebenfalls 800; Entscheidung Daniel,
/// 21.11.)
const WIDTH_DIAGNOSE: i32 = 800;
/// Pango setzt beim Umbruch mitten im Wort sonst Trennstriche, die nicht im Text stehen: Bericht und Befehle zeigen genau,
/// was gesendet wird bzw. dasteht
pub const NO_HYPHENS: &str = "insert_hyphens=\"false\"";
/// Höchste Höhe des Panels in logischen Pixeln (darüber scrollt der Inhalt); höchstens 85 % des Bildschirms
const MAX_HEIGHT: i32 = 760;
/// Niedrigste Höhe
const MIN_HEIGHT: i32 = 160;
/// Abstand zweier Größenänderungen beim Streaming
const RESIZE_EVERY: Duration = Duration::from_millis(150);

/// Wer das Panel gerade zeigt
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Actions,
    Diagnose,
    Palette,
}

impl Source {
    fn window_title(self) -> &'static str {
        match self {
            Source::Actions => "dictate: text actions",
            Source::Diagnose => "dictate: diagnose",
            Source::Palette => "dictate: command palette",
        }
    }

    /// Breite, gesetzt vor jedem Zeigen (`set_default_size`; niri übernimmt sie für das schwebende Fenster auch gegen
    /// `default-column-width` der Fensterregel, im verschachtelten niri belegt: 800 → 720 → 800 am selben Fenster). Die
    /// Fensterregel in `niri/dictate-binds.kdl` (720) gilt damit nur noch als Rückfall
    pub fn width(self) -> i32 {
        match self {
            Source::Actions => WIDTH,
            Source::Diagnose => WIDTH_DIAGNOSE,
            Source::Palette => WIDTH,
        }
    }
}

/// Eingaben des Panels an den Hauptthread
#[derive(Debug, Clone)]
pub enum UiEv {
    Key {
        name: String,
        mods: Mods,
        down: bool,
    },
    Activate(String),
    Hover(Option<String>),
    /// Panel hat den Fokus verloren (anderes Fenster gewählt)
    FocusLost,
    /// Schließen über niri (Mod+Q)
    CloseRequest,
    /// Sekundentakt während der Arbeit
    Tick,
    /// Diagnose: Inhalt des Eingabefelds geändert (nur echte Eingabe mit Fokus; `Debug` zeigt nur die Länge); kommt
    /// vom Feld der Diagnose in `dictate-ui`
    FieldText(SecretText),
    /// Diagnose: das Eingabefeld hat den Fokus bekommen (Klick hinein)
    FieldFocus,
    /// Palette: die Eingabezeile hat sich geändert (ohne Text: der Hauptthread liest ihn beim Verarbeiten, sonst überholte
    /// ein Tippereignis im Kanal ein programmatisches Setzen aus Verlauf oder Stimme)
    PalChanged,
    /// Palette, Abgang: niri hat den durchsichtigen Frame der Öffnung `gen` (`PanelUi::vanish` in `dictate-ui`, Entscheidung 17)
    Vanished(u64),
}

/// An entry of the program in the panel (the diagnosis field, the palette's input line): while the user types in it,
/// it keeps every key except those `to_automaton` names; `keeps_releases`: the releases of the keys it keeps do not go
/// to the automaton either
struct Route {
    entry: glib::WeakRef<gtk::Entry>,
    to_automaton: fn(&str, gdk::ModifierType) -> bool,
    keeps_releases: bool,
}

impl Route {
    /// Does this entry keep the key `name`?
    fn keeps(&self, name: &str, state: gdk::ModifierType) -> bool {
        self.entry.upgrade().is_some_and(|e| typing_in(&e)) && !(self.to_automaton)(name, state)
    }
}

/// Liegt der Fokus im Eingabefeld (der `gtk::Entry` selbst hat ihn nie, sondern sein inneres `GtkText`)?
pub fn field_has_focus(e: &gtk::Entry) -> bool {
    e.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN)
}

/// Tippt der User gerade in diesem Feld? Nur ein gezeigtes Feld zählt: GTK ließ den Fokus nach dem Verbergen an der
/// Eingabezeile der Palette hängen (`FOCUS_WITHIN` blieb), und die Weiche gab danach Buchstaben der Textaktionen an die
/// unsichtbare Zeile statt an den Automaten (`tests/wayland/palette.sh`, P11)
fn typing_in(e: &gtk::Entry) -> bool {
    e.is_mapped() && field_has_focus(e)
}

/// Befehle an den Thread, der die Höhe über niri setzt (niri kann bis 1,5 s brauchen)
enum ResizeCmd {
    /// Neues Fenster (nach dem Zeigen): ID neu suchen
    Mapped,
    Height(i32),
}

/// Messages of the program to its main thread: `M::from(UiEv)` wraps the panel's input
pub trait PanelMsg: From<UiEv> + 'static {}
impl<M: From<UiEv> + 'static> PanelMsg for M {}

/// The niri calls of the height fit (Entscheidung 13), passed in by the program: only on its own window (`app_id`
/// **and** its own PID), never without an ID. The thread of the resizer calls them.
pub trait WindowSizer: Send + 'static {
    /// niri ID of the own window with `app_id`; `None`: none (not mapped yet)
    fn own_window(&self, app_id: &str) -> Result<Option<u64>, String>;
    /// Set the height (logical pixels) of the window `id`
    fn set_window_height(&self, id: u64, height: i32) -> Result<(), String>;
    /// Placement of the own window `id`; `None`: gone, not floating or output unknown
    fn placement(&self, id: u64, app_id: &str) -> Result<Option<Placement>, String>;
    /// Move the floating window `id` by `dy` logical pixels vertically
    fn move_window_by(&self, id: u64, dy: f64) -> Result<(), String>;
}

/// The shared shell of the panel window; the program keeps the parts of its panels next to it. Every method that
/// changes the state of the shell takes `&mut self`: a program that wraps the shell with resets of its own (`PanelUi` in
/// `dictate-ui`) keeps it in a private field and hands out only `&Shell`, so no caller reaches `show`, `hide`, `begin` or
/// `update_palette` past those resets. Through `&Shell` only reads remain ([`Self::lock_off`], [`Self::look`],
/// [`Self::shown`], [`Self::secs`]) and the widgets the views draw into.
pub struct Shell<M: PanelMsg> {
    pub window: gtk::Window,
    title: gtk::Label,
    close_btn: gtk::Box,
    /// Kopf, Felder der Programme, Scrollbereich, Fuß
    outer: gtk::Box,
    pub scroller: gtk::ScrolledWindow,
    pub body: gtk::Box,
    pub footer: gtk::Box,
    /// Eingabefelder der Programme ([`Shell::add_entry`]), in der Reihenfolge ihres Eintrags
    routes: Rc<RefCell<Vec<Route>>>,
    secs: Option<gtk::Label>,
    /// Sperr-Erkennung aus: Zeile im Panel (Markierung und Antwort werden beim Sperren nicht gelöscht)
    lock_off: bool,
    secs_timer: Option<glib::SourceId>,
    items: HashMap<String, gtk::Widget>,
    css: gtk::CssProvider,
    pub palette: Palette,
    pub tx: async_channel::Sender<M>,
    resize: std::sync::mpsc::Sender<ResizeCmd>,
    /// Zuletzt verlangte Höhe und Zeitpunkt (Streaming: höchstens alle [`RESIZE_EVERY`])
    height: Option<i32>,
    resized_at: Option<Instant>,
    /// Eine Größenanpassung ist für nach der Pause vorgemerkt (der Zeitgeber meldet sich mit `Tick`; nie entfernt, er
    /// läuft einmal ab)
    resize_later: Rc<std::cell::Cell<bool>>,
    /// Quelle und Ansicht des letzten Neuaufbaus (`None`: verborgen); ein Wechsel stellt Scroll und Höhe neu
    shown: Option<(Source, String)>,
}

pub fn clickable<M: PanelMsg>(w: &impl IsA<gtk::Widget>, id: &str, tx: &async_channel::Sender<M>) {
    let w = w.as_ref();
    let click = gtk::GestureClick::new();
    click.set_button(1);
    let (tx2, id2, ww) = (tx.clone(), id.to_string(), w.downgrade());
    click.connect_released(move |_, _, x, y| {
        // nur wenn Druck und Loslassen auf demselben Element liegen
        let inside = ww.upgrade().is_some_and(|w| x >= 0.0 && y >= 0.0 && x <= f64::from(w.width()) && y <= f64::from(w.height()));
        if inside {
            let _ = tx2.send_blocking(M::from(UiEv::Activate(id2.clone())));
        }
    });
    w.add_controller(click);
    let motion = gtk::EventControllerMotion::new();
    let (tx3, id3) = (tx.clone(), id.to_string());
    motion.connect_enter(move |_, _, _| {
        let _ = tx3.send_blocking(M::from(UiEv::Hover(Some(id3.clone()))));
    });
    w.add_controller(motion);
    w.set_cursor_from_name(Some("pointer"));
}

pub fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    l.set_wrap(true);
    l.set_wrap_mode(pango::WrapMode::WordChar);
    l.set_selectable(false);
    for c in classes {
        l.add_css_class(c);
    }
    l
}

pub fn markup(m: &str, classes: &[&str]) -> gtk::Label {
    let l = label("", classes);
    l.set_markup(m);
    l
}

pub fn clear(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

pub fn hbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}

pub fn vbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

pub fn chip(key: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(key));
    l.add_css_class("dp-chip");
    l.set_valign(gtk::Align::Center);
    l
}

impl<M: PanelMsg> Shell<M> {
    pub fn new(tx: async_channel::Sender<M>, palette: Palette, sizer: impl WindowSizer) -> Shell<M> {
        let window = gtk::Window::new();
        window.set_title(Some("dictate: text actions"));
        window.set_decorated(false);
        window.set_default_size(WIDTH, -1);
        window.add_css_class("dictate-panel");
        let outer = vbox(0);
        let header = hbox(8);
        header.add_css_class("dp-header");
        let title = label("Text actions", &["dp-title"]);
        title.set_hexpand(true);
        title.set_valign(gtk::Align::Center);
        let close_btn = hbox(0);
        close_btn.add_css_class("dp-close");
        close_btn.set_halign(gtk::Align::End);
        close_btn.set_valign(gtk::Align::Center);
        let x = gtk::Label::new(Some("✕"));
        x.set_halign(gtk::Align::Center);
        x.set_valign(gtk::Align::Center);
        x.set_size_request(32, 32);
        close_btn.append(&x);
        clickable(&close_btn, "close", &tx);
        header.append(&title);
        header.append(&close_btn);
        let body = vbox(0);
        body.add_css_class("dp-body");
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&body));
        let footer = hbox(8);
        footer.add_css_class("dp-footer");
        outer.append(&header);
        outer.append(&scroller);
        outer.append(&footer);
        window.set_child(Some(&outer));

        // Tasten im Capture: vor jedem Kind, alle gehen an den Automaten. Ausnahme: liegt der Fokus in einem Eingabefeld
        // des Programms ([`Shell::add_entry`]), bekommt das Feld alle Tasten außer seinen `to_automaton`, und der
        // Automat sieht sie nicht (ein „c“ im Feld der Diagnose löste sonst Copy aus). Das Loslassen geht an den
        // Automaten, außer bei einem Feld mit `keeps_releases` (das der Diagnose; für die Palette speist es nur die
        // Totzeit, `Gate::release`). Entschieden wird hier synchron am Fokus, nicht am Zustand des Automaten.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let routes: Rc<RefCell<Vec<Route>>> = Rc::default();
        let (t2, r2) = (tx.clone(), routes.clone());
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(name) = key.name() else { return glib::Propagation::Stop };
            if r2.borrow().iter().any(|r| r.keeps(&name, state)) {
                return glib::Propagation::Proceed;
            }
            let _ = t2.send_blocking(M::from(UiEv::Key { name: name.to_string(), mods: mods(state), down: true }));
            glib::Propagation::Stop
        });
        let (t3, r3) = (tx.clone(), routes.clone());
        keys.connect_key_released(move |_, key, _, state| {
            let Some(name) = key.name() else { return };
            if r3.borrow().iter().any(|r| r.keeps_releases && r.keeps(&name, state)) {
                return;
            }
            let _ = t3.send_blocking(M::from(UiEv::Key { name: name.to_string(), mods: mods(state), down: false }));
        });
        window.add_controller(keys);
        let t4 = tx.clone();
        window.connect_is_active_notify(move |w| {
            if !w.is_active() && w.is_visible() {
                let _ = t4.send_blocking(M::from(UiEv::FocusLost));
            }
        });
        let t5 = tx.clone();
        window.connect_close_request(move |_| {
            let _ = t5.send_blocking(M::from(UiEv::CloseRequest));
            glib::Propagation::Stop
        });

        let css = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(&WidgetExt::display(&window), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
        let (rtx, rrx) = std::sync::mpsc::channel::<ResizeCmd>();
        std::thread::Builder::new().name("panel-size".into()).spawn(move || resizer(rrx, sizer)).expect("thread");
        let ui = Shell {
            window,
            title,
            close_btn,
            outer,
            scroller,
            body,
            footer,
            routes,
            secs: None,
            lock_off: false,
            secs_timer: None,
            items: HashMap::new(),
            css,
            palette: palette.clone(),
            tx,
            resize: rtx,
            height: None,
            resized_at: None,
            resize_later: Rc::new(std::cell::Cell::new(false)),
            shown: None,
        };
        ui.set_palette(palette);
        ui
    }

    /// Zustand der Sperr-Erkennung (vor jedem Neuaufbau gesetzt); `true`: neu aufbauen nötig
    pub fn set_lock_off(&mut self, off: bool) -> bool {
        std::mem::replace(&mut self.lock_off, off) != off
    }

    pub fn lock_off(&self) -> bool {
        self.lock_off
    }

    /// Quelle und Ansicht des letzten Neuaufbaus (`None`: verborgen)
    pub fn shown(&self) -> Option<&(Source, String)> {
        self.shown.as_ref()
    }

    /// Sekunden im Kopf (Arbeit), falls die Ansicht sie zeigt
    pub fn secs(&self) -> Option<&gtk::Label> {
        self.secs.as_ref()
    }

    /// Die Sekunden-Anzeige der aktuellen Ansicht (der Sekundentakt schreibt hinein)
    pub fn set_secs(&mut self, l: gtk::Label) {
        self.secs = Some(l);
    }

    /// Eine Bedienfläche der aktuellen Ansicht (Hervorhebung, Lage-Log)
    pub fn insert_item(&mut self, id: String, w: gtk::Widget) {
        self.items.insert(id, w);
    }

    fn set_palette(&self, p: Palette) {
        self.css.load_from_string(&css(&p));
    }

    pub fn update_palette(&mut self, p: Palette) {
        self.palette = p.clone();
        self.set_palette(p);
    }

    pub fn look(&self) -> Look {
        let p = &self.palette;
        Look { tail: p.on_surface_variant.hex(), code_bg: p.outline_variant.hex(), mono: "monospace".into(), error: p.error.hex(), accent: p.primary.hex() }
    }

    /// Zeigen; Felder, die nur eine Quelle hat, setzt das Programm vorher sichtbar (sonst misst niri die erste Höhe
    /// ohne sie)
    pub fn show(&mut self, source: Source) {
        self.window.set_title(Some(source.window_title()));
        self.window.set_default_size(source.width(), -1);
        self.height = None;
        self.window.present();
        let _ = self.resize.send(ResizeCmd::Mapped);
        info!("panel shown");
    }

    /// Verbergen und leeren; die Teile der Programme leeren diese selbst
    pub fn hide(&mut self) {
        self.stop_secs();
        // Fokus abgeben: GTK behielte ihn sonst an einem Feld, das das nächste Panel verbirgt (siehe `typing_in`)
        gtk::prelude::GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
        self.window.set_visible(false);
        clear(&self.body);
        clear(&self.footer);
        self.items.clear();
        self.shown = None;
        debug!("panel hidden");
    }

    /// Ein Eingabefeld des Programms (`slot`: seine Box mit `entry`) zwischen Kopf und Scrollbereich, außerhalb jedes
    /// Neuaufbaus (behält Fokus und Cursor); Reihenfolge wie die Aufrufe. Während der User darin tippt, bekommt es
    /// alle Tasten außer denen, die `to_automaton` nennt ([`Route`])
    pub fn add_entry(&mut self, slot: &impl IsA<gtk::Widget>, entry: &gtk::Entry, to_automaton: fn(&str, gdk::ModifierType) -> bool, keeps_releases: bool) {
        self.outer.insert_child_after(slot, self.scroller.prev_sibling().as_ref());
        self.routes.borrow_mut().push(Route { entry: entry.downgrade(), to_automaton, keeps_releases });
    }

    /// Sekundentakt (`UiEv::Tick`) starten, falls er nicht läuft
    pub fn start_secs(&mut self) {
        if self.secs_timer.is_none() {
            let tx = self.tx.clone();
            self.secs_timer = Some(glib::timeout_add_local(Duration::from_secs(1), move || {
                let _ = tx.send_blocking(M::from(UiEv::Tick));
                glib::ControlFlow::Continue
            }));
        }
    }

    pub fn stop_secs(&mut self) {
        if let Some(id) = self.secs_timer.take() {
            id.remove();
        }
        self.secs = None;
    }

    /// Neuaufbau beginnen: Inhalt, Knöpfe und Bedienflächen leeren (✕ bleibt). `true`: Quelle oder Ansicht hat
    /// gewechselt
    pub fn begin(&mut self, source: Source, view: String) -> bool {
        self.begin_keeping(source, view, None)
    }

    /// Wie [`Self::begin`], aber `keep` (ein Kind des Inhalts) bleibt stehen, samt seiner gemessenen Größe (Bericht der
    /// Diagnose bei ↑/↓)
    pub fn begin_keeping(&mut self, source: Source, view: String, keep: Option<&gtk::Widget>) -> bool {
        let key = Some((source, view));
        let changed = self.shown != key;
        self.shown = key;
        match keep {
            Some(k) => {
                let mut c = self.body.first_child();
                while let Some(w) = c {
                    c = w.next_sibling();
                    if &w != k {
                        self.body.remove(&w);
                    }
                }
            }
            None => clear(&self.body),
        }
        clear(&self.footer);
        self.items.clear();
        self.items.insert("close".into(), self.close_btn.clone().upcast());
        changed
    }

    /// Neuaufbau abschließen: Hervorhebung, beim Wechsel nach oben, Höhe (`shrink`: auch kleiner), Lage-Log
    pub fn finish(&mut self, active: Option<&str>, changed: bool, shrink: bool) {
        self.highlight_active(active);
        if changed {
            self.scroller.vadjustment().set_value(0.0);
        }
        self.fit(shrink);
        self.log_layout();
    }

    pub fn set_title(&mut self, t: &str) {
        self.title.set_text(&t.to_uppercase());
    }

    /// Nur mit Debug-Log (Prüfschritt `wayland`): Lage der Bedienflächen im Fenster nach dem übernächsten Bild, damit
    /// der Test mit der Maus genau trifft. Nur Kennungen und Zahlen, nie Inhalt.
    pub(crate) fn log_layout(&self) {
        if !tracing::enabled!(tracing::Level::DEBUG) {
            return;
        }
        let items: Vec<(String, glib::WeakRef<gtk::Widget>)> = self.items.iter().map(|(id, w)| (id.clone(), w.downgrade())).collect();
        let win = self.window.downgrade();
        let frames = std::cell::Cell::new(0u32);
        self.window.add_tick_callback(move |_, _| {
            frames.set(frames.get() + 1);
            if frames.get() < 2 {
                return glib::ControlFlow::Continue;
            }
            if let Some(win) = win.upgrade() {
                for (id, w) in &items {
                    if let Some(b) = w.upgrade().and_then(|w| w.compute_bounds(&win)) {
                        debug!("panel: layout {id} {:.0} {:.0} {:.0} {:.0}", b.x(), b.y(), b.width(), b.height());
                    }
                }
            }
            glib::ControlFlow::Break
        });
    }

    pub fn button(&mut self, it: &Item) -> gtk::Box {
        let b = hbox(8);
        b.add_css_class("dp-btn");
        b.add_css_class(match it.kind {
            ItemKind::Primary => "primary",
            ItemKind::Secondary => "secondary",
            ItemKind::Ghost | ItemKind::Row => "ghost",
        });
        let l = gtk::Label::new(Some(&it.label));
        b.append(&l);
        if let Some(k) = &it.key {
            b.append(&chip(k));
        }
        if it.enabled {
            clickable(&b, &it.id, &self.tx);
        } else {
            b.add_css_class("disabled");
        }
        self.items.insert(it.id.clone(), b.clone().upcast());
        b
    }

    /// Hervorhebung ohne Neuaufbau (alle Quellen): genau die Fläche `active` trägt `active`
    pub fn highlight_active(&mut self, active: Option<&str>) {
        for (id, w) in &self.items {
            if Some(id.as_str()) == active {
                w.add_css_class("active");
            } else {
                w.remove_css_class("active");
            }
        }
    }

    pub fn scroll(&mut self, s: Scroll) {
        let a = self.scroller.vadjustment();
        let line = 24.0;
        let page = (a.page_size() - line).max(line);
        let v = match s {
            Scroll::LineUp => a.value() - line,
            Scroll::LineDown => a.value() + line,
            Scroll::PageUp => a.value() - page,
            Scroll::PageDown => a.value() + page,
            Scroll::Top => 0.0,
            Scroll::Bottom => a.upper(),
        };
        a.set_value(v.clamp(0.0, (a.upper() - a.page_size()).max(0.0)));
    }

    /// Höhe passend zum Inhalt über niri (Entscheidung 13). `shrink`: auch kleiner werden (Zustandswechsel außer zur
    /// Arbeit); sonst nur wachsen, beim Streaming höchstens alle [`RESIZE_EVERY`]
    pub fn fit(&mut self, shrink: bool) {
        if !self.window.is_visible() {
            return;
        }
        if !shrink {
            if let Some(t) = self.resized_at.filter(|t| t.elapsed() < RESIZE_EVERY) {
                // Streaming: gesammelt nach Ablauf der Pause
                if !self.resize_later.replace(true) {
                    let (tx, pending) = (self.tx.clone(), self.resize_later.clone());
                    glib::timeout_add_local_once(RESIZE_EVERY.saturating_sub(t.elapsed()), move || {
                        pending.set(false);
                        let _ = tx.send_blocking(M::from(UiEv::Tick));
                    });
                }
                return;
            }
        }
        // Natürliche Höhe des ganzen Inhalts (der Scrollbereich gibt die seines Inhalts weiter)
        let outer = self.window.child().expect("child");
        let width = self.shown.as_ref().map_or(WIDTH, |(s, _)| s.width());
        let (_, natural, _, _) = outer.measure(gtk::Orientation::Vertical, width);
        let max = self.max_height();
        let mut want = natural.clamp(MIN_HEIGHT, max);
        if !shrink {
            want = want.max(self.height.unwrap_or(0));
        }
        if self.height == Some(want) {
            return;
        }
        debug!("panel: height {want} (content {natural}, max {max})");
        self.height = Some(want);
        self.resized_at = Some(Instant::now());
        let _ = self.resize.send(ResizeCmd::Height(want));
    }

    /// Spätere Größenanpassung (nach der Pause beim Streaming)
    pub fn fit_pending(&mut self) {
        if self.resize_later.get() {
            return;
        }
        if self.window.is_visible() && self.shown.is_some() {
            self.fit(false);
        }
    }

    fn max_height(&self) -> i32 {
        let monitor = self.window.surface().and_then(|s| WidgetExt::display(&self.window).monitor_at_surface(&s));
        match monitor {
            Some(m) => MAX_HEIGHT.min(m.geometry().height() * 85 / 100),
            None => MAX_HEIGHT,
        }
    }
}

fn mods(state: gdk::ModifierType) -> Mods {
    Mods {
        shift: state.contains(gdk::ModifierType::SHIFT_MASK),
        ctrl: state.contains(gdk::ModifierType::CONTROL_MASK),
        alt: state.contains(gdk::ModifierType::ALT_MASK),
        logo: state.intersects(gdk::ModifierType::SUPER_MASK | gdk::ModifierType::META_MASK | gdk::ModifierType::HYPER_MASK),
    }
}

/// Thread für die Höhe: sucht die eigene Fenster-ID und setzt die zuletzt verlangte Höhe (ältere verfallen)
fn resizer(rx: std::sync::mpsc::Receiver<ResizeCmd>, sizer: impl WindowSizer) {
    let mut id: Option<u64> = None;
    while let Ok(mut cmd) = rx.recv() {
        // nur der neueste Wunsch zählt
        let mut height: Option<i32>;
        loop {
            match cmd {
                ResizeCmd::Mapped => {
                    id = None;
                    height = None;
                }
                ResizeCmd::Height(h) => height = Some(h),
            }
            match rx.try_recv() {
                Ok(c) => cmd = c,
                Err(_) => break,
            }
        }
        let Some(h) = height else { continue };
        if id.is_none() {
            // das Fenster erscheint bei niri erst nach dem Mappen: kurz nachfragen
            for _ in 0..10 {
                match sizer.own_window(APP_ID) {
                    Ok(Some(w)) => {
                        id = Some(w);
                        break;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                    Err(e) => {
                        debug!("panel: niri: {e}");
                        break;
                    }
                }
            }
        }
        let Some(w) = id else {
            debug!("panel: own window not found, height {h} not set");
            continue;
        };
        if let Err(e) = sizer.set_window_height(w, h) {
            warn!("panel: cannot set the height: {e}");
            id = None;
            continue;
        }
        // Oberkante bleibt bei niri: ragt das Panel jetzt unten hinaus, um den Überstand hochschieben (Befund Block C)
        match sizer.placement(w, APP_ID) {
            Ok(Some(p)) => {
                if let Some(dy) = shift_into_view(&p, h) {
                    debug!("panel: move up {:.0} (top {:.0}, height {h}, output {:.0})", -dy, p.top, p.output_height);
                    if let Err(e) = sizer.move_window_by(w, dy) {
                        warn!("panel: cannot move the window: {e}");
                    }
                }
            }
            Ok(None) => debug!("panel: placement unknown, not moved"),
            Err(e) => debug!("panel: niri: {e}"),
        }
    }
}

/// Jede Klassenregel steht unter `window.dictate-panel`: sonst gewinnt `window.dictate-panel label { color: inherit }`
/// (spezifischer) und Farben wie `.dp-error`, `.dp-soft`, `.dp-meta` wirkten auf Labels nie (Fund im Rauchtest W4)
fn css(p: &Palette) -> String {
    let fg = p.on_surface.hex();
    let soft = p.on_surface_variant.hex();
    let bg = p.surface.hex();
    let line = p.outline_variant.hex();
    let acc = p.primary.hex();
    // Text und Rahmen auf gefüllten Akzentflächen (Hauptknopf, angekreuztes Kästchen): `on_primary` wie bei Material 3
    // und im Einstellungsfenster (Entscheidung 22), nicht `surface`
    let on_acc = p.on_primary.hex();
    let err = p.error.hex();
    let acc16 = p.primary.css(0.16);
    let line35 = p.outline_variant.css(0.45);
    // Ecken nach Lesart L42 aus derselben Quelle wie Overlay und Einstellungsfenster
    let (r, r8, r4) = (RADIUS, RADIUS_CONTROL, RADIUS_CHIP);
    format!(
        "window.dictate-panel {{ background-color: {bg}; color: {fg}; border-radius: {r}px; border: 1px solid {line}; }}
window.dictate-panel label {{ color: inherit; }}
window.dictate-panel .dp-header {{ padding: 16px 16px 8px 24px; }}
window.dictate-panel .dp-title {{ color: {soft}; font-weight: 600; letter-spacing: 1px; font-size: 0.85em; }}
window.dictate-panel .dp-close {{ min-width: 32px; min-height: 32px; border-radius: {r8}px; color: {soft}; }}
window.dictate-panel .dp-close:hover, window.dictate-panel .dp-close.active {{ background-color: {acc16}; color: {fg}; }}
window.dictate-panel .dp-body {{ padding: 4px 24px 16px 24px; }}
window.dictate-panel .dp-footer {{ padding: 8px 24px 20px 24px; }}
window.dictate-panel .dp-soft {{ color: {soft}; }}
window.dictate-panel .dp-meta {{ color: {soft}; font-size: 0.85em; }}
window.dictate-panel .dp-strong {{ font-weight: 600; font-size: 1.1em; }}
window.dictate-panel .dp-error {{ color: {err}; }}
window.dictate-panel .dp-preview {{ background-color: {line35}; border-radius: {r8}px; padding: 16px; }}
window.dictate-panel .dp-group {{ color: {soft}; font-size: 0.8em; font-weight: 600; letter-spacing: 1px; margin-top: 20px; margin-bottom: 6px; }}
window.dictate-panel .dp-group-accent {{ color: {acc}; font-size: 0.8em; font-weight: 600; letter-spacing: 1px; }}
window.dictate-panel .dp-row {{ min-height: 40px; padding: 0 12px; margin: 0 -12px; border-radius: {r8}px; }}
window.dictate-panel .dp-row.active {{ background-color: {acc16}; }}
window.dictate-panel .dp-row.disabled {{ opacity: 0.5; }}
window.dictate-panel .dp-chip {{ font-family: monospace; font-size: 0.85em; border: 1px solid {line}; border-radius: {r4}px; padding: 0 6px; min-width: 12px; }}
window.dictate-panel .dp-btn {{ padding: 6px 14px; border-radius: {r8}px; }}
window.dictate-panel .dp-btn.primary {{ background-color: {acc}; color: {on_acc}; }}
window.dictate-panel .dp-btn.primary .dp-chip {{ border-color: {on_acc}; }}
window.dictate-panel .dp-btn.secondary {{ border: 1px solid {line}; }}
window.dictate-panel .dp-btn.active {{ outline: 2px solid {acc}; outline-offset: 2px; }}
window.dictate-panel .dp-btn:hover {{ background-color: {acc16}; }}
window.dictate-panel .dp-btn.primary:hover {{ background-color: {acc}; }}
window.dictate-panel .dp-btn.disabled {{ opacity: 0.5; }}
window.dictate-panel .dp-secret {{ border: 1px solid {err}; border-radius: {r8}px; padding: 16px; }}
window.dictate-panel .dp-doc {{ line-height: 1.4; }}
window.dictate-panel .dp-heading {{ font-weight: 600; font-size: 1.1em; }}
window.dictate-panel .dp-quote {{ border-left: 3px solid {line}; padding-left: 12px; color: {soft}; }}
window.dictate-panel .dp-marker {{ color: {soft}; min-width: 16px; }}
window.dictate-panel .dp-code {{ background-color: {line35}; border-radius: {r8}px; padding: 12px 16px; }}
window.dictate-panel .dp-mono {{ font-family: monospace; }}
window.dictate-panel .dp-copy {{ color: {soft}; font-size: 0.85em; padding: 0 6px; border-radius: {r4}px; }}
window.dictate-panel .dp-copy:hover, window.dictate-panel .dp-copy.active {{ background-color: {acc16}; color: {fg}; }}
window.dictate-panel .dp-field-box {{ padding: 4px 24px 12px 24px; }}
window.dictate-panel .dp-group-plain {{ color: {soft}; font-size: 0.8em; font-weight: 600; letter-spacing: 1px; }}
window.dictate-panel entry.dp-field {{ min-height: 36px; border-radius: {r8}px; border: 1px solid {line}; background-color: {line35}; color: {fg}; padding: 0 10px; box-shadow: none; outline: none; }}
window.dictate-panel entry.dp-field:focus-within, window.dictate-panel entry.dp-field.active {{ border-color: {acc}; }}
window.dictate-panel entry.dp-field:disabled {{ opacity: 0.5; }}
window.dictate-panel .dp-box {{ min-width: 14px; min-height: 14px; border: 2px solid {soft}; border-radius: {r4}px; font-size: 0.75em; font-weight: 700; }}
window.dictate-panel .dp-box.on {{ background-color: {acc}; border-color: {acc}; color: {on_acc}; }}
window.dictate-panel .dp-dot {{ min-width: 6px; min-height: 6px; border-radius: 3px; background-color: {line}; }}
window.dictate-panel .dp-dot.run {{ background-color: {acc}; }}
window.dictate-panel .dp-dot.ok {{ background-color: {soft}; }}
window.dictate-panel .dp-dot.bad {{ background-color: {err}; }}
window.dictate-panel .dp-report {{ font-family: monospace; font-size: 0.85em; }}
window.dictate-panel .dp-sec {{ padding: 4px 4px 4px 8px; border-radius: 0 6px 6px 0; border-left: 3px solid transparent; margin-top: 12px; }}
window.dictate-panel .dp-sec.active {{ background-color: {line35}; }}
window.dictate-panel .dp-sec.bar, window.dictate-panel .dp-sec-body.bar {{ border-left-color: {acc}; }}
window.dictate-panel .dp-sec:hover {{ background-color: {acc16}; }}
window.dictate-panel .dp-sec-body {{ margin-left: 24px; padding-left: 8px; border-left: 3px solid transparent; margin-top: 4px; }}
window.dictate-panel .dp-ev {{ font-family: monospace; font-size: 0.85em; padding: 3px 8px; margin-left: 24px; margin-top: 4px; border-radius: 0 6px 6px 0; border-left: 3px solid transparent; color: {soft}; }}
window.dictate-panel .dp-ev.active {{ background-color: {line35}; border-left-color: {acc}; color: {fg}; }}
window.dictate-panel .dp-ev:hover {{ background-color: {acc16}; }}
"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use dictate_gtk_kit::palette::{Rgb, FALLBACK};

    /// Entscheidung 22: auf gefüllten Akzentflächen steht `on_primary`, nie `surface` (Palette mit unterscheidbaren
    /// Rollen, damit die Prüfung nicht an Tokyo Night hängt, wo beide fast gleich sind)
    #[test]
    fn text_on_the_accent_is_on_primary() {
        let p = Palette { on_primary: Rgb(1, 2, 3), surface: Rgb(4, 5, 6), primary: Rgb(7, 8, 9), ..FALLBACK };
        let c = css(&p);
        assert!(c.contains(".dp-btn.primary { background-color: #070809; color: #010203; }"), "{c}");
        assert!(c.contains(".dp-btn.primary .dp-chip { border-color: #010203; }"));
        assert!(c.contains(".dp-box.on { background-color: #070809; border-color: #070809; color: #010203; }"));
        for line in c.lines().filter(|l| l.contains("background-color: #070809")) {
            assert!(!line.contains("color: #040506;"), "surface als Text auf dem Akzent: {line}");
        }
    }
}
