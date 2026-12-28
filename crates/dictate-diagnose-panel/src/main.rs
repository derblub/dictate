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

//! `dictate-diagnose-panel`: the window of the Linux diagnosis, one process per opening (phase 1, block 11b). Until block 11a
//! the window was built into the overlay. `dictate-diagnose open --from-overlay` becomes this program; the overlay
//! (`dictate-ui`) admits it on `ui.sock` as a session of `kind = "diagnose"`. It runs as a child of `dictate-ui.service` and
//! inherits its sandbox (no network, read-only home). It starts no program.
//!
//! **Order:** read the ticket from stdin, build the hidden window, `panel_open` on `ui.sock`, ask `dictate-diagnose` for the
//! profiles, present the window, then tell the overlay that it is shown (`shown`: its focus check runs within the opening
//! deadline, and copying is allowed only after it).
//!
//! **Threads:** the main thread (GTK) owns the automaton and the window and never waits for a reply. One worker owns the
//! session socket ([`dictate_socket::panel::Link`]), one runs the calls to `dictate-diagnose.sock` ([`calls`]).
//!
//! **Closing** (Esc, focus loss, the shortcut, lock, idle, the end of the report's life) hangs up the session and every running
//! call at once and hides the window; the process stays until `dictate-diagnose` has confirmed that the report is gone
//! ([`calls::CLEAR_FOR`] at most). The time in suspend counts for the idle time and the life of the report ([`now`]).
//!
//! The report, the progress, answers, names and the symptom are never logged, and the selection and the clipboard are never
//! read: Copy hands the report to the overlay.

mod calls;
mod diag_view;
mod niri;
mod panel;
#[cfg(test)]
mod test_dir;

use calls::{Clip, Diag, DiagMsg, Still};
use dictate_diagnose_panel::diag_panel::{self, DiagPanel, Preset};
use dictate_gtk_panel::{Source, UiEv, APP_ID};
use dictate_guard::{wipe_bytes, SecretText};
use dictate_socket::clock::boottime;
use dictate_socket::panel::{wipe_value, Interrupt, Link, LinkErr, Request, IDLE, KIND_DIAGNOSE, REPLY_WAIT};
use gtk::glib;
use panel::PanelUi;
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};
use tracing::{debug, info};

/// What the main thread hears
pub enum Msg {
    /// The overlay admitted the session (its reply to `panel_open`) and the handle that ends it
    Ready(Value, Interrupt),
    Panel(UiEv),
    /// The field „What is wrong?“ changed by the user, or got the focus
    FieldText(SecretText),
    FieldFocus,
    Diag(DiagMsg),
    /// The session ended (the overlay ended it, a request got no answer, or the window was refused)
    Closed(String),
    /// The deadline of the automaton
    Timer,
}

/// What the worker does on the session socket, in order
enum Job {
    Shown,
    Copy {
        text: SecretText,
        still: Still,
        done: mpsc::Sender<Result<(), String>>,
    },
    /// The diagnosis answered after a handoff of the palette (`pal_chosen` is the overlay's)
    Chosen,
    /// The panel is in use (`Request::Alive`)
    Alive,
    Close,
}

/// How often the panel tells the overlay that it is in use: well within [`IDLE`], after which the overlay ends a session. A
/// panel whose main thread hangs says nothing and is ended
const ALIVE_EVERY: Duration = Duration::from_secs(IDLE.as_secs() / 5);

/// The longest nap of the timer while a deadline is pending: it stands still in suspend, the deadline does not ([`now`])
const NAP: Duration = Duration::from_secs(15);

/// The clock of the automaton: `Instant` plus the time that this machine was suspended since the start, so that the idle time
/// and the life of the report run on in suspend (security review of PR 111)
fn now() -> Instant {
    static START: OnceLock<(Instant, Duration)> = OnceLock::new();
    let (mono, boot) = *START.get_or_init(|| (Instant::now(), boottime()));
    mono + boottime().saturating_sub(boot)
}

fn socket_path() -> Option<PathBuf> {
    std::env::var_os("DICTATE_UI_SOCKET")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()).map(|p| p.join("dictate/ui.sock")))
}

/// The reason of an ended session as the log may carry it: one of the fixed names, anything else is `other`, never copied
fn logged_reason(why: &str) -> &'static str {
    ["locked", "another_panel", "idle", "no_window", "hangup", "broken", "done"].into_iter().find(|r| *r == why).unwrap_or("other")
}

fn reason(e: LinkErr) -> String {
    match e {
        LinkErr::Refused(msg) => msg,
        LinkErr::Closed(r) => r,
        _ => "The diagnosis panel was closed".into(),
    }
}

/// Copy over the panel session: the worker sends the text to the overlay, which fills the clipboard
struct LinkClip(mpsc::Sender<Job>);

impl Clip for LinkClip {
    fn copy(&self, text: SecretText, still: Still) -> Result<(), String> {
        let (done, wait) = mpsc::channel();
        let gone = || "the panel was closed".to_string();
        self.0.send(Job::Copy { text, still, done }).map_err(|_| gone())?;
        // the worker answers within the wait of the link; `shown` may be ahead of it in the queue
        wait.recv_timeout(REPLY_WAIT * 2 + Duration::from_secs(1)).unwrap_or_else(|_| Err(gone()))
    }
}

/// What the worker asks of the overlay's session (a fake in the tests)
trait Overlay {
    fn ask(&mut self, req: Request) -> Result<(), LinkErr>;
}

impl Overlay for Link {
    fn ask(&mut self, req: Request) -> Result<(), LinkErr> {
        self.request(&req).map(|mut v| wipe_value(&mut v))
    }
}

/// The jobs of the window in order. A window that the overlay did not verify ends the panel
fn serve<L: Overlay>(link: &mut L, jobs: &mpsc::Receiver<Job>, tx: &async_channel::Sender<Msg>) {
    for job in jobs {
        match job {
            Job::Shown => {
                if let Err(e) = link.ask(Request::Shown) {
                    let _ = tx.send_blocking(Msg::Closed(reason(e)));
                }
            }
            Job::Copy { text, still, done } => {
                // checked right before the clipboard is filled: a copy that waited for a panel that closed is dropped
                let r = if still() { link.ask(Request::Copy { text }).map_err(reason) } else { Err("the panel was closed".into()) };
                let _ = done.send(r);
            }
            Job::Chosen => {
                let _ = link.ask(Request::Chosen);
            }
            Job::Alive => {
                let _ = link.ask(Request::Alive);
            }
            Job::Close => return,
        }
    }
}

fn worker(secret: SecretText, tx: async_channel::Sender<Msg>, jobs: mpsc::Receiver<Job>) {
    let Some(sock) = socket_path() else {
        let _ = tx.send_blocking(Msg::Closed("no socket of the overlay".into()));
        return;
    };
    let closed = tx.clone();
    let link = Link::launched_as(
        &sock,
        KIND_DIAGNOSE,
        secret,
        move |why| {
            let _ = closed.try_send(Msg::Closed(why.to_string()));
        },
        |_| {},
    );
    let mut link = match link {
        Ok(l) => l,
        Err(e) => {
            let _ = tx.send_blocking(Msg::Closed(reason(e)));
            return;
        }
    };
    let meta = std::mem::take(&mut link.metadata);
    let Ok(interrupt) = link.interrupt_handle() else { return };
    if tx.send_blocking(Msg::Ready(meta, interrupt)).is_err() {
        return;
    }
    serve(&mut link, &jobs, &tx);
    link.close();
}

/// What the reply to `panel_open` says: opened by the palette, and its preset (search terms: never logged)
fn opening(meta: &Value) -> (bool, Option<Preset>) {
    let handoff = meta["handoff"] == true;
    let term = |key: &str| meta[key].as_str();
    (handoff, if handoff { diag_panel::preset_of(term("profile"), term("unit"), term("container")) } else { None })
}

/// Route a window event into the automaton. Losing the focus or a close request hangs up the session first: the overlay frees
/// the dictation output at once, also while a copy or the check of the window is under way
fn route_event(d: &mut DiagPanel, ev: UiEv, now: Instant, interrupt: &mut Option<Interrupt>) -> Vec<diag_panel::Effect> {
    if matches!(ev, UiEv::FocusLost | UiEv::CloseRequest) {
        if let Some(h) = interrupt.take() {
            let _ = h.shutdown();
        }
    }
    match ev {
        UiEv::Key { name, mods, down: true } => d.key_press(&name, mods, now),
        UiEv::Key { name, down: false, .. } => {
            d.key_release(&name, now);
            vec![]
        }
        // the ids name only indices (`unit:3`, `ev:1:2`, `sec:S4`)
        UiEv::Activate(id) => {
            debug!("diagnose: click {id}");
            d.activate(&id, now)
        }
        UiEv::Hover(id) => d.hover(id.as_deref()),
        UiEv::FocusLost => {
            info!("diagnose: panel lost the focus");
            d.focus_lost()
        }
        UiEv::CloseRequest => d.close(),
        UiEv::Tick => vec![],
    }
}

async fn events(mut ui: PanelUi, rx: async_channel::Receiver<Msg>, jobs: mpsc::Sender<Job>, io: &Diag) -> Option<Interrupt> {
    let mut diag = DiagPanel::new();
    let mut interrupt: Option<Interrupt> = None;
    let mut timer = Deadline::default();
    let mut alive = now();
    let tx = ui.tx.clone();
    while let Ok(msg) = rx.recv().await {
        let at = now();
        let effects = match msg {
            Msg::Ready(mut meta, handle) => {
                interrupt = Some(handle);
                ui.set_lock_off(meta["lock_off"] == true);
                let (handoff, preset) = opening(&meta);
                wipe_value(&mut meta);
                info!("diagnose: opening{}", if handoff { " (from the palette)" } else { "" });
                if handoff {
                    diag.open_from_palette(preset, at)
                } else {
                    diag.toggle(at)
                }
            }
            Msg::Closed(why) => {
                info!("diagnose: session ended ({})", logged_reason(&why));
                interrupt = None;
                diag.close()
            }
            Msg::Panel(UiEv::Tick) => {
                ui.update_diag_secs(&diag);
                ui.fit_pending();
                vec![]
            }
            Msg::Panel(_) if !diag.is_open() => vec![],
            Msg::Panel(ev) => route_event(&mut diag, ev, at, &mut interrupt),
            Msg::FieldText(t) => diag.field_text(t.as_str().to_string(), at),
            Msg::FieldFocus => diag.field_focused(at),
            Msg::Diag(DiagMsg::Progress { gen, seq, mut line }) => diag.progress_line(gen, seq, line.value_mut()),
            Msg::Diag(DiagMsg::Reply { gen, seq, res }) => match res {
                Ok(mut v) => diag.reply(gen, seq, Ok(v.value_mut()), at),
                Err(e) => diag.reply(gen, seq, Err(e), at),
            },
            Msg::Timer => diag.tick(at),
        };
        // before the first call: the thread compares every call with this number
        io.set_gen(diag.gen());
        let (mut shown, mut chosen) = (false, false);
        for e in effects {
            use diag_panel::Effect as E;
            match e {
                E::Call { gen, seq, call } => io.call(gen, seq, call),
                E::Hangup { seq } => io.hangup(seq),
                E::Show => {
                    ui.show(Source::Diagnose);
                    shown = true;
                }
                E::Hide => ui.hide(),
                E::Render => ui.render_diag(&mut diag),
                E::Highlight => ui.highlight_active(diag.active.as_deref()),
                E::Scroll(s) => ui.scroll(s),
                E::Field(on) => ui.field_focus(on),
                // the overlay says itself that it filled the clipboard
                E::Notice(_) => {}
                E::Chosen => chosen = true,
            }
        }
        if !diag.is_open() {
            break;
        }
        // after the window is presented, and before everything that the overlay takes only from a verified window
        for (wanted, job) in [(shown, Job::Shown), (chosen, Job::Chosen), (at >= alive + ALIVE_EVERY, Job::Alive)] {
            if wanted {
                alive = at;
                let _ = jobs.send(job);
            }
        }
        timer.cancel();
        let wait = diag.next_deadline().map_or(NAP, |t| t.saturating_duration_since(now()).min(NAP));
        timer.arm(wait.max(Duration::from_millis(1)), &tx);
    }
    ui.hide();
    let _ = jobs.send(Job::Close);
    interrupt
}

/// The timer of the automaton's next deadline (`Msg::Timer`), at most one. A source that fired is gone, and removing a
/// source that is gone panics in glib: `cancel` removes only one that has not fired
#[derive(Default)]
struct Deadline(Option<(glib::SourceId, std::rc::Rc<std::cell::Cell<bool>>)>);

impl Deadline {
    fn arm(&mut self, after: Duration, tx: &async_channel::Sender<Msg>) {
        self.cancel();
        let (tx, fired) = (tx.clone(), std::rc::Rc::new(std::cell::Cell::new(false)));
        let seen = fired.clone();
        let id = glib::timeout_add_local_once(after, move || {
            seen.set(true);
            let _ = tx.try_send(Msg::Timer);
        });
        self.0 = Some((id, fired));
    }

    fn cancel(&mut self) {
        if let Some((id, fired)) = self.0.take() {
            if !fired.get() {
                id.remove();
            }
        }
    }
}

fn main() {
    dictate_socket::no_core_dump();
    dictate_guard::panic_report::install();
    let filter = tracing_subscriber::EnvFilter::try_from_env("DICTATE_LOG").unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_ansi(false).with_env_filter(filter).with_writer(std::io::stderr).init();
    if std::env::args_os().len() > 1 {
        eprintln!("dictate-diagnose-panel takes no arguments; the overlay starts it (dictate-diagnose open)");
        std::process::exit(2);
    }
    let mut bytes = vec![0; 64];
    if std::io::stdin().read_exact(&mut bytes).is_err() || !bytes.iter().all(u8::is_ascii_hexdigit) {
        wipe_bytes(&mut bytes);
        return;
    }
    let secret = SecretText::new(String::from_utf8(bytes).unwrap());
    glib::set_prgname(Some(APP_ID));
    if gtk::init().is_err() {
        return;
    }
    let (tx, rx) = async_channel::unbounded();
    let (jobs, work) = mpsc::channel();
    let palette = dictate_gtk_kit::palette::Palette::load(&dictate_gtk_kit::palette::path()).0;
    let ui = PanelUi::new(tx.clone(), palette);
    let back = tx.clone();
    let io = Diag::spawn(calls::endpoint(), LinkClip(jobs.clone()), move |m| {
        let _ = back.try_send(Msg::Diag(m));
    });
    let w_tx = tx.clone();
    let session = std::thread::spawn(move || {
        worker(secret, w_tx.clone(), work);
        let _ = w_tx.try_send(Msg::Closed("done".into()));
    });
    let main = glib::MainContext::default();
    let handle = main.block_on(events(ui, rx, jobs, &io));
    // the end of both threads, with the main loop still running (it takes the window off the screen). The session first says
    // goodbye politely; an overlay that hangs must not keep the process, so it is hung up after a second
    let (done_tx, done) = async_channel::bounded::<()>(1);
    let calls = io.finish();
    std::thread::spawn(move || {
        let polite = Instant::now() + Duration::from_secs(1);
        while !session.is_finished() && Instant::now() < polite {
            std::thread::sleep(Duration::from_millis(5));
        }
        if let Some(h) = handle.filter(|_| !session.is_finished()) {
            let _ = h.shutdown();
        }
        let _ = calls.join();
        let _ = done_tx.send_blocking(());
    });
    let _ = main.block_on(done.recv());
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_panel::{Call, Effect};
    use serde_json::json;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    /// The overlay as the worker sees it: keeps the names of the requests and answers from a list
    struct Fake(Vec<String>, Vec<Result<(), LinkErr>>);

    impl Overlay for Fake {
        fn ask(&mut self, req: Request) -> Result<(), LinkErr> {
            self.0.push(req.name().to_string());
            if self.1.is_empty() {
                Ok(())
            } else {
                self.1.remove(0)
            }
        }
    }

    /// Focus loss hangs up the session and every running call, clears the report and hides the window, in this order
    #[test]
    fn focus_loss_hangs_up_at_once_and_clears() {
        let t = now();
        let mut d = DiagPanel::new();
        d.toggle(t);
        d.tick(t + dictate_gtk_kit::panel::SHOW_DELAY);
        let (client, mut peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut interrupt = Some(Interrupt::from_stream(client));
        let out = route_event(&mut d, UiEv::FocusLost, t, &mut interrupt);
        assert!(interrupt.is_none() && !d.is_open());
        assert_eq!(peer.read(&mut [0]).unwrap(), 0, "the session socket is shut down");
        assert!(matches!(out[0], Effect::Hangup { .. }), "{out:?}");
        assert!(out.iter().any(|e| matches!(e, Effect::Call { call: Call::Clear { .. }, .. })) && out.last() == Some(&Effect::Hide), "{out:?}");
    }

    #[test]
    fn a_window_that_is_not_verified_ends_the_panel() {
        let (tx, rx) = async_channel::unbounded();
        let (jobs, work) = mpsc::channel();
        jobs.send(Job::Shown).unwrap();
        jobs.send(Job::Close).unwrap();
        jobs.send(Job::Alive).unwrap();
        let mut link = Fake(vec![], vec![Err(LinkErr::Refused("The panel is not focused".into()))]);
        serve(&mut link, &work, &tx);
        assert_eq!(link.0, ["shown"], "nothing after the close");
        assert!(matches!(rx.try_recv(), Ok(Msg::Closed(why)) if why == "The panel is not focused"));
    }

    /// The report goes to the overlay only while its panel is open
    #[test]
    fn a_copy_of_a_closed_panel_is_dropped() {
        for (open, asked) in [(true, vec!["copy"]), (false, vec![])] {
            let (tx, _rx) = async_channel::unbounded();
            let (jobs, work) = mpsc::channel();
            let clip = LinkClip(jobs.clone());
            let t = std::thread::spawn(move || clip.copy(SecretText::new("report".into()), Arc::new(move || open)));
            let worker = std::thread::spawn(move || {
                let mut link = Fake(vec![], vec![]);
                serve(&mut link, &work, &tx);
                link.0
            });
            assert_eq!(t.join().unwrap().is_ok(), open);
            jobs.send(Job::Close).unwrap();
            assert_eq!(worker.join().unwrap(), asked);
        }
    }

    #[test]
    fn the_preset_comes_only_with_a_handoff() {
        let preset = |v| opening(&v).1.map(|p| (p.profile, p.unit, p.container));
        assert_eq!(preset(json!({"handoff": true, "unit": "cups"})), Some(("unit".into(), Some("cups".into()), None)));
        assert_eq!(preset(json!({"handoff": true, "profile": "docker", "container": "web"})), Some(("docker".into(), None, Some("web".into()))));
        assert_eq!(preset(json!({"handoff": true})), None);
        assert_eq!(preset(json!({"unit": "cups"})), None);
        assert_eq!((opening(&json!({"handoff": true})).0, opening(&json!({"ok": true})).0), (true, false));
    }

    /// The log gets only fixed names, never the text of a refusal
    #[test]
    fn the_reason_of_an_end_is_one_of_the_fixed_names() {
        assert_eq!((logged_reason("locked"), logged_reason("a unit name")), ("locked", "other"));
    }

    #[test]
    fn the_clock_of_the_automaton_runs_with_the_time() {
        let (a, real) = (now(), Instant::now());
        assert!(a <= real + Duration::from_millis(50) || boottime() > Duration::ZERO);
        std::thread::sleep(Duration::from_millis(10));
        assert!(now() >= a + Duration::from_millis(9));
        const { assert!(NAP.as_secs() <= 15 && ALIVE_EVERY.as_secs() * 2 < IDLE.as_secs()) };
    }

    /// This program starts no other one and reads neither the selection nor the clipboard
    #[test]
    fn the_sources_start_no_program_and_read_no_selection() {
        // only the program, not its tests
        for (name, src) in [("calls.rs", include_str!("calls.rs")), ("diag_view.rs", include_str!("diag_view.rs")), ("panel.rs", include_str!("panel.rs"))] {
            let src = src.split("#[cfg(test)]").next().unwrap();
            for token in ["Command::new", "process::", "read_text", "primary_clipboard", ".clipboard()"] {
                assert!(!src.contains(token), "{name}: {token}");
            }
        }
        for (name, src) in [("main.rs", include_str!("main.rs")), ("niri.rs", include_str!("niri.rs")), ("diag_panel.rs", include_str!("diag_panel.rs"))] {
            let src = src.split("#[cfg(test)]\nmod tests").next().unwrap();
            for token in ["Command", "exec", "posix_spawn", "Action::Spawn", "read_text", "primary_clipboard", ".clipboard()"] {
                assert!(!src.contains(token), "{name}: {token}");
            }
        }
    }
}
