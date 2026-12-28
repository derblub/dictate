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

//! `dictate-palette-panel`: the window of the command palette and the executor of the command it chooses (block 10c-2;
//! until block 10c-1 this was the built-in palette of `dictate-ui`). `dictate-palette open --from-overlay` execs it with
//! the launch ticket on stdin; the overlay (`dictate-ui`) admits it on `ui.sock` as a session of `kind = "palette"`. It
//! runs as a child of `dictate-ui.service` and inherits its sandbox, so the short-runners (`pactl`, `playerctl`,
//! `systemctl`, `loginctl`, `noctalia msg`) stay under it.
//!
//! **Order** (decision of 9c-2b-2, S3/S4/N1): read the ticket from stdin, capture the focused window and the context while the
//! own window is not mapped ([`pal_host::NiriHost::opened`]), build the hidden GTK window, `panel_open` on `ui.sock`, present
//! after the admission, then tell the overlay the window is shown (`shown`, so that its focus check runs within the
//! deadline). Closing on focus loss, `close`, lock and screenshot vanish are in [`events`].
//!
//! **Threads:** the main thread (GTK) owns the automaton and the window and never waits for a reply. One worker owns the
//! session socket ([`dictate_socket::panel::Link`]): `shown`, `leaving`, `voice_cancel`, `notice`, `handoff` and the execution
//! of a command, in the order they were asked, so a `leaving` always comes before the screenshot tool starts. Two lanes
//! ([`pal`]) talk to `dictate-palette.sock` directly. The events the overlay pushes (the recording) are handed to the
//! main thread at once ([`Msg::Voice`]); nothing is done on the reader thread of the link (review of 10c-1, N7).
//!
//! **No network, no key file, no clipboard, no selection:** this process never reads PRIMARY or CLIPBOARD, and links no
//! HTTP, TLS or AI crate (`scripts/deps-policy.txt`). Input, window titles, candidates, targets and answers are never
//! logged. The `argv` of a candidate comes from `dictate-palette` and is run as it is (documented trust, `docs/interfaces/palette.md`).

mod niri;
mod pal;
mod pal_host;
mod pal_view;
mod panel;
#[cfg(test)]
#[path = "../../../tests/source_scan/mod.rs"]
mod source_scan;
#[cfg(test)]
mod test_dir;

use dictate_gtk_kit::programs::Programs;
use dictate_gtk_panel::{UiEv, APP_ID};
use dictate_guard::{wipe, wipe_bytes, SecretText};
use dictate_palette_panel::cmdpal::{self, CmdPal, Lane, VoicePhase};
use dictate_palette_panel::pal_context;
use dictate_palette_panel::pal_exec::{self, Candidate, ExecCtx, Guarded, Outcome};
use dictate_socket::panel::{Event, Handoff, Interrupt, Link, LinkErr, KIND_PALETTE};
use gtk::glib;
use gtk::prelude::*;
use pal::{PalIo, PalMsg};
use pal_host::NiriHost;
use panel::PanelUi;
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tracing::{debug, info};

/// What the main thread hears
pub enum Msg {
    /// The overlay admitted the session (its reply to `panel_open`) and the handle that ends it
    Ready(Value, Interrupt),
    Panel(UiEv),
    /// The input line changed by the user
    PalChanged,
    /// The panel is transparent (`gen` of the vanish)
    Vanished(u64),
    Pal(PalMsg),
    /// The overlay pushed an event of the palette's recording
    Voice(Event),
    /// The inputs of earlier windows that the overlay remembers (the reply to a verified `shown`), oldest first
    History(Vec<SecretText>),
    /// The command was accepted by niri or the program (before `pal_chosen`; ends a vanish)
    Accepted {
        run: u64,
    },
    /// The command `run` is done; `note`: what the overlay shows (the message may carry names: never in the log)
    Executed {
        run: u64,
        intent: &'static str,
        kind: &'static str,
    },
    /// The session ended (the overlay ended it, a request got no answer, or the window was refused)
    Closed(String),
    /// The deadline of the automaton
    Timer,
}

/// What the worker does on the session socket and in the executor, in order
enum Job {
    Shown,
    /// The window is gone; `input` is the input line of the command that was chosen (the overlay keeps it for the next
    /// windows, once)
    Leaving(Option<SecretText>),
    VoiceCancel,
    Execute {
        run: u64,
        cand: Box<Candidate>,
        ctx: ExecCtx,
        prior_app: Option<String>,
    },
    Close,
}

fn socket_path() -> Option<PathBuf> {
    std::env::var_os("DICTATE_UI_SOCKET")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()).map(|p| p.join("dictate/ui.sock")))
}

/// The reason of an ended session as the log may carry it: one of the fixed names of the overlay and of this end, anything
/// else (the text of a refusal, or of a program that is not the overlay) is `other`, never copied (review of PR 110)
fn logged_reason(why: &str) -> &'static str {
    ["locked", "another_panel", "idle", "no_window", "hangup", "broken", "done"].into_iter().find(|r| *r == why).unwrap_or("other")
}

fn reason(e: LinkErr) -> String {
    match e {
        LinkErr::Refused(msg) => msg,
        LinkErr::Closed(r) => r,
        _ => "The command palette was closed".into(),
    }
}

/// The result of an execution for the overlay: a notice, a handoff or nothing (`close` ends the session afterwards)
fn deliver(link: &mut Link, outcome: Outcome, cand: &Candidate, ctx: &ExecCtx, prior_app: Option<String>) -> &'static str {
    let kind = outcome.kind();
    let res = match outcome {
        Outcome::Done(None) => Ok(()),
        Outcome::Done(Some(n)) => link.notice(SecretText::new(n.to_string()), false),
        Outcome::Failed(m) => link.notice(SecretText::new(format!("Command palette: {m}")), true),
        Outcome::Handoff(h) => {
            let handoff = Handoff { kind: h.to_kind(), window: ctx.prior_focus, app: prior_app, target_id: SecretText::new(cand.target_id.clone()) };
            match link.handoff(handoff) {
                // the overlay kept the session (a refused handoff): say why, the user sees nothing otherwise
                Err(LinkErr::Refused(why)) => link.notice(SecretText::new(format!("Command palette: {why}")), true),
                other => other,
            }
        }
    };
    if let Err(e) = res {
        // only the kind of the failure (a reason may carry words of the overlay, never content)
        info!(
            "palette: the overlay did not take the result of {} ({})",
            cand.intent.name(),
            match e {
                LinkErr::NotRunning => "not running",
                LinkErr::Refused(_) => "refused",
                LinkErr::Closed(_) => "closed",
                LinkErr::Broken(_) => "broken",
            }
        );
    }
    kind
}

/// What the worker asks of the overlay's session (a fake in the tests)
trait Overlay {
    fn shown(&mut self) -> Result<Vec<SecretText>, LinkErr>;
    fn leaving(&mut self, input: Option<SecretText>) -> Result<(), LinkErr>;
    fn voice_cancel(&mut self) -> Result<(), LinkErr>;
}

impl Overlay for Link {
    fn shown(&mut self) -> Result<Vec<SecretText>, LinkErr> {
        Link::shown(self)
    }
    fn leaving(&mut self, input: Option<SecretText>) -> Result<(), LinkErr> {
        Link::leaving(self, input)
    }
    fn voice_cancel(&mut self) -> Result<(), LinkErr> {
        Link::voice_cancel(self)
    }
}

/// Runs one command (`run` number, candidate, context, the window before) and says what became of it
type RunCommand<'a, L> = dyn FnMut(&mut L, u64, Box<Candidate>, ExecCtx, Option<String>) -> &'static str + 'a;

/// The kind of an `Executed` for a command that was queued and not run
const NOT_RUN: &str = "not run, the session is gone";

/// The commands of the window, in the order of the user, against the overlay's session. A command runs only while the
/// overlay has verified the window (`shown` was answered) and the session is still there: a refused check, an answer
/// that never came, a session that the overlay ended (`ended`, set by the reader thread of the link) or a request that
/// found it lost revokes it, and every command that is queued then or later is dropped without running anything, not
/// even `pal_chosen` (review of PR 110, finding 1). `run` runs one command and says what became of it
fn serve<L: Overlay>(link: &mut L, jobs: &mpsc::Receiver<Job>, ended: &AtomicBool, tx: &async_channel::Sender<Msg>, run: &mut RunCommand<L>) {
    let (mut verified, mut revoked, mut left) = (false, false, false);
    for job in jobs {
        match job {
            Job::Shown => match link.shown() {
                Ok(history) => {
                    verified = true;
                    let _ = tx.send_blocking(Msg::History(history));
                }
                Err(e) => {
                    revoked = true;
                    let _ = tx.send_blocking(Msg::Closed(reason(e)));
                }
            },
            // The input of the chosen command only from a verified, not revoked window. A second `leaving` goes out only for
            // it (the overlay frees everything at the first one, and takes the input once)
            Job::Leaving(input) => {
                let input = if verified && !revoked { input } else { None };
                if left && input.is_none() {
                    continue;
                }
                left = true;
                // any refusal counts: the panel cannot tell what the overlay no longer allows it (review of PR 110)
                revoked |= link.leaving(input).is_err();
            }
            Job::VoiceCancel => revoked |= link.voice_cancel().is_err(),
            Job::Execute { run: n, cand, ctx, prior_app } => {
                let intent = cand.intent.name();
                let kind = if verified && !revoked && !ended.load(Ordering::SeqCst) { run(link, n, cand, ctx, prior_app) } else { NOT_RUN };
                let _ = tx.send_blocking(Msg::Executed { run: n, intent, kind });
            }
            Job::Close => break,
        }
        if revoked {
            // the command that runs now stops at its next step as well (`Guarded`), not only the ones that wait
            ended.store(true, Ordering::SeqCst);
        }
    }
}

fn worker(
    secret: SecretText,
    programs: Programs,
    tx: async_channel::Sender<Msg>,
    jobs: mpsc::Receiver<Job>,
    ep: std::sync::Arc<Result<dictate_socket::client::Endpoint, String>>,
) {
    let Some(sock) = socket_path() else {
        let _ = tx.send_blocking(Msg::Closed("no socket of the overlay".into()));
        return;
    };
    let ended = std::sync::Arc::new(AtomicBool::new(false));
    let (closed, events, gone) = (tx.clone(), tx.clone(), ended.clone());
    let link = Link::launched_as(
        &sock,
        KIND_PALETTE,
        secret,
        move |why| {
            gone.store(true, Ordering::SeqCst);
            let _ = closed.try_send(Msg::Closed(why.to_string()));
        },
        // N7: only hand the event to the main loop; the reader thread of the link must not wait for the window
        move |event| {
            let _ = events.try_send(Msg::Voice(event));
        },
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
    let sender = tx.clone();
    serve(&mut link, &jobs, &ended, &tx, &mut |link, run, cand, ctx, prior_app| {
        let mut accepted = || {
            let _ = sender.send_blocking(Msg::Accepted { run });
            pal::chosen(&ep, cand.intent.name(), &cand.target_id);
        };
        let outcome = match NiriHost::session() {
            Ok(host) => {
                let mut host = Guarded::new(host.revoked_by(ended.clone()), &ended);
                pal_exec::execute(&cand, &ctx, &programs, &mut host, &mut accepted)
            }
            Err(_) => Outcome::Failed("niri is not reachable".into()),
        };
        deliver(link, outcome, &cand, &ctx, prior_app)
    });
    link.close();
}

/// Route a window event into the automaton. Losing the focus or a close request first tells the overlay that the panel
/// is leaving (it stops pushing the recording at once, review of 10c-1, N1), then the automaton closes
fn route_event(p: &mut CmdPal, ev: UiEv, now: Instant, jobs: &mut Vec<Job>) -> Vec<cmdpal::Effect> {
    match ev {
        UiEv::Key { name, mods, down: true } => p.key_press(&name, mods, now),
        UiEv::Key { name, down: false, .. } => {
            p.key_release(&name, now);
            vec![]
        }
        // the ids name only indices (`row:3`)
        UiEv::Activate(id) => {
            debug!("palette: click {id}");
            p.activate(&id, now)
        }
        UiEv::Hover(id) => p.hover(id.as_deref()),
        UiEv::FocusLost => {
            info!("palette: panel lost the focus, closing");
            jobs.push(Job::Leaving(None));
            p.focus_lost()
        }
        UiEv::CloseRequest => {
            jobs.push(Job::Leaving(None));
            p.close()
        }
        UiEv::Tick => vec![],
    }
}

/// A real loss of the focus or a close request, before any command was chosen: the panel hangs up at once instead of
/// waiting for a request that may be in flight (the overlay's check of the window takes up to three seconds). With a
/// command in flight the window hides on purpose, and the result is still delivered (review of PR 110, finding 1)
fn hangs_up_at_once(ev: &UiEv, running: u32, open: bool) -> bool {
    open && running == 0 && matches!(ev, UiEv::FocusLost | UiEv::CloseRequest)
}

fn phase_of(s: dictate_socket::panel::VoiceState) -> Option<VoicePhase> {
    use dictate_socket::panel::VoiceState as S;
    match s {
        S::Loading => Some(VoicePhase::Loading),
        S::Listening => Some(VoicePhase::Listening),
        S::Finalizing => Some(VoicePhase::Finalizing),
        S::Idle => None,
    }
}

async fn events(
    mut ui: PanelUi,
    rx: async_channel::Receiver<Msg>,
    jobs: mpsc::Sender<Job>,
    io: PalIo,
    prior_focus: Option<(u64, Option<String>)>,
    context: Option<SecretText>,
) -> Option<Interrupt> {
    let mut pal = CmdPal::new();
    let mut ctx = context;
    let mut interrupt: Option<Interrupt> = None;
    let mut timer = Deadline::default();
    let mut running: u32 = 0;
    let mut opened = false;
    let tx = ui.tx.clone();
    while let Ok(msg) = rx.recv().await {
        let now = Instant::now();
        let mut out: Vec<Job> = Vec::new();
        let effects = match msg {
            Msg::Ready(meta, handle) => {
                interrupt = Some(handle);
                ui.set_lock_off(meta["lock_off"] == true);
                opened = true;
                info!(
                    "palette: opening (window {}, context {})",
                    if prior_focus.is_some() { "known" } else { "unknown" },
                    if ctx.is_some() { "known" } else { "missing" }
                );
                pal.open(now)
            }
            Msg::Closed(why) => {
                info!("palette: session ended ({})", logged_reason(&why));
                interrupt = None;
                pal.close()
            }
            Msg::Panel(UiEv::Tick) => {
                ui.update_pal_secs(&pal, now);
                ui.fit_pending();
                vec![]
            }
            Msg::Panel(ev) => {
                if hangs_up_at_once(&ev, running, pal.is_open()) {
                    if let Some(h) = interrupt.take() {
                        info!("palette: focus lost or closed before a command, hanging up");
                        let _ = h.shutdown();
                    }
                }
                route_event(&mut pal, ev, now, &mut out)
            }
            Msg::PalChanged => {
                if pal.is_open() {
                    let mut text = ui.pal_entry.text().to_string();
                    let e = pal.text_changed(&text, now);
                    wipe(&mut text);
                    e
                } else {
                    vec![]
                }
            }
            Msg::Vanished(gen) => pal.vanished(gen, now),
            Msg::Pal(PalMsg::Reply { lane, gen, seq, res }) => match (lane, res) {
                (Lane::Resolve, Ok(mut v)) => pal.resolve_reply(gen, seq, Ok(&*v.value_mut()), now),
                (Lane::Resolve, Err(e)) => pal.resolve_reply(gen, seq, Err(e), now),
                (Lane::Ask, Ok(mut v)) => pal.ask_reply(gen, seq, Ok(&*v.value_mut()), now),
                (Lane::Ask, Err(e)) => pal.ask_reply(gen, seq, Err(e), now),
            },
            Msg::History(earlier) => {
                info!("palette: {} earlier entries", earlier.len());
                pal.load_history(earlier.iter().map(|t| t.as_str().to_string()).collect());
                vec![]
            }
            Msg::Voice(ev) => match ev {
                Event::VoiceState(s) => pal.voice_state(phase_of(s)),
                Event::VoicePartial { stable, tail } => pal.voice_partial(stable.as_str(), tail.as_str()),
                Event::VoiceLevel(l) => pal.voice_level(l),
                Event::VoiceFinal { text } => {
                    info!("palette: final of {} chars", text.as_str().chars().count());
                    pal.voice_final(text.as_str(), now)
                }
                // the end of a Replace goes to the text actions alone
                Event::Replaced { .. } => vec![],
            },
            // niri or the program took the command: a vanish closes now (decision 17), nothing else
            Msg::Accepted { run } => pal.ran(run),
            Msg::Executed { run, intent, kind } => {
                info!("palette: {intent} {kind}");
                running = running.saturating_sub(1);
                // a vanish whose acceptance did not come (an error): close now
                pal.ran(run)
            }
            Msg::Timer => pal.tick(now),
        };
        io.set_gen(pal.gen());
        for e in effects {
            use cmdpal::Effect as E;
            match e {
                E::Show => {
                    ui.show();
                    // after the window is presented: the overlay checks the focus of the own window (order rule)
                    if opened {
                        out.push(Job::Shown);
                        opened = false;
                    }
                }
                E::Hide => {
                    ui.hide();
                    // the context (window titles) is overwritten; the focus stays for a following `Execute`
                    ctx = None;
                    // the overlay frees the dictation and the text output now, not when the command is done (it may take
                    // seconds): `leaving` also cancels a recording that was claimed and has not begun (review of PR 110, 2)
                    out.push(Job::Leaving(None));
                }
                E::Render => ui.render_pal(&pal, Instant::now()),
                E::Highlight => ui.highlight_pal(&pal),
                E::VoiceText => ui.pal_voice_text(&pal),
                E::SetInput(mut t) => {
                    ui.set_pal_text(&t);
                    wipe(&mut t);
                }
                E::Resolve { gen, seq, input } => io.request(Lane::Resolve, gen, seq, input, ctx.clone()),
                E::Ask { gen, seq, input } => io.request(Lane::Ask, gen, seq, input, ctx.clone()),
                E::Hangup { lane, seq } => io.hangup(lane, seq),
                E::Execute { cand, confirmed, prefs, via, run, late, remembered } => {
                    info!(
                        "palette: run {} ({}{}{})",
                        cand.intent.name(),
                        if via == cmdpal::Via::Key { "key" } else { "mouse" },
                        if confirmed { ", confirmed" } else { "" },
                        if late { ", panel not repainted in time" } else { "" }
                    );
                    running += 1;
                    // the input line goes to the overlay's history before the command starts (once, with `leaving`)
                    out.push(Job::Leaving(remembered.map(SecretText::new)));
                    out.push(Job::Execute {
                        run,
                        cand,
                        ctx: ExecCtx { prior_focus: prior_focus.as_ref().map(|f| f.0), prefs, confirmed },
                        prior_app: prior_focus.as_ref().and_then(|f| f.1.clone()),
                    });
                }
                // vanish (decision 17): the panel turns transparent, the shell reports `Vanished`. The overlay hears
                // `leaving` first (the worker keeps the order), before the screenshot tool can start
                E::Vanish { gen } => {
                    out.push(Job::Leaving(None));
                    ui.vanish(gen);
                }
                // Esc during the recording, or closing: cancel it (the overlay drops a late `final`)
                E::VoiceCancel => out.push(Job::VoiceCancel),
            }
        }
        io.set_gen(pal.gen());
        for j in out {
            if jobs.send(j).is_err() {
                return interrupt;
            }
        }
        timer.cancel();
        if !pal.is_open() && running == 0 {
            break;
        }
        if let Some(at) = pal.next_deadline() {
            timer.arm(at.saturating_duration_since(Instant::now()), &tx);
        }
    }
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

/// The search path of the programs that the palette's commands run: the one of the session, or in a test run
/// (`--fake-programs DIR`, passed on by `dictate-palette open --from-overlay`) only that folder: absolute, UTF-8 and
/// present, else an error (`Programs::with_dirs` would drop a bad folder silently, and an empty search path would look
/// like a test). The one place of this program that reads the real search path
fn programs_of(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<Programs, String> {
    let Some(first) = args.next() else { return Ok(Programs::session()) };
    if first != "--fake-programs" {
        return Err(format!("unknown argument {}", first.to_string_lossy()));
    }
    let dir = PathBuf::from(args.next().ok_or("--fake-programs needs a folder")?);
    if let Some(extra) = args.next() {
        return Err(format!("unknown argument {}", extra.to_string_lossy()));
    }
    if !dir.is_absolute() || dir.to_str().is_none() {
        return Err(format!("--fake-programs needs an absolute UTF-8 path, not {}", dir.display()));
    }
    if !dir.is_dir() {
        return Err(format!("--fake-programs: {} is not a directory", dir.display()));
    }
    info!("palette programs only from {} (test mode)", dir.display());
    Ok(Programs::with_dirs([dir]).confined())
}

fn main() {
    dictate_socket::no_core_dump();
    dictate_guard::panic_report::install();
    let filter = tracing_subscriber::EnvFilter::try_from_env("DICTATE_LOG").unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_ansi(false).with_env_filter(filter).with_writer(std::io::stderr).init();
    // the arguments before anything else: a folder for tests that fails never falls back to the real search path
    let programs = match programs_of(std::env::args_os().skip(1)) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("dictate-palette-panel: {e}");
            std::process::exit(2);
        }
    };
    let mut bytes = vec![0; 64];
    if std::io::stdin().read_exact(&mut bytes).is_err() || !bytes.iter().all(u8::is_ascii_hexdigit) {
        wipe_bytes(&mut bytes);
        return;
    }
    let secret = SecretText::new(String::from_utf8(bytes).unwrap());
    // the focus and the context while the own window is not mapped: it is never in them, and the overlay's ticket
    // timeout is 10 s
    let (prior_focus, context) = match NiriHost::session() {
        Ok(h) => {
            let (focus, ctx) = h.opened();
            (focus, ctx.ok().map(SecretText::new))
        }
        Err(_) => (None, None),
    };
    glib::set_prgname(Some(APP_ID));
    if gtk::init().is_err() {
        return;
    }
    let (tx, rx) = async_channel::unbounded();
    let (jobs, work) = mpsc::channel();
    let palette = dictate_gtk_kit::palette::Palette::load(&dictate_gtk_kit::palette::path()).0;
    let ui = PanelUi::new(tx.clone(), palette);
    let ep = pal::endpoint();
    let io = PalIo::spawn(ep, tx.clone());
    let ep = io.endpoint();
    let w_tx = tx.clone();
    let (done_tx, done) = mpsc::channel::<()>();
    let worker_thread = std::thread::spawn(move || {
        worker(secret, programs, w_tx.clone(), work, ep);
        let _ = w_tx.try_send(Msg::Closed("done".into()));
        let _ = done_tx.send(());
    });
    let handle = glib::MainContext::default().block_on(events(ui, rx, jobs, io, prior_focus, context));
    // the worker says goodbye politely (`close`); an overlay that hangs must not keep the process
    if done.recv_timeout(Duration::from_secs(1)).is_err() {
        if let Some(h) = handle {
            let _ = h.shutdown();
        }
    }
    let _ = worker_thread.join();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::ffi::OsString;

    fn args(a: &[&str]) -> impl Iterator<Item = OsString> {
        a.iter().map(OsString::from).collect::<Vec<_>>().into_iter()
    }

    /// `--fake-programs` is the one way to another search path, and a folder that is not usable ends the program: it
    /// never falls back to the real search path
    #[test]
    fn the_search_path_is_the_session_or_one_existing_absolute_folder() {
        assert_eq!(programs_of(args(&[])).unwrap(), Programs::session());
        let dir = TestDir::new("panel-fake-programs");
        let d = dir.path().to_str().unwrap();
        assert_eq!(programs_of(args(&["--fake-programs", d])).unwrap(), Programs::with_dirs([dir.path().to_path_buf()]).confined());
        for bad in [
            vec!["--fake-programs"],
            vec!["--fake-programs", "relative"],
            vec!["--fake-programs", "/does/not/exist/at/all"],
            vec!["--fake-programs", d, "more"],
            vec!["--other"],
            vec!["extra"],
        ] {
            assert!(programs_of(args(&bad)).is_err(), "{bad:?}");
        }
    }

    /// Review of PR 110, finding 1 (recheck): every side effect of a command goes through a host that stops once the session
    /// is gone, and a revocation that the worker finds itself (a refused check, a lost session) ends it for the command
    /// that runs as well as for the ones that wait
    #[test]
    fn the_worker_guards_every_side_effect_and_shares_the_revocation() {
        let src = include_str!("main.rs");
        let src = &src[..src.find("#[cfg(test)]\nmod tests {").unwrap()];
        let worker = &src[src.find("fn worker(").unwrap()..];
        assert!(
            worker.contains("Guarded::new(host.revoked_by(ended.clone()), &ended)"),
            "the real host is wrapped in Guarded and stops its actions at the connect"
        );
        let serve_src = &src[src.find("fn serve<").unwrap()..src.find("fn worker(").unwrap()];
        assert!(serve_src.contains("ended.store(true, Ordering::SeqCst)"), "a revocation of the worker is the end for the running command");
        let (job_tx, job_rx) = mpsc::channel();
        for j in [Job::Shown, execute(1), Job::Close] {
            job_tx.send(j).unwrap();
        }
        let ended = AtomicBool::new(false);
        let (tx, _rx) = async_channel::unbounded();
        let mut l = Fake::new();
        l.shown = Err(LinkErr::Refused("no".into()));
        serve(&mut l, &job_rx, &ended, &tx, &mut |_, _, _, _, _| "done");
        assert!(ended.load(Ordering::SeqCst), "a refused window ends the session for a running command as well");
    }

    /// Review of PR 110, finding 4: the history of the overlay reaches the automaton from the reply to `shown`, and the
    /// input of the chosen command goes back with `leaving`, once, before the command starts and only from a verified,
    /// not revoked window
    #[test]
    fn the_input_of_the_chosen_command_goes_to_the_overlay_with_leaving() {
        // verified: the earlier inputs come in, and the input follows the plain `leaving` of the hide
        let mut l = Fake::new();
        l.history = vec!["one", "two"];
        let jobs = vec![Job::Shown, Job::Leaving(None), Job::Leaving(Some(SecretText::new("open firefox".into()))), execute(1)];
        let (ran, told) = served(&mut l, false, jobs);
        assert_eq!(ran, [1]);
        assert_eq!(told[0], "history 2");
        assert_eq!(l.inputs, [None, Some("open firefox".to_string())], "the input once, after the first `leaving`");
        // nothing more once the input went: a later `leaving` that carries nothing is not sent again
        let mut l = Fake::new();
        served(&mut l, false, vec![Job::Shown, Job::Leaving(Some(SecretText::new("a".into()))), Job::Leaving(None), Job::Leaving(None)]);
        assert_eq!(l.inputs, [Some("a".to_string())]);
        // a window that was refused takes no input to the overlay, nor does a revoked one
        let mut l = Fake::new();
        l.shown = Err(LinkErr::Refused("no".into()));
        served(&mut l, false, vec![Job::Shown, Job::Leaving(Some(SecretText::new("secret input".into())))]);
        assert_eq!(l.inputs, [None], "only the plain `leaving` goes out");
        let mut l = Fake::new();
        l.leaving = Err(LinkErr::Closed("locked".into()));
        served(&mut l, false, vec![Job::Shown, Job::Leaving(None), Job::Leaving(Some(SecretText::new("secret input".into())))]);
        assert_eq!(l.inputs, [None]);
        // an input never reaches the log: the worker and the loop log counts, no text
        let src = include_str!("main.rs");
        let code = &src[..src.find("#[cfg(test)]\nmod tests {").unwrap()];
        for line in code.lines().filter(|l| l.contains("info!(") || l.contains("debug!(") || l.contains("warn!(")) {
            assert!(!line.contains("remembered") && !line.contains("input"), "{line}");
        }
    }

    /// Review of PR 110, finding 1 (recheck): any refusal of `leaving` or `voice_cancel` is a revocation, not only a lost
    /// session: the panel cannot tell what the overlay no longer allows it
    #[test]
    fn any_refusal_of_leaving_revokes_the_commands_that_wait() {
        let mut l = Fake::new();
        l.leaving = Err(LinkErr::Refused("not allowed".into()));
        let (ran, _) = served(&mut l, false, vec![Job::Shown, Job::Leaving(None), execute(1)]);
        assert!(ran.is_empty(), "{ran:?}");
    }

    /// Review of PR 110, finding 1 (recheck): a real loss of the focus or a close request before any command was chosen
    /// hangs up at once; with a command in flight the hiding is intended and the result is still delivered
    #[test]
    fn a_real_loss_of_the_focus_hangs_up_at_once() {
        assert!(hangs_up_at_once(&UiEv::FocusLost, 0, true));
        assert!(hangs_up_at_once(&UiEv::CloseRequest, 0, true));
        assert!(!hangs_up_at_once(&UiEv::FocusLost, 1, true), "a command runs: the window hides on purpose");
        assert!(!hangs_up_at_once(&UiEv::CloseRequest, 2, true));
        assert!(!hangs_up_at_once(&UiEv::FocusLost, 0, false), "not open: nothing to hang up");
        assert!(!hangs_up_at_once(&UiEv::Tick, 0, true));
        let src = include_str!("main.rs");
        let events = &src[src.find("async fn events(").unwrap()..src.find("struct Deadline").unwrap()];
        assert!(events.contains("hangs_up_at_once(") && events.contains("h.shutdown()"));
    }

    /// Review of PR 110: the log names only the fixed reasons; the words of a refusal or of another program never get in
    #[test]
    fn the_log_names_only_fixed_reasons() {
        for r in ["locked", "another_panel", "idle", "no_window", "hangup", "broken", "done"] {
            assert_eq!(logged_reason(r), r);
        }
        for foreign in ["", "Open the file secret.txt", "locked ", "x".repeat(10).as_str()] {
            assert_eq!(logged_reason(foreign), "other");
        }
    }

    /// The overlay's session of the tests: what it answers to `shown`, and what it was asked
    struct Fake {
        shown: Result<(), LinkErr>,
        history: Vec<&'static str>,
        leaving: Result<(), LinkErr>,
        asked: Vec<&'static str>,
        /// What each `leaving` carried
        inputs: Vec<Option<String>>,
    }

    impl Fake {
        fn new() -> Fake {
            Fake { shown: Ok(()), history: vec![], leaving: Ok(()), asked: vec![], inputs: vec![] }
        }
    }

    impl Overlay for Fake {
        fn shown(&mut self) -> Result<Vec<SecretText>, LinkErr> {
            self.asked.push("shown");
            clone_of(&self.shown).map(|()| self.history.iter().map(|h| SecretText::new((*h).into())).collect())
        }
        fn leaving(&mut self, input: Option<SecretText>) -> Result<(), LinkErr> {
            self.asked.push("leaving");
            self.inputs.push(input.map(|t| t.as_str().to_string()));
            clone_of(&self.leaving)
        }
        fn voice_cancel(&mut self) -> Result<(), LinkErr> {
            self.asked.push("voice_cancel");
            Ok(())
        }
    }

    fn clone_of(r: &Result<(), LinkErr>) -> Result<(), LinkErr> {
        match r {
            Ok(()) => Ok(()),
            Err(LinkErr::Refused(m)) => Err(LinkErr::Refused(m.clone())),
            Err(LinkErr::Closed(m)) => Err(LinkErr::Closed(m.clone())),
            Err(_) => Err(LinkErr::NotRunning),
        }
    }

    fn execute(run: u64) -> Job {
        let cand = Candidate::from_value(&serde_json::json!({
            "intent": {"intent": "view_workspace", "workspace": 3},
            "target": {"kind": "workspace", "id": 77},
            "display": "d",
            "detail": null,
            "score": 1.0,
            "class": "run",
            "target_id": "t"
        }))
        .unwrap();
        Job::Execute { run, cand: Box::new(cand), ctx: ExecCtx { prior_focus: None, prefs: Default::default(), confirmed: false }, prior_app: None }
    }

    /// What `serve` ran, and what it told the main loop (`Closed` reasons and the `kind` of each `Executed`)
    fn served(link: &mut Fake, ended: bool, jobs: Vec<Job>) -> (Vec<u64>, Vec<String>) {
        let (job_tx, job_rx) = mpsc::channel();
        for j in jobs {
            job_tx.send(j).unwrap();
        }
        job_tx.send(Job::Close).unwrap();
        let (tx, rx) = async_channel::unbounded();
        let mut ran = vec![];
        serve(link, &job_rx, &AtomicBool::new(ended), &tx, &mut |_, n, _, _, _| {
            ran.push(n);
            "done"
        });
        let mut told = vec![];
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::Closed(why) => told.push(format!("closed {why}")),
                Msg::Executed { run, kind, .. } => told.push(format!("executed {run} {kind}")),
                Msg::History(h) => told.push(format!("history {}", h.len())),
                _ => told.push("other".into()),
            }
        }
        (ran, told)
    }

    /// Review of PR 110, finding 1: a command that waits in the queue never runs when the overlay refused the window, when
    /// the check never was answered, when the session was lost before the answer to `leaving`, or when it ended; each
    /// is still reported as done to the main loop (so the panel can end), and none of them reaches `pal_chosen` (that
    /// happens only inside `run`)
    #[test]
    fn a_queued_command_is_dropped_when_the_window_was_refused_or_the_session_is_gone() {
        // verified: runs
        let mut l = Fake::new();
        let (ran, told) = served(&mut l, false, vec![Job::Shown, execute(1)]);
        assert_eq!((ran, told), (vec![1], vec!["history 0".to_string(), "executed 1 done".to_string()]));
        // the overlay refuses the window: the command typed during the check is dropped
        let mut l = Fake::new();
        l.shown = Err(LinkErr::Refused("The panel window does not have the focus".into()));
        let (ran, told) = served(&mut l, false, vec![Job::Shown, execute(1), execute(2)]);
        assert!(ran.is_empty(), "{ran:?}");
        assert_eq!(told[0], "closed The panel window does not have the focus");
        assert_eq!(&told[1..], [format!("executed 1 {NOT_RUN}"), format!("executed 2 {NOT_RUN}")]);
        // a command that was queued before any answer to `shown` (the check never ran): nothing runs
        let (ran, told) = served(&mut Fake::new(), false, vec![execute(1)]);
        assert!(ran.is_empty() && told == [format!("executed 1 {NOT_RUN}")]);
        // the lock (or any end) before the answer to `leaving`: the screenshot that waits behind it does not start
        let mut l = Fake::new();
        l.leaving = Err(LinkErr::Closed("locked".into()));
        let (ran, _) = served(&mut l, false, vec![Job::Shown, Job::Leaving(None), execute(1)]);
        assert!(ran.is_empty(), "{ran:?}");
        // the overlay ended the session (the reader thread of the link says so): nothing runs
        let (ran, told) = served(&mut Fake::new(), true, vec![Job::Shown, execute(1)]);
        assert!(ran.is_empty() && told == ["history 0".to_string(), format!("executed 1 {NOT_RUN}")]);
        // once revoked, always revoked: a later command does not run either
        let mut l = Fake::new();
        l.leaving = Err(LinkErr::Closed("hangup".into()));
        let (ran, _) = served(&mut l, false, vec![Job::Shown, Job::Leaving(None), execute(1), execute(2)]);
        assert!(ran.is_empty());
    }

    /// Review of PR 110, finding 2: the overlay hears `leaving` once, however often the window goes (hidden for a
    /// command, then the focus is lost)
    #[test]
    fn the_overlay_hears_leaving_once() {
        let mut l = Fake::new();
        served(&mut l, false, vec![Job::Shown, Job::Leaving(None), Job::Leaving(None), Job::VoiceCancel]);
        assert_eq!(l.asked, ["shown", "leaving", "voice_cancel"]);
    }

    /// Review of PR 110, finding 2: hiding the window for a command says `leaving` (the dictation and the text output are
    /// free at once), not only `voice_cancel`
    #[test]
    fn hiding_the_window_says_leaving_not_only_voice_cancel() {
        let src = include_str!("main.rs");
        let src = &src[..src.find("#[cfg(test)]\nmod tests {").unwrap()];
        let hide = &src[src.find("E::Hide => {").unwrap()..];
        let hide = &hide[..hide.find("E::Render").unwrap()];
        assert!(hide.contains("Job::Leaving") && !hide.contains("Job::VoiceCancel"), "{hide}");
    }

    /// Review of 10c-1, N1: the panel tells the overlay that it is leaving whenever its window loses the focus or is
    /// closed, before the automaton closes, so the overlay stops pushing the recording at once and does not rely on the
    /// session ending
    #[test]
    fn losing_the_focus_or_closing_tells_the_overlay_first() {
        for ev in [UiEv::FocusLost, UiEv::CloseRequest] {
            let mut jobs = vec![];
            let mut p = CmdPal::new();
            route_event(&mut p, ev, Instant::now(), &mut jobs);
            assert!(matches!(jobs.as_slice(), [Job::Leaving(None)]), "one `leaving`");
        }
        // an ordinary key or a tick tells it nothing
        let mut jobs = vec![];
        let mut p = CmdPal::new();
        route_event(&mut p, UiEv::Tick, Instant::now(), &mut jobs);
        route_event(&mut p, UiEv::Hover(None), Instant::now(), &mut jobs);
        assert!(jobs.is_empty());
    }

    /// A deadline that fired is not removed again (glib panics on the id of a source that is gone): the screenshot's
    /// `panel not repainted in time` is such a deadline, and the next event used to cancel it
    #[test]
    fn a_deadline_that_fired_is_cancelled_without_a_panic() {
        let (tx, rx) = async_channel::unbounded();
        // `timeout_add_local_once` attaches to the default context of the process
        let ctx = glib::MainContext::default();
        let _owner = ctx.acquire().expect("the default main context");
        {
            let mut d = Deadline::default();
            d.arm(Duration::from_millis(1), &tx);
            while rx.is_empty() {
                ctx.iteration(true);
            }
            assert!(matches!(rx.try_recv(), Ok(Msg::Timer)));
            d.cancel();
            d.cancel();
            // one that has not fired is removed, and is replaced by the next
            d.arm(Duration::from_secs(60), &tx);
            d.arm(Duration::from_secs(60), &tx);
            d.cancel();
            assert!(rx.is_empty());
        }
    }

    /// N7: the callback of the link only hands the event to the main loop (`try_send`); it never waits for the window
    #[test]
    fn the_callbacks_of_the_link_only_hand_over_and_never_wait() {
        let src = include_str!("main.rs");
        let src = &src[..src.find("#[cfg(test)]\nmod tests {").unwrap()];
        let worker = &src[src.find("fn worker(").unwrap()..];
        let worker = &worker[..worker.find("\n}\n").unwrap()];
        let launched = &worker[worker.find("Link::launched_as(").unwrap()..worker.find("let mut link = match link").unwrap()];
        assert_eq!(launched.matches("try_send(").count(), 2, "both callbacks hand over without waiting");
        assert!(!launched.contains("send_blocking") && !launched.contains(".recv") && !launched.contains("lock()"), "{launched}");
    }

    /// Every source file of the panel: the library and the binary (a new file must be listed here, or the test refuses)
    const SOURCES: [(&str, &str); 14] = [
        ("cmdpal.rs", include_str!("cmdpal.rs")),
        ("lib.rs", include_str!("lib.rs")),
        ("main.rs", include_str!("main.rs")),
        ("niri.rs", include_str!("niri.rs")),
        ("pal.rs", include_str!("pal.rs")),
        ("pal_context.rs", include_str!("pal_context.rs")),
        ("pal_exec.rs", include_str!("pal_exec.rs")),
        ("pal_host.rs", include_str!("pal_host.rs")),
        ("pal_url.rs", include_str!("pal_url.rs")),
        ("pal_view.rs", include_str!("pal_view.rs")),
        ("panel.rs", include_str!("panel.rs")),
        ("test_dir.rs", include_str!("test_dir.rs")),
        ("cmdpal/tests.rs", include_str!("cmdpal/tests.rs")),
        ("pal_exec/tests.rs", include_str!("pal_exec/tests.rs")),
    ];

    /// No shell and no free command (the rule of the project: argv only, never `sh -c`). The panel starts a process in
    /// exactly two places, both named here and neither by a name from the wire: the one short runner of `pal_host.rs`
    /// (`Command::new(exe.path())` with an `Exe` that `Programs` resolved, run by `run_child` only) and the one niri
    /// `Action::Spawn` of `niri.rs` (a long-lived program, an absolute path and an argv that `Launch` carries). The folder
    /// is not an excuse: `crates/dictate-ui`'s scan reads this crate too and allows only these two files. `Launch::new(`
    /// stays in `pal_exec.rs` and `Programs::session(` in this file.
    #[test]
    fn no_shell_anywhere() {
        use source_scan::code;
        const SHELLS: [&str; 5] = ["sh", "bash", "zsh", "dash", "fish"];
        let on_disk = {
            let mut n = 0;
            let mut stack = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(d).unwrap() {
                    let p = e.unwrap().path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().is_some_and(|x| x == "rs") {
                        n += 1;
                    }
                }
            }
            n
        };
        assert_eq!(SOURCES.len(), on_disk, "list every source file of the panel in SOURCES");
        let mut dynamic = vec![];
        let mut spawns = vec![];
        for &(name, src) in SOURCES.iter().filter(|(n, _)| !n.contains("tests.rs") && *n != "test_dir.rs") {
            let c = code(src);
            for (i, _) in c.match_indices("Command::new(") {
                let arg = c[i + "Command::new(".len()..].trim_start();
                if let Some(rest) = arg.strip_prefix('"') {
                    let prog = rest.split('"').next().unwrap_or("");
                    assert!(!SHELLS.contains(&prog.rsplit('/').next().unwrap_or(prog)), "{name} runs a shell");
                    panic!("{name}: a fixed program name is not expected in the panel: {prog}");
                }
                assert!(arg.starts_with("exe.path())"), "{name}: Command::new only with a resolved Exe");
                dynamic.push(name);
            }
            assert!(!c.contains("\"-c\""), "{name} passes -c");
            assert!(!c.contains("spawn_command_line") && !c.contains("Subprocess"), "{name} starts a process through glib/gio");
            for bad in
                ["Command as", "CommandExt", "spawn_async", "AppInfo", "UriLauncher", "show_uri", "posix_spawn", "libc::exec", "\"Spawn\"", "process::Command"]
            {
                assert!(!c.contains(bad), "{name} starts a process through {bad}");
            }
            assert!(!c.contains("SpawnSh"), "{name} spawns through niri's shell");
            assert!(name == "pal_exec.rs" || !c.contains("Launch::new("), "{name} composes a Launch");
            assert!(name == "main.rs" || !c.contains("Programs::session("), "{name} reads the real search path");
            if c.contains("Action::Spawn") {
                spawns.push(name);
            }
        }
        assert_eq!(dynamic, ["pal_host.rs"], "exactly one Command::new with a resolved program");
        assert_eq!(spawns, ["niri.rs"], "exactly one niri Spawn");
        // pal_host starts only through `run_child`, which takes only an `Exe`
        let host = code(include_str!("pal_host.rs"));
        assert!(host.contains("pub fn run_child(exe: &Exe, args: &[&str], timeout: Duration)"));
        assert_eq!(host.matches("Command::new(").count(), 1);
        let niri = code(include_str!("niri.rs"));
        assert!(niri.contains("pub fn spawn_at(path: &Path, launch: Launch, revoked: Option<&AtomicBool>)"));
        assert_eq!(niri.matches("Action::Spawn").count(), 1);
    }
}
