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
//! - Jede Quelle wird vor dem Öffnen aufgelöst (gibt es sie nicht, entsteht gar kein Stream) und mit `DONT_MOVE` gepinnt. Ohne
//!   gewählte Quelle (Standard) ist das Ziel `@DEFAULT_SOURCE@`, aufgelöst zu ihrem Namen; der Stream liegt auf genau dieser
//!   Quelle wie bei einer gewählten. Der Reader abonniert die Ereignisse des Servers (`SERVER`), löst die Standardquelle bei
//!   jedem erneut auf und wechselt, sobald sie eine andere ist: er trennt den Stream (bestätigt), meldet
//!   [`Capture::SourceChanged`] (der Ring wird geleert) und öffnet auf der neuen Standardquelle, ohne dass eine laufende
//!   Aufnahme endet (wie auf `main`, wo der Stream der Standardquelle folgt). Der Server meldet den Wechsel (gemessen am
//!   03.12.2026, PipeWire 1.6.12); eine langsame Sicherheitsprüfung ([`DEFAULT_RECHECK`]) deckt einen verlorenen Abonnenten ab.
//!   [`PulseCapture::confirmer`] fragt den Server beim Tastendruck noch einmal (derselbe Socket, die Antwort steht hinter jedem
//!   früheren Ereignis).
//! - **Kein PCM, bevor die Quelle bestätigt ist:** nach dem Öffnen und nach jedem Wechsel fragt der Reader
//!   `Stream::get_device_name` und über die Introspektion den Index der Quelle des eigenen Source-Outputs ab. Bis zur
//!   Bestätigung wird jeder Block verworfen. Eine Abweichung beendet den Reader mit einem Fehler (der Ring wird dann geleert,
//!   der Daemon öffnet nach der Wartezeit neu, „wenn die gewählte Quelle zurückkommt“). Alle fünf Sekunden wird erneut
//!   geprüft (Frist je Prüfung: [`SETUP_TIMEOUT`], danach Fehler).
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
use libpulse_binding::context::subscribe::InterestMaskSet;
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
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Name, den Pulse zur tatsächlichen Standardquelle auflöst.
const DEFAULT_SOURCE: &str = "@DEFAULT_SOURCE@";
/// So lange darf Verbindung, Auflösen der Quelle und die erste Bestätigung dauern.
const SETUP_TIMEOUT: Duration = Duration::from_secs(3);
/// Liefert der bestätigte Stream so lange keinen Block, ist er ausgefallen.
pub const NO_DATA: Duration = Duration::from_secs(2);
/// Abstand der erneuten Prüfung der Quelle in Millisekunden (Tests verkürzen ihn).
pub static REVERIFY_MS: AtomicU64 = AtomicU64::new(5_000);
/// Langsame Sicherheitsprüfung der Standardquelle, falls ein Ereignis des Servers ausbleibt. Das Ereignis ist der Weg; diese
/// Anfrage kostet einmal je Minute einen Rundlauf.
const DEFAULT_RECHECK: Duration = Duration::from_secs(60);
/// So lange wartet der Tastendruck auf die Bestätigung der Standardquelle ([`PulseCapture::confirmer`]).
pub const CONFIRM_WAIT: Duration = Duration::from_millis(300);

fn reverify() -> Duration {
    Duration::from_millis(REVERIFY_MS.load(Ordering::Relaxed))
}

/// Größte Zahl offener Anfragen an den Server, die ein Reader je hielt (Messung für Tests: sie bleibt klein).
pub static OPS_PEAK: AtomicUsize = AtomicUsize::new(0);
/// Zahl der Prüfungen der Quelle seit Prozessstart (Messung für Tests).
pub static VERIFICATIONS: AtomicUsize = AtomicUsize::new(0);
/// So lange wartet der Abbau auf die Bestätigung des Servers, bevor er die Verbindung einfach schließt.
const TEARDOWN: Duration = Duration::from_millis(300);
/// So lange wartet `Drop` auf den Thread (er braucht höchstens [`TEARDOWN`] plus einen Schleifendurchlauf).
const STOP_JOIN: Duration = Duration::from_secs(2);

/// Anfragen des Tastendrucks an den Reader: jede wird beantwortet, sobald die Standardquelle frisch bestätigt ist.
type Requests = Arc<Mutex<Vec<mpsc::Sender<()>>>>;

/// Prüft beim Tastendruck, ob der Strom noch auf der Standardquelle liegt ([`PulseCapture::confirmer`]).
pub type Confirmer = Arc<dyn Fn() -> bool + Send + Sync>;

/// Laufende Aufnahme; `Drop` trennt den Stream bestätigt und beendet den Thread.
pub struct PulseCapture {
    stop: Arc<AtomicBool>,
    wake: UnixStream,
    handle: Option<JoinHandle<()>>,
    requests: Requests,
    /// Ohne gewählte Quelle folgt der Reader der Standardquelle
    default_mode: bool,
}

impl PulseCapture {
    /// Öffnet `source` (leer = Standardquelle) und liefert Blöcke von `fragment_samples` Proben an `sink`. Der Sink darf
    /// nicht blockieren.
    pub fn start(source: &str, fragment_samples: usize, sink: Sink) -> PulseCapture {
        let stop = Arc::new(AtomicBool::new(false));
        let (wake_tx, wake_rx) = UnixStream::pair().expect("Wecksignal anlegen");
        let _ = wake_tx.set_nonblocking(true);
        let _ = wake_rx.set_nonblocking(true);
        let default_mode = source.is_empty();
        let source = source.to_string();
        let requests: Requests = Arc::default();
        let (stop2, requests2) = (stop.clone(), requests.clone());
        let handle = std::thread::Builder::new()
            .name("dictate-audio".into())
            .spawn(move || {
                // Der Sink wandert nur in diesen Thread; Rc ist hier erlaubt, weil er ihn nie verlässt.
                let shared_sink: SharedSink = Rc::new(RefCell::new(sink));
                let result = run(&source, fragment_samples, stop2.clone(), wake_rx, shared_sink.clone(), requests2.clone());
                // wer noch auf eine Antwort wartet, bekommt keine mehr
                requests2.lock().unwrap_or_else(|e| e.into_inner()).clear();
                if let Err(e) = result {
                    if !stop2.load(Ordering::SeqCst) {
                        (shared_sink.borrow_mut())(Capture::Failed(e));
                    }
                }
            })
            .expect("Audio-Thread starten");
        PulseCapture { stop, wake: wake_tx, handle: Some(handle), requests, default_mode }
    }

    /// Eine Prüfung für den Tastendruck, unabhängig von `self` aufrufbar (läuft nie unter dem Lock des Vorlaufs: der Reader
    /// braucht ihn zum Antworten). Ohne gewählte Quelle fragt sie den Server nach der Standardquelle und liefert erst, wenn
    /// der Stream auf ihr liegt und wieder Blöcke kommen (nach einem Wechsel ist der Ring dann schon geleert); `false` bei
    /// Fehler oder wenn der Server nicht innerhalb von [`CONFIRM_WAIT`] antwortet. Mit gewählter Quelle gibt es nichts zu
    /// prüfen (`true`).
    pub fn confirmer(&self) -> Confirmer {
        let (requests, stop, default_mode) = (self.requests.clone(), self.stop.clone(), self.default_mode);
        let wake = self.wake.try_clone().ok();
        Arc::new(move || {
            if !default_mode {
                return true;
            }
            let Some(wake) = wake.as_ref() else { return false };
            if stop.load(Ordering::SeqCst) {
                return false;
            }
            let (tx, rx) = mpsc::channel();
            requests.lock().unwrap_or_else(|e| e.into_inner()).push(tx);
            let _ = (&*wake).write(&[1]);
            rx.recv_timeout(CONFIRM_WAIT).is_ok()
        })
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
    /// Auflösung der Quelle, auf der der Stream liegen muss
    expected_name: String,
    expected_index: u32,
    /// Ohne gewählte Quelle: der Stream folgt der Standardquelle durch Wechsel (`DONT_MOVE` je Stream)
    default_mode: bool,
    /// Die Quelle des Streams ist bestätigt; nur dann gehen Blöcke an den Sink
    verified: bool,
    /// Eine Prüfung läuft (seit `verify_started`); `verify_gen` verwirft veraltete Antworten
    verify_pending: bool,
    verify_started: Option<Instant>,
    verify_gen: u64,
    need_verify: bool,
    res_output: Option<bool>,
    failed: Option<String>,
    ready_at: Option<Instant>,
    last_data: Option<Instant>,
    next_verify: Option<Instant>,
    first: bool,
    /// Proben, die noch keinen ganzen Block füllen
    acc: Vec<f32>,
    /// Die Standardquelle ist neu aufzulösen (Ereignis des Servers, Anfrage des Tastendrucks, Sicherheitsprüfung)
    default_dirty: bool,
    default_pending: bool,
    default_gen: u64,
    next_default_check: Instant,
    /// Die Standardquelle ist eine andere: der Stream wechselt
    switch_to: Option<(String, u32)>,
    /// Anfragen des Tastendrucks, die auf die frische Bestätigung warten
    waiters: Vec<mpsc::Sender<()>>,
}

impl Core {
    fn fail(&mut self, msg: impl Into<String>) {
        if self.failed.is_none() {
            self.failed = Some(msg.into());
        }
    }

    /// Wertet die Antwort der Prüfung aus.
    fn settle(&mut self) {
        match self.res_output {
            Some(false) => self.fail("the audio stream is not on the chosen source"),
            Some(true) => {
                self.verified = true;
                self.verify_pending = false;
                self.verify_started = None;
                self.next_verify = Some(Instant::now() + reverify());
            }
            None => {}
        }
    }

    /// Antwortet den Anfragen des Tastendrucks, sobald nichts mehr aussteht und der Stream auf der Standardquelle liegt.
    fn answer_waiters(&mut self) {
        if !self.waiters.is_empty() && !self.default_dirty && !self.default_pending && self.switch_to.is_none() && self.verified && self.last_data.is_some() {
            for w in self.waiters.drain(..) {
                let _ = w.send(());
            }
        }
    }
}

type Slots = Rc<RefCell<Core>>;
/// Antwort der Auflösung der Quelle: Name und Index, oder Fehler; leer, solange sie aussteht.
type Resolved = Rc<RefCell<Option<Result<(String, u32), ()>>>>;
type SharedSink = Rc<RefCell<Sink>>;
type InfoOp = Operation<dyn FnMut(ListResult<&libpulse_binding::context::introspect::SourceInfo>)>;
type OutputOp = Operation<dyn FnMut(ListResult<&libpulse_binding::context::introspect::SourceOutputInfo>)>;

/// Eine Anfrage an den Server, die noch laufen oder schon fertig sein kann.
trait Pending {
    fn running(&self) -> bool;
    fn cancel_it(&mut self);
}

impl<F: ?Sized> Pending for Operation<F> {
    fn running(&self) -> bool {
        self.get_state() == libpulse_binding::operation::State::Running
    }
    fn cancel_it(&mut self) {
        self.cancel();
    }
}

/// Die offenen Anfragen eines Readers. Fertige werden beim nächsten Eintrag verworfen: ein Stream, der tagelang lebt, prüft
/// alle fünf Sekunden und darf dabei nicht wachsen (Review PR #40, Runde 2, N2).
struct OpList<T: Pending>(Vec<T>);

impl<T: Pending> OpList<T> {
    fn push(&mut self, op: T) {
        self.0.retain(|o| o.running());
        self.0.push(op);
        OPS_PEAK.fetch_max(self.0.len(), Ordering::Relaxed);
    }

    fn cancel_all(&mut self) {
        for o in self.0.iter_mut() {
            o.cancel_it();
        }
        self.0.clear();
    }
}

fn pump(ml: &mut Mainloop, max: Duration) -> Result<(), String> {
    let us = (max.as_micros() as u64).clamp(1_000, 1_000_000);
    ml.prepare(Some(MicroSeconds(us))).map_err(|e| format!("audio main loop: {e}"))?;
    ml.poll().map_err(|e| format!("audio main loop: {e}"))?;
    ml.dispatch().map_err(|e| format!("audio main loop: {e}"))?;
    Ok(())
}

/// Öffnet einen Aufnahme-Stream auf `name` (gepinnt). Die Rückrufe laufen im Reader-Thread; was sie anstoßen, steht im
/// `Core`.
fn open_stream(
    ctx: &mut Context,
    core: &Slots,
    sink: &SharedSink,
    stop: &Arc<AtomicBool>,
    name: &str,
    bytes: u32,
    t0: Instant,
) -> Result<Rc<RefCell<Stream>>, String> {
    let spec = Spec { format: Format::F32le, channels: 1, rate: SAMPLE_RATE };
    let attr = BufferAttr { maxlength: u32::MAX, tlength: u32::MAX, prebuf: u32::MAX, minreq: u32::MAX, fragsize: bytes };
    let stream = Rc::new(RefCell::new(Stream::new(ctx, "dictation", &spec, None).ok_or("cannot create the audio stream")?));
    {
        let core = core.clone();
        stream.borrow_mut().set_moved_callback(Some(Box::new(move || {
            let mut c = core.borrow_mut();
            // Mit `DONT_MOVE` kommt das nicht vor; geschähe es doch, ist der Stream nicht mehr auf der geprüften Quelle
            c.verified = false;
            c.acc.clear();
            c.fail("the audio stream was moved off the chosen source");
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
    // Immer gepinnt: der Name steht fest, ein Server, der den Stream auf ein anderes Gerät legen will, scheitert
    stream
        .borrow_mut()
        .connect_record(Some(name), Some(&attr), StreamFlags::ADJUST_LATENCY | StreamFlags::DONT_MOVE)
        .map_err(|e| format!("cannot open audio source: {e}"))?;
    Ok(stream)
}

/// Trennt einen Stream bestätigt (höchstens [`TEARDOWN`]): ab jetzt erreicht kein Block von ihm mehr den Sink.
fn close_stream(ml: &mut Mainloop, stream: &Rc<RefCell<Stream>>) {
    stream.borrow_mut().set_read_callback(None);
    stream.borrow_mut().set_moved_callback(None);
    let _ = stream.borrow_mut().disconnect();
    let t = Instant::now();
    while !matches!(stream.borrow().get_state(), StreamState::Terminated | StreamState::Failed | StreamState::Unconnected) && t.elapsed() < TEARDOWN {
        if pump(ml, Duration::from_millis(20)).is_err() {
            break;
        }
    }
    stream.borrow_mut().set_state_callback(None);
}

fn run(source: &str, fragment_samples: usize, stop: Arc<AtomicBool>, mut wake_rx: UnixStream, sink: SharedSink, requests: Requests) -> Result<(), String> {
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
    let default_mode = source.is_empty();
    let target = if default_mode { DEFAULT_SOURCE } else { source };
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
            break r.map_err(|_| {
                if default_mode {
                    "there is no default audio source".to_string()
                } else {
                    format!("audio source '{source}' is not available")
                }
            })?;
        }
        if Instant::now() >= deadline {
            return Err("the audio server does not answer".into());
        }
        pump(&mut ml, Duration::from_millis(100))?;
    };

    let core: Slots = Rc::new(RefCell::new(Core {
        expected_name: expected_name.clone(),
        expected_index,
        default_mode,
        verified: false,
        verify_pending: false,
        verify_started: None,
        verify_gen: 0,
        need_verify: false,
        res_output: None,
        failed: None,
        ready_at: None,
        last_data: None,
        next_verify: None,
        first: true,
        acc: Vec::new(),
        default_dirty: false,
        default_pending: false,
        default_gen: 0,
        next_default_check: Instant::now() + DEFAULT_RECHECK,
        switch_to: None,
        waiters: Vec::new(),
    }));

    if default_mode {
        // Ereignisse des Servers: jede Änderung am Server (auch eine andere Standardquelle) lässt die Standardquelle neu
        // auflösen. Der Rückruf setzt nur das Zeichen, alles Weitere geschieht in der Schleife.
        let c2 = core.clone();
        ctx.set_subscribe_callback(Some(Box::new(move |_, _, _| c2.borrow_mut().default_dirty = true)));
        let _ = ctx.subscribe(InterestMaskSet::SERVER, |_| {});
    }

    let bytes = (fragment_samples * 4) as u32;
    let mut stream = open_stream(&mut ctx, &core, &sink, &stop, &expected_name, bytes, t0)?;
    tracing::debug!(target: "dictate_capture", stage = "stream_open");

    let mut ops_info: OpList<InfoOp> = OpList(Vec::new());
    let mut ops_out: OpList<OutputOp> = OpList(Vec::new());

    let result = loop {
        if stop.load(Ordering::SeqCst) {
            break Ok(());
        }
        // Anfragen des Tastendrucks übernehmen: jede verlangt eine frische Auflösung der Standardquelle
        {
            let mut r = requests.lock().unwrap_or_else(|e| e.into_inner());
            if !r.is_empty() {
                let mut c = core.borrow_mut();
                c.waiters.append(&mut r);
                c.default_dirty = true;
            }
        }
        // Wechsel der Standardquelle: alten Stream bestätigt trennen, Ring zurücksetzen, auf der neuen öffnen
        let switch = core.borrow_mut().switch_to.take();
        if let Some((name, index)) = switch {
            tracing::debug!(target: "dictate_capture", stage = "source_switch");
            {
                let mut c = core.borrow_mut();
                c.verify_gen += 1;
                c.default_gen += 1;
                c.default_pending = false;
                c.verified = false;
                c.verify_pending = false;
                c.verify_started = None;
                c.need_verify = false;
                c.res_output = None;
                c.acc.clear();
                c.ready_at = None;
                c.last_data = None;
                c.next_verify = None;
                c.expected_name = name.clone();
                c.expected_index = index;
                // die neue Quelle gilt erst nach einer frischen Auflösung als die Standardquelle
                c.default_dirty = true;
            }
            ops_out.cancel_all();
            ops_info.cancel_all();
            close_stream(&mut ml, &stream);
            // ab hier kommt nichts mehr vom alten Stream; der Ring beginnt leer
            (sink.borrow_mut())(Capture::SourceChanged);
            if stop.load(Ordering::SeqCst) {
                break Ok(());
            }
            stream = match open_stream(&mut ctx, &core, &sink, &stop, &name, bytes, t0) {
                Ok(s) => s,
                Err(e) => break Err(e),
            };
            continue;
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
            // Eine Prüfung ohne Antwort ist ein Fehler, kein Dauerzustand
            if c.verify_pending && c.verify_started.is_some_and(|t| now.duration_since(t) > SETUP_TIMEOUT) {
                break Err("cannot verify the audio source".into());
            }
            if c.need_verify || (c.verified && c.next_verify.is_some_and(|t| t <= now) && !c.verify_pending) {
                let reset = c.need_verify;
                c.need_verify = false;
                if reset {
                    c.verified = false;
                    c.acc.clear();
                }
                c.verify_pending = true;
                c.verify_started = Some(now);
                c.verify_gen += 1;
                VERIFICATIONS.fetch_add(1, Ordering::Relaxed);
                let gen = c.verify_gen;
                c.res_output = None;
                let device = stream.borrow().get_device_name().map(|n| n.to_string());
                let index = stream.borrow().get_index();
                if device.as_deref() != Some(c.expected_name.as_str()) {
                    let msg = format!("the audio stream is not on the chosen source ('{}' instead of '{}')", device.unwrap_or_default(), c.expected_name);
                    c.fail(msg);
                } else if let Some(index) = index {
                    let expected = c.expected_index;
                    drop(c);
                    let core2 = core.clone();
                    ops_out.push(ctx.introspect().get_source_output_info(index, move |r| {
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
                } else {
                    c.fail("cannot verify the audio source");
                }
            }
        }
        // Die Standardquelle neu auflösen (Ereignis, Anfrage des Tastendrucks, langsame Sicherheitsprüfung)
        if default_mode {
            core.borrow_mut().answer_waiters();
            let mut c = core.borrow_mut();
            if c.next_default_check <= Instant::now() {
                c.default_dirty = true;
            }
            if c.default_dirty && !c.default_pending && c.switch_to.is_none() {
                c.default_dirty = false;
                c.default_pending = true;
                c.default_gen += 1;
                c.next_default_check = Instant::now() + DEFAULT_RECHECK;
                let gen = c.default_gen;
                drop(c);
                let core3 = core.clone();
                ops_info.push(ctx.introspect().get_source_info_by_name(DEFAULT_SOURCE, move |r| {
                    let mut c = core3.borrow_mut();
                    if c.default_gen != gen {
                        return;
                    }
                    match r {
                        ListResult::Item(i) => {
                            c.default_pending = false;
                            let name = i.name.as_deref().unwrap_or("").to_string();
                            if i.index != c.expected_index || name != c.expected_name {
                                c.switch_to = Some((name, i.index));
                            }
                        }
                        ListResult::Error => c.fail("there is no default audio source"),
                        ListResult::End => {}
                    }
                }));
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
        } else if c.switch_to.is_none() && now.duration_since(t0) > SETUP_TIMEOUT + SETUP_TIMEOUT && c.last_data.is_none() && c.first {
            drop(c);
            break Err("the audio stream does not open".into());
        }
        // Die nächste Prüfung bestimmt die Wartezeit nur, solange keine läuft (eine laufende hat ihre eigene Frist)
        if c.verified && !c.verify_pending {
            if let Some(t) = c.next_verify {
                wait = wait.min(t.saturating_duration_since(now)).max(Duration::from_millis(5));
            }
        }
        if c.verify_pending {
            if let Some(t) = c.verify_started {
                wait = wait.min((t + SETUP_TIMEOUT).saturating_duration_since(now)).max(Duration::from_millis(5));
            }
        }
        if c.default_mode {
            wait = wait.min(c.next_default_check.saturating_duration_since(now)).max(Duration::from_millis(5));
        }
        drop(c);
        if let Err(e) = pump(&mut ml, wait) {
            break Err(e);
        }
    };

    // Abbau: Stream bestätigt trennen, Verbindung schließen
    core.borrow_mut().verify_gen += 1;
    core.borrow_mut().default_gen += 1;
    ctx.set_subscribe_callback(None);
    ops_info.cancel_all();
    ops_out.cancel_all();
    close_stream(&mut ml, &stream);
    ctx.disconnect();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Fake {
        running: Rc<Cell<bool>>,
        cancelled: Rc<Cell<bool>>,
    }
    impl Pending for Fake {
        fn running(&self) -> bool {
            self.running.get()
        }
        fn cancel_it(&mut self) {
            self.cancelled.set(true);
        }
    }

    /// Fertige Anfragen bleiben nicht liegen: nach tausend Prüfungen hält die Liste nur, was noch läuft (N2).
    #[test]
    fn finished_requests_are_dropped_before_the_next_is_added() {
        let mut ops: OpList<Fake> = OpList(Vec::new());
        let flags: Vec<Rc<Cell<bool>>> = (0..1000).map(|_| Rc::new(Cell::new(true))).collect();
        for (i, f) in flags.iter().enumerate() {
            ops.push(Fake { running: f.clone(), cancelled: Rc::default() });
            // die Antwort kommt, bevor die nächste Prüfung beginnt
            f.set(false);
            assert!(ops.0.len() <= 2, "{} requests at check {i}", ops.0.len());
        }
        // eine, die noch läuft, bleibt, und der Abbau bricht sie ab
        let (run, cancelled) = (Rc::new(Cell::new(true)), Rc::new(Cell::new(false)));
        ops.push(Fake { running: run, cancelled: cancelled.clone() });
        ops.push(Fake { running: Rc::new(Cell::new(true)), cancelled: Rc::default() });
        assert_eq!(ops.0.len(), 2);
        ops.cancel_all();
        assert!(cancelled.get() && ops.0.is_empty());
    }
}
