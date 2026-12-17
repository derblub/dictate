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
//! **Die Quelle ist geprüft** ([`crate::audio::pulse_capture`]): der Stream liegt nachweislich auf der gewählten Quelle (gepinnt
//! mit `DONT_MOVE`, vor dem ersten Block bestätigt, alle fünf Sekunden erneut), sonst meldet er einen Fehler, der Ring wird
//! geleert und der Daemon öffnet nach der Wartezeit neu. Ohne gewählte Quelle ist der Stream auf die aufgelöste
//! Standardquelle gepinnt; wechselt sie, öffnet der Reader auf der neuen und meldet [`Capture::SourceChanged`] (der Ring
//! wird geleert, eine laufende Sitzung geht weiter), und [`Standing::go_live`] fragt den Server vorher noch einmal.
//!
//! **Alter nach Aufnahmezeit, nicht nach Länge:** jeder Block trägt den Zeitpunkt, zu dem er aufgenommen wurde
//! (`CLOCK_BOOTTIME`, zählt die Zeit im Suspend mit). Der Server liefert ein Fragment, wenn es voll ist; [`Pace`] vergleicht
//! die Ankunft mit diesem Takt. Kommt ein Block später als [`MAX_LATE_MS`] oder früher als [`MAX_EARLY_MS`] als der Takt
//! erwartet (Suspend, hängender Server, Rückstau, der auf einmal kommt), ist sein Alter nicht belegt: der Ring wird geleert
//! und der Block verworfen, bis ein Block wieder im Takt ankommt (dann ist der Rückstau abgebaut). Ein verspäteter Block
//! bekommt den Zeitpunkt, an dem er nach dem Takt fertig war, nicht den der Ankunft. [`Ring::take`] schneidet auf Proben,
//! die höchstens [`PREROLL_MS`] vor dem Tastendruck aufgenommen wurden, auf die Probe genau; Fehler der Zeit: höchstens
//! die Verspätung, die noch als belegt gilt, dazu die feste Verzögerung von Quelle und pipewire-pulse (zehn bis einige
//! zehn Millisekunden), die `Pace` nicht sieht (offener Punkt N6).
//!
//! **Ende einer Sitzung:** [`LiveGuard`] merkt sich den Zeitpunkt des Endes (`t_stop`) und wartet auf den Block, der ihn
//! überspannt (höchstens [`DRAIN_MAX`]). Dessen Teil bis `t_stop` geht an die Sitzung, nichts danach; der ganze Block
//! geht in den Ring, der alles vor `t_stop` verwirft (`floor`). Darum erreicht nach dem Ende nichts die Sitzung, und
//! nichts aus der alten Sitzung beginnt die nächste. Was nach `t_stop` aufgenommen wurde, ist für ein schnelles nächstes
//! Diktat ein gültiger Vorlauf.
//!
//! **Datenschutz:** der Ring wird nie auf Platte geschrieben, nie geloggt und nur an die laufende Aufnahme übergeben. Weder
//! der Dauerstream noch der Vorlauf haben Messpunkte, die aus Proben etwas ableiten (kein Pegel, keine Position des ersten
//! Signals, keine Länge des Rings). Beim Schließen, bei jeder Unterbrechung und nach jeder Sitzung wird der Ring geleert;
//! ein Block, der nach dem Schließen noch ankommt, wird verworfen (`retired`).
//!
//! **Kosten:** im Leerlauf liest der Dauerstream in Blöcken von [`crate::audio::STANDING_FRAGMENT_MS`] (50 ms) statt 10 ms.
//! Die Aufwachrate und damit die Last von Daemon, pipewire und pipewire-pulse sinkt auf etwa ein Fünftel (Messung bei
//! `STANDING_FRAGMENT_MS`). Der Strom ist derselbe, der Anfang einer Aufnahme verliert nichts: was beim Tastendruck noch
//! im Server steht, kommt gleich danach als Block der Sitzung.

use crate::audio::{AudioSource, Capture, Confirmer, Sink};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use dictate_core::preroll::{samples_in, span_ns};
/// The ring and its constants live in `dictate-core` (phase 1, block 4); the old names stay.
pub use dictate_core::preroll::{Arrival, Ring, MAX_EARLY_MS, MAX_LATE_MS, PREROLL_MS, PREROLL_SAMPLES};

/// Ist beim Ende einer Sitzung weniger als das noch nicht geliefert, wartet [`LiveGuard`] nicht auf den nächsten Block.
const BOUNDARY_SLACK_NS: u64 = 5_000_000;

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

type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

struct Live {
    sink: Sink,
    /// Der Sitzung gehen nur Blöcke zu, deren Alter belegt ist; ein Rückstau aus der Zeit vor dem Tastendruck wird verworfen,
    /// bis ein Block wieder im Takt ankommt. Danach gehen alle Blöcke an die Sitzung.
    accepting: bool,
}

#[derive(Default)]
struct Inner {
    ring: Ring,
    live: Option<Live>,
    /// Der Strom meldete einen Fehler; er liefert nichts mehr und wird ersetzt
    dead: bool,
    /// `Standing` ist geschlossen: nichts mehr annehmen (ein später ankommender Block füllt den Ring nicht neu)
    retired: bool,
    /// Ende der Aufnahme des jüngsten Blocks
    last_end: u64,
    /// Das Ende der Sitzung wartet auf den Block, der diesen Zeitpunkt überspannt
    closing: Option<u64>,
}

#[derive(Default)]
struct Switch {
    inner: Mutex<Inner>,
    /// Wird nach jedem Block der Sitzung, beim Ende der Sitzung und beim Fehler geweckt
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
    /// Der Strom ist beendet (Gerät weg, Quelle nicht die gewählte, Server neu gestartet, Öffnen gescheitert)
    Failed(String),
}

/// Der dauerhaft offene Aufnahme-Stream mit Ring und Weiche. Drop schließt den Stream und leert den Ring.
pub struct Standing {
    shared: Shared,
    source: String,
    clock: Clock,
    /// Prüfung beim Tastendruck (ohne gewählte Quelle: ist die Standardquelle noch dieselbe?), vor dem Lock aufgerufen
    check: Option<Confirmer>,
    _rec: Box<dyn Send>,
}

impl Standing {
    /// Öffnet den Stream auf `source` (leer = Standard). `events` wird auf dem Audio-Thread aufgerufen und darf nicht
    /// blockieren.
    pub fn open(audio: &dyn AudioSource, source: &str, events: impl Fn(StandingEvent) + Send + 'static) -> Standing {
        Standing::open_with_clock(audio, source, Arc::new(boottime_ns), events)
    }

    /// Wie [`Standing::open`] mit eigener Uhr (Nanosekunden; für Tests, die schneller als in Echtzeit liefern).
    pub fn open_with_clock(audio: &dyn AudioSource, source: &str, clock: Clock, events: impl Fn(StandingEvent) + Send + 'static) -> Standing {
        let shared: Shared = Arc::default();
        let inner = shared.clone();
        let now = clock.clone();
        let sink = Box::new(move |c: Capture| {
            let mut g = lock(&inner);
            if g.retired {
                return;
            }
            match c {
                Capture::Block(b) => {
                    let at = now();
                    let arrival = g.ring.arrive(at, b.len());
                    let end = match arrival {
                        Arrival::Fresh(t) => t,
                        Arrival::Unproven => at,
                    };
                    g.last_end = end;
                    if g.live.is_none() {
                        if let Arrival::Fresh(t) = arrival {
                            g.ring.store(t, b);
                        }
                        return;
                    }
                    let fresh = matches!(arrival, Arrival::Fresh(_));
                    if fresh {
                        if let Some(l) = g.live.as_mut() {
                            l.accepting = true;
                        }
                    }
                    let n = b.len();
                    if let Some(t_stop) = g.closing.filter(|t| end >= *t) {
                        // der Block, der das Ende der Sitzung überspannt: der Teil bis `t_stop` geht an die Sitzung, der
                        // ganze Block in den Ring, der alles vor `t_stop` verwirft
                        let head = samples_in(t_stop.saturating_sub(end.saturating_sub(span_ns(n)))).min(n);
                        if let Some(mut l) = g.live.take() {
                            if l.accepting && head > 0 {
                                (l.sink)(Capture::Block(b[..head].to_vec()));
                            }
                        }
                        g.closing = None;
                        g.ring.set_floor(t_stop);
                        if fresh {
                            g.ring.store(end, b);
                        }
                    } else if let Some(l) = g.live.as_mut() {
                        if l.accepting {
                            (l.sink)(Capture::Block(b));
                        }
                    }
                    drop(g);
                    inner.block.notify_all();
                }
                Capture::Opened(_) => {
                    drop(g);
                    events(StandingEvent::Opened);
                }
                Capture::SourceChanged => {
                    // die Standardquelle wechselte: nichts von der alten Quelle bleibt; eine laufende Sitzung geht weiter
                    g.ring.restart();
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
        let (rec, check) = audio.open_standing_checked(source, sink);
        Standing { shared, source: source.to_string(), clock, check, _rec: rec }
    }

    /// Die Quelle, auf der der Stream geöffnet wurde.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Setzt den Vorlauf vor die Aufnahme: `head` bekommt den Pufferinhalt (nur wenn er nicht leer ist), danach geht jeder
    /// Block an `sink`. Beides geschieht unter dem Lock des Audio-Threads, es gibt also keine Lücke und kein doppeltes
    /// Sample. `Err` gibt den Sink zurück, wenn der Strom nicht lebt (Fehler gemeldet, noch kein Block, nicht mehr im
    /// Takt) oder schon eine Sitzung läuft; dann öffnet der Aufrufer frisch (mit geprüfter Quelle).
    pub fn go_live(&self, head: impl FnOnce(Vec<f32>), sink: Sink) -> Result<LiveGuard, Sink> {
        // Noch einmal beim Server fragen, ob der Strom auf der Standardquelle liegt; nach einem Wechsel ist der Ring dann
        // schon geleert. Nie unter dem Lock: der Reader braucht ihn, um zu antworten. Keine Antwort heißt: nicht belegt.
        if self.check.as_ref().is_some_and(|c| !c()) {
            return Err(sink);
        }
        let mut g = lock(&self.shared);
        if g.dead || g.retired || g.live.is_some() {
            return Err(sink);
        }
        let Some(pre) = g.ring.take((self.clock)()) else { return Err(sink) };
        if !pre.is_empty() {
            head(pre);
        }
        let accepting = g.ring.proven();
        // nur ein Zeitpunkt (die Messung des Starts liest ihn), nichts aus den Proben und keine Länge
        tracing::debug!(target: "dictate_capture", stage = "lead_in_handover");
        g.live = Some(Live { sink, accepting });
        Ok(LiveGuard { shared: self.shared.clone(), clock: self.clock.clone() })
    }
}

impl Drop for Standing {
    fn drop(&mut self) {
        let mut g = lock(&self.shared);
        g.retired = true;
        g.live = None;
        g.ring.clear();
        drop(g);
        self.shared.block.notify_all();
        // danach schließt `_rec` den Stream und wartet auf den Abbau
    }
}

/// Hält die Weiche auf „Sitzung“; Drop beendet die Sitzung an einer genauen Grenze (siehe Kopf des Moduls) und leert den
/// Ring bis dorthin. Vorher wartet Drop auf den Block, der den Zeitpunkt des Endes überspannt (höchstens [`DRAIN_MAX`], im
/// Schnitt ein halbes Fragment), damit das bis dahin Gesprochene nicht fehlt: die Aufnahme ohne Vorlauf wartet auf ihren
/// Thread genauso (`Recording::drop`), nur bei 10 ms statt 50 ms Fragmenten.
pub struct LiveGuard {
    shared: Shared,
    clock: Clock,
}

impl Drop for LiveGuard {
    fn drop(&mut self) {
        let mut g = lock(&self.shared);
        let t_stop = (self.clock)();
        if g.live.is_some() && !g.dead && !g.retired && g.last_end.saturating_add(BOUNDARY_SLACK_NS) < t_stop {
            g.closing = Some(t_stop);
            let deadline = Instant::now() + DRAIN_MAX;
            while g.live.is_some() && !g.dead && !g.retired {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                g = self.shared.block.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
            }
        }
        g.closing = None;
        // Kam der Grenzblock nicht (Frist, Fehler), endet die Sitzung hier; was danach noch ankommt, geht nur in den Ring
        g.live = None;
        g.ring.set_floor(t_stop);
        if g.dead || g.retired || g.last_end < t_stop {
            g.ring.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    const MS: u64 = 1_000_000;
    /// 10 ms bei 16 kHz
    const B10: usize = 160;

    fn block(start: usize, n: usize) -> Vec<f32> {
        (start..start + n).map(|i| i as f32).collect()
    }

    /// Der Dauerstream und der Vorlauf leiten nichts aus Proben ab und loggen es nicht (Befund 2 der Durchsicht): kein
    /// `Tracer` (Pegel, Position des ersten Signals), kein RMS, keine Ringlänge im Log.
    #[test]
    fn the_standing_path_has_no_sample_derived_tracing() {
        let without_tests = |src: &'static str| &src[..src.find("#[cfg(test)]").unwrap()];
        let preroll = without_tests(include_str!("preroll.rs"));
        // the ring moved into the core (block 4 of the phase 1 plan); the rule goes with it
        let ring = without_tests(include_str!("../crates/dictate-core/src/preroll.rs"));
        for (name, src) in [("preroll.rs", preroll), ("dictate-core preroll.rs", ring), ("pulse_capture.rs", include_str!("audio/pulse_capture.rs"))] {
            for w in ["Tracer", "rms_db", "first_signal", "start_levels", "first_read", "dictate_capture_levels"] {
                assert!(!src.contains(w), "{name} mentions {w}");
            }
            for line in src.lines().filter(|l| l.contains("tracing::") || l.contains("debug!") || l.contains("trace!") || l.contains("info!")) {
                assert!(!line.contains("samples") && !line.contains("rms") && !line.contains("level"), "{name}: {line}");
            }
        }
    }

    /// Eine Quelle, die der Test von Hand füttert, mit eigener Uhr.
    struct Manual {
        sink: Arc<Mutex<Option<Sink>>>,
    }
    impl AudioSource for Manual {
        fn open(&self, _source: &str, sink: Sink) -> Box<dyn Send> {
            *self.sink.lock().unwrap() = Some(sink);
            Box::new(())
        }
    }
    struct Rig {
        standing: Standing,
        feed: Arc<Mutex<Option<Sink>>>,
        clock: Arc<AtomicU64>,
        next: usize,
    }
    impl Rig {
        fn new() -> Rig {
            let feed = Arc::default();
            let audio = Manual { sink: Arc::clone(&feed) };
            let clock = Arc::new(AtomicU64::new(1_000_000 * MS));
            let c = clock.clone();
            let standing = Standing::open_with_clock(&audio, "", Arc::new(move || c.load(Ordering::SeqCst)), |_| {});
            Rig { standing, feed, clock, next: 0 }
        }
        /// Ein Block von `len` Proben trifft `after_ms` nach dem vorigen ein.
        fn block_after(&mut self, after_us: u64, len: usize) -> usize {
            self.clock.fetch_add(after_us * 1000, Ordering::SeqCst);
            let first = self.next;
            self.next += len;
            (self.feed.lock().unwrap().as_mut().unwrap())(Capture::Block(block(first, len)));
            first
        }
        /// `n` Blöcke im Takt von 10 ms.
        fn steady(&mut self, n: usize) {
            for _ in 0..n {
                self.block_after(10_000, B10);
            }
        }
        fn now(&self) -> u64 {
            self.clock.load(Ordering::SeqCst)
        }
    }

    /// Eine neue Standardquelle: nichts von der alten bleibt im Ring, der Strom lebt weiter und beginnt seinen Takt neu.
    #[test]
    fn a_source_change_empties_the_ring_and_keeps_the_stream_alive() {
        let mut rig = Rig::new();
        rig.steady(40);
        (rig.feed.lock().unwrap().as_mut().unwrap())(Capture::SourceChanged);
        // die Lücke des Wechsels ist kein Rückstau: der erste Block des neuen Stroms beginnt den Takt
        rig.block_after(120_000, B10);
        let (got, sink) = collector();
        let pre = Arc::new(Mutex::new(Vec::new()));
        let p = pre.clone();
        let guard = rig.standing.go_live(move |v| p.lock().unwrap().extend(v), sink);
        assert!(guard.is_ok(), "the stream lives on after a source change");
        assert!(pre.lock().unwrap().len() <= B10, "{} samples from the old source", pre.lock().unwrap().len());
        assert!(got.lock().unwrap().is_empty());
    }

    struct Checked {
        feed: Arc<Mutex<Option<Sink>>>,
        answer: Arc<std::sync::atomic::AtomicBool>,
    }
    impl AudioSource for Checked {
        fn open(&self, _source: &str, sink: Sink) -> Box<dyn Send> {
            *self.feed.lock().unwrap() = Some(sink);
            Box::new(())
        }
        fn open_standing_checked(&self, source: &str, sink: Sink) -> (Box<dyn Send>, Option<Confirmer>) {
            let a = self.answer.clone();
            (self.open(source, sink), Some(Arc::new(move || a.load(Ordering::SeqCst))))
        }
    }

    /// Bestätigt der Server die Standardquelle beim Tastendruck nicht, gibt es keinen Vorlauf aus dem Dauerstrom.
    #[test]
    fn an_unconfirmed_default_source_refuses_the_hand_over() {
        let feed = Arc::default();
        let answer = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let audio = Checked { feed: Arc::clone(&feed), answer: answer.clone() };
        let clock = Arc::new(AtomicU64::new(1_000_000 * MS));
        let c = clock.clone();
        let standing = Standing::open_with_clock(&audio, "", Arc::new(move || c.load(Ordering::SeqCst)), |_| {});
        for i in 0..40 {
            clock.fetch_add(10_000_000, Ordering::SeqCst);
            (feed.lock().unwrap().as_mut().unwrap())(Capture::Block(block(i * B10, B10)));
        }
        answer.store(false, Ordering::SeqCst);
        let (_got, sink) = collector();
        let heads = Arc::new(Mutex::new(0usize));
        let h = heads.clone();
        assert!(standing.go_live(move |v| *h.lock().unwrap() += v.len(), sink).is_err());
        assert_eq!(*heads.lock().unwrap(), 0, "nothing was handed over");
        answer.store(true, Ordering::SeqCst);
        let (_got, sink) = collector();
        assert!(standing.go_live(|_| {}, sink).is_ok());
    }

    type Got = Arc<Mutex<Vec<f32>>>;
    fn collector() -> (Got, Sink) {
        let got: Got = Arc::default();
        let g = got.clone();
        (
            got,
            Box::new(move |c| {
                if let Capture::Block(b) = c {
                    g.lock().unwrap().extend(b)
                }
            }),
        )
    }

    #[test]
    fn the_lead_in_precedes_the_session_without_gap_or_duplicate() {
        let mut rig = Rig::new();
        rig.steady(80);
        let (got, sink) = collector();
        let g2 = got.clone();
        let guard = rig.standing.go_live(move |pre| g2.lock().unwrap().extend(pre), sink).unwrap_or_else(|_| panic!());
        rig.steady(10);
        drop(guard);
        let seen = got.lock().unwrap().clone();
        assert!(seen.len() >= PREROLL_SAMPLES);
        for (i, w) in seen.windows(2).enumerate() {
            assert_eq!(w[1], w[0] + 1.0, "gap or duplicate at index {i}");
        }
        assert_eq!(seen.len() - 10 * B10, PREROLL_SAMPLES, "500 ms before the key press and everything after");
    }

    /// Das Ende der Sitzung liegt mitten in einem Block: der Teil bis dahin geht an die Sitzung, nichts danach.
    #[test]
    fn the_session_ends_exactly_at_the_stop_time() {
        let mut rig = Rig::new();
        rig.steady(80);
        let (got, sink) = collector();
        let guard = rig.standing.go_live(|_| {}, sink).unwrap_or_else(|_| panic!());
        rig.steady(5);
        // Ende 8 ms nach dem Ende des jüngsten Blocks; der nächste Block endet bei 10 ms
        rig.clock.fetch_add(8 * MS, Ordering::SeqCst);
        let t_stop = rig.now();
        let before = got.lock().unwrap().len();
        let h = std::thread::spawn(move || drop(guard));
        std::thread::sleep(Duration::from_millis(30));
        assert!(!h.is_finished(), "the end waits for the block that spans it");
        let first = rig.block_after(2_000, B10);
        h.join().unwrap();
        let seen = got.lock().unwrap().clone();
        let added = seen.len() - before;
        assert_eq!(added, samples_in(8 * MS), "only the 8 ms before the stop time, not the 2 ms after it");
        assert_eq!(*seen.last().unwrap(), (first + added - 1) as f32);
        // nach dem Ende kommt nichts mehr bei der Sitzung an
        rig.steady(5);
        assert_eq!(got.lock().unwrap().len(), seen.len());
        // und das Nachher steht im Ring: sofort ein neues Diktat beginnt mit den 2 ms nach dem Ende, nie davor
        let pre: Got = Arc::default();
        let p2 = pre.clone();
        let _g = rig.standing.go_live(move |p| p2.lock().unwrap().extend(p), Box::new(|_| {})).unwrap_or_else(|_| panic!());
        let pre = pre.lock().unwrap().clone();
        assert_eq!(pre[0], (first + added) as f32, "starts at the stop time");
        assert_eq!(pre.len(), 5 * B10 + (B10 - added));
        let _ = t_stop;
    }

    #[test]
    fn nothing_from_a_session_is_kept_for_the_next_one() {
        let mut rig = Rig::new();
        rig.steady(80);
        let (first, sink) = collector();
        let guard = rig.standing.go_live(|_| {}, sink).unwrap_or_else(|_| panic!());
        rig.steady(20);
        let h = std::thread::spawn(move || drop(guard));
        rig.clock.fetch_add(2 * MS, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(10));
        let last_of_first_block = rig.block_after(8_000, B10);
        h.join().unwrap();
        let last_in_first = *first.lock().unwrap().last().unwrap();
        let pre: Got = Arc::default();
        let p2 = pre.clone();
        let _g = rig.standing.go_live(move |p| p2.lock().unwrap().extend(p), Box::new(|_| {})).unwrap_or_else(|_| panic!());
        for v in pre.lock().unwrap().iter() {
            assert!(*v > last_in_first, "session audio came back as lead-in");
        }
        let _ = last_of_first_block;
    }

    /// Kommt der Block, der das Ende überspannt, nicht, geht die Sitzung nach `DRAIN_MAX` zu Ende, und nichts bleibt.
    #[test]
    fn the_end_does_not_wait_longer_than_the_limit() {
        let mut rig = Rig::new();
        rig.steady(80);
        let guard = rig.standing.go_live(|_| {}, Box::new(|_| {})).unwrap_or_else(|_| panic!());
        rig.steady(3);
        rig.clock.fetch_add(20 * MS, Ordering::SeqCst);
        let t = Instant::now();
        drop(guard);
        let waited = t.elapsed();
        assert!(waited >= DRAIN_MAX - Duration::from_millis(5) && waited < DRAIN_MAX + Duration::from_millis(150), "waited {waited:?}");
        let g = lock(&rig.standing.shared);
        assert!(g.ring.is_empty() && g.live.is_none());
    }

    #[test]
    fn a_block_after_closing_does_not_refill_the_ring_or_reach_a_session() {
        let mut rig = Rig::new();
        rig.steady(80);
        let shared = rig.standing.shared.clone();
        let feed = rig.feed.clone();
        let clock = rig.clock.clone();
        drop(rig.standing);
        assert!(lock(&shared).ring.is_empty());
        clock.fetch_add(10 * MS, Ordering::SeqCst);
        (feed.lock().unwrap().as_mut().unwrap())(Capture::Block(block(0, B10)));
        (feed.lock().unwrap().as_mut().unwrap())(Capture::Opened(Duration::ZERO));
        (feed.lock().unwrap().as_mut().unwrap())(Capture::Failed("late".into()));
        let g = lock(&shared);
        assert!(g.ring.is_empty(), "a late block refilled the retired ring");
        assert!(!g.dead, "and a late failure changes nothing");
    }

    /// Beim Tastendruck steht ein Rückstau im Server (Suspend): er gehört nicht in die Sitzung.
    #[test]
    fn a_backlog_at_the_key_press_is_not_dictated() {
        let mut rig = Rig::new();
        rig.steady(80);
        rig.block_after(8 * 3600 * 1_000_000, B10); // erster Block nach dem Aufwachen: Alter unbelegt
        let (got, sink) = collector();
        let g2 = got.clone();
        let guard = rig.standing.go_live(move |p| g2.lock().unwrap().extend(p), sink).unwrap_or_else(|_| panic!());
        for _ in 0..30 {
            rig.block_after(100, B10); // der Rückstau kommt in Schüben
        }
        assert!(got.lock().unwrap().is_empty(), "stale backlog reached the dictation");
        rig.steady(3);
        assert_eq!(got.lock().unwrap().len(), 3 * B10, "from the first block on time, everything is dictated");
        drop(guard);
    }

    #[test]
    fn a_hiccup_during_the_session_loses_no_speech() {
        let mut rig = Rig::new();
        rig.steady(80);
        let (got, sink) = collector();
        let guard = rig.standing.go_live(|_| {}, sink).unwrap_or_else(|_| panic!());
        rig.steady(5);
        rig.block_after(120_000, B10); // 120 ms später als der Takt: nach der Sitzung zählt jedes Sample
        rig.block_after(100, B10);
        rig.steady(5);
        assert_eq!(got.lock().unwrap().len(), 12 * B10);
        drop(guard);
    }

    /// Attrappe: ein Erzeuger mit fortlaufend nummerierten Proben in einem eigenen Thread, der eine eigene Uhr führt (10 ms
    /// je Block), damit er schneller als in Echtzeit laufen kann.
    struct Counter {
        stop: Arc<AtomicBool>,
        clock: Arc<AtomicU64>,
        fail_after: Option<usize>,
        /// Pause zwischen zwei Blöcken (echte Zeit)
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
        fn open(&self, _source: &str, mut sink: Sink) -> Box<dyn Send> {
            let stop = self.stop.clone();
            let clock = self.clock.clone();
            let fail_after = self.fail_after;
            let pause = Duration::from_micros(self.pause_us);
            let h = std::thread::spawn(move || {
                sink(Capture::Opened(Duration::ZERO));
                let mut next = 0usize;
                let mut blocks = 0usize;
                while !stop.load(Ordering::SeqCst) {
                    if fail_after == Some(blocks) {
                        sink(Capture::Failed("gone".into()));
                        return;
                    }
                    clock.fetch_add(10 * MS, Ordering::SeqCst);
                    sink(Capture::Block(block(next, B10)));
                    next += B10;
                    blocks += 1;
                    std::thread::sleep(pause);
                }
            });
            Box::new(CounterRec(self.stop.clone(), Some(h)))
        }
    }
    fn counter(fail_after: Option<usize>) -> (Counter, Clock) {
        let clock = Arc::new(AtomicU64::new(1_000_000 * MS));
        let c = clock.clone();
        (Counter { stop: Arc::new(AtomicBool::new(false)), clock, fail_after, pause_us: 100 }, Arc::new(move || c.load(Ordering::SeqCst)))
    }

    fn wait_for(what: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(5), "timeout: {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn hand_over_is_gapless_without_duplicates_while_the_producer_runs() {
        for _ in 0..20 {
            let (audio, clock) = counter(None);
            let standing = Standing::open_with_clock(&audio, "", clock, |_| {});
            std::thread::sleep(Duration::from_millis(60));
            let got: Got = Arc::default();
            let g1 = got.clone();
            let (g2, sink) = collector();
            let _ = g2;
            let g3 = got.clone();
            let guard = standing
                .go_live(
                    move |pre| {
                        assert!(pre.len() <= PREROLL_SAMPLES);
                        g1.lock().unwrap().extend(pre)
                    },
                    Box::new(move |c| {
                        if let Capture::Block(b) = c {
                            g3.lock().unwrap().extend(b)
                        }
                    }),
                )
                .unwrap_or_else(|_| panic!("the stream was alive"));
            drop(sink);
            wait_for("live blocks", || got.lock().unwrap().len() > PREROLL_SAMPLES + 3_000);
            drop(guard);
            let seen = got.lock().unwrap().clone();
            for (i, w) in seen.windows(2).enumerate() {
                assert_eq!(w[1], w[0] + 1.0, "gap or duplicate at index {i}: {} then {}", w[0], w[1]);
            }
            // nach dem Ende der Sitzung kommt nichts mehr an
            let n = got.lock().unwrap().len();
            std::thread::sleep(Duration::from_millis(10));
            assert_eq!(got.lock().unwrap().len(), n);
            drop(standing);
        }
    }

    #[test]
    fn a_failed_stream_refuses_the_hand_over_and_reports_once() {
        let (audio, clock) = counter(Some(30));
        let events: Arc<Mutex<Vec<StandingEvent>>> = Arc::default();
        let e2 = events.clone();
        let standing = Standing::open_with_clock(&audio, "", clock, move |e| e2.lock().unwrap().push(e));
        wait_for("failure", || events.lock().unwrap().contains(&StandingEvent::Failed("gone".into())));
        assert_eq!(events.lock().unwrap()[0], StandingEvent::Opened);
        assert!(standing.go_live(|_| panic!("no pre-roll from a dead stream"), Box::new(|_| {})).is_err());
        assert!(lock(&standing.shared).ring.is_empty(), "a failed stream leaves nothing behind");
    }

    #[test]
    fn a_failure_during_a_session_reaches_the_session_sink() {
        let (audio, clock) = counter(Some(1500));
        let standing = Standing::open_with_clock(&audio, "", clock, |_| {});
        std::thread::sleep(Duration::from_millis(5));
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
}
