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

//! Aufnahme über die asynchrone libpulse-API mit geprüfter Quelle (Vorlauf-Puffer, `features.preroll`).
//!
//! **Warum nicht `pa_simple`:** der Dauerstream des Vorlauf-Puffers läuft ohne Tastendruck, ein Server, der ihn auf ein
//! anderes Gerät legt, würde dann dauernd mithören. Gemessen am 03.12.2026 mit PipeWire 1.6.12 (privater Server, nur
//! virtuelle Geräte): nennt man beim Öffnen eine Quelle, die es nicht gibt, legt pipewire-pulse den Stream **still** auf
//! die Standardquelle (auch mit `DONT_MOVE`); verschwindet das Gerät unter einem Stream ohne `DONT_MOVE`, wird er auf eine
//! andere Quelle verschoben (der Move-Rückruf meldet es), mit `DONT_MOVE` endet er mit einem Fehler; `move-source-output`
//! und eine neue Standardquelle verschieben einen `DONT_MOVE`-Stream nicht. `pa_simple` kann weder `DONT_MOVE` setzen noch
//! die tatsächliche Quelle abfragen.
//!
//! **Darum:**
//! - Eine gewählte Quelle wird vor dem Öffnen aufgelöst (gibt es sie nicht, entsteht gar kein Stream) und mit `DONT_MOVE`
//!   gepinnt. Ohne gewählte Quelle (Standard) folgt der Stream der Standardquelle, ein Wechsel beendet ihn aber (Rückruf
//!   „moved“): der Daemon öffnet dann neu auf der neuen Standardquelle, der Ring ist leer.
//! - **Kein PCM, bevor die Quelle bestätigt ist:** nach dem Öffnen und nach jedem Move fragt der Reader
//!   `Stream::get_device_name` und über die Introspektion den Index der Quelle des eigenen Source-Outputs ab (bei der
//!   Standardquelle zusätzlich, ob sie noch die Standardquelle ist). Bis zur Bestätigung wird jeder Block verworfen. Eine
//!   Abweichung beendet den Reader mit einem Fehler (der Ring wird dann geleert, der Daemon öffnet nach der Wartezeit neu,
//!   „wenn die gewählte Quelle zurückkommt“). Alle fünf Sekunden wird erneut geprüft.
//! - **Frist ohne Daten** ([`NO_DATA`]): liefert der Server so lange nichts, meldet der Reader selbst einen Fehler; der Daemon
//!   erholt sich ohne weiteren Tastendruck.
//! - **Abbrechbar, ohne Abkoppeln:** der Reader hat einen eigenen Thread mit eigener Hauptschleife, die blockierungsfrei in
//!   `poll` wartet und über ein Wecksignal sofort aufwacht. `Drop` setzt das Stoppzeichen, weckt, der Thread trennt den
//!   Stream (bestätigt, höchstens [`TEARDOWN`]), schließt die Verbindung und endet; erst dann kehrt `Drop` zurück. Nach dem
//!   Stoppzeichen geht kein Block mehr an den Sink.
//!
//! Löcher im Datenstrom (`PeekResult::Hole`) werden wie bei `pa_simple` übergangen.

use crate::audio::{Capture, Sink, SAMPLE_RATE};
use libpulse_binding::callbacks::ListResult;
use libpulse_binding::context::{Context, FlagSet as CtxFlags, State as CtxState};
use libpulse_binding::def::BufferAttr;
use libpulse_binding::mainloop::api::Mainloop as _;
use libpulse_binding::mainloop::events::io::FlagSet as IoFlags;
use libpulse_binding::mainloop::standard::Mainloop;
use libpulse_binding::operation::Operation;
use libpulse_binding::sample::{Format, Spec};
use libpulse_binding::stream::{FlagSet as StreamFlags, PeekResult, State as StreamState, Stream};
use libpulse_binding::time::MicroSeconds;
use std::cell::RefCell;
use std::io::{Read, Write};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Name, den Pulse zur tatsächlichen Standardquelle auflöst.
const DEFAULT_SOURCE: &str = "@DEFAULT_SOURCE@";
/// So lange darf Verbindung, Auflösen der Quelle und die erste Bestätigung dauern.
const SETUP_TIMEOUT: Duration = Duration::from_secs(3);
/// Liefert der bestätigte Stream so lange keinen Block, ist er ausgefallen.
pub const NO_DATA: Duration = Duration::from_secs(2);
/// Abstand der erneuten Prüfung der Quelle.
const REVERIFY: Duration = Duration::from_secs(5);
/// So lange wartet der Abbau auf die Bestätigung des Servers, bevor er die Verbindung einfach schließt.
const TEARDOWN: Duration = Duration::from_millis(300);
/// So lange wartet `Drop` auf den Thread (er braucht höchstens [`TEARDOWN`] plus einen Schleifendurchlauf).
const STOP_JOIN: Duration = Duration::from_secs(2);

/// Laufende Aufnahme; `Drop` trennt den Stream bestätigt und beendet den Thread.
pub struct PulseCapture {
    stop: Arc<AtomicBool>,
    wake: UnixStream,
    handle: Option<JoinHandle<()>>,
}

impl PulseCapture {
    /// Öffnet `source` (leer = Standardquelle) und liefert Blöcke von `fragment_samples` Proben an `sink`. Der Sink darf
    /// nicht blockieren.
    pub fn start(source: &str, fragment_samples: usize, sink: Sink) -> PulseCapture {
        let stop = Arc::new(AtomicBool::new(false));
        let (wake_tx, wake_rx) = UnixStream::pair().expect("Wecksignal anlegen");
        let _ = wake_tx.set_nonblocking(true);
        let _ = wake_rx.set_nonblocking(true);
        let source = source.to_string();
        let stop2 = stop.clone();
        let handle = std::thread::Builder::new()
            .name("dictate-audio".into())
            .spawn(move || {
                // Der Sink wandert nur in diesen Thread; Rc ist hier erlaubt, weil er ihn nie verlässt.
                let shared_sink: SharedSink = Rc::new(RefCell::new(sink));
                if let Err(e) = run(&source, fragment_samples, stop2.clone(), wake_rx, shared_sink.clone()) {
                    if !stop2.load(Ordering::SeqCst) {
                        (shared_sink.borrow_mut())(Capture::Failed(e));
                    }
                }
            })
            .expect("Audio-Thread starten");
        PulseCapture { stop, wake: wake_tx, handle: Some(handle) }
    }
}

impl Drop for PulseCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = (&self.wake).write(&[1]);
        if let Some(h) = self.handle.take() {
            if !crate::audio::join_with_timeout(h, STOP_JOIN) {
                // Nach dem Stoppzeichen liefert der Reader nichts mehr; der Thread ist nur noch im Abbau.
                tracing::warn!("audio reader does not stop within {} ms, detaching it", STOP_JOIN.as_millis());
            }
        }
    }
}

/// Zustand des Readers; nur im Reader-Thread.
struct Core {
    /// Auflösung der gewählten bzw. der Standardquelle beim Öffnen
    expected_name: String,
    expected_index: u32,
    /// Eine Quelle ist gewählt (`DONT_MOVE`); sonst folgt der Stream der Standardquelle
    pinned: bool,
    /// Die Quelle des Streams ist bestätigt; nur dann gehen Blöcke an den Sink
    verified: bool,
    /// Eine Prüfung läuft; `verify_gen` verwirft veraltete Antworten
    verify_pending: bool,
    verify_gen: u64,
    need_verify: bool,
    res_default: Option<bool>,
    res_output: Option<bool>,
    failed: Option<String>,
    ready_at: Option<Instant>,
    last_data: Option<Instant>,
    next_verify: Option<Instant>,
    first: bool,
    /// Proben, die noch keinen ganzen Block füllen
    acc: Vec<f32>,
}

impl Core {
    fn fail(&mut self, msg: impl Into<String>) {
        if self.failed.is_none() {
            self.failed = Some(msg.into());
        }
    }

    /// Wertet die Antworten der Prüfung aus.
    fn settle(&mut self) {
        if self.res_output == Some(false) {
            self.fail("the audio stream is not on the chosen source");
        } else if !self.pinned && self.res_default == Some(false) {
            self.fail("the default audio source changed");
        } else if self.res_output == Some(true) && (self.pinned || self.res_default == Some(true)) {
            self.verified = true;
            self.verify_pending = false;
            self.next_verify = Some(Instant::now() + REVERIFY);
        }
    }
}

type Slots = Rc<RefCell<Core>>;
/// Antwort der Auflösung der Quelle: Name und Index, oder Fehler; leer, solange sie aussteht.
type Resolved = Rc<RefCell<Option<Result<(String, u32), ()>>>>;
type SharedSink = Rc<RefCell<Sink>>;
type InfoOp = Operation<dyn FnMut(ListResult<&libpulse_binding::context::introspect::SourceInfo>)>;
type OutputOp = Operation<dyn FnMut(ListResult<&libpulse_binding::context::introspect::SourceOutputInfo>)>;

fn pump(ml: &mut Mainloop, max: Duration) -> Result<(), String> {
    let us = (max.as_micros() as u64).clamp(1_000, 1_000_000);
    ml.prepare(Some(MicroSeconds(us))).map_err(|e| format!("audio main loop: {e}"))?;
    ml.poll().map_err(|e| format!("audio main loop: {e}"))?;
    ml.dispatch().map_err(|e| format!("audio main loop: {e}"))?;
    Ok(())
}

fn run(source: &str, fragment_samples: usize, stop: Arc<AtomicBool>, mut wake_rx: UnixStream, sink: SharedSink) -> Result<(), String> {
    let t0 = Instant::now();
    tracing::debug!(target: "dictate_capture", stage = "stream_connect");
    let mut ml = Mainloop::new().ok_or("cannot create the audio main loop")?;
    let wake_fd = wake_rx.as_raw_fd();
    let _wake_event = ml.new_io_event(
        wake_fd,
        IoFlags::INPUT,
        Box::new(move |_, _, _| {
            let mut buf = [0u8; 16];
            while wake_rx.read(&mut buf).map(|n| n > 0).unwrap_or(false) {}
        }),
    );
    let mut ctx = Context::new(&ml, "dictate").ok_or("cannot create the audio context")?;
    ctx.connect(None, CtxFlags::NOFLAGS, None).map_err(|e| format!("cannot connect to the audio server: {e}"))?;

    let deadline = Instant::now() + SETUP_TIMEOUT;
    while ctx.get_state() != CtxState::Ready {
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        if matches!(ctx.get_state(), CtxState::Failed | CtxState::Terminated) || Instant::now() >= deadline {
            return Err("cannot connect to the audio server".into());
        }
        pump(&mut ml, Duration::from_millis(100))?;
    }

    // Quelle auflösen: gibt es sie nicht, öffnet gar kein Stream (pipewire-pulse legte ihn sonst auf die Standardquelle)
    let pinned = !source.is_empty();
    let target = if pinned { source } else { DEFAULT_SOURCE };
    let resolved: Resolved = Rc::default();
    let _resolve_op = {
        let slot = resolved.clone();
        ctx.introspect().get_source_info_by_name(target, move |r| {
            let mut s = slot.borrow_mut();
            match r {
                ListResult::Item(i) => *s = Some(Ok((i.name.as_deref().unwrap_or("").to_string(), i.index))),
                ListResult::End | ListResult::Error => {
                    if s.is_none() {
                        *s = Some(Err(()));
                    }
                }
            }
        })
    };
    let (expected_name, expected_index) = loop {
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        if let Some(r) = resolved.borrow().clone() {
            break r.map_err(|_| if pinned { format!("audio source '{source}' is not available") } else { "there is no default audio source".to_string() })?;
        }
        if Instant::now() >= deadline {
            return Err("the audio server does not answer".into());
        }
        pump(&mut ml, Duration::from_millis(100))?;
    };

    let core: Slots = Rc::new(RefCell::new(Core {
        expected_name,
        expected_index,
        pinned,
        verified: false,
        verify_pending: false,
        verify_gen: 0,
        need_verify: false,
        res_default: None,
        res_output: None,
        failed: None,
        ready_at: None,
        last_data: None,
        next_verify: None,
        first: true,
        acc: Vec::new(),
    }));

    let spec = Spec { format: Format::F32le, channels: 1, rate: SAMPLE_RATE };
    let bytes = (fragment_samples * 4) as u32;
    let attr = BufferAttr { maxlength: u32::MAX, tlength: u32::MAX, prebuf: u32::MAX, minreq: u32::MAX, fragsize: bytes };
    let stream = Rc::new(RefCell::new(Stream::new(&mut ctx, "dictation", &spec, None).ok_or("cannot create the audio stream")?));

    {
        let core = core.clone();
        stream.borrow_mut().set_moved_callback(Some(Box::new(move || {
            let mut c = core.borrow_mut();
            // Jede Verschiebung beendet den Reader: er öffnet neu (Standardquelle) bzw. meldet den Fehler (gewählte Quelle)
            c.verified = false;
            c.acc.clear();
            if c.pinned {
                c.fail("the audio stream was moved off the chosen source");
            } else {
                c.fail("the default audio source changed");
            }
        })));
    }
    {
        let (core, st, sink, stop) = (core.clone(), stream.clone(), sink.clone(), stop.clone());
        let block_bytes = bytes as usize;
        stream.borrow_mut().set_read_callback(Some(Box::new(move |_| {
            let mut ready: Vec<Vec<f32>> = Vec::new();
            {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                let mut s = st.borrow_mut();
                let mut c = core.borrow_mut();
                loop {
                    match s.peek() {
                        Ok(PeekResult::Empty) | Err(_) => break,
                        Ok(PeekResult::Hole(_)) => {
                            let _ = s.discard();
                        }
                        Ok(PeekResult::Data(d)) => {
                            if c.verified {
                                c.acc.extend(d.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
                            }
                            let _ = s.discard();
                        }
                    }
                }
                let n = block_bytes / 4;
                while c.acc.len() >= n {
                    let rest = c.acc.split_off(n);
                    ready.push(std::mem::replace(&mut c.acc, rest));
                }
                if !ready.is_empty() {
                    c.last_data = Some(Instant::now());
                }
            }
            for b in ready {
                let first = std::mem::replace(&mut core.borrow_mut().first, false);
                let mut out = sink.borrow_mut();
                if first {
                    out(Capture::Opened(t0.elapsed()));
                }
                out(Capture::Block(b));
            }
        })));
    }
    let mut flags = StreamFlags::ADJUST_LATENCY;
    if pinned {
        flags |= StreamFlags::DONT_MOVE;
    }
    // Gewählte Quelle: ausdrücklich nennen und pinnen. Standard: ohne Namen, der Server wählt; die Prüfung vergleicht
    // danach mit dem aufgelösten Namen.
    let dev = if pinned { Some(source) } else { None };
    stream.borrow_mut().connect_record(dev, Some(&attr), flags).map_err(|e| format!("cannot open audio source: {e}"))?;
    tracing::debug!(target: "dictate_capture", stage = "stream_open");

    let mut ops_info: Vec<InfoOp> = Vec::new();
    let mut ops_out: Vec<OutputOp> = Vec::new();

    let result = loop {
        if stop.load(Ordering::SeqCst) {
            break Ok(());
        }
        {
            let mut c = core.borrow_mut();
            if let Some(m) = c.failed.take() {
                break Err(m);
            }
            if matches!(ctx.get_state(), CtxState::Failed | CtxState::Terminated) {
                break Err("the connection to the audio server was lost".into());
            }
            // Der Zustand des Streams wird hier gelesen, nicht im Rückruf: der Rückruf feuert schon während `connect_record`,
            // das den Stream gerade geliehen hat
            match stream.borrow().get_state() {
                StreamState::Ready if c.ready_at.is_none() => {
                    c.ready_at = Some(Instant::now());
                    c.need_verify = true;
                }
                StreamState::Failed | StreamState::Terminated => break Err("the audio stream ended".into()),
                _ => {}
            }
            let now = Instant::now();
            if c.need_verify || (c.verified && c.next_verify.is_some_and(|t| t <= now) && !c.verify_pending) {
                let reset = c.need_verify;
                c.need_verify = false;
                if reset {
                    c.verified = false;
                    c.acc.clear();
                }
                c.verify_pending = true;
                c.verify_gen += 1;
                let gen = c.verify_gen;
                c.res_default = None;
                c.res_output = None;
                let device = stream.borrow().get_device_name().map(|n| n.to_string());
                let index = stream.borrow().get_index();
                if device.as_deref() != Some(c.expected_name.as_str()) {
                    let msg = format!("the audio stream is not on the chosen source ('{}' instead of '{}')", device.unwrap_or_default(), c.expected_name);
                    c.fail(msg);
                } else if let Some(index) = index {
                    drop(c);
                    let intro = ctx.introspect();
                    let (core2, expected) = (core.clone(), core.borrow().expected_index);
                    ops_out.push(intro.get_source_output_info(index, move |r| {
                        let mut c = core2.borrow_mut();
                        if c.verify_gen != gen {
                            return;
                        }
                        match r {
                            ListResult::Item(i) => {
                                c.res_output = Some(i.source == expected);
                                c.settle();
                            }
                            ListResult::Error => c.fail("cannot verify the audio source"),
                            ListResult::End => {}
                        }
                    }));
                    if !core.borrow().pinned {
                        let core3 = core.clone();
                        ops_info.push(intro.get_source_info_by_name(DEFAULT_SOURCE, move |r| {
                            let mut c = core3.borrow_mut();
                            if c.verify_gen != gen {
                                return;
                            }
                            match r {
                                ListResult::Item(i) => {
                                    c.res_default = Some(i.index == c.expected_index);
                                    c.settle();
                                }
                                ListResult::Error => c.fail("cannot verify the default audio source"),
                                ListResult::End => {}
                            }
                        }));
                    }
                } else {
                    c.fail("cannot verify the audio source");
                }
            }
        }
        let c = core.borrow();
        let now = Instant::now();
        let mut wait = Duration::from_secs(1);
        if let Some(r) = c.ready_at {
            if !c.verified && now.duration_since(r) > SETUP_TIMEOUT {
                drop(c);
                break Err("cannot verify the audio source".into());
            }
            let since = c.last_data.unwrap_or(c.ready_at.unwrap_or(now));
            if c.verified && now.duration_since(since) > NO_DATA {
                drop(c);
                break Err("the audio source delivers no data".into());
            }
            if c.verified {
                wait = wait.min(NO_DATA.saturating_sub(now.duration_since(since))).max(Duration::from_millis(5));
            }
        } else if now.duration_since(t0) > SETUP_TIMEOUT + SETUP_TIMEOUT {
            drop(c);
            break Err("the audio stream does not open".into());
        }
        if let Some(t) = c.next_verify.filter(|_| c.verified) {
            wait = wait.min(t.saturating_duration_since(now)).max(Duration::from_millis(5));
        }
        drop(c);
        if let Err(e) = pump(&mut ml, wait) {
            break Err(e);
        }
    };

    // Abbau: Stream bestätigt trennen, Verbindung schließen
    core.borrow_mut().verify_gen += 1;
    stream.borrow_mut().set_read_callback(None);
    stream.borrow_mut().set_moved_callback(None);
    for op in ops_info.iter_mut() {
        op.cancel();
    }
    for op in ops_out.iter_mut() {
        op.cancel();
    }
    let _ = stream.borrow_mut().disconnect();
    let t = Instant::now();
    while !matches!(stream.borrow().get_state(), StreamState::Terminated | StreamState::Failed | StreamState::Unconnected) && t.elapsed() < TEARDOWN {
        if pump(&mut ml, Duration::from_millis(20)).is_err() {
            break;
        }
    }
    stream.borrow_mut().set_state_callback(None);
    ctx.disconnect();
    result
}
