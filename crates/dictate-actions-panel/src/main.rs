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

//! One GTK window per launch. Only the worker owns the session socket.
//! No GTK callback waits for a reply or reads either Wayland selection.
mod niri;
mod service;
mod view;

use dictate_actions_panel::{Answer, Effect, GrabInfo, Outcome, Panel, Phase, RunEv, Source, Target};
use dictate_gtk_kit::palette;
use dictate_gtk_panel::{Shell, UiEv, APP_ID};
use dictate_guard::{wipe_bytes, SecretText};
use dictate_socket::panel::{Event, Interrupt, Link, LinkErr, Request, KIND_ACTIONS};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use tracing::{info, warn};

struct PanelUi {
    shell: Shell<Msg>,
    doc: Option<gtk::Box>,
    hint: Option<gtk::Label>,
    copied: Rc<RefCell<HashMap<usize, glib::SourceId>>>,
}
impl std::ops::Deref for PanelUi {
    type Target = Shell<Msg>;
    fn deref(&self) -> &Self::Target {
        &self.shell
    }
}

enum Msg {
    Ready(Target, serde_json::Value, Interrupt),
    Panel(UiEv),
    Grab(u64, Result<GrabInfo, String>, SecretText),
    Run(u64, u64, RunEv),
    Copy(u64, Option<usize>, Result<u64, String>),
    Replaced(u64, Answer),
    ReplaceEnded(Outcome, String),
    /// The session ended, with the reason of [`Link`]
    Closed(String),
    Idle,
}
impl From<UiEv> for Msg {
    fn from(e: UiEv) -> Self {
        Self::Panel(e)
    }
}

fn path(name: &str, default: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()).map(|p| p.join(default)))
}

fn reason(e: LinkErr) -> String {
    match e {
        LinkErr::Refused(msg) => msg,
        _ => "The text actions panel was closed".into(),
    }
}

/// How often the panel asks whether the overlay is still there while a Replace runs. One that hangs gives no reply, which
/// ends the session, and the panel shows the text again
const ALIVE_EVERY: Duration = Duration::from_secs(5);

/// What the answer to `replace` says about the text. `ended`: the session was over before, so nothing was sent
fn answer(ended: bool, res: Result<bool, LinkErr>) -> Answer {
    match res {
        Ok(true) => Answer::Follows,
        Ok(false) => Answer::Taken,
        Err(LinkErr::Refused(e)) => Answer::Refused(e),
        Err(_) if ended => Answer::Refused("the connection to dictate-ui is gone".into()),
        Err(_) => Answer::Lost,
    }
}

/// The text of a copy without the overlay; it is overwritten when the clipboard lets go of it
struct Offered(SecretText);

impl AsRef<[u8]> for Offered {
    fn as_ref(&self) -> &[u8] {
        self.0.as_str().as_bytes()
    }
}

/// Puts `text` into the clipboard from this process. It offers the text only as long as it runs ([`offer_until_replaced`])
fn copy_here(text: SecretText) -> Result<u64, String> {
    let n = text.as_str().chars().count() as u64;
    let bytes = glib::Bytes::from_owned(Offered(text));
    let offers: Vec<_> = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"].map(|t| gdk::ContentProvider::for_bytes(t, &bytes)).into();
    let display = gdk::Display::default().ok_or("no display")?;
    display.clipboard().set_content(Some(&gdk::ContentProvider::new_union(&offers))).map_err(|e| format!("Cannot copy: {e}"))?;
    info!("text actions: copied without the overlay ({n} chars)");
    Ok(n)
}

/// On Wayland the text of a clipboard comes from the program that copied it: the process stays, without a window, until
/// something else is copied. The overlay ends the panels that it does not know (`scopes.rs` there) with SIGTERM; it is ignored
/// from here on, because nothing is shown any more and the text would be gone from the clipboard
fn offer_until_replaced() {
    // SAFETY: sets the disposition of one signal, no handler runs
    unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
    let Some(clipboard) = gdk::Display::default().map(|d| d.clipboard()) else { return };
    let done = glib::MainLoop::new(None, false);
    let quit = done.clone();
    clipboard.connect_changed(move |c| {
        if !c.is_local() {
            quit.quit();
        }
    });
    if clipboard.is_local() {
        done.run();
    }
}

/// The launch reply identifies the parent even if it exits before prctl runs.
/// Check after arming the signal to cover reparenting during startup.
fn bind_parent(parent: Option<u64>) -> bool {
    // SAFETY: integer arguments only. SIGKILL also closes a stalled window.
    unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) == 0 && Some(libc::getppid() as u64) == parent }
}

fn worker(secret: SecretText, tx: async_channel::Sender<Msg>, jobs: mpsc::Receiver<Effect>) {
    let Some(sock) = path("DICTATE_UI_SOCKET", "dictate/ui.sock") else { return };
    let (closed, ended) = (tx.clone(), tx.clone());
    let on_closed = move |reason: &str| {
        let _ = closed.try_send(Msg::Closed(reason.into()));
    };
    // a Replace runs: ask now and then whether the overlay is still there
    let waiting = Arc::new(AtomicBool::new(false));
    let over = waiting.clone();
    let on_event = move |event| {
        if let Event::Replaced { outcome, reason } = event {
            over.store(false, Ordering::SeqCst);
            let _ = ended.try_send(Msg::ReplaceEnded(outcome, reason));
        }
    };
    let Ok(mut link) = Link::launched_as(&sock, KIND_ACTIONS, secret, on_closed, on_event) else {
        return;
    };
    let meta = std::mem::take(&mut link.metadata);
    let parent = meta["parent_pid"].as_u64();
    let managed = meta["managed"] == true;
    let mut target =
        if meta["handoff"] == true { Target { window: meta["window"].as_u64(), app_id: meta["app"].as_str().map(str::to_string) } } else { niri::target() };
    if !managed && !bind_parent(parent) {
        // Keep the result available for Copy without ever entering the waiting state.
        target.window = None;
    }
    let app = target.app_id.clone();
    let Ok(interrupt) = link.interrupt_handle() else { return };
    if tx.send_blocking(Msg::Ready(target, meta, interrupt)).is_err() {
        return;
    }
    let mut selection = None;
    loop {
        let job = match jobs.recv_timeout(ALIVE_EVERY) {
            Ok(job) => job,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if waiting.load(Ordering::SeqCst) && link.request(&Request::Alive).is_err() {
                    waiting.store(false, Ordering::SeqCst);
                }
                continue;
            }
        };
        match job {
            Effect::Grab { gen, source } => {
                let mut question = SecretText::default();
                let res = link.read().map_err(reason).and_then(|(name, text)| {
                    if source.as_str() != name {
                        return Err("Unexpected text source".into());
                    }
                    if source == Source::Question {
                        question = text.clone();
                    }
                    service::grab(&text, source, app.clone())
                });
                if let Ok(g) = &res {
                    selection = Some(g.id.clone());
                }
                let _ = tx.send_blocking(Msg::Grab(gen, res, question));
            }
            Effect::Run { gen, run_gen, id, action } => {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let mut deltas = 0;
                    let result = service::run(&id, &action, |d| {
                        deltas += 1;
                        tx.send_blocking(Msg::Run(gen, run_gen, RunEv::Delta(d))).is_ok()
                    });
                    let name = match &result {
                        RunEv::Result { .. } => "result",
                        RunEv::Cancelled => "cancelled",
                        RunEv::Error(_) => "error",
                        _ => "ended",
                    };
                    info!("act_run {run_gen}: {name}, {deltas} deltas");
                    let _ = tx.send_blocking(Msg::Run(gen, run_gen, result));
                });
            }
            Effect::CancelRun { id } => service::cancel(&id),
            Effect::Copy { gen, id, block } => {
                let res = service::result(&id, block).and_then(|text| {
                    let n = text.as_str().chars().count() as u64;
                    link.copy(text).map_err(reason)?;
                    Ok(n)
                });
                let _ = tx.send_blocking(Msg::Copy(gen, block, res));
            }
            Effect::Chosen => {
                let _ = link.request(&Request::Chosen);
            }
            Effect::Settings(_) => {
                if let Err(e) = link.request(&Request::Settings) {
                    warn!("the settings did not open: {}", reason(e));
                }
            }
            Effect::Replace { gen, text, window } => {
                let ended = link.ended();
                // before the request: the end may come right after the answer
                waiting.store(true, Ordering::SeqCst);
                let res = answer(ended, link.replace(window, SecretText::new(text)));
                if managed && matches!(res, Answer::Refused(_)) && !bind_parent(parent) {
                    return;
                }
                if res != Answer::Follows {
                    waiting.store(false, Ordering::SeqCst);
                }
                if !matches!(res, Answer::Follows | Answer::Taken) {
                    warn!("replace: {res:?}");
                }
                let _ = tx.send_blocking(Msg::Replaced(gen, res));
            }
            Effect::Clear => {}
            _ => unreachable!(),
        }
    }
    link.close();
    if let Some(id) = selection {
        service::clear(&id);
    }
}

/// Route a GTK shell event into the panel state machine.
///
/// Note on S4 (focus loss): after the overlay has verified the panel window once, it does not poll niri for focus
/// loss, so ending the session promptly on focus loss relies on this handler closing the panel and shutting down the
/// session socket immediately (which also interrupts any in-flight `read` or `copy` on the worker thread and frees
/// dictation output). While a Replace runs the focus goes to its target, so losing it says nothing: the panel is hidden and
/// must keep the text until it knows the end; if the text is not surely in the window, the user looks there before copying. The overlay's backstops if the panel ever hangs are `IDLE`, a panel shortcut, and screen lock.
fn handle_ui_event(p: &mut Panel, interrupt: &mut Option<Interrupt>, event: UiEv, now: Instant, on_tick: impl FnOnce(&Panel)) -> Vec<Effect> {
    if matches!(event, UiEv::FocusLost) && p.stays() {
        return vec![];
    }
    if matches!(event, UiEv::FocusLost | UiEv::CloseRequest) {
        if let Some(handle) = interrupt.take() {
            let _ = handle.shutdown();
        }
    }
    match event {
        UiEv::Key { name, mods, down: true } => p.key_press(&name, mods, now),
        UiEv::Key { name, down: false, .. } => {
            p.key_release(&name, now);
            vec![]
        }
        UiEv::Activate(id) => p.activate(&id, now),
        UiEv::Hover(id) => p.hover(id.as_deref()),
        UiEv::FocusLost => p.focus_lost(),
        UiEv::CloseRequest => p.close(),
        UiEv::Tick => {
            on_tick(p);
            vec![]
        }
    }
}

/// `true`: this process holds the clipboard
async fn events(mut ui: PanelUi, rx: async_channel::Receiver<Msg>, jobs: mpsc::Sender<Effect>) -> bool {
    let mut panel = Panel::new();
    let mut offers = false;
    let mut interrupt = None;
    let mut timer: Option<glib::SourceId> = None;
    while let Ok(msg) = rx.recv().await {
        let now = Instant::now();
        let effects = match msg {
            Msg::Ready(target, meta, handle) => {
                interrupt = Some(handle);
                ui.shell.set_lock_off(meta["lock_off"] == true);
                let effects = if meta["handoff"] == true {
                    let source = match meta["source"].as_str() {
                        Some("question") => Source::Question,
                        Some("clipboard") => Source::Clipboard,
                        _ => Source::Selection,
                    };
                    panel.open_with(source, meta["preselect"].as_str(), None, target, now)
                } else {
                    panel.toggle(target, now)
                };
                // A verified, focused window is mandatory even for a fast grab.
                panel.visible = true;
                ui.shell.show(dictate_gtk_panel::Source::Actions);
                ui.render(&panel);
                effects
            }
            Msg::Closed(reason) => panel.link_closed(&reason, now),
            Msg::Panel(ev) => handle_ui_event(&mut panel, &mut interrupt, ev, now, |p| {
                ui.update_secs(p);
                ui.shell.fit_pending();
                if p.phase == Phase::Result && !ui.copied_shown() {
                    ui.render(p);
                }
            }),
            Msg::Grab(gen, res, question) => {
                if let Err(e) = &res {
                    if e == dictate_socket::panel::CLIPBOARD_PASSWORD {
                        info!("text actions: grab failed: The clipboard holds a password");
                    } else {
                        info!("text actions: grab failed");
                    }
                }
                panel.question = question.as_str().into();
                panel.grab_done(gen, res, now)
            }
            Msg::Run(gen, run_gen, ev) => panel.run_event(gen, run_gen, ev, now),
            Msg::Copy(gen, block, res) => {
                let done = res.is_ok() && gen == panel.gen();
                let effects = panel.copied(gen, block, res);
                if let Some(i) = block.filter(|_| done) {
                    ui.block_copied(i, &panel);
                }
                effects
            }
            Msg::Replaced(gen, res) => panel.replaced(gen, res, now),
            Msg::ReplaceEnded(outcome, reason) => panel.replace_ended(outcome, &reason, now),
            Msg::Idle => panel.tick(now),
        };
        let mut effects = std::collections::VecDeque::from(effects);
        while let Some(e) = effects.pop_front() {
            match e {
                Effect::CopyHere { gen, text } => {
                    let res = copy_here(SecretText::new(text));
                    offers |= res.is_ok();
                    effects.extend(panel.copied_here(gen, res));
                }
                Effect::Show => ui.shell.show(dictate_gtk_panel::Source::Actions),
                Effect::Hide => ui.shell.hide(),
                Effect::Render => ui.render(&panel),
                Effect::Stream => ui.stream(&panel),
                Effect::Scroll(s) => ui.shell.scroll(s),
                Effect::Highlight => ui.highlight(&panel),
                Effect::Notice(_) => {}
                job => {
                    // the worker is gone only when there was no session at all
                    if jobs.send(job).is_err() && !panel.is_open() {
                        return offers;
                    }
                }
            }
        }
        if let Some(old) = timer.take() {
            old.remove();
        }
        if !panel.is_open() {
            break;
        }
        if let Some(at) = panel.next_deadline() {
            let tx = ui.tx.clone();
            timer = Some(glib::timeout_add_local(at.saturating_duration_since(Instant::now()).max(Duration::from_millis(1)), move || {
                let _ = tx.try_send(Msg::Idle);
                glib::ControlFlow::Continue
            }));
        }
    }
    offers
}

fn main() {
    dictate_socket::no_core_dump();
    dictate_guard::panic_report::install();
    let filter = tracing_subscriber::EnvFilter::try_from_env("DICTATE_LOG").unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_ansi(false).with_env_filter(filter).with_writer(std::io::stderr).init();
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
    let shell = Shell::new(tx.clone(), palette::Palette::load(&palette::path()).0, niri::NiriSizer);
    let ui = PanelUi { shell, doc: None, hint: None, copied: Default::default() };
    let io = std::thread::spawn(move || {
        worker(secret, tx.clone(), work);
        let _ = tx.try_send(Msg::Closed("hangup".into()));
    });
    if glib::MainContext::default().block_on(events(ui, rx, jobs)) {
        offer_until_replaced();
    }
    let _ = io.join();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::net::UnixStream;

    /// Review of PR #104, P2: losing focus closes the panel and shuts down the session socket immediately.
    #[test]
    fn focus_loss_closes_panel_and_shuts_down_session_socket() {
        let now = Instant::now();
        let mut panel = Panel::new();
        panel.toggle(Target::default(), now);
        panel.visible = true;
        assert!(panel.is_open());

        let (client, mut peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut interrupt = Some(Interrupt::from_stream(client));

        let effects = handle_ui_event(&mut panel, &mut interrupt, UiEv::FocusLost, now, |_| {});
        assert!(!panel.is_open(), "focus loss must close the panel");
        assert!(effects.contains(&Effect::Hide), "focus loss must hide the window: {effects:?}");
        assert!(effects.contains(&Effect::Clear), "focus loss must clear the selection: {effects:?}");
        assert!(interrupt.is_none(), "focus loss must consume the interrupt handle");
        assert_eq!(peer.read(&mut [0]).unwrap(), 0, "focus loss must shut down the session socket");
    }

    /// While a Replace runs the focus goes to its target: the panel and its session stay, or the text would be lost
    #[test]
    fn focus_loss_from_a_replace_on_changes_nothing() {
        let now = Instant::now();
        let mut panel = Panel::new();
        panel.toggle(Target { window: Some(7), app_id: None }, now);
        panel.visible = true;
        let grab = serde_json::json!({"id": "1", "replace_ok": true, "actions": [{"key": "r", "name": "rephrase", "label": "Rephrase", "output": "replace", "allowed": true}]});
        panel.grab_done(1, Ok(GrabInfo::from_json(&grab, String::new()).unwrap()), now);
        let mut at = now;
        let mut later = || {
            at += Duration::from_secs(2);
            at
        };
        panel.activate("action:rephrase", later());
        panel.run_event(1, 1, RunEv::Result { output: "replace".into(), truncated: false, note: None, text: "new".into(), diff: vec![] }, later());
        assert!(matches!(panel.activate("replace", later())[0], Effect::Replace { .. }));
        let (client, _peer) = UnixStream::pair().unwrap();
        let mut interrupt = Some(Interrupt::from_stream(client));
        assert!(handle_ui_event(&mut panel, &mut interrupt, UiEv::FocusLost, later(), |_| {}).is_empty());
        assert!(panel.is_open() && interrupt.is_some());
        // it may not be in the window: the user looks there, and the text is still here
        panel.replaced(1, Answer::Follows, later());
        assert!(panel.replace_ended(Outcome::Unclear, "it was stopped", later()).contains(&Effect::Show));
        assert!(handle_ui_event(&mut panel, &mut interrupt, UiEv::FocusLost, later(), |_| {}).is_empty());
        assert!(panel.is_open() && interrupt.is_some());
        // the user closes it all the same
        assert!(handle_ui_event(&mut panel, &mut interrupt, UiEv::CloseRequest, later(), |_| {}).contains(&Effect::Clear));
        assert!(!panel.is_open() && interrupt.is_none());
    }

    /// What the panel may say about the text after each way a request can end
    #[test]
    fn only_a_refusal_or_a_session_that_was_over_is_certain() {
        let lost = || LinkErr::Closed("hangup".into());
        assert_eq!(answer(false, Ok(true)), Answer::Follows);
        assert_eq!(answer(false, Ok(false)), Answer::Taken);
        assert_eq!(answer(false, Err(LinkErr::Refused("no".into()))), Answer::Refused("no".into()));
        assert_eq!(answer(false, Err(lost())), Answer::Lost);
        assert_eq!(answer(false, Err(LinkErr::Broken("no reply".into()))), Answer::Lost);
        assert!(matches!(answer(true, Err(lost())), Answer::Refused(_)), "nothing was sent");
    }

    /// Review of PR #104, N2: focus loss interrupts an in-flight `read` on the session socket immediately so the
    /// worker unblocks and the overlay sees the hang-up without waiting for `REPLY_WAIT`.
    #[test]
    fn focus_loss_interrupts_an_in_flight_panel_read() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        let dir = std::env::temp_dir().join(format!("dictate-actions-panel-n2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("ui.sock");
        let listener = UnixListener::bind(&sock).unwrap();

        let (in_flight_tx, in_flight_rx) = mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut r = BufReader::new(stream);
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            assert!(line.contains("\"panel_open\""), "{line}");
            writeln!(r.get_ref(), r#"{{"ok":true,"session":1}}"#).unwrap();
            line.clear();
            r.read_line(&mut line).unwrap();
            assert!(line.contains("\"read\""), "{line}");
            in_flight_tx.send(()).unwrap();
            line.clear();
            r.read_line(&mut line).unwrap()
        });

        let mut link = Link::launched(&sock, SecretText::new("0".repeat(64)), |_| {}).unwrap();
        let mut interrupt = Some(link.interrupt_handle().unwrap());
        let now = Instant::now();
        let mut panel = Panel::new();
        panel.toggle(Target::default(), now);
        panel.visible = true;

        let started = Instant::now();
        let worker = std::thread::spawn(move || link.read());
        in_flight_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let effects = handle_ui_event(&mut panel, &mut interrupt, UiEv::FocusLost, now, |_| {});
        assert!(!panel.is_open());
        assert!(effects.contains(&Effect::Hide));

        let read_res = worker.join().unwrap();
        assert_eq!(read_res.err(), Some(LinkErr::Closed("hangup".into())));
        assert!(started.elapsed() < Duration::from_secs(5), "in-flight read must abort promptly on focus loss");
        assert_eq!(server.join().unwrap(), 0, "the overlay socket must see the hang-up");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
