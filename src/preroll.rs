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

//! Vorlauf-Puffer (`features.preroll`, F5 Schritt 3): ein dauerhaft offener Aufnahme-Stream, dessen letzte
//! [`PREROLL_MS`] Millisekunden nur im Arbeitsspeicher liegen und beim Tastendruck vor die Aufnahme gesetzt werden.
//!
//! **Ein Stream, kein zweiter beim Tastendruck:** zwei Pulse-Streams lassen sich nie Probe für Probe aneinanderfügen.
//! Der Dauerstream hat darum eine Weiche hinter einem Mutex ([`Standing`]): im Leerlauf füllt er den Ring, in einer
//! Sitzung reicht er jeden Block an deren Sink weiter. [`Standing::go_live`] leert den Ring in den Sink und stellt die
//! Weiche im selben Lock um; der Audio-Thread wartet am selben Lock. Darum gibt es am Übergang weder eine Lücke noch ein
//! doppeltes Sample.
//!
//! **Kosten:** im Leerlauf liest der Dauerstream in Blöcken von [`crate::audio::STANDING_FRAGMENT_MS`] (50 ms) statt 10 ms.
//! Die Aufwachrate und damit die Last von Daemon, pipewire und pipewire-pulse sinkt auf etwa ein Fünftel (Messung bei
//! `STANDING_FRAGMENT_MS`). Der Strom ist derselbe, der Anfang einer Aufnahme verliert nichts: was beim Tastendruck noch
//! im Server steht, kommt gleich danach als Block der Sitzung. Am Ende einer Sitzung wartet [`LiveGuard`] auf den Block, der
//! gerade gefüllt wird (höchstens 80 ms), damit das zuletzt Gesprochene nicht fehlt.
//!
//! **Datenschutz:** der Ring wird nie auf Platte geschrieben, nie geloggt (die Messpunkte tragen nur Zahlen, siehe
//! [`crate::audio::Tracer`]) und nur an die laufende Aufnahme übergeben. Am Ende einer Sitzung, beim Schließen und bei
//! jeder Unterbrechung wird er geleert; nach einer Aufnahme bleibt nichts übrig.
//!
//! **Alter:** Blöcke tragen ihre Ankunftszeit auf `CLOCK_BOOTTIME` (zählt anders als `Instant` die Zeit im Suspend mit).
//! Eine Lücke zwischen zwei Blöcken von mehr als [`MAX_GAP_MS`] (Suspend, hängender Server) leert den Ring. Liefert der
//! Server nach einer Pause einen Rückstau auf einmal, passt `Ring::take` die Länge an die verstrichene Zeit an, statt
//! den Rückstau als Vorlauf auszugeben. Ist der letzte Block beim Tastendruck älter als [`MAX_GAP_MS`] oder kam noch
//! keiner, lehnt `go_live` ab, und der Daemon öffnet wie bei ausgeschaltetem Puffer frisch.

use crate::audio::{AudioSource, Capture, Tracer, SAMPLE_RATE};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Länge des Vorlaufs. Gemessen (PR #38, `PLAN-features.md` F5): vom Tastendruck bis zum ersten Block vergehen 52/74 ms
/// (Median/Maximum), bis zum ersten Sample der Aufnahme bei einem kalten USB-Mikrofon bis zu 85 ms, und eine langsame
/// Fokusabfrage kann weitere 250 ms kosten. 500 ms decken diese Summe mit Reserve ab, nehmen aber nicht mehr Gesprochenes
/// vor dem Tastendruck mit als nötig (Silero und Whisper erhalten ohnehin 250 ms vor dem ersten Sprachbereich).
pub const PREROLL_MS: usize = 500;
pub const PREROLL_SAMPLES: usize = SAMPLE_RATE as usize * PREROLL_MS / 1000;
/// Größte Lücke zwischen zwei Blöcken (und größtes Alter des letzten Blocks beim Tastendruck), die als lückenlos gilt.
/// Blöcke kommen alle 10 ms; 250 ms überstehen jede Planungsverzögerung, nicht aber einen Suspend.
pub const MAX_GAP_MS: u64 = 250;
const MAX_GAP_NS: u64 = MAX_GAP_MS * 1_000_000;

/// Jetzt in Nanosekunden auf `CLOCK_BOOTTIME`.
pub fn boottime_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` ist ein gültiger Zeiger auf eine lebende `timespec`.
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) } != 0 {
        // CLOCK_BOOTTIME gibt es seit Linux 2.6.39; ohne ihn zählt die Monotonic-Uhr (ohne Suspend, Rest bleibt gültig).
        // SAFETY: wie oben
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    }
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// Die letzten höchstens [`PREROLL_SAMPLES`] Proben mit der Ankunftszeit je Block. Rein und ohne Uhr testbar: jede
/// Zeit wird übergeben.
#[derive(Default)]
pub struct Ring {
    blocks: VecDeque<(u64, Vec<f32>)>,
    samples: usize,
    /// Ankunft des jüngsten Blocks, auch wenn der Ring danach geleert wurde (Leerlauf und Sitzung); `None` = noch kein Block
    last_at: Option<u64>,
}

impl Ring {
    pub fn push(&mut self, at: u64, block: Vec<f32>) {
        if self.last_at.is_some_and(|t| at.saturating_sub(t) > MAX_GAP_NS) {
            self.clear();
        }
        self.last_at = Some(at);
        self.samples += block.len();
        self.blocks.push_back((at, block));
        // Der Ring behält immer mindestens PREROLL_SAMPLES; `take` schneidet auf die genaue Länge
        while self.blocks.len() > 1 && self.samples - self.blocks[0].1.len() >= PREROLL_SAMPLES {
            if let Some((_, b)) = self.blocks.pop_front() {
                self.samples -= b.len();
            }
        }
    }

    /// Während einer Sitzung: der Strom lebt, auch wenn er nicht in den Ring schreibt.
    pub fn touch(&mut self, at: u64) {
        self.last_at = Some(at);
    }

    /// Verwirft den Inhalt. Die Ankunftszeit des jüngsten Blocks bleibt: der Strom lebt weiter.
    pub fn clear(&mut self) {
        self.blocks.clear();
        self.samples = 0;
    }

    pub fn len(&self) -> usize {
        self.samples
    }

    pub fn is_empty(&self) -> bool {
        self.samples == 0
    }

    /// Nimmt den Vorlauf heraus (älteste Probe zuerst, höchstens [`PREROLL_SAMPLES`]) und leert den Ring. `None`, wenn
    /// noch kein Block kam oder der jüngste mehr als [`MAX_GAP_MS`] vor `now` ankam (der Strom liefert nicht mehr).
    pub fn take(&mut self, now: u64) -> Option<Vec<f32>> {
        let last = self.last_at?;
        if now.saturating_sub(last) > MAX_GAP_NS {
            self.clear();
            return None;
        }
        let mut n = self.samples.min(PREROLL_SAMPLES);
        if let (Some((first_at, first)), Some((last_block_at, _))) = (self.blocks.front(), self.blocks.back()) {
            // Die Blöcke decken so viel Zeit ab: den Abstand der Ankunft plus die Länge des ältesten. Mehr Proben
            // sind ein Rückstau (der Server lieferte Altes auf einmal) und gehören nicht zum Vorlauf.
            let span = last_block_at.saturating_sub(*first_at);
            let real = (span as u128 * SAMPLE_RATE as u128 / 1_000_000_000) as usize + first.len();
            n = n.min(real);
        }
        let mut all: Vec<f32> = Vec::with_capacity(self.samples);
        for (_, b) in &self.blocks {
            all.extend_from_slice(b);
        }
        self.clear();
        let from = all.len() - n.min(all.len());
        Some(all.split_off(from))
    }
}

type Sink = Box<dyn FnMut(Capture) + Send>;

struct Live {
    sink: Sink,
    trace: Tracer,
}

#[derive(Default)]
struct Inner {
    ring: Ring,
    live: Option<Live>,
    /// Der Strom meldete einen Fehler; er liefert nichts mehr und wird ersetzt
    dead: bool,
    /// Blöcke, die in der laufenden Sitzung an deren Sink gingen (für das Ausliefern des Rests beim Ende)
    live_blocks: u64,
}

#[derive(Default)]
struct Switch {
    inner: Mutex<Inner>,
    /// Wird nach jedem Block der Sitzung und beim Fehler geweckt
    block: Condvar,
}

type Shared = Arc<Switch>;

fn lock(shared: &Shared) -> MutexGuard<'_, Inner> {
    shared.inner.lock().unwrap_or_else(|e| e.into_inner())
}

/// So lange wartet das Ende einer Sitzung höchstens auf den Block, der gerade beim Server gefüllt wird (ein Fragment
/// plus Reserve). Liefert der Strom nicht mehr, geht die Sitzung danach trotzdem zu Ende.
const DRAIN_MAX: Duration = Duration::from_millis(crate::audio::STANDING_FRAGMENT_MS as u64 + 30);

/// Was der Dauerstream dem Daemon meldet (ohne Audio).
#[derive(Debug, PartialEq, Eq)]
pub enum StandingEvent {
    /// Der erste Block liegt vor
    Opened,
    /// Der Strom ist beendet (Gerät weg, Server neu gestartet, Öffnen gescheitert)
    Failed(String),
}

/// Der dauerhaft offene Aufnahme-Stream mit Ring und Weiche. Drop schließt den Stream und leert den Ring.
pub struct Standing {
    shared: Shared,
    source: String,
    _rec: Box<dyn Send>,
}

impl Standing {
    /// Öffnet den Stream auf `source` (leer = Standard). `events` wird auf dem Audio-Thread aufgerufen und darf nicht
    /// blockieren.
    pub fn open(audio: &dyn AudioSource, source: &str, events: impl Fn(StandingEvent) + Send + 'static) -> Standing {
        let shared: Shared = Arc::default();
        let inner = shared.clone();
        let sink = Box::new(move |c: Capture| {
            let mut g = lock(&inner);
            match c {
                Capture::Block(b) => {
                    let now = boottime_ns();
                    match g.live.as_mut() {
                        Some(l) => {
                            l.trace.block(&b);
                            (l.sink)(Capture::Block(b));
                            g.ring.touch(now);
                            g.live_blocks += 1;
                            inner.block.notify_all();
                        }
                        None => g.ring.push(now, b),
                    }
                }
                Capture::Opened(_) => {
                    drop(g);
                    events(StandingEvent::Opened);
                }
                Capture::Failed(e) => {
                    g.dead = true;
                    g.ring.clear();
                    if let Some(l) = g.live.as_mut() {
                        (l.sink)(Capture::Failed(e.clone()));
                    }
                    drop(g);
                    inner.block.notify_all();
                    events(StandingEvent::Failed(e));
                }
            }
        });
        let rec = audio.open_standing(source, sink);
        Standing { shared, source: source.to_string(), _rec: rec }
    }

    /// Die Quelle, auf der der Stream geöffnet wurde.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Setzt den Vorlauf vor die Aufnahme: `head` bekommt den Pufferinhalt (nur wenn er nicht leer ist), danach geht jeder
    /// Block an `sink`. Beides geschieht unter dem Lock des Audio-Threads, es gibt also keine Lücke und kein doppeltes
    /// Sample. `Err` gibt den Sink zurück, wenn der Strom nicht lebt (Fehler gemeldet, noch kein Block, letzter Block zu
    /// alt) oder schon eine Sitzung läuft; dann öffnet der Aufrufer frisch.
    pub fn go_live(&self, head: impl FnOnce(Vec<f32>), sink: Sink) -> Result<LiveGuard, Sink> {
        let mut g = lock(&self.shared);
        if g.dead || g.live.is_some() {
            return Err(sink);
        }
        let Some(pre) = g.ring.take(boottime_ns()) else { return Err(sink) };
        let mut trace = Tracer::new();
        trace.first_read(pre.len());
        trace.block(&pre);
        tracing::debug!(target: "dictate_capture", stage = "preroll", samples = pre.len());
        if !pre.is_empty() {
            head(pre);
        }
        g.live = Some(Live { sink, trace });
        Ok(LiveGuard { shared: self.shared.clone() })
    }
}

impl Drop for Standing {
    fn drop(&mut self) {
        lock(&self.shared).ring.clear();
        // danach schließt `_rec` den Stream
    }
}

/// Hält die Weiche auf „Sitzung“; Drop stellt sie zurück auf „Puffern“ und leert den Ring. Vorher wartet Drop auf den
/// Block, der beim Server gerade gefüllt wird (höchstens [`DRAIN_MAX`], im Schnitt ein halbes Fragment), damit das zuletzt
/// Gesprochene nicht fehlt: die Aufnahme ohne Vorlauf wartet auf ihren Thread genauso (`Recording::drop`), nur bei 10 ms
/// statt 50 ms Fragmenten.
pub struct LiveGuard {
    shared: Shared,
}

impl Drop for LiveGuard {
    fn drop(&mut self) {
        let mut g = lock(&self.shared);
        if g.live.is_some() && !g.dead {
            let seen = g.live_blocks;
            let deadline = Instant::now() + DRAIN_MAX;
            while g.live_blocks == seen && !g.dead {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                g = self.shared.block.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
            }
        }
        if let Some(l) = g.live.take() {
            l.trace.finish();
        }
        g.ring.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    const MS: u64 = 1_000_000;

    fn block(start: usize, n: usize) -> Vec<f32> {
        (start..start + n).map(|i| i as f32).collect()
    }

    /// Füllt den Ring mit fortlaufenden Proben im Takt von 10 ms; liefert die nächste Probennummer und die Zeit.
    fn fill(r: &mut Ring, blocks: usize) -> (usize, u64) {
        let mut at = 1_000 * MS;
        for i in 0..blocks {
            r.push(at, block(i * 160, 160));
            at += 10 * MS;
        }
        (blocks * 160, at - 10 * MS)
    }

    #[test]
    fn keeps_only_the_last_500_ms_in_order() {
        let mut r = Ring::default();
        let (next, last) = fill(&mut r, 200);
        assert!(r.len() >= PREROLL_SAMPLES && r.len() < PREROLL_SAMPLES + 160);
        let pre = r.take(last + 5 * MS).unwrap();
        assert_eq!(pre.len(), PREROLL_SAMPLES);
        assert_eq!(pre, block(next - PREROLL_SAMPLES, PREROLL_SAMPLES), "the newest samples, oldest first, gapless");
        assert!(r.is_empty(), "taking empties the ring");
    }

    #[test]
    fn short_history_returns_everything() {
        let mut r = Ring::default();
        let (next, last) = fill(&mut r, 7);
        assert_eq!(r.take(last).unwrap(), block(0, next));
    }

    #[test]
    fn no_block_yet_or_a_stale_stream_gives_none() {
        let mut r = Ring::default();
        assert!(r.take(5).is_none(), "nothing arrived yet");
        let (_, last) = fill(&mut r, 20);
        assert!(r.take(last + MAX_GAP_MS * MS + 1).is_none());
        assert!(r.is_empty(), "the stale content is dropped");
        // genau an der Grenze lebt der Strom noch
        let mut r = Ring::default();
        let (_, last) = fill(&mut r, 20);
        assert!(r.take(last + MAX_GAP_MS * MS).is_some());
    }

    #[test]
    fn a_gap_between_blocks_drops_what_came_before() {
        let mut r = Ring::default();
        let (_, last) = fill(&mut r, 30);
        // Suspend: nach 8 Stunden kommt der nächste Block
        let resumed = last + 8 * 3600 * 1000 * MS;
        r.push(resumed, block(100_000, 160));
        r.push(resumed + 10 * MS, block(100_160, 160));
        assert_eq!(r.take(resumed + 15 * MS).unwrap(), block(100_000, 320), "nothing older than the gap");
    }

    #[test]
    fn a_backlog_burst_is_cut_to_the_elapsed_time() {
        let mut r = Ring::default();
        // 60 Blöcke (600 ms Audio) treffen innerhalb von 3 ms ein: der Server lieferte Altes auf einmal
        let t0 = 1_000 * MS;
        for i in 0..60 {
            r.push(t0 + i as u64 * 50_000, block(i * 160, 160));
        }
        let pre = r.take(t0 + 3 * MS + 1).unwrap();
        assert!(pre.len() <= 160 + 3 * 16 + 16, "only the elapsed time plus one block, got {}", pre.len());
        assert_eq!(*pre.last().unwrap(), (60 * 160 - 1) as f32, "and it is the newest part");
    }

    #[test]
    fn clearing_keeps_the_stream_alive() {
        let mut r = Ring::default();
        let (_, last) = fill(&mut r, 20);
        r.clear();
        assert_eq!(r.take(last + 20 * MS).unwrap(), Vec::<f32>::new(), "alive but empty right after a session");
    }

    /// Attrappe: ein Erzeuger mit fortlaufend nummerierten Proben in einem eigenen Thread.
    struct Counter {
        stop: Arc<AtomicBool>,
        fail_after: Option<usize>,
        /// Pause zwischen zwei Blöcken
        pause_us: u64,
    }
    struct CounterRec(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);
    impl Drop for CounterRec {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
            if let Some(h) = self.1.take() {
                let _ = h.join();
            }
        }
    }
    impl AudioSource for Counter {
        fn open(&self, _source: &str, mut sink: Box<dyn FnMut(Capture) + Send>) -> Box<dyn Send> {
            let stop = self.stop.clone();
            let fail_after = self.fail_after;
            let pause = std::time::Duration::from_micros(self.pause_us);
            let h = std::thread::spawn(move || {
                sink(Capture::Opened(std::time::Duration::ZERO));
                let mut next = 0usize;
                let mut blocks = 0usize;
                while !stop.load(Ordering::SeqCst) {
                    if fail_after == Some(blocks) {
                        sink(Capture::Failed("gone".into()));
                        return;
                    }
                    sink(Capture::Block(block(next, 160)));
                    next += 160;
                    blocks += 1;
                    std::thread::sleep(pause);
                }
            });
            Box::new(CounterRec(self.stop.clone(), Some(h)))
        }
    }

    fn wait_for(what: &str, f: impl Fn() -> bool) {
        let t = std::time::Instant::now();
        while !f() {
            assert!(t.elapsed() < std::time::Duration::from_secs(5), "timeout: {what}");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn hand_over_is_gapless_without_duplicates_while_the_producer_runs() {
        for _ in 0..20 {
            let audio = Counter { stop: Arc::new(AtomicBool::new(false)), fail_after: None, pause_us: 400 };
            let standing = Standing::open(&audio, "", |_| {});
            // erst Vorlauf sammeln, dann mitten im Lauf umschalten
            std::thread::sleep(std::time::Duration::from_millis(40));
            let got: Arc<Mutex<Vec<f32>>> = Arc::default();
            let g1 = got.clone();
            let g2 = got.clone();
            let guard = standing
                .go_live(
                    move |pre| {
                        assert!(pre.len() <= PREROLL_SAMPLES);
                        g1.lock().unwrap().extend(pre)
                    },
                    Box::new(move |c| {
                        if let Capture::Block(b) = c {
                            g2.lock().unwrap().extend(b)
                        }
                    }),
                )
                .unwrap_or_else(|_| panic!("the stream was alive"));
            wait_for("live blocks", || got.lock().unwrap().len() > PREROLL_SAMPLES + 3_000);
            drop(guard);
            let seen = got.lock().unwrap().clone();
            for (i, w) in seen.windows(2).enumerate() {
                assert_eq!(w[1], w[0] + 1.0, "gap or duplicate at index {i}: {} then {}", w[0], w[1]);
            }
            // nach dem Ende der Sitzung kommt nichts mehr an
            let n = got.lock().unwrap().len();
            std::thread::sleep(std::time::Duration::from_millis(10));
            assert_eq!(got.lock().unwrap().len(), n);
            drop(standing);
            audio.stop.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn nothing_from_a_session_is_kept_for_the_next_one() {
        let audio = Counter { stop: Arc::new(AtomicBool::new(false)), fail_after: None, pause_us: 400 };
        let standing = Standing::open(&audio, "", |_| {});
        std::thread::sleep(std::time::Duration::from_millis(30));
        let first: Arc<Mutex<Vec<f32>>> = Arc::default();
        let f2 = first.clone();
        let guard = standing
            .go_live(
                |_| {},
                Box::new(move |c| {
                    if let Capture::Block(b) = c {
                        f2.lock().unwrap().extend(b)
                    }
                }),
            )
            .unwrap_or_else(|_| panic!());
        wait_for("session audio", || first.lock().unwrap().len() > 4_000);
        drop(guard);
        let last_of_first = *first.lock().unwrap().last().unwrap();
        let pre: Arc<Mutex<Vec<f32>>> = Arc::default();
        let p2 = pre.clone();
        // sofort nach dem Ende: der Vorlauf enthält nur Proben, die nach dem Ende der ersten Sitzung ankamen
        let guard2 = standing.go_live(move |p| p2.lock().unwrap().extend(p), Box::new(|_| {})).unwrap_or_else(|_| panic!());
        for v in pre.lock().unwrap().iter() {
            assert!(*v > last_of_first, "session audio came back as pre-roll");
        }
        drop(guard2);
    }

    #[test]
    fn a_failed_stream_refuses_the_hand_over_and_reports_once() {
        let audio = Counter { stop: Arc::new(AtomicBool::new(false)), fail_after: Some(30), pause_us: 400 };
        let events: Arc<Mutex<Vec<StandingEvent>>> = Arc::default();
        let e2 = events.clone();
        let standing = Standing::open(&audio, "", move |e| e2.lock().unwrap().push(e));
        wait_for("failure", || events.lock().unwrap().contains(&StandingEvent::Failed("gone".into())));
        assert_eq!(events.lock().unwrap()[0], StandingEvent::Opened);
        assert!(standing.go_live(|_| panic!("no pre-roll from a dead stream"), Box::new(|_| {})).is_err());
    }

    #[test]
    fn a_failure_during_a_session_reaches_the_session_sink() {
        let audio = Counter { stop: Arc::new(AtomicBool::new(false)), fail_after: Some(1500), pause_us: 400 };
        let standing = Standing::open(&audio, "", |_| {});
        std::thread::sleep(std::time::Duration::from_millis(15));
        let failed = Arc::new(AtomicBool::new(false));
        let f2 = failed.clone();
        let _guard = standing
            .go_live(
                |_| {},
                Box::new(move |c| {
                    if matches!(c, Capture::Failed(_)) {
                        f2.store(true, Ordering::SeqCst)
                    }
                }),
            )
            .unwrap_or_else(|_| panic!());
        wait_for("failure in the session", || failed.load(Ordering::SeqCst));
    }

    /// Beim Ende der Sitzung kommt der Block an, der gerade gefüllt wird (wie das `join` der Aufnahme ohne Vorlauf):
    /// das zuletzt Gesprochene fehlt nicht.
    #[test]
    fn ending_a_session_delivers_the_block_in_flight() {
        let audio = Counter { stop: Arc::new(AtomicBool::new(false)), fail_after: None, pause_us: 20_000 };
        let standing = Standing::open(&audio, "", |_| {});
        std::thread::sleep(std::time::Duration::from_millis(60));
        let blocks = Arc::new(Mutex::new(0usize));
        let b2 = blocks.clone();
        let guard = standing
            .go_live(
                |_| {},
                Box::new(move |c| {
                    if let Capture::Block(_) = c {
                        *b2.lock().unwrap() += 1
                    }
                }),
            )
            .unwrap_or_else(|_| panic!());
        wait_for("session blocks", || *blocks.lock().unwrap() >= 3);
        let before = *blocks.lock().unwrap();
        let t = std::time::Instant::now();
        drop(guard);
        assert!(*blocks.lock().unwrap() > before, "the block in flight was lost");
        assert!(t.elapsed() < DRAIN_MAX + std::time::Duration::from_millis(40), "waited {:?}", t.elapsed());
    }

    /// Liefert der Strom nichts mehr, geht das Ende trotzdem nach `DRAIN_MAX` durch.
    #[test]
    fn ending_a_session_does_not_wait_longer_than_the_limit() {
        let audio = Counter { stop: Arc::new(AtomicBool::new(false)), fail_after: None, pause_us: 600_000 };
        let standing = Standing::open(&audio, "", |_| {});
        std::thread::sleep(std::time::Duration::from_millis(30));
        let guard = standing.go_live(|_| {}, Box::new(|_| {})).unwrap_or_else(|_| panic!());
        let t = std::time::Instant::now();
        drop(guard);
        let waited = t.elapsed();
        assert!(waited >= DRAIN_MAX - std::time::Duration::from_millis(5) && waited < DRAIN_MAX + std::time::Duration::from_millis(100), "waited {waited:?}");
        audio.stop.store(true, Ordering::SeqCst);
        drop(standing);
    }
}
