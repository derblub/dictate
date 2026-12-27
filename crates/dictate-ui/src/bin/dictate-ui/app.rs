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

//! Hauptthread von `dictate-ui run`: GTK, Overlay, Haltelogik (`ui::hold`), Warteschlange der Textausgabe
//! (`ui::output::Queue`, ausgeführt im Ausgabe-Thread `output`) und die Nachrichten der Threads aus `link`. Abfrage
//! des Tastenzustands im Takt `hold::POLL` nur, solange gehalten wird; die Geräte werden dafür bei jedem Halten neu
//! geöffnet und danach geschlossen.
//!
//! The windows of the text actions, the command palette and the diagnosis are programs of their own; the overlay launches
//! them, admits their session on `ui.sock` and keeps one open at a time.
//!
//! Mod+E bei offener Palette nimmt für ihre Eingabezeile auf (`ui::voice_owner`, L23): Zustand, Mitschrift, Pegel und
//! `final` dieser Sitzung gehen an den Automaten statt an Overlay und Ausgabe, ausgeführt wird nie.

use crate::diagnose::{self, Clearer};
use crate::launch::{self, Start, Ticket};
use crate::link::{self, Commander, CtlServer, Msg};
use crate::lock::Logind;
use crate::mpris::Mpris;
use crate::output::{Done, Output};
use crate::overlay::Overlay;
use crate::panel_link::{LinkMsg, Sessions};
use crate::protocol::{self, Event, State};
use crate::ui::boot_hint::{self, Asker, Next, Timing};
use crate::ui::ctl::{self, UiCmd};
use crate::ui::fake_keys::FileKeys;
use crate::ui::hold::{self, DaemonCmd, Hold, Out};
use crate::ui::keys::{Evdev, KeySource};
use crate::ui::last_text::LastText;
use crate::ui::output::{OutCfg, Queue};
use crate::ui::palette::{self, Palette, Source};
use crate::ui::panel_link::Handoff;
use crate::ui::panel_link::Kind;
use crate::ui::view::{self, NoticeKind};
use crate::ui::voice_owner::{Route, VoiceOwner};
use dictate_gtk_kit::programs::{settings_launch, Programs};
use dictate_guard::{wipe, SecretText};
use dictate_protocol::Source as TextSource;
use dictate_socket::panel::{Event as PanelEvent, Outcome, VoiceState};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

/// Dauer von Hinweisen (`notice_timeout` in init.lua)
const NOTICE: Duration = Duration::from_secs(3);
/// Hinweis im Overlay, solange kein Modell geladen ist (klickbar -> dictate-settings --page model)
const MODEL_HINT_TEXT: &str = "No speech model installed · Click or press Mod+E to download";
const MODEL_HINT_SHOW: Duration = Duration::from_secs(20);
/// A pasted text nobody has fetched yet (`clip.rs`): it may still arrive, and until then it is what a paste by hand inserts
const UNCONFIRMED: &str = "has not taken the text yet. It stays in the clipboard until it is pasted";
/// Hinweis, wenn das Halten nicht erkannt wurde und die Aufnahme als Schalter weiterläuft (`hold::Out::Latched`)
const LATCHED_TEXT: &str = "Key release not detected: press the dictate key again to stop";

struct Notice {
    text: String,
    kind: NoticeKind,
    timer: glib::SourceId,
}

/// Stehender anklickbarer Hinweis im Overlay, sobald es frei ist (Modell-Hinweis und Boot-Hinweis).
#[derive(Default)]
struct TimedHint {
    pending: bool,
    until: Option<glib::SourceId>,
    shown: bool,
}

impl TimedHint {
    fn end(&mut self) -> bool {
        let was = self.pending || self.until.is_some();
        self.pending = false;
        if let Some(t) = self.until.take() {
            // läuft noch (ein abgelaufener Zeitgeber hat `until` selbst geleert)
            t.remove();
        }
        was
    }
}

/// Erststart-Hinweis im Overlay (einmal je Start von `dictate-ui`, wenn Modell oder Silero-VAD fehlen oder CUDA
/// ohne Parakeet-Rückfall fehlt)
#[derive(Default)]
struct ModelHint {
    offered: bool,
    /// Optional daemon-supplied hint text (e.g. E6 no-CUDA message); `None` uses [`MODEL_HINT_TEXT`]
    text: Option<String>,
    hint: TimedHint,
}

/// Boot-Hinweis (`ui::boot_hint`): Fragen an den Daemon, ein wartendes „ja“, der stehende Hinweis
struct Boot {
    asker: Asker,
    hint: TimedHint,
}

impl Boot {
    /// Hinweis beenden (Diagnose geöffnet): auch ein wartendes „ja“ entfällt
    fn end(&mut self) -> bool {
        self.hint.end()
    }
}

struct App {
    hold: Hold,
    state: State,
    stable: String,
    tail: String,
    notice: Option<Notice>,
    overlay: Overlay,
    keys: Option<Box<dyn KeySource>>,
    /// Öffnet die Tastaturen; läuft im Hilfsthread, das Ergebnis kommt als `Msg::Keys`
    open_keys: Arc<dyn Fn() -> Box<dyn KeySource> + Send + Sync>,
    /// Nummer des laufenden Haltens (ein spät geöffnetes Gerät eines früheren wird sofort geschlossen)
    poll_gen: u64,
    /// Letzte Abfrage (für das Log: Zeitpunkt, zu dem E losgelassen gesehen wurde)
    last_e: Option<bool>,
    poll: Option<glib::SourceId>,
    tx: async_channel::Sender<Msg>,
    /// Gerade im Rückruf des Abfrage-Timers (der Timer endet dann über seinen Rückgabewert, nicht über `remove`)
    in_tick: bool,
    cmd: Commander,
    /// Nummer des letzten `start` (siehe `Msg::Failed`)
    start_seq: u64,
    /// Beobachtet `palette.json` (Noctalia schreibt sie bei jedem Wechsel von Schema oder Modus neu)
    _palette_watch: Option<gio::FileMonitor>,
    palette_reload: Option<glib::SourceId>,
    /// Warteschlange der Textausgabe (Hauptthread) und der Ausgabe-Thread
    queue: Queue,
    /// Letztes Diktat für `paste-last`: nur im Speicher, 30 Minuten (`ui::last_text`)
    last: LastText,
    /// Zeitgeber, der den Text zur Frist verwirft (ein abgelaufener wird nur vergessen, nie mit `remove` entfernt)
    last_timer: Option<glib::SourceId>,
    out: Option<Output>,
    out_cfg: OutCfg,
    ticket: Option<Ticket>,
    /// The panel that opens as soon as the panels of earlier overlays have ended
    opening: Option<Start>,
    /// The panel processes of this overlay that still run
    children: HashMap<u32, launch::Child>,
    /// Where the scopes of the panels are noted for the next overlay (`scopes.rs`)
    panels: PathBuf,
    /// Laufende Replace-Aufträge der Ausgabe: Nummer → Zeichen
    replaces: HashMap<u64, Replacing>,
    /// Sperr-Erkennung (logind); `None` nur ganz am Anfang
    logind: Option<Logind>,
    /// Medien pausieren, solange aufgenommen wird (`mpris.rs`, F2)
    media: Mpris,
    /// Deletes the report at `dictate-diagnose` when the session of its panel ends, on lock and at the start (`diagnose.rs`)
    clearer: Clearer,
    /// The open panel session is one of the diagnosis (as of the last [`apply_link`])
    diagnosing: bool,
    model_hint: ModelHint,
    boot: Boot,
    /// The search path of programs, for the settings window that a panel asks for (`open_settings`)
    programs: Programs,
    /// Übergabe aus der Palette an die Textaktionen bzw. die Diagnose: Absicht und Ziel-ID für `pal_chosen`, sobald das
    /// Panel Erfolg meldet (`Effect::Chosen`, Lesart L34); vergessen, sobald das Panel zu ist. Nie loggen
    act_origin: Option<Deferred>,
    /// Wem die laufende bzw. nächste Aufnahme gehört (Fenster oder Palette)
    voice: VoiceOwner,
    /// The daemon's control socket, resolved once at start
    sock: PathBuf,
    /// The panel session of a panel program on `ui.sock` (`panel_link.rs`, block 9c-2b)
    sessions: Sessions,
    /// `--fake-programs`: the folder with the fake programs of a test run, passed on to the palette's program when it is
    /// launched (block 10c-1)
    fake_programs: Option<PathBuf>,
}

type Shared = Rc<RefCell<App>>;

/// The `pal_chosen` that waits for the panel that took over from the palette: intent and target id (never logged; wiped when
/// it is dropped, review of 10c-1, N3). It goes straight to `dictate-palette` ([`crate::chosen`])
struct Deferred {
    intent: &'static str,
    target_id: SecretText,
}

pub fn run(fake_keys: Option<PathBuf>, boot_timing: Timing, programs: Programs, fake_programs: Option<PathBuf>) -> Result<(), String> {
    let start = Instant::now();
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return Err("WAYLAND_DISPLAY is not set: dictate-ui runs only in a Wayland session".into());
    }
    // Steuer-Socket zuerst: eine zweite Instanz endet hier, bevor sie GTK und das Display anfasst
    let (tx, rx) = async_channel::unbounded::<Msg>();
    let tx_quit = tx.clone();
    let tx_media = tx.clone();
    // both sockets only in $XDG_RUNTIME_DIR/dictate (or the override variables), never in a shared directory
    let sock = protocol::socket_path()?;
    let ctl = ctl::socket_path()?;
    let panels = crate::scopes::file_for(&ctl);
    let _ctl = CtlServer::bind(ctl, tx.clone())?;
    // the overlay has no window of its own, only a layer surface with a namespace of its own; the program name stays the
    // `app_id` of the panels, so that whatever GTK would ever open here is taken for one of them
    glib::set_prgname(Some(dictate_gtk_panel::APP_ID));
    gtk::init().map_err(|e| format!("cannot initialise GTK: {e}"))?;
    let overlay = Overlay::new(start)?;
    overlay.prepare();
    info!("GTK ready after {} ms", start.elapsed().as_millis());

    let events = link::spawn_listener(sock.clone(), tx.clone());
    let cmd = Commander::spawn(sock.clone(), tx.clone(), events);

    let open_keys: Arc<dyn Fn() -> Box<dyn KeySource> + Send + Sync> = match fake_keys {
        Some(p) => {
            info!("key state from {} (test mode)", p.display());
            Arc::new(move || Box::new(FileKeys::new(p.clone())))
        }
        None => Arc::new(|| {
            let t = Instant::now();
            let e = Evdev::open();
            info!("keys: {} keyboard(s) with E opened in {:.1} ms", e.len(), t.elapsed().as_secs_f64() * 1000.0);
            Box::new(e)
        }),
    };
    let out = Output::spawn(tx.clone(), open_keys.clone())?;
    let app: Shared = Rc::new(RefCell::new(App {
        hold: Hold::new(),
        state: State::Idle,
        stable: String::new(),
        tail: String::new(),
        notice: None,
        overlay,
        keys: None,
        open_keys,
        poll_gen: 0,
        last_e: None,
        tx,
        poll: None,
        in_tick: false,
        cmd,
        start_seq: 0,
        _palette_watch: None,
        palette_reload: None,
        queue: Queue::new(),
        last: LastText::default(),
        last_timer: None,
        out: Some(out),
        out_cfg: OutCfg::default(),
        ticket: None,
        opening: None,
        children: HashMap::new(),
        panels,
        fake_programs,
        sessions: Sessions::default(),
        replaces: HashMap::new(),
        logind: None,
        media: Mpris::new(tx_media),
        clearer: Clearer::new(diagnose::endpoint()),
        diagnosing: false,
        model_hint: ModelHint::default(),
        boot: Boot { asker: Asker::new(boot_timing), hint: TimedHint::default() },
        programs,
        act_origin: None,
        voice: VoiceOwner::new(),
        sock: sock.clone(),
    }));
    // Klick auf den stehenden Hinweis (nur solange er steht, sonst nimmt das Overlay keine Klicks an)
    {
        let tx = app.borrow().tx.clone();
        app.borrow().overlay.on_click(move || {
            let _ = tx.send_blocking(Msg::OverlayClick);
        });
    }
    if boot_timing != Timing::default() {
        info!("boot hint: test timing {boot_timing:?}");
    }
    // an overlay that died took its panel along (both run in one unit), and nobody cleared then: a report of before goes now
    app.borrow().clearer.clear();
    boot_ask_later(&app, boot_timing.first);
    watch_palette(&app);
    // Sperre: vor dem ersten Kürzel abonnieren (asynchron, blockiert nie)
    let logind = Logind::start(app.borrow().tx.clone());
    app.borrow_mut().logind = Some(logind);

    let main_loop = glib::MainLoop::new(None, false);
    // Signale in einem eigenen Thread (signal-hook), Ende über den Kanal: so endet der Hauptthread geordnet
    let mut signals = signal_hook::iterator::Signals::new([libc::SIGTERM, libc::SIGINT, libc::SIGHUP]).map_err(|e| format!("signals: {e}"))?;
    let quit = tx_quit;
    std::thread::Builder::new()
        .name("signals".into())
        .spawn(move || {
            if let Some(sig) = signals.forever().next() {
                info!("signal {sig}");
                let _ = quit.send_blocking(Msg::Quit);
            }
        })
        .map_err(|e| e.to_string())?;
    let a = app.clone();
    let ml = main_loop.clone();
    glib::spawn_future_local(async move {
        while let Ok(msg) = rx.recv().await {
            if matches!(msg, Msg::Quit) {
                break;
            }
            handle(&a, msg);
        }
        ml.quit();
    });
    main_loop.run();

    // Beenden: eine laufende Aufnahme abbrechen (sonst nähme der Daemon bis `max_listen_s` weiter auf)
    let recording = {
        let a = app.borrow();
        a.hold.polling() || a.hold.latched() || matches!(a.state, State::Loading | State::Listening)
    };
    if recording {
        info!("exiting during a recording: cancelling it");
        link::cancel_on_exit();
    }
    // Offene Diagnose: ebenso (Bericht und Antwort nicht liegen lassen)
    // the panel ends with this unit: its own clear may not go out any more
    app.borrow().clearer.at_exit(app.borrow().diagnosing);
    // Was wir pausiert haben, wieder abspielen (synchron und knapp; der Hauptthread läuft nicht mehr)
    app.borrow_mut().media.shutdown();
    // Ausgabe beenden: laufenden Auftrag abbrechen, Tasten loslassen, Eingabemethode zerstören
    if let Some(out) = app.borrow_mut().out.take() {
        out.shutdown();
    }
    info!("exiting");
    Ok(())
}

fn handle(this: &Shared, msg: Msg) {
    handle_msg(this, msg);
    // ein wartender oder stehender Hinweis zeigt sich, sobald das Overlay frei ist (Panel zu, Aufnahme vorbei,
    // entsperrt), und verschwindet, solange es das nicht ist
    let redraw = {
        let a = this.borrow();
        let free = overlay_free(&a);
        let show_model = free && a.model_hint.hint.until.is_some();
        let show_boot = !show_model && free && a.boot.hint.until.is_some();
        (free && (a.model_hint.hint.pending || a.boot.hint.pending)) || a.model_hint.hint.shown != show_model || a.boot.hint.shown != show_boot
    };
    if redraw {
        render(this);
    }
}

fn handle_msg(this: &Shared, msg: Msg) {
    match msg {
        Msg::Ctl(UiCmd::Actions) => {
            info!("shortcut actions");
            actions_key(this);
        }
        Msg::Ctl(UiCmd::Diagnose) => {
            info!("shortcut diagnose");
            diagnose_key(this);
        }
        Msg::Ctl(UiCmd::Palette) => {
            info!("shortcut palette");
            palette_key(this);
        }
        Msg::Ctl(UiCmd::PasteLast) => {
            info!("shortcut paste-last");
            paste_last(this);
        }
        Msg::BootHint(ans) => boot_answer(this, ans),
        Msg::ModelReady { ready, hint } => {
            let mut changed = false;
            {
                let mut a = this.borrow_mut();
                if ready {
                    a.model_hint.text = None;
                    changed = a.model_hint.hint.end();
                } else {
                    if a.model_hint.text != hint {
                        a.model_hint.text = hint;
                        if a.model_hint.hint.shown {
                            changed = true;
                        }
                    }
                    if !a.model_hint.offered {
                        a.model_hint.offered = true;
                        a.model_hint.hint.pending = true;
                        changed = true;
                    }
                }
            }
            if changed {
                render(this);
            }
        }
        Msg::OverlayClick => {
            enum ClickAction {
                Model,
                Boot,
                None,
            }
            let action = {
                let mut a = this.borrow_mut();
                if a.model_hint.hint.shown {
                    a.model_hint.hint.end();
                    ClickAction::Model
                } else if a.boot.hint.shown {
                    ClickAction::Boot
                } else {
                    ClickAction::None
                }
            };
            match action {
                ClickAction::Model => {
                    info!("model hint: clicked");
                    render(this);
                    let opened = open_settings(&this.borrow().programs, "model");
                    if !opened {
                        notice(this, "Open dictate-settings › Model to download a model".into(), NoticeKind::Info);
                    }
                }
                ClickAction::Boot => {
                    info!("boot hint: clicked");
                    diagnose_key(this);
                }
                ClickAction::None => {}
            }
        }
        Msg::ChildExited(pid) => {
            let mut a = this.borrow_mut();
            a.children.remove(&pid);
            if a.ticket.as_ref().is_some_and(|t| t.pid == pid) {
                let name = panel_name(a.ticket.as_ref().map(|t| t.start.kind));
                a.ticket = None;
                a.act_origin = None;
                drop(a);
                info!("{name}: panel process exited before connecting");
                notice(this, format!("{} ended before it opened. The reason is in the log: journalctl --user -u dictate-ui", capital(name)), NoticeKind::Info);
            }
        }
        Msg::OpenPanel => {
            let start = this.borrow_mut().opening.take();
            if let Some(start) = start {
                launch_panel(this, start);
            }
        }
        Msg::TicketExpired(pid) => {
            let mut a = this.borrow_mut();
            if a.ticket.as_ref().is_some_and(|t| t.pid == pid) {
                let name = panel_name(a.ticket.as_ref().map(|t| t.start.kind));
                a.ticket = None;
                a.act_origin = None;
                drop(a);
                info!("{name}: launch ticket expired before panel connected");
                notice(this, format!("{} did not start in time", capital(name)), NoticeKind::Info);
            }
        }
        Msg::WindowDeadline(id) => {
            // the notice names the panel of the session that ends, not always the text actions (review of PR 110)
            let name = panel_name(this.borrow().sessions.kind());
            let effects = this.borrow_mut().sessions.deadline(id);
            if !effects.is_empty() {
                apply_link(this, effects);
                notice(this, format!("Cannot verify the {name} window"), NoticeKind::Info);
            }
        }
        Msg::Link(m) => link_msg(this, m),
        Msg::Lock(ev) => {
            let reason = this.borrow_mut().logind.as_mut().and_then(|l| l.event(ev));
            if let Some(r) = reason {
                locked(this, r);
            }
        }
        Msg::Ctl(c) => {
            if matches!(c, UiCmd::Hold | UiCmd::Toggle) {
                tracing::debug!(target: "dictate_capture", stage = "ui_dispatch");
            }
            info!("shortcut {}", c.name());
            // Decided before the hold state changes (review of PR 110, finding 3): while the palette is on its way a
            // recording shortcut only ever stops. A start that went out earlier can still wait in the command queue or at the
            // daemon (a slow first start, a recording that is still finalizing), and no time window or event tells reliably
            // that it is done; the `stop` goes behind it in the same queue, never starts anything and takes a waiting start
            // back. No polling and no latch is left that could stop or start anything later
            let mut dropped = vec![];
            let (say, outs) = {
                let mut a = this.borrow_mut();
                let a = &mut *a;
                match c {
                    UiCmd::Hold | UiCmd::Toggle => {
                        let not_ready = palette_not_ready(a);
                        recording_shortcut(c == UiCmd::Toggle, not_ready, a.state, &mut a.hold, Instant::now())
                    }
                    UiCmd::Cancel => {
                        a.clear_notice();
                        dropped = a.cancel_output();
                        // eine Aufnahme der Palette: ihr `final` verwerfen (`cancel` schickt `hold.cancel` ohnehin)
                        a.voice.cancel();
                        (false, a.hold.cancel())
                    }
                    UiCmd::Actions | UiCmd::Diagnose | UiCmd::Palette | UiCmd::PasteLast => unreachable!("handled above"),
                }
            };
            // the panel of a Replace that never began shows its text again
            for r in dropped {
                replace_ended(this, r, &Done::Stopped, false);
            }
            // the notice never replaces the effects: the stop goes out in every case (review of PR 110, third round)
            if say {
                info!("palette: recording not started, the window is not verified yet");
                notice(this, "Command palette is not ready yet".into(), NoticeKind::Info);
            }
            apply(this, outs);
            if c == UiCmd::Cancel {
                // the recording view of the palette's panel goes (its list returns)
                this.borrow_mut().sessions.push(PanelEvent::VoiceState(VoiceState::Idle));
            }
            render(this);
        }
        Msg::Event(ev) => event(this, ev),
        Msg::Quit => {}
        Msg::Keys { gen, keys } => {
            {
                let mut a = this.borrow_mut();
                if a.poll.is_none() || gen != a.poll_gen {
                    // Halten schon vorbei: Geräte sofort schließen
                    return;
                }
                a.keys = Some(keys);
            }
            // erste Abfrage sofort (ein sehr kurzer Druck wäre sonst schon vorbei)
            let outs = sample(this);
            apply(this, outs);
        }
        Msg::Disconnected => {
            let outs = {
                let mut a = this.borrow_mut();
                a.state = State::Idle;
                a.media.recording(false);
                a.stable.clear();
                a.tail.clear();
                a.voice.reset();
                a.queue.forget_undo();
                a.sessions.push(PanelEvent::VoiceState(VoiceState::Idle));
                a.hold.reset()
            };
            apply(this, outs);
            render(this);
        }
        Msg::Limit(n) => {
            let mut a = this.borrow_mut();
            a.hold.set_daemon_limit(n);
            debug!("daemon max_listen_s {n}, hold cap {} s", a.hold.cap().as_secs());
        }
        Msg::OutCfg(c) => {
            debug!("output: paste {}, delay {} ms, {} terminal classes, {} keyboard-only apps", c.paste, c.delay_ms, c.terminals.len(), c.keyboard_only.len());
            let mut a = this.borrow_mut();
            a.media.set_enabled(c.pause_media);
            a.out_cfg = c;
        }
        Msg::Media(m) => this.borrow_mut().media.on(m),
        Msg::OutputDone { id, done, began, written_window } => {
            let replaced = this.borrow_mut().replaces.remove(&id);
            let note = if let Some(r) = replaced {
                replace_ended(this, r, &done, began)
            } else {
                match &done {
                    Done::Written | Done::Stopped => None,
                    Done::Unconfirmed => Some((format!("Dictation: the window {UNCONFIRMED}"), NoticeKind::Info)),
                    Done::Failed(e) => Some((format!("Dictation: {e}"), NoticeKind::Error)),
                }
            };
            {
                let mut a = this.borrow_mut();
                a.queue.done(id, written_window);
                a.pump_output();
            }
            if let Some((text, kind)) = note {
                notice(this, text, kind);
            }
        }
        Msg::OutputNotice(text, kind) => notice(this, text, kind),
        Msg::Failed { cmd, seq, msg, model_missing, profile } => {
            // Start gescheitert (Daemon fehlt, Fehler): kein Halten ohne Aufnahme; nur das Halten, das dieses `start`
            // ausgelöst hat (eine späte Antwort setzt kein neueres zurück)
            let (outs, opened) = {
                let mut a = this.borrow_mut();
                if matches!(cmd, DaemonCmd::Start | DaemonCmd::Toggle) {
                    // das `start`/`toggle` der Palette: es beginnt keine Sitzung für sie
                    a.voice.failed(seq);
                }
                let outs = if cmd == DaemonCmd::Start && seq == a.start_seq { a.hold.reset() } else { vec![] };
                let opened = if model_missing {
                    a.model_hint.hint.end();
                    Some(open_settings(&a.programs, "model"))
                } else {
                    None
                };
                (outs, opened)
            };
            apply(this, outs);
            match opened {
                Some(ok) => show_model_missing(this, msg, profile, ok),
                None => notice(this, msg, NoticeKind::Error),
            }
        }
    }
}

fn format_model_missing_notice(msg: String, profile: Option<&str>, opened: bool) -> String {
    let base = msg.trim_end_matches(protocol::OPENING_MODEL_SETTINGS);
    let generic_missing = profile.is_none() && matches!(base, "Speech model missing" | "Speech model or Silero VAD is missing");
    if generic_missing {
        if opened {
            "Speech model missing · Opening Model settings".into()
        } else {
            "Speech model missing · Open dictate-settings › Model".into()
        }
    } else if opened {
        msg
    } else {
        format!("{base} · Open dictate-settings › Model")
    }
}

fn format_error_notice(msg: String) -> String {
    if msg.starts_with(protocol::GLOBAL_LOAD_PROFILE_ACTIVE_PREFIX) || msg.starts_with(protocol::BACKGROUND_LOAD_ERROR_PREFIX) {
        msg
    } else {
        format!("Dictation error: {msg}")
    }
}

fn show_model_missing(this: &Shared, msg: String, profile: Option<String>, opened: bool) {
    let text = format_model_missing_notice(msg, profile.as_deref(), opened);
    notice(this, text, if opened { NoticeKind::Info } else { NoticeKind::Error });
}

fn event(this: &Shared, ev: Event) {
    match ev {
        Event::State { state } => {
            debug!("daemon state {}", state.name());
            let outs = {
                let mut a = this.borrow_mut();
                let a = &mut *a;
                let was_recording = matches!(a.state, State::Loading | State::Listening);
                a.state = state;
                let recording = matches!(state, State::Loading | State::Listening);
                // jede Aufnahme (auch die der Palette): das Mikrofon hört die Musik so oder so
                a.media.recording(recording);
                let route = a.voice.state(recording, state == State::Finalizing, pal_takes_voice(a));
                if recording && !was_recording {
                    info!(
                        "recording for the {}",
                        match route {
                            Route::Window => "window",
                            Route::Palette => "command palette",
                            Route::Discard => "command palette (cancelled, discarded)",
                        }
                    );
                }
                match route {
                    Route::Window => {
                        if recording && !was_recording {
                            a.queue.recording_started();
                        }
                        if state == State::Finalizing {
                            // Eingabemethode schon jetzt anlegen: ihr `activate` liegt beim `final` vor
                            if let Some(o) = &a.out {
                                o.arm();
                            }
                        }
                    }
                    // nie `recording_started` und keine Eingabemethode: das `final` geht nicht in die Ausgabe
                    Route::Palette => {
                        a.sessions.push(PanelEvent::VoiceState(match state {
                            State::Loading => VoiceState::Loading,
                            State::Listening => VoiceState::Listening,
                            State::Finalizing => VoiceState::Finalizing,
                            State::Idle | State::Error => VoiceState::Idle,
                        }));
                    }
                    Route::Discard => {}
                }
                match state {
                    State::Loading | State::Idle => {
                        a.stable.clear();
                        a.tail.clear();
                    }
                    _ => {}
                }
                // Fehler von früher weg, sobald eine neue Aufnahme beginnt (Hinweise wie „press again“ bleiben)
                if recording && a.notice.as_ref().is_some_and(|n| n.kind == NoticeKind::Error) {
                    a.clear_notice();
                }
                a.hold.daemon_state(recording)
            };
            apply(this, outs);
            render(this);
        }
        Event::Partial { stable, tail } => {
            let route = this.borrow().voice.route();
            match route {
                Route::Window => {
                    let show = {
                        let mut a = this.borrow_mut();
                        a.stable = stable;
                        a.tail = tail;
                        matches!(a.state, State::Listening | State::Finalizing)
                    };
                    if show {
                        render(this);
                    }
                }
                Route::Palette => {
                    // the texts move into the event (a `SecretText` wipes them when it drops)
                    this.borrow_mut().sessions.push(PanelEvent::VoicePartial { stable: SecretText::new(stable), tail: SecretText::new(tail) });
                }
                Route::Discard => {
                    let (mut stable, mut tail) = (stable, tail);
                    wipe(&mut stable);
                    wipe(&mut tail);
                }
            }
        }
        Event::Level { db, .. } => {
            // die Ausleihe nicht im `match` halten (darin wird `borrow_mut` gebraucht)
            let route = this.borrow().voice.route();
            match route {
                Route::Window => {
                    let a = this.borrow();
                    if a.state == State::Listening && a.notice.is_none() && a.overlay.visible() {
                        a.overlay.set_level(view::level_from_db(db));
                    }
                }
                Route::Palette => {
                    let level = view::level_from_db(db) as f32;
                    this.borrow_mut().sessions.push(PanelEvent::VoiceLevel(level));
                }
                Route::Discard => {}
            }
        }
        Event::Final { mut text, cancelled, keys, .. } => {
            let mut remembered = false;
            let mut refused_undo = false;
            // Ins Log nur Länge und Tasten, nie den Text
            {
                let mut a = this.borrow_mut();
                let a = &mut *a;
                let chars = text.chars().count();
                match a.voice.final_event() {
                    Route::Window => {
                        let queued = a.queue.on_final(&text, &keys, cancelled);
                        refused_undo = !queued && !cancelled && text.is_empty() && !keys.is_empty();
                        // nur ein ausgegebenes Diktat wird gemerkt (nie ein abgebrochenes, nie die Palette)
                        if queued {
                            a.last.remember(&text, Instant::now());
                            remembered = true;
                        }
                        if cancelled {
                            info!("final: cancelled");
                        } else {
                            info!("final: {chars} chars, {} keys, {}", keys.len(), if queued { "queued for output" } else { "discarded" });
                        }
                    }
                    // Tasten im `final` („undo that“) gehören nie zur Eingabezeile; ausgeführt wird nie (B5)
                    Route::Palette => {
                        info!("final: {chars} chars for the command palette{}", if cancelled { " (cancelled)" } else { "" });
                        // the panel on `ui.sock` gets the same: an empty text if cancelled; the input line is replaced, never run
                        a.sessions.push(PanelEvent::VoiceFinal { text: SecretText::new(if cancelled { String::new() } else { text.clone() }) });
                    }
                    Route::Discard => {
                        info!("final: {chars} chars of a cancelled palette recording, discarded");
                    }
                }
                wipe(&mut text);
                a.stable.clear();
                a.tail.clear();
                a.state = State::Idle;
                a.pump_output();
            }
            if refused_undo {
                notice(this, "Nothing to undo: the last dictation was not confirmed".into(), NoticeKind::Info);
            }
            if remembered {
                arm_last_timer(this);
            }
            render(this);
        }
        Event::Error { msg, model_missing, profile } => {
            if model_missing {
                let opened = {
                    let mut a = this.borrow_mut();
                    a.model_hint.hint.end();
                    open_settings(&a.programs, "model")
                };
                show_model_missing(this, msg, profile, opened);
            } else {
                notice(this, format_error_notice(msg), NoticeKind::Error);
            }
        }
        Event::Overlay { overlay } => {
            this.borrow_mut().overlay.apply_cfg(overlay);
            render(this);
        }
        // Terminals: dort Return statt Shift+Return und nie einfügen (die Config kommt danach ganz, `Msg::OutCfg`)
        Event::Terminals { classes } => this.borrow_mut().out_cfg.terminals = classes,
    }
}

/// Palette laden und die Datei beobachten (auch Anlegen, Löschen und Ersetzen per Umbenennen); neu geladen wird
/// 50 ms nach der letzten Änderung (Noctalia schreibt mehrere Vorlagen kurz nacheinander)
fn watch_palette(this: &Shared) {
    let path = palette::path();
    reload_palette(this, &path);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let monitor = match gio::File::for_path(&path).monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
        Ok(m) => m,
        Err(e) => {
            warn!("palette: cannot watch {}: {e}", path.display());
            return;
        }
    };
    let weak = Rc::downgrade(this);
    monitor.connect_changed(move |_, _, _, _| {
        let Some(this) = weak.upgrade() else { return };
        if let Some(id) = this.borrow_mut().palette_reload.take() {
            id.remove();
        }
        let (weak, path) = (Rc::downgrade(&this), path.clone());
        let id = glib::timeout_add_local_once(Duration::from_millis(50), move || {
            if let Some(this) = weak.upgrade() {
                this.borrow_mut().palette_reload = None;
                reload_palette(&this, &path);
            }
        });
        this.borrow_mut().palette_reload = Some(id);
    });
    this.borrow_mut()._palette_watch = Some(monitor);
}

fn reload_palette(this: &Shared, path: &std::path::Path) {
    let (p, src) = Palette::load(path);
    match src {
        Source::File => info!("palette from {} ({})", path.display(), if p.dark { "dark" } else { "light" }),
        Source::Fallback(why) => info!("palette: built-in Tokyo Night ({why})"),
    }
    if this.borrow().overlay.palette() != p {
        this.borrow_mut().overlay.set_palette(p);
        render(this);
    }
}

impl App {
    fn clear_notice(&mut self) {
        if let Some(n) = self.notice.take() {
            n.timer.remove();
        }
    }

    /// Läuft oder endet gerade eine Aufnahme (dann kommt noch ein `final`)?
    fn in_flight(&self) -> bool {
        self.hold.polling() || self.hold.latched() || matches!(self.state, State::Loading | State::Listening | State::Finalizing)
    }

    /// Nächsten Auftrag an den Ausgabe-Thread; ist nichts mehr zu tun, die Eingabemethode zerstören (nur für die
    /// Dauer einer Ausgabe, Regel 4.9)
    fn pump_output(&mut self) {
        let Some(out) = &self.out else { return };
        if let Some(job) = self.queue.take_next() {
            debug!("output: {}", job.describe());
            out.job(job, self.out_cfg.clone());
        } else if self.queue.idle() && self.state != State::Finalizing {
            out.disarm();
        }
    }

    /// Mod+Ctrl+E: Ausgabe leeren und abbrechen (Befund 2), ein spätes `final` verwerfen (Befund 3)
    fn cancel_output(&mut self) -> Vec<Replacing> {
        let in_flight = self.in_flight();
        let c = self.queue.cancel(in_flight);
        if let (Some(id), Some(out)) = (c.running, &self.out) {
            out.cancel(id);
        }
        // no `OutputDone` comes for a Replace that never began (the running one still tells its end)
        let dropped: Vec<u64> = self.replaces.keys().copied().filter(|id| Some(*id) != c.running).collect();
        let dropped = dropped.into_iter().filter_map(|id| self.replaces.remove(&id)).collect();
        if c.running.is_some() || c.dropped > 0 {
            info!("output cancelled ({} running, {} waiting dropped)", c.running.map_or(0, |_| 1), c.dropped);
        }
        if !in_flight {
            self.pump_output();
        }
        dropped
    }
}

impl App {
    /// The panel of `session` no longer waits for its Replace: take the job back, or stop it if it runs (then `OutputDone`
    /// tells its end)
    fn stop_replace(&mut self, session: u64) {
        let Some(id) = self.replaces.iter().find(|(_, r)| r.session == session).map(|(id, _)| *id) else { return };
        info!("text actions: the panel hung up, output job {id} is stopped");
        if self.queue.take_back(id) {
            self.replaces.remove(&id);
            self.clear_notice();
        } else if let Some(out) = &self.out {
            out.cancel(id);
        }
    }
}

/// A Replace in the output queue
struct Replacing {
    chars: u64,
    /// The panel session that waits for its end
    session: u64,
}

/// What the end of the output job of a Replace means for its text. `began`: something was sent to the window
fn replace_outcome(done: &Done, began: bool) -> (Outcome, String) {
    let not_all = if began { Outcome::Unclear } else { Outcome::Nothing };
    match done {
        Done::Written => (Outcome::Written, String::new()),
        Done::Unconfirmed => (Outcome::Clipboard, String::new()),
        Done::Stopped => (not_all, "it was stopped".into()),
        Done::Failed(e) => (not_all, e.clone()),
    }
}

/// A Replace has ended: its panel hears how, and shows the text again if it is not in the window. The notice is for what the
/// panel does not say
fn replace_ended(this: &Shared, r: Replacing, done: &Done, began: bool) -> Option<(String, NoticeKind)> {
    let (outcome, reason) = replace_outcome(done, began);
    let (heard, effects) = this.borrow_mut().sessions.replace_done(r.session, outcome, reason);
    apply_link(this, effects);
    if heard && matches!(done, Done::Stopped | Done::Failed(_)) {
        // "Replacing ... Mod+Ctrl+E stops" no longer holds, and the panel says the rest
        this.borrow_mut().clear_notice();
        render(this);
    }
    match done {
        Done::Written => Some((format!("Replaced {}", crate::ui::panel::plural(r.chars, "character", "characters")), NoticeKind::Info)),
        Done::Unconfirmed => Some((format!("The window {UNCONFIRMED}"), NoticeKind::Info)),
        _ if heard => None,
        Done::Stopped => Some(("Replace stopped".to_string(), NoticeKind::Info)),
        Done::Failed(e) => Some((format!("Replace: {e}"), NoticeKind::Error)),
    }
}

/// Zeitgeber auf die Frist des gemerkten Diktats (ersetzt den alten); beim Ablauf wird der Text verworfen
fn arm_last_timer(this: &Shared) {
    let Some(deadline) = this.borrow().last.deadline() else { return };
    let weak = Rc::downgrade(this);
    let id = glib::timeout_add_local_once(deadline.saturating_duration_since(Instant::now()), move || {
        let Some(this) = weak.upgrade() else { return };
        let mut a = this.borrow_mut();
        // abgelaufen: nur vergessen, nie `remove` darauf
        a.last_timer = None;
        if a.last.expire(Instant::now()) {
            info!("last dictation: expired, discarded");
        }
    });
    if let Some(old) = this.borrow_mut().last_timer.replace(id) {
        old.remove();
    }
}

/// `dictate-ui paste-last` (Mod+Alt+E): das letzte Diktat noch einmal über dieselbe Ausgabekette. Ins Log nur Länge
fn paste_last(this: &Shared) {
    let text = {
        let mut a = this.borrow_mut();
        if session_locked(&a) {
            a.last.clear();
        }
        a.last.get(Instant::now())
    };
    let Some(mut text) = text else {
        info!("paste-last: nothing to paste");
        notice(this, "Nothing to paste".into(), NoticeKind::Info);
        return;
    };
    {
        let mut a = this.borrow_mut();
        let chars = text.chars().count();
        let id = a.queue.push_text(std::mem::take(&mut text));
        info!("paste-last: queued as output job {id} ({chars} chars)");
        a.pump_output();
    }
    wipe(&mut text);
}

fn notice(this: &Shared, text: String, kind: NoticeKind) {
    let weak = Rc::downgrade(this);
    let timer = glib::timeout_add_local_once(NOTICE, move || {
        if let Some(this) = weak.upgrade() {
            // Der Timer ist gerade abgelaufen: Hinweis nur vergessen (ein `remove` darauf wäre ein Fehler)
            this.borrow_mut().notice = None;
            render(&this);
        }
    });
    {
        let mut a = this.borrow_mut();
        a.clear_notice();
        a.notice = Some(Notice { text, kind, timer });
    }
    render(this);
}

fn render(this: &Shared) {
    let mut a = this.borrow_mut();
    let a = &mut *a;
    let free = overlay_free(a);
    if free && a.model_hint.hint.pending {
        a.model_hint.hint.pending = false;
        let weak = Rc::downgrade(this);
        a.model_hint.hint.until = Some(glib::timeout_add_local_once(MODEL_HINT_SHOW, move || {
            if let Some(this) = weak.upgrade() {
                // abgelaufen: nur vergessen (ein `remove` darauf wäre ein Fehler)
                this.borrow_mut().model_hint.hint.until = None;
                info!("model hint: ended");
                render(&this);
            }
        }));
        info!("model hint: shown");
    }
    let show_model = free && a.model_hint.hint.until.is_some();
    a.model_hint.hint.shown = show_model;
    if !show_model && free && a.boot.hint.pending {
        a.boot.hint.pending = false;
        let weak = Rc::downgrade(this);
        a.boot.hint.until = Some(glib::timeout_add_local_once(a.boot.asker.timing().show, move || {
            if let Some(this) = weak.upgrade() {
                // abgelaufen: nur vergessen (ein `remove` darauf wäre ein Fehler)
                this.borrow_mut().boot.hint.until = None;
                info!("boot hint: ended");
                render(&this);
            }
        }));
        info!("boot hint: shown");
    }
    let show_boot = !show_model && free && a.boot.hint.until.is_some();
    a.boot.hint.shown = show_boot;
    let model_text = a.model_hint.text.as_deref().unwrap_or(MODEL_HINT_TEXT);
    let notice = a
        .notice
        .as_ref()
        .map(|n| (n.text.as_str(), n.kind))
        .or(show_model.then_some((model_text, NoticeKind::Info)))
        .or(show_boot.then_some((boot_hint::TEXT, NoticeKind::Info)));
    // eine Aufnahme der Palette zeigt sich nur im Panel; im Overlay stehen dann nur Hinweise und Fehler
    let state = if a.voice.hides_overlay() { State::Idle } else { a.state };
    let content = view::content(state, &a.stable, &a.tail, notice);
    a.overlay.show(&content, state == State::Listening);
    a.overlay.set_clickable(show_model || show_boot);
}

/// Boot-Hinweis nur, wenn das Overlay sonst nichts zeigt, kein Panel offen und die Sitzung nicht gesperrt ist
fn overlay_free(a: &App) -> bool {
    a.notice.is_none() && !a.in_flight() && !own_panel_open(a) && !a.sessions.is_open() && !session_locked(a)
}

/// Nach `after` das Diagnoseprogramm fragen, ob der vorige Boot unsauber endete (`diag_boot_hint`), in einem Hilfsthread
fn boot_ask_later(this: &Shared, after: Duration) {
    let weak = Rc::downgrade(this);
    // einmalig: läuft ab und wird nie entfernt
    glib::timeout_add_local_once(after, move || {
        let Some(this) = weak.upgrade() else { return };
        let (tx, attempt) = {
            let a = this.borrow();
            (a.tx.clone(), a.boot.asker.attempt())
        };
        info!("boot hint: asking (attempt {attempt})");
        let ep = this.borrow().clearer.endpoint();
        let spawned = std::thread::Builder::new().name("boot-hint".into()).spawn(move || {
            let ans = diagnose::boot_hint(&ep);
            let _ = tx.send_blocking(Msg::BootHint(ans));
        });
        if let Err(e) = spawned {
            warn!("boot hint: cannot start the thread: {e}");
        }
    });
}

fn boot_answer(this: &Shared, ans: boot_hint::Answer) {
    let next = this.borrow_mut().boot.asker.answer(ans);
    info!("boot hint: answer {}", ans.name());
    match next {
        Next::Ask(d) => boot_ask_later(this, d),
        Next::Show => {
            this.borrow_mut().boot.hint.pending = true;
            render(this);
        }
        Next::Done => {}
    }
}

/// What a start shortcut (hold or toggle) does while the palette is on its way
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    /// No palette is pending: the shortcut works as always
    Allow,
    /// A recording runs, loads or is held: only a `stop` goes out (it never starts one)
    Stop,
    /// Nothing is known to run: the same `stop` goes out, because a start that went out earlier may still wait, and the
    /// user is told why no recording starts (review of 10c-1, N1)
    StopAndSay,
}

fn palette_gate(palette_not_ready: bool, state: State, holding: bool) -> Gate {
    if !palette_not_ready {
        Gate::Allow
    } else if holding || matches!(state, State::Loading | State::Listening) {
        // `Loading` may be a model that loads without a recording, and a `stop` then does nothing: it never starts
        Gate::Stop
    } else {
        // idle, finalizing (the recording is gone, a toggle would be a new start) or failed: a start from before the
        // palette may still be queued (`pending_start` at the daemon); the stop takes it back
        Gate::StopAndSay
    }
}

/// The hold-to-talk or toggle shortcut as one decision: the effects for the hold state and whether the user is told that
/// the palette is not ready. While the palette is on its way the effects are those of [`Hold::stop_only`] in every state
/// of the daemon, never a start; without a palette on its way they are those of the plain shortcut. The caller applies
/// the effects whatever it says to the user
fn recording_shortcut(toggle: bool, palette_not_ready: bool, state: State, hold: &mut Hold, now: Instant) -> (bool, Vec<Out>) {
    match palette_gate(palette_not_ready, state, hold.polling() || hold.latched()) {
        Gate::Allow if toggle => (false, hold.toggle()),
        Gate::Allow => (false, hold.press(now)),
        Gate::Stop => (false, hold.stop_only()),
        Gate::StopAndSay => (true, hold.stop_only()),
    }
}

/// The palette is on its way (its launch ticket is not redeemed yet) or its window is not verified yet
fn palette_not_ready(a: &App) -> bool {
    a.sessions.palette_pending() || a.opening.as_ref().or(a.ticket.as_ref().map(|t| &t.start)).is_some_and(|s| s.kind == Kind::Palette)
}

/// Folgen der Haltelogik ausführen
fn apply(this: &Shared, outs: Vec<Out>) {
    for o in outs {
        match o {
            Out::Daemon(c) => {
                let mut a = this.borrow_mut();
                let a = &mut *a;
                // Mod+E bei offener Palette: die Aufnahme gehört ihrer Eingabezeile, wenn gerade keine läuft (L23, L32)
                let palette = matches!(c, DaemonCmd::Start | DaemonCmd::Toggle) && a.voice.claim(a.state == State::Idle, pal_takes_voice(a));
                let seq = if palette { a.cmd.send_palette(c == DaemonCmd::Toggle) } else { a.cmd.send(c) };
                if palette {
                    a.voice.sent(seq);
                }
                if c == DaemonCmd::Start {
                    a.start_seq = seq;
                }
            }
            Out::Keys(true) => start_polling(this),
            Out::Keys(false) => stop_polling(this),
            Out::Latched => {
                info!("hold: key release not detected, recording continues until the next press");
                notice(this, LATCHED_TEXT.into(), NoticeKind::Info);
            }
        }
    }
}

fn start_polling(this: &Shared) {
    stop_polling(this);
    let weak = Rc::downgrade(this);
    let id = glib::timeout_add_local(hold::POLL, move || {
        let Some(this) = weak.upgrade() else { return glib::ControlFlow::Break };
        tick(&this)
    });
    let mut a = this.borrow_mut();
    a.poll_gen += 1;
    a.poll = Some(id);
    a.last_e = None;
    // Öffnen im Hilfsthread: der Hauptthread (Overlay, Kürzel) wartet nie auf `open`
    let (open, tx, gen) = (a.open_keys.clone(), a.tx.clone(), a.poll_gen);
    let spawned = std::thread::Builder::new().name("keys-open".into()).spawn(move || {
        let keys = open();
        let _ = tx.send_blocking(Msg::Keys { gen, keys });
    });
    if let Err(e) = spawned {
        warn!("hold: cannot open the keyboards: {e}");
    }
}

/// Eine Abfrage; bis die Geräte offen sind, keine (die Haltelogik zählt nur echte Ergebnisse)
fn sample(this: &Shared) -> Vec<Out> {
    let mut a = this.borrow_mut();
    let Some(k) = a.keys.as_mut() else { return vec![] };
    let e = k.e_down();
    if a.last_e == Some(true) && e == Some(false) {
        info!("hold: E released");
    }
    a.last_e = e;
    a.hold.sample(Instant::now(), e)
}

fn tick(this: &Shared) -> glib::ControlFlow {
    this.borrow_mut().in_tick = true;
    let outs = sample(this);
    apply(this, outs);
    let mut a = this.borrow_mut();
    a.in_tick = false;
    if a.poll.is_some() {
        glib::ControlFlow::Continue
    } else {
        glib::ControlFlow::Break
    }
}

fn stop_polling(this: &Shared) {
    let mut a = this.borrow_mut();
    // Geräte sofort schließen
    if a.keys.take().is_some() {
        debug!("hold: key state closed");
    }
    if let Some(id) = a.poll.take() {
        if !a.in_tick {
            id.remove();
        }
    }
}

// --- Textaktionen ---------------------------------------------------------------------------------------------

/// Mod+I: offen schließt; zu: öffnen. Eine offene Diagnose oder Palette endet mit ihrer Sitzung (ein Panel zur Zeit,
/// `session_closed_for_own_panel`)
fn actions_key(this: &Shared) {
    if session_closed_for_own_panel(this, "text actions") {
        return;
    }
    if session_locked(&this.borrow()) {
        info!("text actions: session is locked, not opening");
        notice(this, "Text actions: the session is locked".into(), NoticeKind::Info);
    } else {
        start_panel(this, Start::default());
    }
}

/// What the user calls the panel of a kind, for the log and the notices
fn panel_name(kind: Option<Kind>) -> &'static str {
    match kind {
        Some(Kind::Palette) => "command palette",
        Some(Kind::Diagnose) => "diagnosis",
        _ => "text actions",
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The fields of the `panel_open` reply that the overlay adds to what the shortcut chose. The source has a meaning only for
/// the text actions: the palette's panel and the diagnosis read no text here (review of 10c-1, N8)
pub(crate) fn complete_meta(start: &mut Start, lock_off: bool) {
    if start.kind == Kind::Actions {
        start.meta["source"] = start.source.as_str().into();
    }
    start.meta["lock_off"] = lock_off.into();
}

/// Opens a panel, after the panels that an earlier overlay left behind have ended (one panel at a time)
fn start_panel(this: &Shared, start: Start) {
    if !crate::scopes::available() {
        return launch_panel(this, start);
    }
    let tx = {
        let mut a = this.borrow_mut();
        a.opening = Some(start);
        a.tx.clone()
    };
    end_other_panels(this, move || drop(tx.send_blocking(Msg::OpenPanel)));
}

/// Ends the panels that have no session with this overlay: those of an earlier one, and an own one that hung up and still shows
/// the text of a Replace
fn end_other_panels(this: &Shared, done: impl FnOnce() + 'static) {
    let app = this.clone();
    let a = this.borrow();
    for c in a.children.values().filter(|c| c.left) {
        info!("ending the panel that shows the text of a Replace without a session");
        if let Err(e) = crate::scopes::terminate(&c.process) {
            debug!("it has ended already: {e}");
        }
    }
    crate::scopes::end_others(a.panels.clone(), move || app.borrow().children.values().map(|c| c.scope.clone()).collect(), done);
}

fn launch_panel(this: &Shared, mut start: Start) {
    let mut a = this.borrow_mut();
    let kind = start.kind;
    complete_meta(&mut start, a.logind.as_ref().is_some_and(Logind::off));
    match launch::launch(start, a.fake_programs.as_deref(), a.tx.clone()) {
        Ok((ticket, process, input)) => {
            let tx = a.tx.clone();
            let pid = ticket.pid;
            a.ticket = Some(ticket);
            let scope = crate::scopes::name(pid);
            let pending = match (scope, process.and_then(|p| Ok((p.try_clone()?, p)))) {
                (Ok(scope), Ok((process, handle))) => {
                    a.children.insert(pid, launch::Child { scope: scope.clone(), process, left: false });
                    Some(crate::scopes::enclose(a.panels.clone(), scope, pid, handle))
                }
                (Err(e), _) | (_, Err(e)) => {
                    warn!("panel process {pid} has no scope of its own: {e}");
                    None
                }
            };
            let app = this.clone();
            glib::spawn_future_local(async move {
                let lifetime = match pending {
                    Some(pending) => pending.await,
                    None => crate::scopes::Lifetime::Unavailable,
                };
                if let Some(ticket) = app.borrow_mut().ticket.as_mut().filter(|t| t.pid == pid) {
                    if let Err(e) = ticket.release(input, lifetime) {
                        warn!("panel process {pid} did not receive its ticket: {e}");
                    }
                }
            });
            glib::timeout_add_local_once(launch::WAIT, move || {
                let _ = tx.try_send(Msg::TicketExpired(pid));
            });
        }
        Err(e) => {
            a.act_origin = None;
            drop(a);
            let name = panel_name(Some(kind));
            match &e {
                launch::LaunchError::Missing { programs, .. } => warn!("{name}: not opened, missing next to dictate-ui: {}", programs.join(", ")),
                launch::LaunchError::Io(e) => warn!("{name}: not opened: {e}"),
            }
            notice(this, e.notice(name), NoticeKind::Error);
        }
    }
}

/// Sitzung gesperrt (oder Schlaf): Panel schließen, Markierung, Antwort und Diagnose im Daemon löschen (Regel 7, wie
/// früher `on_lock` in actions.lua: gelöscht wird auch bei geschlossenem Panel), sofort und nicht hinter einem wartenden
/// Greifen oder Copy. Die Ausgabe wird abgebrochen wie mit Mod+Ctrl+E (ein Replace oder Diktat schriebe sonst unter dem
/// Sperrbildschirm weiter). Ein Mod+I, dessen Fokus gerade gemerkt wird, öffnet danach nicht mehr (sonst läse es
/// PRIMARY hinter dem Sperrbildschirm).
fn locked(this: &Shared, reason: crate::ui::lock::Reason) {
    {
        let mut a = this.borrow_mut();
        let open = a.sessions.is_open();
        info!("session locked ({}): {}clearing the text actions and the diagnosis", reason.name(), if open { "closing the panel, " } else { "" });
        // a Replace that never began needs no answer: its panel closes with the session below
        drop(a.cancel_output());
        // Sperre: die Aufnahme endet (der Abbruch kommt als Zustand nach), die Medien laufen weiter
        a.media.recording(false);
        a.last.clear();
        a.queue.forget_undo();
        a.ticket = None;
        a.opening = None;
        a.act_origin = None;
        let sock = a.sock.clone();
        std::thread::spawn(move || {
            let _ = link::request(&sock, &protocol::Request::ActClear);
        });
        // straight at the program that holds the report, repeated until it is confirmed (security review of PR 111)
        a.clearer.clear();
    }
    // the panel session of a panel program ends (`closed` `locked`); its read, copy or Replace that ends later goes
    // nowhere
    let effects = this.borrow_mut().sessions.lock();
    apply_link(this, effects);
    // the panels of the palette and of the diagnosis are sessions like the text actions' one: `sessions.lock()` ended them.
    // A panel without a session with this overlay shows its text until it is ended here
    end_other_panels(this, || {});
}

/// Sitzung gerade gesperrt (dann öffnet das Panel nicht, auch nicht über den Steuer-Socket)
fn session_locked(a: &App) -> bool {
    a.logind.as_ref().is_some_and(Logind::locked)
}

/// Replace of the text actions (the built-in panel or a panel session): queue an output job that types `text` into
/// `window` once it has the focus again; returns the notice
fn queue_replace(a: &mut App, session: u64, text: String, window: u64) -> (String, NoticeKind) {
    let chars = text.chars().count() as u64;
    let id = a.queue.push_replace(text, window);
    a.replaces.insert(id, Replacing { chars, session });
    info!("text actions: replace queued as output job {id} ({chars} chars)");
    a.pump_output();
    (format!("Replacing {}. Mod+Ctrl+E stops", crate::ui::panel::plural(chars, "character", "characters")), NoticeKind::Info)
}

// --- Panel session of a panel program on `ui.sock` (block 9c-2b) -------------------------------------------------

/// Is the overlay opening a panel (it is about to launch it, or its program has not connected yet)?
fn own_panel_open(a: &App) -> bool {
    a.ticket.is_some() || a.opening.is_some()
}

/// A shortcut of a panel of the overlay while a panel session is open: the session ends and nothing opens (one panel
/// at a time). `true` if a session was open. While a Replace runs its panel is hidden and holds the only copy of the text: the
/// shortcut then only says so, and the session goes on
fn session_closed_for_own_panel(this: &Shared, what: &str) -> bool {
    let opening = {
        let mut a = this.borrow_mut();
        let (ticket, opening) = (a.ticket.take(), a.opening.take());
        ticket.is_some() || opening.is_some()
    };
    if opening {
        this.borrow_mut().act_origin = None;
        return true;
    }
    if this.borrow().sessions.replacing() {
        info!("{what}: refused, a Replace is still running");
        notice(this, "Replace is still running. Mod+Ctrl+E stops it".into(), NoticeKind::Info);
        return true;
    }
    // a palette whose window is gone and that only waits for the result of a command is no window to close: the shortcut
    // (the palette's, the text actions' and the diagnosis') ends that session and goes on to open its own panel instead
    // of closing an invisible one (review of PR 110, finding 2)
    if this.borrow().sessions.palette_leaving() {
        info!("{what}: the previous palette only waits for a command, ending it");
        let (_, effects) = this.borrow_mut().sessions.own_panel_asked();
        apply_link(this, effects);
        return false;
    }
    let kind = this.borrow().sessions.kind();
    let (open, effects) = this.borrow_mut().sessions.own_panel_asked();
    if open {
        info!("{what}: the {} is open, closing it", if kind == Some(Kind::Actions) { "text actions panel" } else { panel_name(kind) });
    }
    apply_link(this, effects);
    open
}

fn link_msg(this: &Shared, m: LinkMsg) {
    if let LinkMsg::CopyDone { id, chars, res: Ok(()) } = &m {
        if this.borrow().sessions.current().load(std::sync::atomic::Ordering::SeqCst) == *id {
            let n = crate::ui::panel::plural(*chars, "character", "characters");
            let what = if this.borrow().sessions.kind() == Some(Kind::Diagnose) { format!("Copied the report ({n})") } else { format!("Copied {n}") };
            notice(this, what, NoticeKind::Info);
        }
    }
    let (opened, effects) = {
        let mut a = this.borrow_mut();
        let a = &mut *a;
        let locked = session_locked(a);
        a.sessions.admit(&mut a.ticket, m, locked)
    };
    if let Some(id) = opened {
        let tx = this.borrow().tx.clone();
        glib::timeout_add_local_once(launch::WAIT, move || {
            let _ = tx.try_send(Msg::WindowDeadline(id));
        });
    }
    apply_link(this, effects);
}

/// The effects of the panel session that are not writes on its socket
fn apply_link(this: &Shared, effects: Vec<crate::ui::panel_link::Effect>) {
    use crate::ui::panel_link::Effect as E;
    let mut notices = vec![];
    let mut cancel_voice = false;
    let mut handover = None;
    let mut no_output = None;
    {
        let mut a = this.borrow_mut();
        let a = &mut *a;
        for e in effects {
            match e {
                // while a session is open its window has the focus: dictation output waits, as for the built-in panel
                E::Output { blocked } => {
                    if let Some(o) = &a.out {
                        o.set_panel_visible(blocked);
                    }
                }
                E::Chosen => {
                    if let Some(Deferred { intent, target_id }) = a.act_origin.take() {
                        info!("palette: {intent} succeeded in the {} panel", panel_name(a.sessions.kind()));
                        crate::chosen::later(intent, target_id);
                    }
                }
                E::Settings => {
                    if !open_settings(&a.programs, "actions") {
                        notices.push(("Cannot open the settings: dictate-settings is not installed".into(), NoticeKind::Error));
                    }
                }
                E::StartRead { id, pid } => crate::panel_link::start_read(
                    id,
                    pid,
                    a.sessions.start.source,
                    a.sessions.start.question.clone(),
                    a.sessions.current(),
                    a.out.as_ref().map(Output::handle),
                    a.tx.clone(),
                ),
                E::StartCopy { id, text } => crate::panel_link::start_copy(id, text, a.sessions.current(), a.out.as_ref().map(Output::handle), a.tx.clone()),
                // without the output thread nothing would ever tell the end
                E::Replace { id, .. } if a.out.is_none() => no_output = Some(id),
                E::Replace { id, text, window } => notices.push(queue_replace(a, id, text.as_str().to_string(), window)),
                E::StopReplace { id } => a.stop_replace(id),
                E::Left { pid } => {
                    if let Some(c) = a.children.get_mut(&pid) {
                        c.left = true;
                    }
                }
                // the palette's panel on `ui.sock` (block 10c-1)
                E::StartShown { id, pid } => crate::panel_link::start_shown(id, pid, a.tx.clone()),
                E::Notice { text, error } => notices.push((text.as_str().to_string(), if error { NoticeKind::Error } else { NoticeKind::Info })),
                E::VoiceCancel => cancel_voice = true,
                E::Handoff(h) => handover = Some(h),
                // written by `Sessions` itself
                E::Reply { .. } | E::Refuse { .. } | E::Close { .. } | E::End { .. } | E::Replaced { .. } => {}
            }
        }
    }
    if let Some(id) = no_output {
        let (_, effects) = this.borrow_mut().sessions.replace_done(id, Outcome::Nothing, "the text output is not available".into());
        apply_link(this, effects);
    }
    if !this.borrow().sessions.is_open() && !own_panel_open(&this.borrow()) {
        this.borrow_mut().act_origin = None;
    }
    diagnosis_ended(this);
    if cancel_voice {
        cancel_palette_voice(this);
    }
    for (t, k) in notices {
        notice(this, t, k);
    }
    // after the end of the palette session (the automaton ended it in the step that made this effect)
    if let Some(h) = handover {
        pal_handoff(this, h);
    }
}

/// Keeps `diagnosing` in step with the open session, whatever ended or began it. When a session of the diagnosis is over, the
/// overlay deletes the report as well: the panel does it itself, but one that was killed or crashed cannot
fn diagnosis_ended(this: &Shared) {
    let mut a = this.borrow_mut();
    let open = a.sessions.kind() == Some(Kind::Diagnose);
    let was = std::mem::replace(&mut a.diagnosing, open);
    if was && !open {
        a.clearer.clear();
    } else if open && !was {
        // a late repetition for an earlier panel must not delete what this one collects; its own end clears again
        a.clearer.stop();
    }
}

/// Einstellungsfenster auf einer Seite: über niri (`Spawn` mit argv, keine Shell) wie aus der Palette, nie als
/// Kindprozess. Ein Kind erbte die Härtung von `dictate-ui.service` (Heimatordner nur lesbar, kein Netz): es könnte
/// weder Modelle laden noch einen Browser öffnen (docs/systemd-hardening.md). Die Anfrage an niri läuft in einem eigenen
/// Thread (der Hauptthread wartet nie auf niri); niri meldet einen Startfehler nicht (`niri::spawn_at`)
fn open_settings(programs: &Programs, page: &'static str) -> bool {
    let Some(launch) = settings_launch(programs, Some(page)) else {
        warn!("cannot start dictate-settings: not in PATH");
        return false;
    };
    let _ = std::thread::Builder::new().name("settings-spawn".into()).spawn(move || {
        if let Err(e) = crate::niri::socket().and_then(|sock| crate::niri::spawn_at(&sock, launch)) {
            warn!("cannot start dictate-settings: {e}");
        }
    });
    true
}

// --- Diagnose -------------------------------------------------------------------------------------------------

/// Mod+Shift+I (`dictate-diagnose open` → `dictate-ui diagnose`): an open diagnosis closes (its session ends, like those of the
/// other panels), any other open panel closes only (one panel at a time); else the overlay launches the panel of the diagnosis
/// (`dictate-diagnose open --from-overlay`, `kind = "diagnose"` on `ui.sock`), unless the session is locked
fn diagnose_key(this: &Shared) {
    if session_closed_for_own_panel(this, "diagnose") {
        return;
    }
    if session_locked(&this.borrow()) {
        info!("diagnose: session is locked, not opening");
        notice(this, "Diagnosis: the session is locked".into(), NoticeKind::Info);
        return;
    }
    open_diagnosis(this, serde_json::json!({}));
}

/// Launches the panel of the diagnosis; `meta`: the preset of a handoff (search terms, never logged). The boot hint has done
/// its work then
fn open_diagnosis(this: &Shared, meta: serde_json::Value) {
    info!("diagnose: opening");
    if this.borrow_mut().boot.end() {
        info!("boot hint: ended (diagnosis opened)");
    }
    start_panel(this, Start { kind: Kind::Diagnose, meta: meta.into(), ..Start::default() });
}

// --- Befehlspalette ---------------------------------------------------------------------------------------------

/// Mod+Alt+Space (`dictate-palette open` → `dictate-ui palette`): an open palette closes (its session ends, like the text
/// actions' one); another open panel closes only (one panel at a time); else the overlay launches the palette's panel
/// (`dictate-palette open --from-overlay`, `kind = "palette"` on `ui.sock`), unless the session is locked. The panel
/// captures the focus and the context itself, before its window is mapped
fn palette_key(this: &Shared) {
    if session_closed_for_own_panel(this, "palette") {
        return;
    }
    if session_locked(&this.borrow()) {
        info!("palette: session is locked, not opening");
        notice(this, "Command palette: the session is locked".into(), NoticeKind::Info);
        return;
    }
    start_panel(this, Start { kind: Kind::Palette, ..Start::default() });
}

/// Übergabe aus der Palette (`ask`, `text_action`, `explain_clipboard`, `diagnose`): öffnet die passende Quelle des Panels
/// der Textaktionen bzw. die Diagnose mit Vorbelegung. Die Sitzung der Palette ist da schon zu (der Automat beendete sie im
/// selben Schritt); dieselben Sperren wie beim Kürzel (Sperre, ein anderes Panel dazwischen): dann verfällt die Übergabe
/// ohne `pal_chosen`. Frage, Suchbegriffe und Ziel-ID nie loggen; sie sind `SecretText` und werden auch beim frühen
/// Rückweg überschrieben (Durchsicht von 10c-1, N3)
fn pal_handoff(this: &Shared, h: crate::ui::panel_link::Handover) {
    let crate::ui::panel_link::Handover { handoff, intent, window, app, target_id } = h;
    let pe = {
        let mut a = this.borrow_mut();
        if session_locked(&a) || own_panel_open(&a) || a.sessions.is_open() {
            info!("palette: {intent} not handed over (lock, shortcut or another panel came first)");
            return;
        }
        let (source, preselect, question) = match handoff {
            Handoff::Ask { question } => (TextSource::Question, None, Some(question)),
            Handoff::TextAction { action } => (TextSource::Selection, Some(action), None),
            Handoff::ExplainClipboard => (TextSource::Clipboard, None, None),
            Handoff::Diagnose { profile, unit, container } => {
                info!("palette: {intent} handed over to the diagnosis panel");
                a.act_origin = Some(Deferred { intent, target_id });
                drop(a);
                let term = |t: &Option<SecretText>| t.as_ref().map(|t| t.as_str().to_string());
                open_diagnosis(this, serde_json::json!({"handoff": true, "profile": profile, "unit": term(&unit), "container": term(&container)}));
                return;
            }
        };
        info!("palette: {intent} handed over to the text actions panel ({})", source.as_str());
        a.act_origin = Some(Deferred { intent, target_id });
        Start {
            kind: Kind::Actions,
            source,
            question: question.unwrap_or_default(),
            meta: serde_json::json!({"handoff":true,"window":window,"app":app,"preselect":preselect}).into(),
        }
    };
    start_panel(this, pe);
}

/// Nimmt die Palette eine Aufnahme an? Eine Sitzung des Palette-Panels auf `ui.sock` ist offen, ihr Fenster ist geprüft
/// (`shown`) und es geht nicht (Abgang, Fokusverlust, `leaving`)
fn pal_takes_voice(a: &App) -> bool {
    a.sessions.takes_voice()
}

/// Gab es eine Aufnahme der Palette (des eingebauten Panels oder eines Palette-Panels auf `ui.sock`), `cancel` (nach dem
/// `start` der Reihe nach) und das Halten beenden; ihr `final` wird verworfen
fn cancel_palette_voice(this: &Shared) {
    let outs = {
        let mut a = this.borrow_mut();
        if a.voice.cancel() {
            info!("palette: recording cancelled");
            a.hold.cancel()
        } else {
            vec![]
        }
    };
    apply(this, outs);
    render(this);
}

#[cfg(test)]
mod tests {
    use super::{format_error_notice, format_model_missing_notice, Gate, Kind};
    use crate::protocol::State;
    use crate::protocol::{BACKGROUND_LOAD_ERROR_PREFIX, GLOBAL_LOAD_PROFILE_ACTIVE_PREFIX, OPENING_MODEL_SETTINGS};

    /// The body of `fn name` of this file (up to the next function at the left margin)
    fn body(name: &str) -> String {
        let src = include_str!("app.rs");
        let src = &src[..src.find("#[cfg(test)]\nmod tests {").expect("tests module")];
        let start = src.find(&format!("\nfn {name}(")).unwrap_or_else(|| panic!("fn {name}"));
        let rest = &src[start + 1..];
        rest[..rest[1..].find("\n}\n").map_or(rest.len(), |e| e + 3)].to_string()
    }

    /// Review of block 9c-2b-1, S5: the wiring of the panel session in `app.rs` needs a GTK main thread, so a test cannot
    /// run it; the places that end a session or feed it are checked in the source, as `sources_stay_apart` does. The
    /// behaviour of the automaton behind them is tested in `ui::panel_link` and `panel_link/tests.rs`
    #[test]
    fn the_panel_session_is_wired_into_the_lock_the_shortcuts_and_the_effects() {
        // the lock ends the session and carries out what that means (hang up, free the text output)
        let locked = body("locked");
        let at = locked.find("sessions.lock()").expect("the lock ends the session");
        assert!(locked[at..].contains("apply_link(this, effects)"), "the effects of the lock are carried out");
        // the shortcut of another panel ends it (one panel at a time)
        assert!(body("session_closed_for_own_panel").contains("sessions.own_panel_asked()"));
        // the log names the panel of the session that is closed (a palette is no text actions panel)
        assert!(body("session_closed_for_own_panel").contains("panel_name(kind)"));
        // `panel_open` is admitted against the launch ticket with the state of the lock
        let msg = body("link_msg");
        assert!(msg.contains("session_locked(a)") && msg.contains("sessions.admit(&mut a.ticket, m, locked)") && msg.contains("WindowDeadline(id)"));
        // read and copy run with the session of the automaton, the text output of the overlay and the way back
        let apply = body("apply_link");
        assert!(
            apply.contains("start_read(")
                && apply.contains("a.sessions.start.source")
                && apply.contains("a.sessions.start.question.clone()")
                && !apply.contains("std::mem::take(&mut a.sessions.start.question)")
        );
        assert!(apply.contains("start_copy(id, text, a.sessions.current(), a.out.as_ref().map(Output::handle), a.tx.clone())"));
        assert!(apply.contains("set_panel_visible(blocked)") && apply.contains("queue_replace(a, id, text.as_str().to_string(), window)"));
        // Review of PR #104, N1: the 10-second ticket timeout reports a timeout, not a missing install
        let start = body("launch_panel");
        assert!(start.contains("Msg::TicketExpired(pid)") && !start.contains("Msg::ChildExited(pid)"));
        let dispatch = body("handle_msg");
        // block 10c-1: the notices name the panel of the ticket (text actions or command palette), each with its own text
        assert!(dispatch.contains("Msg::TicketExpired(pid)") && dispatch.contains("did not start in time"));
        assert!(dispatch.contains("ended before it opened"));
        // review of PR 110: the window deadline names the panel of the session, not always the text actions
        assert!(dispatch.contains("Cannot verify the {name} window") && !dispatch.contains("Cannot verify the text actions window"));
        assert!(dispatch.contains("panel_name(a.ticket.as_ref().map(|t| t.start.kind))"));
        assert_eq!(
            (super::panel_name(Some(Kind::Actions)), super::panel_name(Some(Kind::Palette)), super::panel_name(None)),
            ("text actions", "command palette", "text actions")
        );
        assert_eq!(super::panel_name(Some(Kind::Diagnose)), "diagnosis");
        assert_eq!(super::capital("command palette"), "Command palette");
        // block 11b: whatever ends a session of the diagnosis, the overlay deletes the report too; the lock always does, and
        // so do the start and the end of the overlay
        assert!(apply.contains("diagnosis_ended(this)") && body("diagnosis_ended").contains("a.clearer.clear()"));
        assert!(body("diagnosis_ended").contains("a.clearer.stop()"));
        assert!(body("locked").contains("a.clearer.clear()"));
        let run = include_str!("app.rs");
        let run = &run[run.find("\npub fn run(").unwrap()..run.find("\nfn handle").unwrap()];
        assert!(run.contains("clearer.clear()") && run.contains("clearer.at_exit("));
        // the diagnosis opens like the other panels: with a ticket, refused while locked
        let key = body("diagnose_key");
        assert!(key.find("session_locked(").unwrap() < key.find("open_diagnosis(").unwrap());
        assert!(body("open_diagnosis").contains("start_panel(this, Start { kind: Kind::Diagnose"));
        assert!(!dispatch.contains("Install dictate-actions"));
        // block 10c-1: the effects of the palette's session, and a handoff from it records `pal_chosen` straight at `dictate-palette`
        for effect in [
            "E::StartShown { id, pid } => crate::panel_link::start_shown(id, pid, a.tx.clone())",
            "E::VoiceCancel => cancel_voice = true",
            "E::Handoff(h) => handover = Some(h)",
        ] {
            assert!(apply.contains(effect), "{effect}");
        }
        // the handoff comes with the intent and the target id (`Handover`, wiped on every way out) and records `pal_chosen` later
        assert!(apply.contains("crate::chosen::later(intent, target_id)"));
        assert!(apply.contains("cancel_palette_voice(this)"));
        assert!(body("pal_handoff").contains("Handover { handoff, intent, window, app, target_id } = h"));
        // the shortcut starts the palette's panel with the ticket, like the text actions' one
        let key = body("palette_key");
        assert!(key.contains("session_closed_for_own_panel(this, \"palette\")") && key.contains("Kind::Palette"));
        // all three shortcuts (Mod+Alt+Space, Mod+I, Mod+Shift+I) share it
        assert!(body("session_closed_for_own_panel").contains("sessions.palette_leaving()"), "an invisible palette is no window to close");
        // a running Replace keeps its panel, whatever shortcut comes: the check stands before everything that ends a session
        let shortcut = body("session_closed_for_own_panel");
        assert!(shortcut.find("sessions.replacing()").unwrap() < shortcut.find("sessions.own_panel_asked()").unwrap());
        let src = include_str!("app.rs");
        for what in ["\"text actions\"", "\"diagnose\"", "\"palette\""] {
            assert!(src.contains(&format!("session_closed_for_own_panel(this, {what})")), "{what}");
        }
        assert!(body("pal_takes_voice").contains("a.sessions.takes_voice()"));
        assert!(body("launch_panel").contains("complete_meta(&mut start,"));
        // review of 10c-1, N1: no recording starts for a palette whose window is not verified; it says so
        // review of PR 110, finding 3: the decision is made before the hold state changes and a stop goes out as `stop`;
        // no time window or event decides whether an earlier start is done
        let dispatch = body("handle_msg");
        // the whole decision is one function; the dispatch applies its effects whatever it says to the user: no `return`
        // between the notice and `apply` (review of PR 110, third round, L1: that `return` was the original bug)
        let call = dispatch.find("recording_shortcut(").expect("the decision is made by `recording_shortcut`");
        assert!(call < dispatch.find("Command palette is not ready yet").unwrap());
        let notice_at = dispatch.find("Command palette is not ready yet").unwrap();
        let apply_at = notice_at + dispatch[notice_at..].find("apply(this, outs)").expect("the effects are applied after the notice");
        assert!(!dispatch[notice_at..apply_at].contains("return"), "nothing may return between the notice and the effects");
        assert!(!dispatch.contains("a.hold.press(") && !dispatch.contains("a.hold.toggle()"), "the hold state changes only in the decision");
        assert!(!body("apply").contains("palette_pending"), "apply decides nothing about the palette");
        assert!(body("palette_not_ready").contains("sessions.palette_pending()") && body("palette_not_ready").contains("Kind::Palette"));
        let src_all = include_str!("app.rs");
        assert!(!src_all.contains(concat!("start", "_sent")) && !src_all.contains(concat!("START", "_ANSWER")), "no clock decides about a start");
    }

    /// Review of PR 110, findings 3 and N1: while the palette is on its way the shortcuts of the recording only stop, in
    /// every state of the daemon and however long ago a start went out; the user is told when nothing is known to run
    /// (a toggle during finalizing would become a new start of the daemon). No palette on its way leaves the shortcuts alone
    #[test]
    fn while_the_palette_is_on_its_way_a_shortcut_only_stops() {
        use super::palette_gate as gate;
        for state in [State::Idle, State::Loading, State::Listening, State::Finalizing, State::Error] {
            for holding in [false, true] {
                assert_eq!(gate(false, state, holding), Gate::Allow, "{state:?}");
            }
        }
        assert_eq!(gate(true, State::Loading, false), Gate::Stop);
        assert_eq!(gate(true, State::Listening, false), Gate::Stop);
        assert_eq!(gate(true, State::Idle, true), Gate::Stop, "a hold or latch");
        // nothing is known to run: the start that went out earlier may still wait (finalizing, a slow first start, an answer
        // later than three seconds, an error of an older command), so the shortcut stops it as well; it never starts
        for state in [State::Idle, State::Finalizing, State::Error] {
            assert_eq!(gate(true, state, false), Gate::StopAndSay, "{state:?}");
        }
    }

    /// Review of PR 110, finding 3, the path of the report: a start went out, the palette opens later (the daemon is
    /// still finalizing, a start is queued at the daemon); every shortcut that follows sends a `stop` behind it, whatever
    /// the events say in between, and nothing that arrives late starts anything: not a state event, not a late answer,
    /// not a late keyboard sample
    #[test]
    fn a_stop_behind_an_earlier_start_is_sent_whatever_the_events_say_and_late_events_start_nothing() {
        use super::palette_gate as gate;
        use crate::ui::hold::{DaemonCmd, Hold, Out};
        let t0 = std::time::Instant::now();
        let mut h = Hold::new();
        // Mod+E before the palette: a start is queued (the daemon is finalizing, it sets `pending_start`)
        let sent: Vec<DaemonCmd> = h.press(t0).into_iter().filter_map(|o| if let Out::Daemon(c) = o { Some(c) } else { None }).collect();
        assert_eq!(sent, [DaemonCmd::Start]);
        // the key was released at once: a late `finalizing` and `idle` of the older recording end the hold
        h.daemon_state(false);
        h.reset();
        // the palette opens; five seconds later the daemon still reports finalizing: the second shortcut
        for state in [State::Finalizing, State::Idle, State::Error] {
            let g = gate(true, state, h.polling() || h.latched());
            assert_ne!(g, Gate::Allow, "{state:?}");
            let outs = h.stop_only();
            let cmds: Vec<DaemonCmd> = outs.iter().filter_map(|o| if let Out::Daemon(c) = o { Some(*c) } else { None }).collect();
            assert_eq!(cmds, [DaemonCmd::Stop], "{state:?}: a stop, never a start");
            // late events: a loading of the older start, a failure of an older sequence, a sample of the keys, the end
            let mut late = vec![];
            late.extend(h.daemon_state(true));
            late.extend(h.sample(t0 + std::time::Duration::from_secs(6), Some(true)));
            late.extend(h.daemon_state(false));
            late.extend(h.reset());
            assert!(late.iter().all(|o| !matches!(o, Out::Keys(true) | Out::Daemon(DaemonCmd::Start | DaemonCmd::Toggle))), "{state:?}: {late:?}");
            assert!(!h.polling() && !h.latched());
        }
    }

    /// Review of PR 110, third round, L1: the decision as the dispatch applies it. While the palette is on its way, every
    /// shortcut of the recording yields the `stop` and never a start, in every state, held or not, and says so exactly when
    /// nothing is known to run; without a palette on its way the shortcut is the plain one
    #[test]
    fn the_recording_shortcut_yields_a_stop_and_never_a_start_while_the_palette_opens() {
        use super::recording_shortcut as shortcut;
        use crate::ui::hold::{DaemonCmd, Hold, Out};
        let now = std::time::Instant::now();
        let cmds = |outs: &[Out]| -> Vec<DaemonCmd> { outs.iter().filter_map(|o| if let Out::Daemon(c) = o { Some(*c) } else { None }).collect() };
        for toggle in [false, true] {
            for state in [State::Idle, State::Loading, State::Listening, State::Finalizing, State::Error] {
                for held in [false, true] {
                    let mut h = Hold::new();
                    if held {
                        h.press(now);
                    }
                    let (say, outs) = shortcut(toggle, true, state, &mut h, now);
                    assert_eq!(cmds(&outs), [DaemonCmd::Stop], "toggle {toggle}, {state:?}, held {held}: {outs:?}");
                    assert!(!outs.iter().any(|o| matches!(o, Out::Keys(true))), "no polling starts");
                    let nothing_known = !held && matches!(state, State::Idle | State::Finalizing | State::Error);
                    assert_eq!(say, nothing_known, "toggle {toggle}, {state:?}, held {held}");
                }
            }
            // no palette on its way: the plain shortcut, a start
            let mut h = Hold::new();
            let (say, outs) = shortcut(toggle, false, State::Idle, &mut h, now);
            assert!(!say && cmds(&outs) == [if toggle { DaemonCmd::Toggle } else { DaemonCmd::Start }], "{outs:?}");
        }
    }

    /// Review of PR 110, finding 3: a stop for the palette that is not ready ends a hold or latch and goes out as the
    /// unambiguous `stop`, and it never starts the polling of the keys
    #[test]
    fn the_stop_of_a_shortcut_is_a_stop_and_never_starts_the_keys() {
        use crate::ui::hold::{DaemonCmd, Hold, Out};
        let stop = |o: &Out| matches!(o, Out::Daemon(DaemonCmd::Stop));
        let mut h = Hold::new();
        let outs = h.stop_only();
        assert!(outs.len() == 1 && stop(&outs[0]), "idle: just the stop");
        assert!(!h.polling() && !h.latched());
        // while a key is held, the stop ends the polling and nothing starts it again
        let mut h = Hold::new();
        h.press(std::time::Instant::now());
        assert!(h.polling());
        let outs = h.stop_only();
        assert!(matches!(outs[0], Out::Keys(false)) && stop(&outs[1]) && outs.len() == 2, "held: keys off, then stop");
        assert!(!h.polling());
        assert!(!h.stop_only().iter().any(|o| matches!(o, Out::Keys(true) | Out::Daemon(DaemonCmd::Start | DaemonCmd::Toggle))));
    }

    /// Review of 10c-1, N8: the reply of `panel_open` to a palette carries no `source`; the text actions' one still does
    #[test]
    fn the_palette_reply_has_no_source_and_the_text_actions_one_has() {
        use crate::launch::Start;
        let mut palette = Start { kind: Kind::Palette, ..Start::default() };
        super::complete_meta(&mut palette, true);
        assert_eq!(*palette.meta, serde_json::json!({"lock_off": true}));
        let mut actions =
            Start { kind: Kind::Actions, source: dictate_protocol::Source::Question, meta: serde_json::json!({"handoff": true}).into(), ..Start::default() };
        super::complete_meta(&mut actions, false);
        assert_eq!(*actions.meta, serde_json::json!({"handoff": true, "source": "question", "lock_off": false}));
    }

    #[test]
    fn model_missing_notice_keeps_short_e3a_copy_and_preserves_specific_e5_and_e6_messages() {
        // Generic E3a missing model keeps the concise wording.
        assert_eq!(
            format_model_missing_notice(format!("Speech model or Silero VAD is missing{OPENING_MODEL_SETTINGS}"), None, true),
            "Speech model missing · Opening Model settings"
        );
        assert_eq!(format_model_missing_notice("Speech model missing".into(), None, false), "Speech model missing · Open dictate-settings › Model");

        // E6 no-CUDA message is preserved verbatim (never collapsed into "Speech model missing").
        let e6 = format!("No CUDA GPU found (Whisper will not run on the CPU). Install dictate-cpu{OPENING_MODEL_SETTINGS}");
        assert_eq!(format_model_missing_notice(e6.clone(), None, true), e6);
        let fallback = format_model_missing_notice(e6, None, false);
        assert!(
            fallback.contains("No CUDA GPU found") && fallback.contains("dictate-cpu") && fallback.ends_with("Open dictate-settings › Model"),
            "{fallback}"
        );

        // E5 profile message stays intact.
        let e5 = format!("Profile \"mail\" model \"ggml-small.bin\": No CUDA GPU found{OPENING_MODEL_SETTINGS}");
        assert_eq!(format_model_missing_notice(e5.clone(), Some("mail"), true), e5);

        // 51-M2: global load failure during a running profile dictation must not prefix "Dictation error: ".
        let prof_active = format!("{GLOBAL_LOAD_PROFILE_ACTIVE_PREFIX} (cannot load model: boom)");
        assert_eq!(format_error_notice(prof_active.clone()), prof_active);
        // R2-M3: background load failure outside any dictation must not prefix "Dictation error: ".
        let bg_load = format!("{BACKGROUND_LOAD_ERROR_PREFIX}: CUDA GPU load failed (OOM)");
        assert_eq!(format_error_notice(bg_load.clone()), bg_load);
        assert_eq!(format_error_notice("audio failed".into()), "Dictation error: audio failed");
    }
}
