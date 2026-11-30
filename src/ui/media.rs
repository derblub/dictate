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

//! Medien pausieren, solange aufgenommen wird (F2, `PLAN-features.md`): der reine Teil ohne D-Bus und GTK. Den
//! Session-Bus (gio, MPRIS) bedient `src/bin/dictate-ui/mpris.rs`; dessen Rückrufe melden nur Ergebnisse, entschieden
//! wird hier.
//!
//! **Regeln**
//! - Eine Aufnahme pausiert erst nach [`HOLD`] (ein kurzes Antippen pausiert nichts), und nur die Player, die in diesem
//!   Moment `Playing` melden. Genau diese merkt sich der Automat ([`Held`]); fortgesetzt wird nur, was in dieser Liste
//!   steht (der Glue setzt außerdem nur fort, was dann noch `Paused` ist).
//! - Fortgesetzt wird [`RELEASE`] nach dem Ende der Aufnahme (Text fertig, Abbruch, Sperre, Fehler, Daemon weg), sofort,
//!   wenn die Funktion abgeschaltet wird. Beginnt in dieser Frist die nächste Aufnahme, bleibt die Menge erhalten und
//!   die Musik läuft nicht kurz an (schnelle Folgediktate).
//! - Pro Aufnahme höchstens ein Pausieren ([`Media::attempted`]); höchstens ein Auftrag an den Bus zugleich. Alles
//!   wird nach jeder Eingabe neu abgeglichen (`reconcile`), eine späte Antwort ändert darum nie die Regeln.
//! - Antworten, die nach dem Ende einer Aufnahme eintreffen, werden nicht verworfen: ein Player, der pausiert wurde,
//!   steht in der Liste und wird fortgesetzt.
//! - Namen der Player stehen nirgends im Log: [`Held`] hat kein `Debug` mit Inhalt.

use std::fmt;
use std::time::Duration;

/// So lange muss die Aufnahme laufen, bevor etwas pausiert wird
pub const HOLD: Duration = Duration::from_millis(300);
/// So lange nach dem Ende der Aufnahme wartet das Fortsetzen (schnelle Folgediktate)
pub const RELEASE: Duration = Duration::from_millis(400);

/// Ein von uns pausierter Player: Busname und eindeutiger Name seines Besitzers zur Zeit des Pausierens (ein neuer
/// Prozess unter demselben Namen wird nie angefasst)
#[derive(Clone, PartialEq, Eq)]
pub struct Held {
    pub name: String,
    pub owner: String,
}

impl fmt::Debug for Held {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Held(..)")
    }
}

/// Welcher Zeitgeber
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerKind {
    /// [`HOLD`] nach dem Beginn
    Arm,
    /// [`RELEASE`] nach dem Ende
    Release,
}

/// Was der Aufrufer tun soll
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    /// Nach `after` [`Media::timer`] mit denselben Werten aufrufen
    Timer { kind: TimerKind, gen: u64, after: Duration },
    /// Player auflisten, die spielenden pausieren, danach [`Media::paused`]
    Pause,
    /// Diese Player fortsetzen (nur wenn noch pausiert), danach [`Media::resumed`]
    Resume(Vec<Held>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Idle,
    Pausing,
    Resuming,
}

#[derive(Debug)]
pub struct Media {
    enabled: bool,
    recording: bool,
    /// [`HOLD`] dieser Aufnahme ist um
    armed: bool,
    /// Für diese Aufnahme wurde schon pausiert (oder es läuft)
    attempted: bool,
    /// [`RELEASE`] nach dem Ende ist um
    released: bool,
    /// Zähler der Aufnahmen und Enden: ein alter Zeitgeber trifft nie
    gen: u64,
    held: Vec<Held>,
    op: Op,
}

impl Default for Media {
    fn default() -> Self {
        Media::new(true)
    }
}

impl Media {
    pub fn new(enabled: bool) -> Media {
        Media { enabled, recording: false, armed: false, attempted: false, released: true, gen: 0, held: vec![], op: Op::Idle }
    }

    /// Von uns pausierte Player, die noch nicht fortgesetzt sind
    pub fn holding(&self) -> bool {
        !self.held.is_empty() || self.op != Op::Idle
    }

    /// `features.pause_media` (beim Verbinden und nach jeder Änderung der Config)
    pub fn set_enabled(&mut self, on: bool) -> Vec<Out> {
        self.enabled = on;
        self.reconcile()
    }

    /// Läuft gerade eine Aufnahme (Zustand `loading` oder `listening`)? Nur Wechsel zählen; wiederholte Aufrufe ändern nichts.
    pub fn recording(&mut self, rec: bool) -> Vec<Out> {
        if rec == self.recording {
            return vec![];
        }
        self.recording = rec;
        self.gen += 1;
        let mut out = vec![];
        if rec {
            self.armed = false;
            self.attempted = false;
            self.released = false;
            if self.enabled {
                out.push(Out::Timer { kind: TimerKind::Arm, gen: self.gen, after: HOLD });
            }
        } else {
            self.armed = false;
            self.released = !self.holding();
            if !self.released {
                out.push(Out::Timer { kind: TimerKind::Release, gen: self.gen, after: RELEASE });
            }
        }
        out.extend(self.reconcile());
        out
    }

    /// Zeitgeber abgelaufen; ein alter (`gen` passt nicht) tut nichts
    pub fn timer(&mut self, kind: TimerKind, gen: u64) -> Vec<Out> {
        if gen != self.gen {
            return vec![];
        }
        match kind {
            TimerKind::Arm if self.recording => self.armed = true,
            TimerKind::Release if !self.recording => self.released = true,
            _ => return vec![],
        }
        self.reconcile()
    }

    /// Antwort auf [`Out::Pause`]: die Player, die pausiert wurden (auch bei später Antwort)
    pub fn paused(&mut self, players: Vec<Held>) -> Vec<Out> {
        self.op = Op::Idle;
        for p in players {
            if !self.held.contains(&p) {
                self.held.push(p);
            }
        }
        // das Ende der Aufnahme kam, bevor die Antwort da war: das Fortsetzen wartet nur noch auf Ruhe
        if !self.recording && !self.released {
            self.released = true;
        }
        self.reconcile()
    }

    /// Antwort auf [`Out::Resume`]
    pub fn resumed(&mut self) -> Vec<Out> {
        self.op = Op::Idle;
        self.reconcile()
    }

    /// Beenden von `dictate-ui`: alles, was noch fortzusetzen ist, sofort und ohne Frist (der Aufrufer setzt synchron fort)
    pub fn shutdown(&mut self) -> Vec<Held> {
        self.enabled = false;
        self.recording = false;
        self.gen += 1;
        std::mem::take(&mut self.held)
    }

    fn want_paused(&self) -> bool {
        self.enabled && self.recording && self.armed
    }

    fn reconcile(&mut self) -> Vec<Out> {
        if self.op != Op::Idle {
            return vec![];
        }
        if self.want_paused() && !self.attempted {
            self.attempted = true;
            self.op = Op::Pausing;
            return vec![Out::Pause];
        }
        let may_release = !self.recording && (self.released || !self.enabled);
        let disabled_mid_recording = !self.enabled && self.recording;
        if (may_release || disabled_mid_recording) && !self.held.is_empty() {
            self.op = Op::Resuming;
            return vec![Out::Resume(std::mem::take(&mut self.held))];
        }
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(n: &str) -> Held {
        Held { name: n.into(), owner: format!(":1.{}", n.len()) }
    }

    fn timer_of(out: &[Out]) -> (TimerKind, u64) {
        out.iter()
            .find_map(|o| match o {
                Out::Timer { kind, gen, .. } => Some((*kind, *gen)),
                _ => None,
            })
            .expect("timer requested")
    }

    /// Beginnt eine Aufnahme und lässt die Haltefrist verstreichen
    fn armed(m: &mut Media) -> Vec<Out> {
        let out = m.recording(true);
        let (k, g) = timer_of(&out);
        assert_eq!(k, TimerKind::Arm);
        m.timer(k, g)
    }

    #[test]
    fn a_short_tap_pauses_nothing() {
        let mut m = Media::default();
        let out = m.recording(true);
        assert_eq!(out, vec![Out::Timer { kind: TimerKind::Arm, gen: 1, after: HOLD }]);
        // Ende vor Ablauf: der Zeitgeber der Aufnahme trifft nie mehr
        assert!(m.recording(false).is_empty());
        assert!(m.timer(TimerKind::Arm, 1).is_empty());
        assert!(!m.holding());
    }

    #[test]
    fn pauses_after_the_hold_and_resumes_after_the_release_grace() {
        let mut m = Media::default();
        assert_eq!(armed(&mut m), vec![Out::Pause]);
        assert!(m.paused(vec![h("a")]).is_empty());
        let out = m.recording(false);
        let (k, g) = timer_of(&out);
        assert_eq!(k, TimerKind::Release);
        assert_eq!(out.len(), 1, "no resume before the grace is over: {out:?}");
        assert_eq!(m.timer(k, g), vec![Out::Resume(vec![h("a")])]);
        assert!(m.resumed().is_empty());
        assert!(!m.holding());
    }

    #[test]
    fn nothing_playing_means_nothing_to_resume_and_no_second_try() {
        let mut m = Media::default();
        assert_eq!(armed(&mut m), vec![Out::Pause]);
        assert!(m.paused(vec![]).is_empty(), "no loop: one attempt per recording");
        assert!(m.recording(false).is_empty());
        assert!(!m.holding());
    }

    #[test]
    fn quick_follow_up_keeps_the_set_and_never_lets_the_music_start() {
        let mut m = Media::default();
        armed(&mut m);
        m.paused(vec![h("a")]);
        let out = m.recording(false);
        let (rk, rg) = timer_of(&out);
        // zweite Aufnahme in der Frist: kein Fortsetzen, der alte Zeitgeber trifft nicht mehr
        let out = m.recording(true);
        let (ak, ag) = timer_of(&out);
        assert!(!out.iter().any(|o| matches!(o, Out::Resume(_))));
        assert!(m.timer(rk, rg).is_empty());
        // Haltefrist der zweiten: pausiert noch einmal; `a` ist schon pausiert und steht nicht zweimal in der Liste
        assert_eq!(m.timer(ak, ag), vec![Out::Pause]);
        assert!(m.paused(vec![h("a"), h("bb")]).is_empty());
        let out = m.recording(false);
        let (rk, rg) = timer_of(&out);
        match &m.timer(rk, rg)[..] {
            [Out::Resume(v)] => assert_eq!(v, &vec![h("a"), h("bb")]),
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn a_new_recording_while_resuming_waits_for_the_resume_to_finish() {
        let mut m = Media::default();
        armed(&mut m);
        m.paused(vec![h("a")]);
        let (k, g) = timer_of(&m.recording(false));
        assert!(matches!(&m.timer(k, g)[..], [Out::Resume(_)]));
        // Fortsetzen läuft noch; die nächste Aufnahme wird nach der Haltefrist erst nach `resumed` pausieren
        let (ak, ag) = timer_of(&m.recording(true));
        assert!(m.timer(ak, ag).is_empty(), "one bus job at a time");
        assert_eq!(m.resumed(), vec![Out::Pause]);
    }

    #[test]
    fn late_pause_answer_after_the_end_is_resumed() {
        let mut m = Media::default();
        assert_eq!(armed(&mut m), vec![Out::Pause]);
        // Ende, bevor der Bus geantwortet hat (Aufruf hängt)
        let out = m.recording(false);
        assert!(out.iter().all(|o| matches!(o, Out::Timer { .. })));
        assert!(m.holding(), "the answer is still to come");
        assert_eq!(m.paused(vec![h("a")]), vec![Out::Resume(vec![h("a")])]);
    }

    #[test]
    fn switching_off_resumes_at_once_even_mid_recording_and_stays_off() {
        let mut m = Media::default();
        armed(&mut m);
        m.paused(vec![h("a")]);
        assert_eq!(m.set_enabled(false), vec![Out::Resume(vec![h("a")])]);
        m.resumed();
        // mit ausgeschalteter Funktion pausiert die nächste Aufnahme nichts, auch kein Zeitgeber
        assert!(m.recording(false).is_empty());
        assert!(m.recording(true).is_empty());
        assert!(m.timer(TimerKind::Arm, 99).is_empty());
        assert!(!m.holding());
    }

    #[test]
    fn switching_on_mid_recording_pauses_once_the_hold_is_over() {
        let mut m = Media::new(false);
        assert!(m.recording(true).is_empty());
        // eingeschaltet: es gibt keine Haltefrist mehr zu warten, `armed` fehlt aber: erst die nächste Aufnahme zählt
        assert!(m.set_enabled(true).is_empty());
        assert!(m.recording(false).is_empty());
        assert_eq!(armed(&mut m), vec![Out::Pause]);
    }

    #[test]
    fn repeated_state_does_nothing() {
        let mut m = Media::default();
        let out = m.recording(true);
        assert_eq!(out.len(), 1);
        assert!(m.recording(true).is_empty());
        assert!(m.recording(false).is_empty());
        assert!(m.recording(false).is_empty());
    }

    #[test]
    fn disabled_and_idle_never_ask_the_bus() {
        let mut m = Media::new(false);
        assert!(m.recording(true).is_empty());
        assert!(m.timer(TimerKind::Arm, 1).is_empty());
        assert!(m.recording(false).is_empty());
    }

    #[test]
    fn shutdown_hands_back_everything_and_ignores_later_timers() {
        let mut m = Media::default();
        armed(&mut m);
        m.paused(vec![h("a")]);
        assert_eq!(m.shutdown(), vec![h("a")]);
        assert!(m.shutdown().is_empty());
        assert!(!m.holding());
        assert!(m.timer(TimerKind::Release, 2).is_empty());
    }

    #[test]
    fn names_never_reach_a_debug_print() {
        let held = Held { name: "org.mpris.MediaPlayer2.qqsecret".into(), owner: ":1.99".into() };
        assert!(!format!("{held:?} {:?}", Out::Resume(vec![held.clone()])).contains("qqsecret"));
    }
}
