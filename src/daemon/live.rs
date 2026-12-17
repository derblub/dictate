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

//! The service's side of a dictation session on the core (phase 1, block 6 of `PLAN-phase-1-core-split.md`).
//!
//! The engine thread prepares the model and starts one [`dictate_core::session::Session`] per recording; the
//! capture thread feeds it through a [`Feed`], and the session's events reach the core thread of the service through a
//! [`ServiceSink`]:
//!
//! - [`Feed`] is the capture adapter of one recording. It holds the audio while the model loads (the capture starts at
//!   once, as before) and hands it over as one block when the session starts, under the same lock the capture takes, so
//!   no later block overtakes it. An empty queue of the session takes a block of any length, so the bound of the queue
//!   (`stream::QUEUE_MS`) counts only audio that waits behind a running pass. The level comes from the capture side
//!   (`Core::start_listening`), also while the model loads; the session's own `Level` events are not used.
//! - [`Lent`] lends a loaded engine of the cache to the session; the cache keeps its entry, so limits, idle unloading
//!   and the list of loaded models see it as before.
//! - [`ServiceSink`] forwards previews and failed passes to the core thread and keeps the end of the session in an
//!   [`EndSlot`]. An end the engine thread did not ask for (the engine failed, audio was lost, a panic) is also reported
//!   at once, with the messages the service used before ([`notice`]); the core thread then cancels the recording.
//!
//! Privacy: nothing here logs; text leaves only in the messages to the core thread.

use super::{Msg, Session as Engine};
use crate::stream::Partial;
use dictate_core::session::{AbortReason, AudioBlock, Event, EventSink, FeedError, Session, SessionId, Transcriber, PANIC_MESSAGE};

/// What the user sees when the recognition fell so far behind that the queue of the session was full (never with a
/// length limit set: `core_options::service_session`).
pub(super) const QUEUE_FULL_MESSAGE: &str = "recognition fell too far behind and audio was lost; the dictation stopped there";
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

/// A loaded engine in the cache; a running session holds a second reference.
pub(super) type EngineSlot = Arc<Mutex<Box<dyn Engine>>>;

/// The engine behind a slot. A panic during a pass leaves the lock poisoned; the engine thread drops the whole cache
/// after a panic anyway, so the poison is ignored here.
pub(super) fn engine(slot: &EngineSlot) -> MutexGuard<'_, Box<dyn Engine>> {
    slot.lock().unwrap_or_else(|e| e.into_inner())
}

/// A loaded engine lent to one core session. It times the final pass (`final_ms`), which the service reports as part
/// of `finalize_ms`, as before block 6.
pub(super) struct Lent {
    pub(super) engine: EngineSlot,
    pub(super) final_ms: Arc<AtomicU64>,
}

impl Transcriber for Lent {
    fn push(&mut self, pcm: &[f32]) {
        engine(&self.engine).push(pcm)
    }
    fn due(&self) -> bool {
        engine(&self.engine).due()
    }
    fn tick(&mut self) -> anyhow::Result<Option<Partial>> {
        engine(&self.engine).tick()
    }
    fn finish(&mut self) -> anyhow::Result<String> {
        let t = Instant::now();
        let r = engine(&self.engine).finish();
        self.final_ms.store(t.elapsed().as_millis() as u64, Ordering::Relaxed);
        r
    }
    fn reset(&mut self) {
        engine(&self.engine).reset()
    }
    fn overrun(&self) -> bool {
        engine(&self.engine).overrun()
    }
    fn set_language(&mut self, lang: Option<&str>) {
        engine(&self.engine).set_language(lang)
    }
}

pub(super) type CoreSession = Session<Lent>;

/// Capture adapter of one recording (generation `gen` of the service).
pub(super) struct Feed {
    id: SessionId,
    /// The core thread, for a block the session refused because its queue was full
    core: Sender<Msg>,
    /// Samples captured in this recording, held or fed
    samples: AtomicU64,
    /// The recording has stopped; changed and read only under the lock of `state`
    stopped: AtomicBool,
    state: Mutex<FeedState>,
}

enum FeedState {
    /// The model is not ready yet: the audio waits here
    Waiting(Vec<f32>),
    Live(CoreSession),
    /// The recording has ended or its model failed: blocks are dropped
    Closed,
}

impl Feed {
    pub(super) fn new(gen: u64, core: Sender<Msg>) -> Arc<Feed> {
        Arc::new(Feed {
            id: SessionId(gen),
            core,
            samples: AtomicU64::new(0),
            stopped: AtomicBool::new(false),
            state: Mutex::new(FeedState::Waiting(Vec::new())),
        })
    }

    fn state(&self) -> MutexGuard<'_, FeedState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A block of the capture (or the pre-roll head). Returns at once: the session only queues it. A block that does
    /// not fit into the session's queue is lost: the session ends at the gap with the text before it, the feed takes
    /// no more blocks, and the core thread hears of it at once ([`Msg::AudioCut`]) and stops the recording. A block
    /// after the end is dropped.
    pub(super) fn push(&self, pcm: Vec<f32>) {
        let mut state = self.state();
        if self.stopped.load(Ordering::Relaxed) {
            return;
        }
        if self.samples.load(Ordering::Relaxed) == 0 {
            // as before block 6: when the first audio of a recording arrives, and whether its model was ready (no content)
            tracing::debug!(target: "dictate_capture", stage = "engine_audio", gen = self.id.0, samples = pcm.len(), model_ready = matches!(*state, FeedState::Live(_)));
        }
        match &mut *state {
            FeedState::Waiting(held) => {
                self.samples.fetch_add(pcm.len() as u64, Ordering::Relaxed);
                held.extend_from_slice(&pcm);
            }
            FeedState::Live(session) => {
                self.samples.fetch_add(pcm.len() as u64, Ordering::Relaxed);
                if session.feed(AudioBlock { session: self.id, samples: pcm.into_boxed_slice() }) == Err(FeedError::QueueFull) {
                    self.stopped.store(true, Ordering::Relaxed);
                    let _ = self.core.send(Msg::AudioCut(self.id.0, QUEUE_FULL_MESSAGE.into()));
                }
            }
            FeedState::Closed => {}
        }
    }

    /// The recording has stopped: blocks of a capture thread that missed the end are dropped from now on, while the
    /// audio held so far still reaches the session (`Core::end_listening`; before block 6 the engine thread dropped them
    /// by their generation).
    pub(super) fn stop_intake(&self) {
        let _state = self.state();
        self.stopped.store(true, Ordering::Relaxed);
    }

    /// The session is ready: the held audio goes first, as one block, then every block of the capture.
    pub(super) fn go_live(&self, session: CoreSession) {
        let mut state = self.state();
        match std::mem::replace(&mut *state, FeedState::Closed) {
            FeedState::Waiting(held) => {
                if !held.is_empty() {
                    let _ = session.feed(AudioBlock { session: self.id, samples: held.into_boxed_slice() });
                }
                *state = FeedState::Live(session);
            }
            // closed before the model was ready: the session ends without text
            FeedState::Closed | FeedState::Live(_) => drop(session.cancel()),
        }
    }

    /// Ends the feeding; gives the session back if it runs.
    pub(super) fn close(&self) -> Option<CoreSession> {
        match std::mem::replace(&mut *self.state(), FeedState::Closed) {
            FeedState::Live(session) => Some(session),
            FeedState::Waiting(_) | FeedState::Closed => None,
        }
    }

    /// Length of the audio of this recording so far.
    pub(super) fn audio_ms(&self) -> u64 {
        self.samples.load(Ordering::Relaxed) / 16
    }
}

/// How a session ended: with its raw text or without.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum End {
    Text(String),
    Aborted(AbortReason),
}

#[derive(Default)]
struct EndState {
    /// The engine thread asked for the end (finish, cancel); an end before that is reported by the sink
    requested: bool,
    end: Option<End>,
    /// The sink reported the end to the core thread
    notified: bool,
}

/// The end of one session, written by its sink, read by the engine thread.
#[derive(Default)]
pub(super) struct EndSlot(Mutex<EndState>);

impl EndSlot {
    fn state(&self) -> MutexGuard<'_, EndState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The engine thread asks for the end; from now on the sink reports nothing.
    pub(super) fn request(&self) {
        self.state().requested = true;
    }

    /// The end, once the session's thread has ended, and whether the sink already reported it.
    pub(super) fn take(&self) -> (Option<End>, bool) {
        let mut s = self.state();
        (s.end.take(), s.notified)
    }

    /// Did the session end by itself after a panic of its engine? The engine thread drops its cache then.
    pub(super) fn panicked(&self) -> bool {
        matches!(&self.state().end, Some(End::Aborted(AbortReason::EngineFailed(m))) if m == PANIC_MESSAGE)
    }
}

/// What the client sees after a panic of the engine (never the panic's own text, it may quote dictated text; the panic
/// hook logs the source location).
pub(super) fn panic_message() -> String {
    format!("engine thread panicked: {}", crate::panic_report::WITHHELD)
}

/// The message to the core thread for an end the engine thread did not ask for, as the service reported it before:
/// lost audio like a failed capture, a failed engine like `EngineFailed`, a panic like a panic of the engine thread.
pub(super) fn notice(gen: u64, reason: &AbortReason) -> Option<Msg> {
    match reason {
        AbortReason::Cancelled => None,
        AbortReason::AudioLost(m) => Some(Msg::AudioFailed(gen, m.clone())),
        AbortReason::EngineFailed(m) if m == PANIC_MESSAGE => Some(Msg::Panicked(panic_message())),
        AbortReason::EngineFailed(m) => Some(Msg::EngineFailed(m.clone())),
    }
}

/// Events of one session to the core thread. Never blocks: it only sends on unbounded channels and takes the lock of
/// the [`EndSlot`], which nobody holds for long.
pub(super) struct ServiceSink {
    gen: u64,
    core: Mutex<Sender<Msg>>,
    end: Arc<EndSlot>,
}

impl ServiceSink {
    pub(super) fn new(gen: u64, core: Sender<Msg>, end: Arc<EndSlot>) -> ServiceSink {
        ServiceSink { gen, core: Mutex::new(core), end }
    }

    fn send(&self, msg: Msg) {
        let _ = self.core.lock().unwrap_or_else(|e| e.into_inner()).send(msg);
    }
}

impl EventSink for ServiceSink {
    fn emit(&self, event: Event) {
        match event {
            // the capture side measures the level (`Feed`)
            Event::Level { .. } => {}
            Event::Partial { stable, tail, .. } => self.send(Msg::Partial(Partial { stable, tail })),
            Event::PassFailed { message, .. } => self.send(Msg::Error(message)),
            Event::Final { text, .. } => self.end.state().end = Some(End::Text(text)),
            Event::Aborted { reason, .. } => {
                let msg = {
                    let mut s = self.end.state();
                    let msg = if s.requested { None } else { notice(self.gen, &reason) };
                    s.notified = msg.is_some();
                    s.end = Some(End::Aborted(reason));
                    msg
                };
                if let Some(msg) = msg {
                    self.send(msg);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::SessionOptions;
    use std::sync::mpsc;

    /// Counts what it gets; its final text names the samples in the order they came (first and last value).
    #[derive(Default)]
    struct Counting {
        pcm: Vec<f32>,
    }

    impl Engine for Counting {
        fn push(&mut self, pcm: &[f32]) {
            self.pcm.extend_from_slice(pcm)
        }
        fn due(&self) -> bool {
            false
        }
        fn tick(&mut self) -> anyhow::Result<Option<Partial>> {
            Ok(None)
        }
        fn finish(&mut self) -> anyhow::Result<String> {
            let order_kept = self.pcm.windows(2).all(|w| w[0] <= w[1]);
            Ok(format!("samples={} ordered={order_kept}", self.pcm.len()))
        }
        fn reset(&mut self) {
            self.pcm.clear()
        }
    }

    fn start(feed: &Feed) -> (Arc<EndSlot>, mpsc::Receiver<Msg>) {
        start_with(feed, Box::new(Counting::default()), 10_000)
    }

    fn start_with(feed: &Feed, engine: Box<dyn Engine>, queue_ms: u64) -> (Arc<EndSlot>, mpsc::Receiver<Msg>) {
        let (tx, rx) = mpsc::channel();
        let end = Arc::new(EndSlot::default());
        let slot: EngineSlot = Arc::new(Mutex::new(engine));
        let opts = SessionOptions { queue_ms, max_listen_s: 0, ..SessionOptions::default() };
        let lent = Lent { engine: slot, final_ms: Arc::default() };
        let session = Session::start_with(feed.id, lent, &opts, Box::new(ServiceSink::new(feed.id.0, tx, end.clone())));
        feed.go_live(session);
        (end, rx)
    }

    /// A feed for the tests; what it tells the core thread arrives on the receiver.
    fn feed(gen: u64) -> (Arc<Feed>, mpsc::Receiver<Msg>) {
        let (tx, rx) = mpsc::channel();
        (Feed::new(gen, tx), rx)
    }

    fn ramp(from: usize, n: usize) -> Vec<f32> {
        (from..from + n).map(|i| i as f32).collect()
    }

    /// Audio captured while the model loads goes first, in one block and in order; later blocks follow it.
    #[test]
    fn held_audio_goes_first_and_in_order() {
        let (feed, _core) = feed(4);
        feed.push(ramp(0, 8000));
        feed.push(ramp(8000, 8000));
        let (end, _rx) = start(&feed);
        feed.push(ramp(16_000, 160));
        assert_eq!(feed.audio_ms(), 1010);
        let session = feed.close().expect("the session runs");
        end.request();
        session.finish().wait().expect("the engine comes back");
        assert_eq!(end.take(), (Some(End::Text("samples=16160 ordered=true".into())), false));
        // after the end nothing is fed or counted
        feed.push(ramp(0, 160));
        assert_eq!(feed.audio_ms(), 1010);
    }

    /// After the stop, blocks of a capture thread that missed the end are dropped; what was held still reaches the session.
    #[test]
    fn blocks_after_the_stop_are_dropped() {
        let (feed, _core) = feed(6);
        feed.push(ramp(0, 1600));
        feed.stop_intake();
        feed.push(ramp(1600, 160));
        let (end, _rx) = start(&feed);
        feed.push(ramp(1760, 160));
        assert_eq!(feed.audio_ms(), 100);
        end.request();
        feed.close().expect("the session runs").finish().wait().expect("the engine comes back");
        assert_eq!(end.take().0, Some(End::Text("samples=1600 ordered=true".into())));
    }

    /// Counts like [`Counting`]; its first pass waits until the test opens the gate (a pass on a slow machine).
    struct Slow {
        inner: Counting,
        gate: Arc<(Mutex<(bool, bool)>, std::sync::Condvar)>,
    }

    impl Engine for Slow {
        fn push(&mut self, pcm: &[f32]) {
            self.inner.push(pcm)
        }
        fn due(&self) -> bool {
            !self.gate.0.lock().unwrap().0
        }
        fn tick(&mut self) -> anyhow::Result<Option<Partial>> {
            let (lock, cv) = &*self.gate;
            let mut g = lock.lock().unwrap();
            g.0 = true;
            cv.notify_all();
            while !g.1 {
                g = cv.wait(g).unwrap();
            }
            Ok(None)
        }
        fn finish(&mut self) -> anyhow::Result<String> {
            self.inner.finish()
        }
        fn reset(&mut self) {
            self.inner.reset()
        }
    }

    /// F2 of the review of block 6: a block that finds the queue full is reported to the core thread at once, while the
    /// pass still runs; the feed takes nothing more, and the session still ends with the text before the gap.
    #[test]
    fn a_full_queue_is_reported_at_once_and_keeps_the_text() {
        let (feed, core) = feed(7);
        let gate = Arc::new((Mutex::new((false, false)), std::sync::Condvar::new()));
        let (end, _rx) = start_with(&feed, Box::new(Slow { inner: Counting::default(), gate: gate.clone() }), 20);
        feed.push(ramp(0, 320));
        {
            let (lock, cv) = &*gate;
            let mut g = lock.lock().unwrap();
            while !g.0 {
                g = cv.wait(g).unwrap();
            }
        }
        feed.push(ramp(320, 320));
        feed.push(ramp(640, 320));
        assert!(matches!(core.try_recv(), Ok(Msg::AudioCut(7, m)) if m == QUEUE_FULL_MESSAGE), "reported while the pass runs");
        feed.push(ramp(960, 320));
        assert!(core.try_recv().is_err(), "reported once, nothing taken after the gap");
        {
            let (lock, cv) = &*gate;
            lock.lock().unwrap().1 = true;
            cv.notify_all();
        }
        end.request();
        feed.close().expect("the session runs").finish().wait().expect("the engine comes back");
        assert_eq!(end.take().0, Some(End::Text("samples=640 ordered=true".into())));
    }

    /// A feed closed before its model was ready drops its audio and ends a late session without text.
    #[test]
    fn a_closed_feed_drops_audio() {
        let (feed, _core) = feed(5);
        feed.push(ramp(0, 160));
        assert!(feed.close().is_none());
        let (end, rx) = start(&feed);
        let t = std::time::Instant::now();
        while end.take().0.is_none() {
            assert!(t.elapsed() < std::time::Duration::from_secs(5), "the late session did not end");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(rx.try_iter().next().is_none(), "a requested end is not reported");
    }

    /// Ends the engine thread did not ask for reach the core thread with the messages of the old path.
    #[test]
    fn ends_by_themselves_are_reported_once() {
        assert!(matches!(notice(3, &AbortReason::AudioLost("lost".into())), Some(Msg::AudioFailed(3, m)) if m == "lost"));
        assert!(matches!(notice(3, &AbortReason::EngineFailed("broken".into())), Some(Msg::EngineFailed(m)) if m == "broken"));
        assert!(matches!(notice(3, &AbortReason::EngineFailed(PANIC_MESSAGE.into())), Some(Msg::Panicked(m)) if m.contains("panicked")));
        assert!(notice(3, &AbortReason::Cancelled).is_none());

        let (tx, rx) = mpsc::channel();
        let end = Arc::new(EndSlot::default());
        let sink = ServiceSink::new(3, tx, end.clone());
        sink.emit(Event::Aborted { session: SessionId(3), reason: AbortReason::EngineFailed("broken".into()) });
        assert!(matches!(rx.try_recv(), Ok(Msg::EngineFailed(_))));
        assert_eq!(end.take(), (Some(End::Aborted(AbortReason::EngineFailed("broken".into()))), true));

        // asked for: the engine thread reports it itself
        let (tx, rx) = mpsc::channel();
        let end = Arc::new(EndSlot::default());
        let sink = ServiceSink::new(3, tx, end.clone());
        end.request();
        sink.emit(Event::Aborted { session: SessionId(3), reason: AbortReason::EngineFailed("broken".into()) });
        assert!(rx.try_recv().is_err());
        assert!(!end.take().1);
    }
}
