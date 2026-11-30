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

//! Letztes Diktat für „erneut einfügen“ (`dictate-ui paste-last`, Mod+Alt+E; `PLAN-features.md` F1).
//!
//! Der Text lebt **nur im Arbeitsspeicher** von `dictate-ui`, höchstens [`LIFETIME`] (30 Minuten, feste Konstante, kein
//! Einstellungswert) und wird beim Verwerfen überschrieben ([`crate::actions::store::wipe`]). Er geht nie auf die Platte,
//! nie ins Log (`Debug` zeigt nur die Länge), nie an den Daemon. Die Uhr wird eingespeist (`now`), damit Tests die Frist
//! prüfen können; der Besitzer stellt zusätzlich einen Zeitgeber auf [`LastText::deadline`], damit der Text wirklich
//! verschwindet und nicht nur beim nächsten Aufruf ignoriert wird.

use std::time::{Duration, Instant};

use crate::actions::store::wipe;

/// Höchste Lebensdauer des gemerkten Textes (Entscheidung Daniel, 26.11.2026)
pub const LIFETIME: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
pub struct LastText {
    text: String,
    at: Option<Instant>,
}

impl std::fmt::Debug for LastText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LastText({} chars)", self.text.chars().count())
    }
}

impl LastText {
    /// Neuer Endtext eines Diktats; ersetzt und überschreibt den vorigen, die Frist beginnt neu. Leerer Text (nur
    /// Leerraum und Steuerzeichen) wird nicht gemerkt und lässt den vorigen stehen.
    pub fn remember(&mut self, text: &str, now: Instant) {
        if text.trim().is_empty() || crate::ui::output::sanitize(text).trim().is_empty() {
            return;
        }
        wipe(&mut self.text);
        self.text = text.to_string();
        self.at = Some(now);
    }

    /// Text zum erneuten Einfügen (eine Kopie; der Speicher behält ihn bis zur Frist, zwei Aufrufe geben zweimal aus).
    /// Abgelaufen: verwerfen und `None`.
    pub fn get(&mut self, now: Instant) -> Option<String> {
        self.expire(now);
        self.at.map(|_| self.text.clone())
    }

    /// Frist abgelaufen? Dann verworfen; liefert, ob etwas verworfen wurde. Bei genau 30:00 gilt der Text als abgelaufen.
    pub fn expire(&mut self, now: Instant) -> bool {
        match self.at {
            Some(at) if now.saturating_duration_since(at) >= LIFETIME => {
                self.clear();
                true
            }
            _ => false,
        }
    }

    /// Sofort vergessen (Sperre der Sitzung)
    pub fn clear(&mut self) {
        wipe(&mut self.text);
        self.at = None;
    }

    /// Zeitpunkt, zu dem der Text verfällt (für den Zeitgeber); `None`, wenn nichts gemerkt ist
    pub fn deadline(&self) -> Option<Instant> {
        self.at.map(|at| at + LIFETIME)
    }

    pub fn is_empty(&self) -> bool {
        self.at.is_none()
    }
}

impl Drop for LastText {
    fn drop(&mut self) {
        wipe(&mut self.text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expires_at_thirty_minutes_and_is_gone() {
        let t0 = Instant::now();
        let mut l = LastText::default();
        assert_eq!(l.get(t0), None);
        l.remember("hello world", t0);
        assert_eq!(l.deadline(), Some(t0 + LIFETIME));
        assert_eq!(l.get(t0 + Duration::from_secs(29 * 60 + 59)).as_deref(), Some("hello world"));
        // zweimal ausgeben geht, der Speicher behält den Text
        assert_eq!(l.get(t0 + Duration::from_secs(29 * 60 + 59)).as_deref(), Some("hello world"));
        assert_eq!(l.get(t0 + Duration::from_secs(30 * 60 + 1)), None);
        assert!(l.is_empty(), "discarded, not only ignored");
        assert_eq!(l.deadline(), None);
        assert!(!l.expire(t0 + Duration::from_secs(4000)));
    }

    #[test]
    fn expire_discards_without_a_call_to_get() {
        let t0 = Instant::now();
        let mut l = LastText::default();
        l.remember("x y", t0);
        assert!(!l.expire(t0 + Duration::from_secs(60)));
        assert!(l.expire(t0 + LIFETIME));
        assert!(l.is_empty());
    }

    #[test]
    fn next_text_replaces_and_restarts_the_clock() {
        let t0 = Instant::now();
        let mut l = LastText::default();
        l.remember("one", t0);
        let t1 = t0 + Duration::from_secs(20 * 60);
        l.remember("two", t1);
        assert_eq!(l.get(t0 + Duration::from_secs(40 * 60)).as_deref(), Some("two"));
        assert_eq!(l.deadline(), Some(t1 + LIFETIME));
    }

    #[test]
    fn blank_text_is_not_remembered_and_keeps_the_previous() {
        let t0 = Instant::now();
        let mut l = LastText::default();
        l.remember("keep", t0);
        l.remember(" \n\t", t0);
        assert_eq!(l.get(t0).as_deref(), Some("keep"));
    }

    #[test]
    fn clear_forgets_and_debug_hides_the_text() {
        let t0 = Instant::now();
        let mut l = LastText::default();
        l.remember("secret words", t0);
        let shown = format!("{l:?}");
        assert!(!shown.contains("secret"), "{shown}");
        l.clear();
        assert_eq!(l.get(t0), None);
    }
}
