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
mod test_dir;

use dictate_gtk_kit::programs::Programs;
use dictate_gtk_panel::{UiEv, APP_ID};
use dictate_guard::{wipe, wipe_bytes, SecretText};
use dictate_palette_panel::cmdpal::{self, CmdPal, Lane, VoicePhase};
use dictate_palette_panel::pal_context;
use dictate_palette_panel::pal_exec::{self, Candidate, ExecCtx, Outcome};
use dictate_socket::panel::{Event, Handoff, Interrupt, Link, LinkErr, KIND_PALETTE};
use gtk::glib;
use gtk::prelude::*;
use pal::{PalIo, PalMsg};
use pal_host::NiriHost;
use panel::PanelUi;
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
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
    /// The command was accepted by niri or the program (before `pal_chosen`; ends a vanish)
    Accepted { run: u64 },
    /// The command `run` is done; `note`: what the overlay shows (the message may carry names: never in the log)
    Executed { run: u64, intent: &'static str, kind: &'static str },
    /// The session ended (the overlay ended it, a request got no answer, or the window was refused)
    Closed(String),
    /// The deadline of the automaton
    Timer,
}

/// What the worker does on the session socket and in the executor, in order
enum Job {
    Shown,
    Leaving,
    VoiceCancel,
    Execute { run: u64, cand: Box<Candidate>, ctx: ExecCtx, prior_app: Option<String> },
    Close,
}

fn socket_path() -> Option<PathBuf> {
    std::env::var_os("DICTATE_UI_SOCKET")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()).map(|p| p.join("dictate/ui.sock")))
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
        info!("palette: the overlay did not take the result of {} ({})", cand.intent.name(), match e {
            LinkErr::NotRunning => "not running",
            LinkErr::Refused(_) => "refused",
            LinkErr::Closed(_) => "closed",
            LinkErr::Broken(_) => "broken",
        });
    }
    kind
}

fn worker(secret: SecretText, programs: Programs, tx: async_channel::Sender<Msg>, jobs: mpsc::Receiver<Job>, ep: std::sync::Arc<Result<dictate_socket::client::Endpoint, String>>) {
    let Some(sock) = socket_path() else {
        let _ = tx.send_blocking(Msg::Closed("no socket of the overlay".into()));
        return;
    };
    let (closed, events) = (tx.clone(), tx.clone());
    let link = Link::launched_as(
        &sock,
        KIND_PALETTE,
        secret,
        move |why| {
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
    for job in jobs {
        match job {
            Job::Shown => {
                if let Err(e) = link.shown() {
                    let _ = tx.send_blocking(Msg::Closed(reason(e)));
                }
            }
            Job::Leaving => {
                let _ = link.leaving();
            }
            Job::VoiceCancel => {
                let _ = link.voice_cancel();
            }
            Job::Execute { run, cand, ctx, prior_app } => {
                let intent = cand.intent.name();
                let mut accepted = || {
                    let _ = tx.send_blocking(Msg::Accepted { run });
                    pal::chosen(&ep, intent, &cand.target_id);
                };
                let outcome = match NiriHost::session() {
                    Ok(mut host) => pal_exec::execute(&cand, &ctx, &programs, &mut host, &mut accepted),
                    Err(_) => Outcome::Failed("niri is not reachable".into()),
                };
                let kind = deliver(&mut link, outcome, &cand, &ctx, prior_app);
                let _ = tx.send_blocking(Msg::Executed { run, intent, kind });
            }
            Job::Close => break,
        }
    }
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
            jobs.push(Job::Leaving);
            p.focus_lost()
        }
        UiEv::CloseRequest => {
            jobs.push(Job::Leaving);
            p.close()
        }
        UiEv::Tick => vec![],
    }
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

async fn events(mut ui: PanelUi, rx: async_channel::Receiver<Msg>, jobs: mpsc::Sender<Job>, io: PalIo, prior_focus: Option<(u64, Option<String>)>, context: Option<SecretText>) -> Option<Interrupt> {
    let mut pal = CmdPal::new();
    let mut ctx = context;
    let mut interrupt: Option<Interrupt> = None;
    let mut timer: Option<glib::SourceId> = None;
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
                info!("palette: session ended ({})", if why.len() <= 24 { why.as_str() } else { "other" });
                interrupt = None;
                pal.close()
            }
            Msg::Panel(UiEv::Tick) => {
                ui.update_pal_secs(&pal, now);
                ui.fit_pending();
                vec![]
            }
            Msg::Panel(ev) => route_event(&mut pal, ev, now, &mut out),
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
            Msg::Voice(ev) => match ev {
                Event::VoiceState(s) => pal.voice_state(phase_of(s)),
                Event::VoicePartial { stable, tail } => pal.voice_partial(stable.as_str(), tail.as_str()),
                Event::VoiceLevel(l) => pal.voice_level(l),
                Event::VoiceFinal { text } => {
                    info!("palette: final of {} chars", text.as_str().chars().count());
                    pal.voice_final(text.as_str(), now)
                }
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
                    // also a recording that was claimed and has not begun (the automaton does not know it yet)
                    out.push(Job::VoiceCancel);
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
                E::Execute { cand, confirmed, prefs, via, run, late } => {
                    info!(
                        "palette: run {} ({}{}{})",
                        cand.intent.name(),
                        if via == cmdpal::Via::Key { "key" } else { "mouse" },
                        if confirmed { ", confirmed" } else { "" },
                        if late { ", panel not repainted in time" } else { "" }
                    );
                    running += 1;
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
                    out.push(Job::Leaving);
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
        if let Some(old) = timer.take() {
            old.remove();
        }
        if !pal.is_open() && running == 0 {
            break;
        }
        if let Some(at) = pal.next_deadline() {
            let t2 = tx.clone();
            timer = Some(glib::timeout_add_local_once(at.saturating_duration_since(Instant::now()), move || {
                let _ = t2.try_send(Msg::Timer);
            }));
        }
    }
    let _ = jobs.send(Job::Close);
    interrupt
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
    Ok(Programs::with_dirs([dir]))
}

fn main() {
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
        assert_eq!(programs_of(args(&["--fake-programs", d])).unwrap(), Programs::with_dirs([dir.path().to_path_buf()]));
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

    /// Review of 10c-1, N1: the panel tells the overlay that it is leaving whenever its window loses the focus or is
    /// closed, before the automaton closes, so the overlay stops pushing the recording at once and does not rely on the
    /// session ending
    #[test]
    fn losing_the_focus_or_closing_tells_the_overlay_first() {
        for ev in [UiEv::FocusLost, UiEv::CloseRequest] {
            let mut jobs = vec![];
            let mut p = CmdPal::new();
            route_event(&mut p, ev, Instant::now(), &mut jobs);
            assert!(matches!(jobs.as_slice(), [Job::Leaving]), "one `leaving`");
        }
        // an ordinary key or a tick tells it nothing
        let mut jobs = vec![];
        let mut p = CmdPal::new();
        route_event(&mut p, UiEv::Tick, Instant::now(), &mut jobs);
        route_event(&mut p, UiEv::Hover(None), Instant::now(), &mut jobs);
        assert!(jobs.is_empty());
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
}
