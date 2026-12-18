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

//! One dictation session on its own thread (section 2.3 of `PLAN-phase-1-core-split.md`, block 4).
//!
//! The platform adapter hands mono PCM at 16 kHz to [`Session::feed`] in blocks and returns at once; recognition runs on
//! the session's thread, events go to an [`EventSink`]. Every event names its [`SessionId`], so a front end can compare it
//! with the session it started before it types.
//!
//! The logic is the one the engine thread of the Linux service ran before block 6; since then the service runs on this
//! session (`dictate::daemon`), and `tests/core_vs_daemon.rs` checks both against the recorded fixtures of block 1:
//!
//! - **Backlog:** every block that already waits is pushed in one go, then at most one pass runs. Under load the session
//!   gives up previews, never audio.
//! - **Bounded queue:** at most `queue_ms` of audio wait, counted in audio and not in blocks, so the adapter chooses its
//!   block size; an empty queue takes any block (a pre-roll head, the audio captured while a model loaded). A block that
//!   does not fit is lost ([`FeedError::QueueFull`], the caller reports it at once); the session does not guess over the
//!   gap: it ends like [`Session::finish`] with the text of every block before the gap and takes no block after it.
//!   [`Session::audio_lost`] ends it without text ([`AbortReason::AudioLost`]) for a capture that fails or skips. The
//!   control messages (finish, cancel) are not part of the bound, so [`Session::finish`] never waits for a running pass.
//! - **Failed passes:** a failed preview is reported ([`Event::PassFailed`]) and the next pass waits [`TICK_BACKOFF`];
//!   [`MAX_TICK_FAILS`] failures in a row, or a phrase that grows without a commit ([`Transcriber::overrun`]), end the
//!   session with [`AbortReason::EngineFailed`]. Once the end with text was asked for (finish, or a cut at a gap), they
//!   no longer abort: the final pass runs over everything and keeps the text, as the service did before block 6.
//! - **Length limit:** after `max_listen_s` seconds of audio the session ends by itself like [`Session::finish`], with the
//!   text. The Linux service passes 0 and keeps its own limit in wall-clock time from the start (`dictate::daemon`), which
//!   stops the capture too; counted in audio, a pre-roll head would end the session before the service stops listening
//!   and lose the end of what was said.
//! - **End:** exactly one [`Event::Final`] or [`Event::Aborted`] ends a session; no event follows it.
//!
//! Privacy: nothing here logs audio, levels or text; the sink is the only way out.

use crate::level::LevelMeter;
use crate::recognizer::Recognizer;
use crate::stream::{Partial, SessionOptions, Streamer, RATE};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Number of a dictation session, chosen by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionId(pub u64);

/// Mono PCM, 16 kHz, f32 in [-1, 1]. The platform adapter resamples and downmixes.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioBlock {
    pub session: SessionId,
    pub samples: Box<[f32]>,
}

/// What a session reports. Text appears only in `Partial` and `Final`; messages never quote dictated text.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Level of the input, at most ten per second (`level::LevelMeter`)
    Level { session: SessionId, rms_db: f32, speech: bool },
    /// Running text: confirmed part of the session and unconfirmed rest of the current phrase
    Partial { session: SessionId, stable: String, tail: String },
    /// A preview pass failed; the session goes on
    PassFailed { session: SessionId, message: String },
    /// Final text of the session, before the local final stage (corrections, commands, punctuation)
    Final { session: SessionId, text: String },
    /// The session ended without text
    Aborted { session: SessionId, reason: AbortReason },
}

impl Event {
    pub fn session(&self) -> SessionId {
        match self {
            Event::Level { session, .. }
            | Event::Partial { session, .. }
            | Event::PassFailed { session, .. }
            | Event::Final { session, .. }
            | Event::Aborted { session, .. } => *session,
        }
    }
}

/// Why a session ended without text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AbortReason {
    /// [`Session::cancel`]
    Cancelled,
    /// Audio is missing: the queue was full, or the capture failed (message of the adapter)
    AudioLost(String),
    /// The recogniser failed (message as the service shows it)
    EngineFailed(String),
}

/// Receives the events of a session, from the caller's thread (`Level`, inside [`Session::feed`]) and from the session's
/// thread (the others). The session holds no lock of its own while it calls the sink, and the last event of a session
/// waits until every other delivery has returned, so nothing follows it.
///
/// Contract: return soon and never block (a `Level` delivery is time of the capture thread); never wait for a lock that
/// a caller of [`Session::feed`] may hold while it feeds; never call back into the session (feed, finish, cancel, wait).
/// A panic in the sink on the session's thread ends the session like a panic of the recogniser
/// ([`AbortReason::EngineFailed`] with [`PANIC_MESSAGE`]).
pub trait EventSink: Send + Sync {
    fn emit(&self, event: Event);
}

impl<F: Fn(Event) + Send + Sync> EventSink for F {
    fn emit(&self, event: Event) {
        self(event)
    }
}

/// Why [`Session::feed`] did not take a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedError {
    /// The block did not fit into the queue (`queue_ms`): it is lost, and the session ends like [`Session::finish`] with
    /// the text of the blocks before it ([`Event::Final`]). The caller reports the loss; later blocks get `Ended`
    QueueFull,
    /// The session has ended (final text, abort, length limit)
    Ended,
    /// The block names another session; it was ignored
    OtherSession,
}

/// The recognition behind a session: push audio, run a pass when one is due, finish or reset. [`StreamTranscriber`] is
/// the real one (the [`Streamer`] over a [`Recognizer`]); the trait is the seam where the service and the tests put
/// theirs (it has the methods of `dictate::daemon::Session`).
pub trait Transcriber: Send {
    fn push(&mut self, pcm: &[f32]);
    /// Is a pass due (enough new audio since the last one)?
    fn due(&self) -> bool;
    fn tick(&mut self) -> anyhow::Result<Option<Partial>>;
    fn finish(&mut self) -> anyhow::Result<String>;
    fn reset(&mut self);
    /// Does the open phrase grow without a commit (committing fails for good)?
    fn overrun(&self) -> bool {
        false
    }
    /// Language of this session (`None` = the one the recogniser was loaded with)
    fn set_language(&mut self, _lang: Option<&str>) {}
}

/// The [`Streamer`] over a [`Recognizer`]. The Linux service has the same pair behind its own seam (`RealSession` in
/// `dictate::daemon`), so it can keep loaded engines in a cache between sessions.
pub struct StreamTranscriber {
    recognizer: Box<dyn Recognizer>,
    streamer: Streamer,
}

impl StreamTranscriber {
    pub fn new(recognizer: Box<dyn Recognizer>, opts: &SessionOptions) -> Self {
        StreamTranscriber { recognizer, streamer: Streamer::new(opts) }
    }

    /// The recogniser back, for the next session (a loaded model is expensive).
    pub fn into_recognizer(self) -> Box<dyn Recognizer> {
        self.recognizer
    }
}

impl Transcriber for StreamTranscriber {
    fn push(&mut self, pcm: &[f32]) {
        self.streamer.push(pcm)
    }
    fn due(&self) -> bool {
        self.streamer.due()
    }
    fn tick(&mut self) -> anyhow::Result<Option<Partial>> {
        self.streamer.tick(self.recognizer.as_mut())
    }
    fn finish(&mut self) -> anyhow::Result<String> {
        self.streamer.finish(self.recognizer.as_mut())
    }
    fn reset(&mut self) {
        self.streamer.reset()
    }
    fn overrun(&self) -> bool {
        self.streamer.overrun()
    }
    fn set_language(&mut self, lang: Option<&str>) {
        // only recognisers with a language hint get a language
        if self.recognizer.capabilities().language_hint {
            self.recognizer.set_language(lang)
        }
    }
}

/// After a failed pass the next one waits this long (as in the service).
pub const TICK_BACKOFF: Duration = Duration::from_secs(1);
/// So many failed passes in a row end the session.
pub const MAX_TICK_FAILS: u32 = 3;
/// Message of an [`AbortReason::EngineFailed`] after a panic of the recogniser (never the panic's own text: it may quote
/// dictated text).
pub const PANIC_MESSAGE: &str = "the speech engine stopped unexpectedly";

enum Work {
    Audio(Box<[f32]>),
    Finish,
    /// Wakes the thread after an abort was set (cancel, lost audio)
    Wake,
}

/// Delivery of events. Its lock is held only to read and change these two fields, never while the sink runs.
#[derive(Default)]
struct Delivery {
    /// `true` once the last event is due; no event starts after it
    ended: bool,
    /// Deliveries running now (a `Level` on the caller's thread, an event on the session's thread)
    busy: usize,
}

/// Counts one running delivery; dropping it (also while a panic unwinds) ends the delivery.
struct Busy<'a>(&'a Shared);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.delivery().busy -= 1;
        self.0.idle.notify_all();
    }
}

struct Shared {
    id: SessionId,
    sink: Box<dyn EventSink>,
    delivery: Mutex<Delivery>,
    /// Signalled when a delivery ends; the last event waits on it
    idle: Condvar,
    /// Set by the caller's side: the thread ends the session with this reason before it takes the next block
    abort: Mutex<Option<AbortReason>>,
    aborting: AtomicBool,
    /// The end with text was asked for ([`Session::finish`], or a cut at a lost block): failed passes no longer abort
    finishing: AtomicBool,
    meter: Mutex<LevelMeter>,
    /// Samples in the queue now, and the most it takes (`queue_ms`)
    queued: AtomicU64,
    bound: u64,
}

impl Shared {
    fn delivery(&self) -> MutexGuard<'_, Delivery> {
        self.delivery.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sends an event unless the session has ended; `last` ends it and is sent after every delivery still running.
    /// After an abort was asked for (cancel, lost audio) only the last event is sent. Returns whether it was sent.
    fn emit(&self, event: Event, last: bool) -> bool {
        let busy = {
            let mut d = self.delivery();
            if d.ended || (!last && self.aborting.load(Ordering::SeqCst)) {
                return false;
            }
            if last {
                d.ended = true;
                while d.busy > 0 {
                    d = self.idle.wait(d).unwrap_or_else(|e| e.into_inner());
                }
                None
            } else {
                d.busy += 1;
                Some(Busy(self))
            }
        };
        self.sink.emit(event);
        drop(busy);
        true
    }

    fn set_abort(&self, reason: AbortReason) {
        let mut slot = self.abort.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(reason);
        }
        self.aborting.store(true, Ordering::SeqCst);
    }

    fn take_abort(&self) -> Option<AbortReason> {
        if !self.aborting.load(Ordering::SeqCst) {
            return None;
        }
        self.abort.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn is_ended(&self) -> bool {
        self.delivery().ended
    }

    /// Makes room for `n` samples in the queue: always when it is empty, otherwise only within the bound.
    fn reserve(&self, n: u64) -> bool {
        self.queued.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |q| (q == 0 || q.saturating_add(n) <= self.bound).then(|| q.saturating_add(n))).is_ok()
    }

    /// The thread took `n` samples out of the queue.
    fn taken(&self, n: usize) {
        self.queued.fetch_sub(n as u64, Ordering::SeqCst);
    }
}

/// A running dictation session. Dropping it without [`Session::finish`] cancels it.
pub struct Session<T: Transcriber + 'static = StreamTranscriber> {
    shared: Arc<Shared>,
    /// Unbounded: the bound of the queue is counted in audio ([`Shared::reserve`]), so control messages never wait
    tx: Option<Sender<Work>>,
    thread: Option<JoinHandle<Option<T>>>,
}

/// A session that was asked to end. [`Ending::wait`] waits for its last event and gives the transcriber back.
pub struct Ending<T: Transcriber + 'static> {
    thread: Option<JoinHandle<Option<T>>>,
}

impl<T: Transcriber + 'static> Ending<T> {
    /// Waits until the last event was sent. `None` if the transcriber panicked (it is dropped then).
    pub fn wait(mut self) -> Option<T> {
        self.thread.take().and_then(|t| t.join().ok().flatten())
    }
}

impl Session<StreamTranscriber> {
    /// Starts a session over a recogniser with the real streamer.
    pub fn start(id: SessionId, recognizer: Box<dyn Recognizer>, opts: &SessionOptions, sink: Box<dyn EventSink>) -> Self {
        let transcriber = StreamTranscriber::new(recognizer, opts);
        Session::start_with(id, transcriber, opts, sink)
    }
}

impl<T: Transcriber + 'static> Session<T> {
    /// Starts a session over any [`Transcriber`] (the service's own, a test double).
    pub fn start_with(id: SessionId, mut transcriber: T, opts: &SessionOptions, sink: Box<dyn EventSink>) -> Self {
        transcriber.set_language(opts.language.as_deref());
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            id,
            sink,
            delivery: Mutex::new(Delivery::default()),
            idle: Condvar::new(),
            abort: Mutex::new(None),
            aborting: AtomicBool::new(false),
            finishing: AtomicBool::new(false),
            meter: Mutex::new(LevelMeter::default()),
            queued: AtomicU64::new(0),
            bound: opts.queue_ms.saturating_mul(RATE as u64) / 1000,
        });
        let max_samples = (opts.max_listen_s > 0).then(|| opts.max_listen_s.saturating_mul(RATE as u64));
        let worker = Worker { shared: shared.clone(), transcriber, max_samples, samples: 0, last: None, tick_failed: None, tick_fails: 0 };
        let thread = std::thread::Builder::new().name(format!("dictate-session-{}", id.0)).spawn(move || worker.run(rx)).expect("spawn the session thread");
        Session { shared, tx: Some(tx), thread: Some(thread) }
    }

    pub fn id(&self) -> SessionId {
        self.shared.id
    }

    /// Hands a block to the session and returns at once. A block that does not fit into the queue is lost and ends the
    /// session at the gap, with the text before it ([`FeedError::QueueFull`]); a block of another session is ignored.
    ///
    /// One thread feeds a session: the caller serialises its calls (the service feeds under the lock of its capture
    /// adapter). Two threads feeding at the same moment could get `Ok` for a block that lands behind the parked end of
    /// a session cut at a full queue; that block would be dropped without a word.
    pub fn feed(&self, block: AudioBlock) -> Result<(), FeedError> {
        if block.session != self.shared.id {
            return Err(FeedError::OtherSession);
        }
        if self.shared.aborting.load(Ordering::SeqCst) || self.shared.finishing.load(Ordering::SeqCst) || self.shared.is_ended() {
            return Err(FeedError::Ended);
        }
        let level = self.shared.meter.lock().unwrap_or_else(|e| e.into_inner()).push(&block.samples);
        if let Some(l) = level {
            self.shared.emit(Event::Level { session: self.shared.id, rms_db: l.db, speech: l.speech }, false);
        }
        let Some(tx) = self.tx.as_ref() else { return Err(FeedError::Ended) };
        let n = block.samples.len();
        if !self.shared.reserve(n as u64) {
            // a cut at the gap: the session finishes with every block before this one, and takes none after it
            if !self.shared.finishing.swap(true, Ordering::SeqCst) {
                let _ = tx.send(Work::Finish);
            }
            return Err(FeedError::QueueFull);
        }
        match tx.send(Work::Audio(block.samples)) {
            Ok(()) => Ok(()),
            Err(_) => {
                self.shared.taken(n);
                Err(FeedError::Ended)
            }
        }
    }

    /// Ends the session with its text: every block fed so far is recognised first. Returns at once, also while a pass
    /// hangs and the queue is full (the message is not counted in the bound and waits behind the queued audio).
    pub fn finish(mut self) -> Ending<T> {
        self.shared.finishing.store(true, Ordering::SeqCst);
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Work::Finish);
        }
        Ending { thread: self.thread.take() }
    }

    /// Ends the session without text; blocks still in the queue are dropped. After this call no event but the last is
    /// let through to the sink; one let through just before (a preview of a pass that just ended) may still arrive.
    pub fn cancel(self) -> Ending<T> {
        self.abort(AbortReason::Cancelled)
    }

    /// The capture failed or skipped audio: the session ends with [`AbortReason::AudioLost`] and this message.
    pub fn audio_lost(self, message: impl Into<String>) -> Ending<T> {
        self.abort(AbortReason::AudioLost(message.into()))
    }

    fn abort(mut self, reason: AbortReason) -> Ending<T> {
        self.shared.set_abort(reason);
        if let Some(tx) = self.tx.take() {
            // the thread sees the abort before the next block it takes
            let _ = tx.send(Work::Wake);
        }
        Ending { thread: self.thread.take() }
    }
}

impl<T: Transcriber + 'static> Drop for Session<T> {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            self.shared.set_abort(AbortReason::Cancelled);
            let _ = tx.send(Work::Wake);
        }
        // the thread ends by itself; nobody waits for it
    }
}

struct Worker<T: Transcriber> {
    shared: Arc<Shared>,
    transcriber: T,
    max_samples: Option<u64>,
    samples: u64,
    last: Option<Partial>,
    tick_failed: Option<Instant>,
    tick_fails: u32,
}

/// How a session ends.
enum End {
    Text(String),
    Abort(AbortReason),
}

impl<T: Transcriber> Worker<T> {
    fn run(mut self, rx: Receiver<Work>) -> Option<T> {
        let shared = self.shared.clone();
        // `reset` is guarded too: a panic in it must not cost the session its last event
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let end = self.serve(&rx);
            self.transcriber.reset();
            end
        }));
        match outcome {
            Ok(end) => {
                let event = match end {
                    End::Text(text) => Event::Final { session: shared.id, text },
                    End::Abort(reason) => Event::Aborted { session: shared.id, reason },
                };
                shared.emit(event, true);
                Some(self.transcriber)
            }
            Err(_) => {
                shared.emit(Event::Aborted { session: shared.id, reason: AbortReason::EngineFailed(PANIC_MESSAGE.into()) }, true);
                None
            }
        }
    }

    fn serve(&mut self, rx: &Receiver<Work>) -> End {
        let mut next: Option<Work> = None;
        loop {
            if let Some(reason) = self.shared.take_abort() {
                return End::Abort(reason);
            }
            let job = match next.take() {
                Some(j) => j,
                None => match rx.recv() {
                    Ok(j) => j,
                    // the session was dropped without finish
                    Err(_) => return End::Abort(AbortReason::Cancelled),
                },
            };
            // an abort set while the thread waited for this message comes before it (a lost block before a finish)
            if let Some(reason) = self.shared.take_abort() {
                return End::Abort(reason);
            }
            match job {
                Work::Wake => {}
                Work::Finish => return self.finish(),
                Work::Audio(block) => {
                    self.shared.taken(block.len());
                    let mut pcm = block.into_vec();
                    // Backlog: everything that already waits goes in one push, then at most one pass
                    loop {
                        match rx.try_recv() {
                            Ok(Work::Audio(more)) => {
                                self.shared.taken(more.len());
                                pcm.extend_from_slice(&more)
                            }
                            Ok(other) => {
                                next = Some(other);
                                break;
                            }
                            Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
                        }
                    }
                    if let Some(reason) = self.shared.take_abort() {
                        return End::Abort(reason);
                    }
                    let mut limit_reached = false;
                    if let Some(max) = self.max_samples {
                        let room = max.saturating_sub(self.samples) as usize;
                        if pcm.len() >= room {
                            pcm.truncate(room);
                            limit_reached = true;
                        }
                    }
                    if let Some(end) = self.audio(&pcm) {
                        return end;
                    }
                    if limit_reached {
                        return self.finish();
                    }
                }
            }
        }
    }

    /// One push and at most one pass; `Some` ends the session.
    fn audio(&mut self, pcm: &[f32]) -> Option<End> {
        self.samples += pcm.len() as u64;
        self.transcriber.push(pcm);
        let backoff = self.tick_failed.is_some_and(|t| t.elapsed() < TICK_BACKOFF);
        // as in the service, a phrase that cannot be committed wins over the third failed pass in the same step
        let mut fail = None;
        if !backoff && self.transcriber.due() {
            match self.transcriber.tick() {
                Ok(Some(p)) => {
                    self.tick_fails = 0;
                    if self.last.as_ref() != Some(&p) {
                        self.last = Some(p.clone());
                        self.shared.emit(Event::Partial { session: self.shared.id, stable: p.stable, tail: p.tail }, false);
                    }
                }
                Ok(None) => self.tick_fails = 0,
                Err(e) => {
                    self.tick_failed = Some(Instant::now());
                    self.tick_fails += 1;
                    self.shared.emit(Event::PassFailed { session: self.shared.id, message: format!("transcription failed: {e:#}") }, false);
                    if self.tick_fails >= MAX_TICK_FAILS {
                        fail = Some(format!("transcription failed {} times in a row, stopping", self.tick_fails));
                    }
                }
            }
        }
        if self.transcriber.overrun() {
            fail = Some("transcription cannot keep up, stopping".into());
        }
        // after a stop the final pass still runs over everything (the failure was reported as `PassFailed`)
        if self.shared.finishing.load(Ordering::SeqCst) {
            return None;
        }
        fail.map(|m| End::Abort(AbortReason::EngineFailed(m)))
    }

    fn finish(&mut self) -> End {
        match self.transcriber.finish() {
            Ok(text) => End::Text(text),
            Err(e) => End::Abort(AbortReason::EngineFailed(format!("transcription failed: {e:#}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Condvar;

    const ID: SessionId = SessionId(3);

    /// Opens a pass only when the test says so, and tells the test that a pass is waiting.
    #[derive(Default)]
    struct Gate {
        state: Mutex<(usize, bool)>,
        cv: Condvar,
    }

    impl Gate {
        fn pass(&self) {
            let mut s = self.state.lock().unwrap();
            s.0 += 1;
            self.cv.notify_all();
            while !s.1 {
                s = self.cv.wait(s).unwrap();
            }
        }
        fn wait_waiting(&self, n: usize) {
            let mut s = self.state.lock().unwrap();
            while s.0 < n {
                s = self.cv.wait(s).unwrap();
            }
        }
        fn open(&self) {
            self.state.lock().unwrap().1 = true;
            self.cv.notify_all();
        }
    }

    /// Counts samples; a pass is due every 1600 samples. A pass can wait at a gate, fail or panic.
    #[derive(Default)]
    struct Fake {
        samples: usize,
        since: usize,
        ticks: usize,
        gate: Option<Arc<Gate>>,
        /// The first pass (counted from 1) that waits at the gate; 0 = every pass
        gate_at: usize,
        fail_ticks: bool,
        fail_finish: bool,
        panic_tick: bool,
        panic_reset: bool,
        overrun_at: Option<usize>,
        language: Option<Option<String>>,
    }

    impl Transcriber for Fake {
        fn push(&mut self, pcm: &[f32]) {
            self.samples += pcm.len();
            self.since += pcm.len();
        }
        fn due(&self) -> bool {
            self.since >= 1600
        }
        fn tick(&mut self) -> anyhow::Result<Option<Partial>> {
            if let Some(g) = self.gate.as_ref().filter(|_| self.ticks + 1 >= self.gate_at) {
                g.pass();
            }
            assert!(!self.panic_tick, "fake pass");
            self.since = 0;
            self.ticks += 1;
            if self.fail_ticks {
                anyhow::bail!("fake failure");
            }
            Ok(Some(Partial { stable: format!("w{}", self.ticks), tail: String::new() }))
        }
        fn finish(&mut self) -> anyhow::Result<String> {
            if self.fail_finish {
                anyhow::bail!("fake final failure");
            }
            Ok(format!("samples={}", self.samples))
        }
        fn reset(&mut self) {
            assert!(!self.panic_reset, "fake reset");
            self.samples = 0;
            self.since = 0;
        }
        fn overrun(&self) -> bool {
            self.overrun_at.is_some_and(|n| self.samples >= n)
        }
        fn set_language(&mut self, lang: Option<&str>) {
            self.language = Some(lang.map(str::to_string));
        }
    }

    /// Options with a bound of the queue in milliseconds of audio (16 samples each) and a length limit.
    fn opts(queue_ms: u64, max_listen_s: u64) -> SessionOptions {
        SessionOptions { queue_ms, max_listen_s, ..SessionOptions::default() }
    }

    fn start(fake: Fake, opts: &SessionOptions) -> (Session<Fake>, Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        let session = Session::start_with(ID, fake, opts, Box::new(move |e: Event| drop(tx.send(e))));
        (session, rx)
    }

    fn block(n: usize) -> AudioBlock {
        AudioBlock { session: ID, samples: vec![0.1; n].into() }
    }

    /// All events after the end; checks that each names the session and that exactly one ends it, at the end.
    fn events(rx: &Receiver<Event>) -> Vec<Event> {
        let v: Vec<Event> = rx.try_iter().collect();
        assert!(v.iter().all(|e| e.session() == ID));
        let ends = v.iter().filter(|e| matches!(e, Event::Final { .. } | Event::Aborted { .. })).count();
        assert_eq!(ends, 1, "exactly one end: {v:?}");
        assert!(matches!(v.last(), Some(Event::Final { .. } | Event::Aborted { .. })), "the end is the last event: {v:?}");
        v
    }

    /// Waits until the session has ended by itself (a block is refused then).
    fn wait_ended<T: Transcriber>(s: &Session<T>) {
        let t = Instant::now();
        while s.feed(AudioBlock { session: s.id(), samples: Box::new([]) }) != Err(FeedError::Ended) {
            assert!(t.elapsed() < Duration::from_secs(5), "the session did not end by itself");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn last(v: &[Event]) -> &Event {
        v.last().unwrap()
    }

    /// Hears speech everywhere and names the length of what it decodes.
    struct Words;

    impl Recognizer for Words {
        fn capabilities(&self) -> crate::recognizer::Capabilities {
            crate::recognizer::Capabilities { vocabulary_prompt: false, language_hint: false, preview_window: None, warmup: false }
        }
        fn decode_partial(&mut self, pcm: &[f32], _: &crate::recognizer::DecodeOpts) -> anyhow::Result<Vec<crate::segment::Segment>> {
            Ok(vec![crate::segment::Segment { text: format!(" teil{}", pcm.len()), t0_ms: 0, t1_ms: 0, no_speech_prob: 0.0 }])
        }
        fn decode_final(&mut self, pcm: &[f32], _: &crate::recognizer::DecodeOpts) -> anyhow::Result<Vec<crate::segment::Segment>> {
            Ok(vec![crate::segment::Segment { text: format!(" fertig{}", pcm.len()), t0_ms: 0, t1_ms: 0, no_speech_prob: 0.0 }])
        }
        fn speech_ranges(&mut self, pcm: &[f32]) -> anyhow::Result<Vec<std::ops::Range<usize>>> {
            Ok(std::iter::once(0..pcm.len()).collect())
        }
    }

    /// `Session::start` runs the real streamer over the recogniser: its final text is the streamer's over the same audio.
    #[test]
    fn start_runs_the_streamer_over_the_recogniser() {
        let audio: Vec<f32> = (0..16_000).map(|i| 0.1 * (i as f32 * 0.3).sin()).collect();
        let opts = SessionOptions::default();
        let mut alone = Streamer::new(&opts);
        alone.push(&audio);
        let expected = alone.finish(&mut Words).unwrap();
        assert!(expected.starts_with("fertig"), "{expected}");
        let (tx, rx) = mpsc::channel();
        let s = Session::start(ID, Box::new(Words), &opts, Box::new(move |e: Event| drop(tx.send(e))));
        for block in audio.chunks(320) {
            s.feed(AudioBlock { session: ID, samples: block.into() }).unwrap();
        }
        let back = s.finish().wait().expect("the transcriber comes back");
        assert_eq!(last(&events(&rx)), &Event::Final { session: ID, text: expected });
        // the recogniser can serve the next session
        let _ = back.into_recognizer();
    }

    #[test]
    fn finish_gives_the_text_of_every_fed_block() {
        let (s, rx) = start(Fake::default(), &opts(10_000, 0));
        for _ in 0..10 {
            s.feed(block(320)).unwrap();
        }
        let fake = s.finish().wait().unwrap();
        let v = events(&rx);
        assert_eq!(last(&v), &Event::Final { session: ID, text: "samples=3200".into() });
        assert_eq!(fake.samples, 0, "reset after the end");
        assert!(v.iter().any(|e| matches!(e, Event::Partial { .. })));
    }

    #[test]
    fn cancel_gives_no_text() {
        let (s, rx) = start(Fake::default(), &opts(10_000, 0));
        s.feed(block(320)).unwrap();
        s.cancel().wait().unwrap();
        assert_eq!(last(&events(&rx)), &Event::Aborted { session: ID, reason: AbortReason::Cancelled });
    }

    #[test]
    fn dropping_a_session_cancels_it() {
        let (s, rx) = start(Fake::default(), &opts(10_000, 0));
        s.feed(block(320)).unwrap();
        drop(s);
        let e = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(e, Event::Aborted { session: ID, reason: AbortReason::Cancelled });
    }

    /// Backpressure: while a pass hangs, the queue takes `queue_ms` of audio (here two blocks of 20 ms); the next block
    /// is lost, and the session ends at the gap with the text of every block before it instead of guessing over the gap.
    /// Nothing is accepted afterwards.
    #[test]
    fn a_full_queue_ends_the_session_at_the_gap_with_its_text() {
        let gate = Arc::new(Gate::default());
        let (s, rx) = start(Fake { gate: Some(gate.clone()), ..Fake::default() }, &opts(40, 0));
        s.feed(block(1600)).unwrap();
        gate.wait_waiting(1);
        s.feed(block(320)).unwrap();
        s.feed(block(320)).unwrap();
        assert_eq!(s.feed(block(320)), Err(FeedError::QueueFull));
        assert_eq!(s.feed(block(320)), Err(FeedError::Ended));
        gate.open();
        s.finish().wait().unwrap();
        let v = events(&rx);
        assert_eq!(last(&v), &Event::Final { session: ID, text: "samples=2240".into() });
    }

    /// S5 of the review of block 4: the bound counts audio, not blocks. Small blocks fill it no faster than large ones.
    #[test]
    fn the_bound_of_the_queue_counts_audio_not_blocks() {
        let gate = Arc::new(Gate::default());
        let (s, rx) = start(Fake { gate: Some(gate.clone()), ..Fake::default() }, &opts(100, 0));
        s.feed(block(1600)).unwrap();
        gate.wait_waiting(1);
        // 100 ms are 1600 samples: ten blocks of 10 ms fit, the eleventh does not
        for i in 0..10 {
            assert_eq!(s.feed(block(160)), Ok(()), "block {i}");
        }
        assert_eq!(s.feed(block(160)), Err(FeedError::QueueFull));
        gate.open();
        s.finish().wait().unwrap();
        assert_eq!(last(&events(&rx)), &Event::Final { session: ID, text: "samples=3200".into() });
    }

    /// An empty queue takes a block longer than its bound: the adapter hands over a pre-roll head or the audio it held
    /// while a model loaded in one block, and the session must not end over it.
    #[test]
    fn an_empty_queue_takes_a_block_longer_than_its_bound() {
        let (s, rx) = start(Fake::default(), &opts(20, 0));
        s.feed(block(16_000)).unwrap();
        s.finish().wait().unwrap();
        assert_eq!(last(&events(&rx)), &Event::Final { session: ID, text: "samples=16000".into() });
    }

    /// S4 of the review of block 4: `finish` never waits for a hanging pass, even with a full queue, and the session
    /// still ends with the text of every block.
    #[test]
    fn finish_returns_at_once_behind_a_hanging_pass_and_keeps_the_text() {
        let gate = Arc::new(Gate::default());
        // a queue of two blocks of 100 ms
        let (s, rx) = start(Fake { gate: Some(gate.clone()), ..Fake::default() }, &opts(200, 0));
        s.feed(block(1600)).unwrap();
        gate.wait_waiting(1);
        s.feed(block(1600)).unwrap();
        s.feed(block(1600)).unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        let finisher = std::thread::spawn(move || {
            let ending = s.finish();
            let _ = done_tx.send(());
            ending
        });
        let returned = done_rx.recv_timeout(Duration::from_secs(2));
        // the pass still hangs: nothing has reached the end yet
        assert!(returned.is_ok(), "finish waited for the hanging pass");
        assert!(!rx.try_iter().any(|e| matches!(e, Event::Final { .. } | Event::Aborted { .. })), "the session ended before the pass did");
        gate.open();
        finisher.join().unwrap().wait().unwrap();
        assert_eq!(last(&events(&rx)), &Event::Final { session: ID, text: "samples=4800".into() });
    }

    /// F1 of the review of block 6: after the stop, an overrun in the backlog still in flight does not abort; the final
    /// pass runs and the text stays, as in the service before block 6.
    #[test]
    fn an_overrun_after_the_stop_keeps_the_text() {
        let gate = Arc::new(Gate::default());
        let (s, rx) = start(Fake { gate: Some(gate.clone()), overrun_at: Some(4800), ..Fake::default() }, &opts(10_000, 0));
        s.feed(block(1600)).unwrap();
        gate.wait_waiting(1);
        s.feed(block(1600)).unwrap();
        s.feed(block(1600)).unwrap();
        let ending = s.finish();
        gate.open();
        ending.wait().unwrap();
        assert_eq!(last(&events(&rx)), &Event::Final { session: ID, text: "samples=4800".into() });
    }

    /// The same for the third failed pass in a row, which fails while the stop is already asked for.
    #[test]
    fn the_third_failed_pass_after_the_stop_keeps_the_text() {
        let gate = Arc::new(Gate::default());
        let (s, rx) = start(Fake { gate: Some(gate.clone()), gate_at: 3, fail_ticks: true, ..Fake::default() }, &opts(10_000, 0));
        for i in 0..2 {
            if i > 0 {
                std::thread::sleep(TICK_BACKOFF + Duration::from_millis(50));
            }
            s.feed(block(1600)).unwrap();
            let t = Instant::now();
            while !rx.try_iter().any(|e| matches!(e, Event::PassFailed { .. })) {
                assert!(t.elapsed() < Duration::from_secs(5), "pass {i} not reported");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        std::thread::sleep(TICK_BACKOFF + Duration::from_millis(50));
        s.feed(block(1600)).unwrap();
        gate.wait_waiting(1);
        let ending = s.finish();
        gate.open();
        ending.wait().unwrap();
        assert_eq!(last(&events(&rx)), &Event::Final { session: ID, text: "samples=4800".into() });
    }

    /// Under load the session gives up previews, not audio: the backlog goes in one push and one pass.
    #[test]
    fn under_load_previews_are_dropped_and_audio_is_kept() {
        let gate = Arc::new(Gate::default());
        let (s, rx) = start(Fake { gate: Some(gate.clone()), ..Fake::default() }, &opts(10_000, 0));
        s.feed(block(1600)).unwrap();
        gate.wait_waiting(1);
        for _ in 0..5 {
            s.feed(block(1600)).unwrap();
        }
        gate.open();
        let fake = s.finish().wait().unwrap();
        assert_eq!(fake.ticks, 2, "one pass before the backlog, one for all of it");
        assert_eq!(last(&events(&rx)), &Event::Final { session: ID, text: "samples=9600".into() });
    }

    #[test]
    fn a_lost_capture_ends_with_audio_lost() {
        let (s, rx) = start(Fake::default(), &opts(10_000, 0));
        s.feed(block(320)).unwrap();
        s.audio_lost("capture failed").wait().unwrap();
        assert_eq!(last(&events(&rx)), &Event::Aborted { session: ID, reason: AbortReason::AudioLost("capture failed".into()) });
    }

    /// `max_listen_s` of audio end the session like a stop, with exactly that much audio.
    #[test]
    fn the_length_limit_ends_like_a_stop() {
        let (s, rx) = start(Fake::default(), &opts(10_000, 1));
        for _ in 0..60 {
            // blocks after the limit may find the session ended
            let _ = s.feed(block(320));
        }
        let t = Instant::now();
        while s.feed(block(0)) != Err(FeedError::Ended) {
            assert!(t.elapsed() < Duration::from_secs(5), "no automatic stop");
            std::thread::sleep(Duration::from_millis(1));
        }
        s.finish().wait().unwrap();
        assert_eq!(last(&events(&rx)), &Event::Final { session: ID, text: "samples=16000".into() });
    }

    /// A failed pass is reported and the session goes on; after the backoff the next one runs; three in a row end it.
    #[test]
    fn three_failed_passes_in_a_row_end_the_session() {
        let (s, rx) = start(Fake { fail_ticks: true, ..Fake::default() }, &opts(10_000, 0));
        for i in 0..3 {
            if i > 0 {
                std::thread::sleep(TICK_BACKOFF + Duration::from_millis(50));
            }
            s.feed(block(1600)).unwrap();
            let t = Instant::now();
            while !rx.try_iter().any(|e| matches!(e, Event::PassFailed { .. })) {
                assert!(t.elapsed() < Duration::from_secs(5), "pass {i} not reported");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        // the session ends by itself; a stop asked for before that would keep the text
        wait_ended(&s);
        s.finish().wait().unwrap();
        let v = events(&rx);
        assert_eq!(last(&v), &Event::Aborted { session: ID, reason: AbortReason::EngineFailed("transcription failed 3 times in a row, stopping".into()) });
    }

    #[test]
    fn a_failed_pass_is_reported_with_its_message() {
        let (s, rx) = start(Fake { fail_ticks: true, ..Fake::default() }, &opts(10_000, 0));
        s.feed(block(1600)).unwrap();
        s.finish().wait().unwrap();
        let v = events(&rx);
        assert!(v.contains(&Event::PassFailed { session: ID, message: "transcription failed: fake failure".into() }), "{v:?}");
        assert_eq!(last(&v), &Event::Final { session: ID, text: "samples=1600".into() });
    }

    #[test]
    fn a_failed_final_pass_ends_without_text() {
        let (s, rx) = start(Fake { fail_finish: true, ..Fake::default() }, &opts(10_000, 0));
        s.feed(block(320)).unwrap();
        s.finish().wait().unwrap();
        assert_eq!(last(&events(&rx)), &Event::Aborted { session: ID, reason: AbortReason::EngineFailed("transcription failed: fake final failure".into()) });
    }

    #[test]
    fn a_phrase_that_cannot_be_committed_ends_the_session() {
        let (s, rx) = start(Fake { overrun_at: Some(640), ..Fake::default() }, &opts(10_000, 0));
        s.feed(block(320)).unwrap();
        s.feed(block(320)).unwrap();
        wait_ended(&s);
        s.finish().wait().unwrap();
        assert_eq!(last(&events(&rx)), &Event::Aborted { session: ID, reason: AbortReason::EngineFailed("transcription cannot keep up, stopping".into()) });
    }

    /// A panic of the recogniser ends the session with a fixed message (never the panic's own text).
    #[test]
    fn a_panic_ends_the_session_without_its_text() {
        let (s, rx) = start(Fake { panic_tick: true, ..Fake::default() }, &opts(10_000, 0));
        s.feed(block(1600)).unwrap();
        assert!(s.finish().wait().is_none(), "the broken transcriber is dropped");
        assert_eq!(last(&events(&rx)), &Event::Aborted { session: ID, reason: AbortReason::EngineFailed(PANIC_MESSAGE.into()) });
    }

    #[test]
    fn a_panic_in_reset_still_ends_the_session() {
        let (s, rx) = start(Fake { panic_reset: true, ..Fake::default() }, &opts(10_000, 0));
        s.feed(block(1600)).unwrap();
        assert!(s.finish().wait().is_none(), "the broken transcriber is dropped");
        assert_eq!(last(&events(&rx)), &Event::Aborted { session: ID, reason: AbortReason::EngineFailed(PANIC_MESSAGE.into()) });
    }

    /// The session's thread waits in the sink for a lock that the feeding side holds: `feed` must still return.
    #[test]
    fn a_sink_that_shares_a_lock_with_the_feeding_thread_does_not_deadlock() {
        let service = Arc::new(Mutex::new(()));
        let (entered_tx, entered_rx) = mpsc::channel();
        let entered_tx = Mutex::new(entered_tx);
        let (tx, rx) = mpsc::channel();
        let lock = service.clone();
        let sink = move |e: Event| {
            if matches!(e, Event::Partial { .. }) {
                let _ = entered_tx.lock().unwrap().send(());
                drop(lock.lock().unwrap());
            }
            let _ = tx.send(e);
        };
        let s = Arc::new(Session::start_with(ID, Fake::default(), &opts(10_000, 0), Box::new(sink)));
        let held = service.lock().unwrap();
        s.feed(block(1600)).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(5)).expect("the preview reaches the sink");
        let (done_tx, done_rx) = mpsc::channel();
        let feeder = s.clone();
        let thread = std::thread::spawn(move || {
            let _ = done_tx.send(feeder.feed(block(1600)));
        });
        let fed = done_rx.recv_timeout(Duration::from_secs(5));
        drop(held);
        thread.join().unwrap();
        assert_eq!(fed, Ok(Ok(())), "feed waited for the sink");
        let s = Arc::try_unwrap(s).ok().unwrap();
        assert_eq!(s.finish().wait().unwrap().samples, 0, "reset after the end");
        assert_eq!(last(&events(&rx)), &Event::Final { session: ID, text: "samples=3200".into() });
    }

    #[test]
    fn a_slow_sink_does_not_hold_up_feed() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let entered_tx = Mutex::new(entered_tx);
        let (tx, rx) = mpsc::channel();
        let sink = move |e: Event| {
            if matches!(e, Event::Partial { .. }) {
                let _ = entered_tx.lock().unwrap().send(());
                std::thread::sleep(Duration::from_millis(500));
            }
            let _ = tx.send(e);
        };
        let s = Session::start_with(ID, Fake::default(), &opts(10_000, 0), Box::new(sink));
        s.feed(block(1600)).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(5)).expect("the preview reaches the sink");
        let t = Instant::now();
        for _ in 0..5 {
            s.feed(block(320)).unwrap();
        }
        let took = t.elapsed();
        assert!(took < Duration::from_millis(250), "feed waited {took:?} for the sink");
        s.finish().wait().unwrap();
        assert_eq!(last(&events(&rx)), &Event::Final { session: ID, text: "samples=3200".into() });
    }

    /// A level that the sink is receiving on the feeding thread comes before the last event, never after it.
    #[test]
    fn the_last_event_waits_for_a_level_in_delivery() {
        let gate = Arc::new(Gate::default());
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let held = Mutex::new((entered_tx, release_rx, 0usize));
        let (tx, rx) = mpsc::channel();
        let sink = move |e: Event| {
            if matches!(e, Event::Level { .. }) {
                let mut h = held.lock().unwrap();
                h.2 += 1;
                if h.2 == 2 {
                    let _ = h.0.send(());
                    let _ = h.1.recv();
                }
            }
            let _ = tx.send(e);
        };
        // the first pass waits at the gate and then finds the phrase overrun: the session ends by itself
        let fake = Fake { gate: Some(gate.clone()), overrun_at: Some(1600), ..Fake::default() };
        let s = Arc::new(Session::start_with(ID, fake, &opts(10_000, 0), Box::new(sink)));
        s.feed(block(1600)).unwrap();
        gate.wait_waiting(1);
        let feeder = s.clone();
        let thread = std::thread::spawn(move || {
            let _ = feeder.feed(block(1600));
        });
        entered_rx.recv_timeout(Duration::from_secs(5)).expect("the second level reaches the sink");
        gate.open();
        std::thread::sleep(Duration::from_millis(200));
        let early: Vec<Event> = rx.try_iter().collect();
        assert!(!early.iter().any(|e| matches!(e, Event::Aborted { .. })), "the end came during a delivery: {early:?}");
        release_tx.send(()).unwrap();
        thread.join().unwrap();
        Arc::try_unwrap(s).ok().unwrap().finish().wait().unwrap();
        let mut v = early;
        v.extend(rx.try_iter());
        let (tx2, rx2) = mpsc::channel();
        v.into_iter().for_each(|e| tx2.send(e).unwrap());
        let v = events(&rx2);
        assert_eq!(v.iter().filter(|e| matches!(e, Event::Level { .. })).count(), 2);
        assert_eq!(last(&v), &Event::Aborted { session: ID, reason: AbortReason::EngineFailed("transcription cannot keep up, stopping".into()) });
    }

    /// After `cancel` no preview starts, even from a pass that was already running (the service shows previews only
    /// while it records).
    #[test]
    fn no_preview_follows_a_cancel() {
        let gate = Arc::new(Gate::default());
        let (s, rx) = start(Fake { gate: Some(gate.clone()), ..Fake::default() }, &opts(10_000, 0));
        s.feed(block(1600)).unwrap();
        gate.wait_waiting(1);
        let ending = s.cancel();
        gate.open();
        assert_eq!(ending.wait().unwrap().ticks, 1, "the running pass ended");
        let v = events(&rx);
        assert!(!v.iter().any(|e| matches!(e, Event::Partial { .. })), "a preview after cancel: {v:?}");
        assert_eq!(last(&v), &Event::Aborted { session: ID, reason: AbortReason::Cancelled });
    }

    /// As in the service: when the third failed pass and an overrun come in the same step, the overrun is the reason.
    #[test]
    fn an_overrun_wins_over_the_third_failed_pass() {
        let (s, rx) = start(Fake { fail_ticks: true, overrun_at: Some(4800), ..Fake::default() }, &opts(10_000, 0));
        for i in 0..3 {
            if i > 0 {
                std::thread::sleep(TICK_BACKOFF + Duration::from_millis(50));
            }
            s.feed(block(1600)).unwrap();
            let t = Instant::now();
            while !rx.try_iter().any(|e| matches!(e, Event::PassFailed { .. })) {
                assert!(t.elapsed() < Duration::from_secs(5), "pass {i} not reported");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        // the session ends by itself; a stop asked for before that would keep the text
        wait_ended(&s);
        s.finish().wait().unwrap();
        assert_eq!(last(&events(&rx)), &Event::Aborted { session: ID, reason: AbortReason::EngineFailed("transcription cannot keep up, stopping".into()) });
    }

    #[test]
    fn a_block_of_another_session_is_refused() {
        let (s, rx) = start(Fake::default(), &opts(10_000, 0));
        assert_eq!(s.feed(AudioBlock { session: SessionId(4), samples: vec![0.1; 320].into() }), Err(FeedError::OtherSession));
        s.finish().wait().unwrap();
        assert_eq!(last(&events(&rx)), &Event::Final { session: ID, text: "samples=0".into() });
    }

    #[test]
    fn the_language_of_the_session_reaches_the_transcriber() {
        let o = SessionOptions { language: Some("en".into()), ..opts(10_000, 0) };
        let (s, _rx) = start(Fake::default(), &o);
        let fake = s.finish().wait().unwrap();
        assert_eq!(fake.language, Some(Some("en".into())));
    }

    #[test]
    fn levels_come_at_most_ten_times_a_second() {
        let (s, rx) = start(Fake::default(), &opts(10_000, 0));
        for _ in 0..50 {
            s.feed(block(320)).unwrap();
        }
        s.finish().wait().unwrap();
        let levels: Vec<(f32, bool)> =
            events(&rx).iter().filter_map(|e| if let Event::Level { rms_db, speech, .. } = e { Some((*rms_db, *speech)) } else { None }).collect();
        assert_eq!(levels.len(), 10);
        assert!(levels.iter().all(|(db, speech)| db.is_finite() && *speech));
    }
}
