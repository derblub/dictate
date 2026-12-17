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

//! The ring of the pre-roll buffer (`features.preroll`): the samples of the last [`PREROLL_MS`] milliseconds by capture
//! time, with the check of the arrival against the clock of the audio server ([`Ring::arrive`]). Moved from
//! `dictate::preroll` (phase 1, block 4 of `PLAN-phase-1-core-split.md`); the standing stream that feeds it, its switch
//! to a session and the `CLOCK_BOOTTIME` clock stay with the Linux service (`dictate::preroll::Standing`). Every time is
//! passed in, so the ring is pure and testable without a clock. The ring lives only in memory and is never logged.

use crate::stream::RATE;
use std::collections::VecDeque;

/// Länge des Vorlaufs. Gemessen (PR #38, `PLAN-features.md` F5): vom Tastendruck bis zum ersten Block vergehen 52/74 ms
/// (Median/Maximum), bis zum ersten Sample der Aufnahme bei einem kalten USB-Mikrofon bis zu 85 ms, und eine langsame
/// Fokusabfrage kann weitere 250 ms kosten. 500 ms decken diese Summe mit Reserve ab, nehmen aber nicht mehr Gesprochenes
/// vor dem Tastendruck mit als nötig (Silero und Whisper erhalten ohnehin 250 ms vor dem ersten Sprachbereich).
pub const PREROLL_MS: usize = 500;
pub const PREROLL_SAMPLES: usize = RATE * PREROLL_MS / 1000;
pub const PREROLL_NS: u64 = PREROLL_MS as u64 * 1_000_000;
/// So viel später als der Takt des Servers darf ein Block ankommen, damit sein Alter noch als belegt gilt (Planungsverzögerung
/// des Daemons, nicht Suspend oder hängender Server). Ein Block und ein halber bei 50-ms-Fragmenten: PipeWire liefert die
/// Fragmente im Takt seiner Quanten, am privaten Server gemessen alle 42 ms viermal und dann nach 85 ms (Mittel 50 ms).
pub const MAX_LATE_MS: u64 = 75;
/// So viel früher (mehr Audio als Zeit vergangen ist) darf ein Block gegenüber dem vorigen ankommen: Jitter. Mehr ist ein
/// Rückstau (dort kommen Blöcke im Abstand von Mikrosekunden).
pub const MAX_EARLY_MS: u64 = 25;
const MAX_LATE_NS: u64 = MAX_LATE_MS * 1_000_000;
const MAX_EARLY_NS: u64 = MAX_EARLY_MS * 1_000_000;
/// Zeitkonstante, mit der der Takt der Ankunft nachgeführt wird (Gerätetakt gegen `CLOCK_BOOTTIME` driftet um etwa 100 ppm).
const LEAK_NS: u64 = 2_000_000_000;

/// Dauer von `samples` Proben in Nanosekunden.
pub fn span_ns(samples: usize) -> u64 {
    (samples as u128 * 1_000_000_000 / RATE as u128) as u64
}

/// Anzahl der Proben, die in `ns` Nanosekunden anfallen (abgerundet).
pub fn samples_in(ns: u64) -> usize {
    (ns as u128 * RATE as u128 / 1_000_000_000) as usize
}

/// Ergebnis der Takt-Prüfung eines Blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrival {
    /// Das Alter ist belegt; der Wert ist das Ende der Aufnahme des Blocks auf `CLOCK_BOOTTIME`
    Fresh(u64),
    /// Das Alter ist nicht belegt (nach einer Lücke, bei einem Rückstau, zu spät oder zu früh)
    Unproven,
}

/// Vergleicht die Ankunft der Blöcke mit dem Takt des Servers. Rein und ohne Uhr testbar: jede Zeit wird übergeben.
#[derive(Default)]
struct Pace {
    /// Ankunft des jüngsten Blocks
    prev: Option<u64>,
    /// Ende der Aufnahme des jüngsten belegten Blocks nach dem Takt
    sched: u64,
    proven: bool,
    /// Länge des jüngsten Blocks in Proben
    last_len: usize,
}

impl Pace {
    fn anchor(&mut self, at: u64) {
        self.sched = at;
        self.proven = true;
    }

    fn arrive(&mut self, at: u64, len: usize) -> Arrival {
        let dur = span_ns(len);
        self.last_len = len;
        let Some(prev) = self.prev.replace(at) else {
            // der erste Block dieses Streams: vor dem Öffnen nahm er nichts auf, nichts kann älter sein
            self.anchor(at);
            return Arrival::Fresh(at);
        };
        let dt = at.saturating_sub(prev);
        if !self.proven {
            // Ein Block, der im Takt ankommt, kam aus einer leeren Warteschlange: der Rückstau ist abgebaut
            if dt >= dur / 2 && dt <= dur + MAX_LATE_NS {
                self.anchor(at);
                return Arrival::Fresh(at);
            }
            return Arrival::Unproven;
        }
        let expect = self.sched + dur;
        let d = at as i128 - expect as i128; // > 0: später als der Takt
        if d > MAX_LATE_NS as i128 || d < -(MAX_EARLY_NS as i128) {
            self.proven = false;
            return Arrival::Unproven;
        }
        if d <= 0 {
            // Ein Block kann nicht vor seiner Aufnahme ankommen: der Takt war zu spät angesetzt und folgt der Ankunft
            self.sched = at;
        } else {
            // Verspätet: nach dem Takt war er fertig. Der Takt folgt der Ankunft langsam (Drift des Gerätetakts).
            let leak = d * dt.min(LEAK_NS) as i128 / LEAK_NS as i128;
            self.sched = (expect as i128 + leak) as u64;
        }
        Arrival::Fresh(self.sched.min(at))
    }

    /// Der Strom liefert nicht mehr im Takt: der jüngste Block liegt länger zurück als zwei Blöcke plus Verspätung (die
    /// Lücke im Takt der Quanten ist bis zu 1,7 Blöcke lang). Das Fehlende kommt beim Tastendruck als erster Block der
    /// Sitzung, es geht also nichts verloren; zu alte Proben nimmt `take` ohnehin nicht mit.
    fn stalled(&self, now: u64) -> bool {
        self.prev.is_none_or(|p| now.saturating_sub(p) > 2 * span_ns(self.last_len) + MAX_LATE_NS)
    }
}

struct Block {
    /// Ende der Aufnahme
    end: u64,
    pcm: Vec<f32>,
}

impl Block {
    fn start(&self) -> u64 {
        self.end.saturating_sub(span_ns(self.pcm.len()))
    }

    /// Entfernt die Proben, die vor `floor` aufgenommen wurden (Probe `j` beginnt bei `start + j / Rate`).
    fn trim_before(&mut self, floor: u64) {
        let start = self.start();
        if floor > start {
            let n = ((floor - start) as u128 * RATE as u128).div_ceil(1_000_000_000) as usize;
            self.pcm.drain(..n.min(self.pcm.len()));
        }
    }
}

/// Die Proben der letzten [`PREROLL_MS`] Millisekunden mit dem Ende der Aufnahme je Block. Rein und ohne Uhr testbar: jede
/// Zeit wird übergeben.
#[derive(Default)]
pub struct Ring {
    blocks: VecDeque<Block>,
    samples: usize,
    pace: Pace,
    /// Nichts, was vor diesem Zeitpunkt aufgenommen wurde, bleibt im Ring (Ende der letzten Sitzung)
    floor: u64,
}

impl Ring {
    /// Prüft die Ankunft eines Blocks von `len` Proben gegen den Takt. Ist das Alter nicht belegt, wird der Ring geleert.
    pub fn arrive(&mut self, at: u64, len: usize) -> Arrival {
        let a = self.pace.arrive(at, len);
        if a == Arrival::Unproven {
            self.clear();
        }
        a
    }

    /// Legt einen Block ab, dessen Aufnahme bei `end` endete (Wert aus [`Arrival::Fresh`]).
    pub fn store(&mut self, end: u64, pcm: Vec<f32>) {
        let mut b = Block { end, pcm };
        b.trim_before(self.floor);
        if b.pcm.is_empty() {
            return;
        }
        self.samples += b.pcm.len();
        self.blocks.push_back(b);
        // Was vor `end - PREROLL_MS` aufgenommen wurde, braucht nie jemand: `take` schneidet ab `jetzt - PREROLL_MS`, und
        // jetzt ist nie vor `end`
        let oldest = end.saturating_sub(PREROLL_NS);
        while self.blocks.front().is_some_and(|f| f.end <= oldest) {
            if let Some(f) = self.blocks.pop_front() {
                self.samples -= f.pcm.len();
            }
        }
    }

    /// Prüfen und ablegen in einem (für Tests und den Leerlauf).
    pub fn push(&mut self, at: u64, pcm: Vec<f32>) {
        if let Arrival::Fresh(end) = self.arrive(at, pcm.len()) {
            self.store(end, pcm);
        }
    }

    /// Ab jetzt bleibt nichts im Ring, was vor `t` aufgenommen wurde.
    pub fn set_floor(&mut self, t: u64) {
        self.floor = self.floor.max(t);
        let floor = self.floor;
        for b in self.blocks.iter_mut() {
            self.samples -= b.pcm.len();
            b.trim_before(floor);
            self.samples += b.pcm.len();
        }
        self.blocks.retain(|b| !b.pcm.is_empty());
    }

    /// Neuer Strom auf einer anderen Quelle: der Inhalt stammt von der alten, und der Takt beginnt neu (der erste Block des
    /// neuen Stroms nahm vor seinem Öffnen nichts auf).
    pub fn restart(&mut self) {
        self.clear();
        self.pace = Pace::default();
    }

    /// Verwirft den Inhalt. Der Takt bleibt: der Strom lebt weiter.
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

    /// Ist das Alter der laufenden Blöcke belegt (kein Rückstau, kein Suspend)?
    pub fn proven(&self) -> bool {
        self.pace.proven
    }

    /// Nimmt den Vorlauf heraus (älteste Probe zuerst): alle Proben, die höchstens [`PREROLL_MS`] vor `now` und nicht vor
    /// dem Ende der letzten Sitzung aufgenommen wurden; danach ist der Ring leer. `None`, wenn noch kein Block kam oder der
    /// Strom nicht mehr im Takt liefert (der jüngste Block liegt länger zurück als zwei Blöcke plus [`MAX_LATE_MS`]);
    /// `Some` mit leerem Inhalt, wenn der Strom lebt, aber nichts Belegtes im Ring liegt.
    pub fn take(&mut self, now: u64) -> Option<Vec<f32>> {
        if self.pace.stalled(now) {
            self.clear();
            return None;
        }
        let cutoff = now.saturating_sub(PREROLL_NS).max(self.floor);
        let mut out: Vec<f32> = Vec::new();
        if self.pace.proven {
            for b in self.blocks.iter_mut() {
                b.trim_before(cutoff);
                out.extend_from_slice(&b.pcm);
            }
        }
        self.clear();
        if out.len() > PREROLL_SAMPLES {
            out.drain(..out.len() - PREROLL_SAMPLES);
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;
    /// 50 ms bei 16 kHz
    const B50: usize = 800;

    fn block(start: usize, n: usize) -> Vec<f32> {
        (start..start + n).map(|i| i as f32).collect()
    }

    /// Füllt den Ring mit fortlaufenden Proben im Takt der Blöcke; liefert die nächste Probennummer und die Ankunft des
    /// jüngsten Blocks.
    fn fill(r: &mut Ring, blocks: usize, len: usize) -> (usize, u64) {
        let mut at = 1_000_000 * MS;
        let step = span_ns(len);
        for i in 0..blocks {
            r.push(at, block(i * len, len));
            at += step;
        }
        (blocks * len, at - step)
    }

    #[test]
    fn keeps_the_last_500_ms_by_capture_time() {
        let mut r = Ring::default();
        let (next, last) = fill(&mut r, 40, B50);
        let pre = r.take(last).unwrap();
        assert_eq!(pre.len(), PREROLL_SAMPLES, "exactly 500 ms");
        assert_eq!(pre, block(next - PREROLL_SAMPLES, PREROLL_SAMPLES), "the newest samples, oldest first, gapless");
        assert!(r.is_empty(), "taking empties the ring");
    }

    #[test]
    fn the_cut_is_exact_inside_a_block() {
        let mut r = Ring::default();
        let (next, last) = fill(&mut r, 40, B50);
        // 20 ms nach dem jüngsten Block: die Proben der letzten 500 ms reichen 20 ms weniger weit zurück
        let pre = r.take(last + 20 * MS).unwrap();
        assert_eq!(pre.len(), PREROLL_SAMPLES - 320);
        assert_eq!(*pre.last().unwrap(), (next - 1) as f32);
        assert_eq!(pre[0], (next - (PREROLL_SAMPLES - 320)) as f32);
    }

    #[test]
    fn short_history_returns_everything() {
        let mut r = Ring::default();
        let (next, last) = fill(&mut r, 3, B50);
        assert_eq!(r.take(last).unwrap(), block(0, next));
    }

    #[test]
    fn no_block_yet_or_a_stalled_stream_gives_none() {
        let mut r = Ring::default();
        assert!(r.take(5).is_none(), "nothing arrived yet");
        let (_, last) = fill(&mut r, 20, B50);
        // der jüngste Block liegt 200 ms zurück: 500 ms Ring wären bis zu 700 ms alt, der Strom liefert nicht mehr im Takt
        assert!(r.take(last + 200 * MS).is_none());
        assert!(r.is_empty(), "the stale content is dropped");
        // genau an der Grenze (zwei Blöcke plus Verspätung) lebt der Strom noch
        let mut r = Ring::default();
        let (_, last) = fill(&mut r, 20, B50);
        assert!(r.take(last + 100 * MS + MAX_LATE_MS * MS).is_some());
        let mut r = Ring::default();
        let (_, last) = fill(&mut r, 20, B50);
        assert!(r.take(last + 100 * MS + MAX_LATE_MS * MS + 1).is_none());
    }

    /// Ein verspäteter Block (Planungsverzögerung) gilt als zu dem Zeitpunkt aufgenommen, an dem er nach dem Takt fertig war.
    #[test]
    fn a_late_block_is_dated_by_the_schedule_not_its_arrival() {
        let mut r = Ring::default();
        let (next, last) = fill(&mut r, 20, B50);
        let at = last + 50 * MS + 40 * MS; // 40 ms später als der Takt
        assert!(matches!(r.arrive(at, B50), Arrival::Fresh(t) if t + 38 * MS < at && t + 42 * MS > at));
        r.store(at - 40 * MS, block(next, B50));
        let pre = r.take(at).unwrap();
        // die jüngsten Proben sind 40 ms alt: 460 ms Aufnahme in den letzten 500 ms
        assert_eq!(pre.len(), PREROLL_SAMPLES - 640);
    }

    #[test]
    fn too_late_is_unproven_and_empties_the_ring() {
        let mut r = Ring::default();
        let (_, last) = fill(&mut r, 20, B50);
        let at = last + 50 * MS + MAX_LATE_MS * MS + 1;
        assert_eq!(r.arrive(at, B50), Arrival::Unproven);
        assert!(r.is_empty());
        assert!(!r.proven());
        assert_eq!(r.take(at + MS).unwrap(), Vec::<f32>::new(), "alive, but nothing is provably recent");
    }

    #[test]
    fn a_resume_after_suspend_drops_the_backlog_until_a_block_arrives_on_time() {
        let mut r = Ring::default();
        let (_, last) = fill(&mut r, 30, B50);
        let resumed = last + 8 * 3600 * 1000 * MS;
        // der Server liefert den Rückstau auf einmal: 12 Blöcke (600 ms) in 1 ms
        for i in 0..12u64 {
            r.push(resumed + i * 80_000, block(100_000 + i as usize * B50, B50));
            assert!(r.is_empty(), "backlog block {i} is not provably recent");
        }
        // danach kommen Blöcke im Takt: der erste davon ist belegt
        let t = resumed + 12 * 80_000 + 50 * MS;
        r.push(t, block(500_000, B50));
        r.push(t + 50 * MS, block(500_000 + B50, B50));
        assert_eq!(r.take(t + 50 * MS).unwrap(), block(500_000, 2 * B50), "nothing from before the resume");
    }

    #[test]
    fn a_backlog_burst_in_a_running_stream_is_not_recent_audio() {
        let mut r = Ring::default();
        let (_, last) = fill(&mut r, 30, B50);
        // 10 Blöcke auf einmal
        let mut at = last + 20 * MS;
        for i in 0..10usize {
            r.push(at, block(200_000 + i * B50, B50));
            at += 100_000;
        }
        assert!(r.is_empty());
        assert!(!r.proven());
    }

    /// Der Takt, den PipeWire am privaten Server wirklich lieferte (03.12.2026, 50-ms-Fragmente einer Nullsenke): viermal nach
    /// 42,6 ms, dann nach 85,2 ms. Der erste Block kam nach 60 ms.
    #[test]
    fn the_measured_delivery_pattern_of_pipewire_stays_proven() {
        let mut r = Ring::default();
        let mut at = 1_000_000 * MS + 60 * MS;
        let mut next = 0usize;
        for i in 0..300usize {
            let dt = if i % 5 == 4 { 85_200_000 } else { 42_600_000 };
            if i > 0 {
                at += dt;
            }
            assert!(matches!(r.arrive(at, B50), Arrival::Fresh(_)), "block {i}");
            r.store(at, block(next, B50));
            next += B50;
        }
        let pre = r.take(at).unwrap();
        assert!(pre.len() >= PREROLL_SAMPLES - B50, "the ring holds about 500 ms, got {}", pre.len());
    }

    #[test]
    fn jitter_within_the_limits_keeps_the_stream_proven() {
        let mut r = Ring::default();
        let mut at = 1_000_000 * MS;
        // abwechselnd 15 ms zu früh und 15 ms zu spät
        for i in 0..200usize {
            at += if i % 2 == 0 { 35 * MS } else { 65 * MS };
            assert!(matches!(r.arrive(at, B50), Arrival::Fresh(_)), "block {i}");
        }
    }

    #[test]
    fn clock_drift_of_the_device_does_not_unprove_a_long_running_stream() {
        let mut r = Ring::default();
        let mut at = 1_000_000 * MS;
        // der Gerätetakt läuft 300 ppm langsam: ein Block alle 50,015 ms, eine Stunde lang
        for i in 0..72_000usize {
            at += 50_015_000;
            assert!(matches!(r.arrive(at, B50), Arrival::Fresh(_)), "block {i}");
        }
    }

    #[test]
    fn the_floor_drops_older_samples_when_storing_and_taking() {
        let mut r = Ring::default();
        let (next, last) = fill(&mut r, 20, B50);
        // der Boden liegt 30 ms vor dem Ende des jüngsten Blocks
        r.set_floor(last - 30 * MS);
        assert_eq!(r.len(), 480);
        // ein Block, der den Boden überspannt, behält nur den Teil danach
        let mut r2 = Ring::default();
        r2.set_floor(1_000_000 * MS + 30 * MS);
        r2.push(1_000_000 * MS + 50 * MS, block(0, B50));
        assert_eq!(r2.take(1_000_000 * MS + 50 * MS).unwrap(), block(480, 320));
        let _ = next;
    }

    #[test]
    fn clearing_keeps_the_stream_alive() {
        let mut r = Ring::default();
        let (_, last) = fill(&mut r, 20, B50);
        r.clear();
        assert_eq!(r.take(last + 20 * MS).unwrap(), Vec::<f32>::new(), "alive but empty right after a session");
    }
}
