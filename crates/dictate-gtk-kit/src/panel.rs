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

//! The plain parts that the panels of the overlay share (text actions, diagnosis and command palette; phase 1, block 9c
//! of `PLAN-phase-1-core-split.md`): the interactive items of a state, the modifier keys, the scroll commands, the
//! notice for a missing daemon and the placement math of the floating window. No GTK, so the automata of the panels and
//! their unit tests use them without a GTK library; the GTK window itself is in `dictate-gtk-panel`.

use serde_json::Value;
use std::time::Duration;

/// Der Wartezustand beim Lesen der Markierung erscheint erst nach dieser Zeit (kurze Grabs ohne Flackern)
pub const SHOW_DELAY: Duration = Duration::from_millis(150);

/// Meldung des Daemons, wenn er fehlt (gleicher Text wie im CLI)
pub const DAEMON_DOWN: &str = "The dictate daemon is not running";

/// Kennzeichen der Meldung `diagnose::service::UNKNOWN_SESSION` („Unknown or expired diagnosis, collect again“)
pub const UNKNOWN_SESSION_MARK: &str = "unknown or expired";

/// Fehler eines Aufrufs an den Daemon oder ein Werkzeug (`Debug` nur die Art, die Meldung kann Namen tragen); geteilt von
/// den Panels der Diagnose und der Palette
#[derive(Clone, PartialEq, Eq)]
pub enum CallErr {
    DaemonDown,
    Timeout,
    /// Der Daemon hat abgebrochen (`cancelled`)
    Cancelled,
    /// Meldung des Daemons oder der Verbindung (nie loggen: kann Namen tragen)
    Failed(String),
}

impl CallErr {
    /// Der Daemon kennt die Sitzung nicht (mehr)
    pub fn unknown_session(&self) -> bool {
        matches!(self, CallErr::Failed(m) if m.to_lowercase().contains(UNKNOWN_SESSION_MARK))
    }

    /// Aus einer Antwortzeile mit `ok: false`
    pub fn from_reply(v: &Value) -> CallErr {
        if v["cancelled"] == true {
            return CallErr::Cancelled;
        }
        CallErr::Failed(v["error"].as_str().unwrap_or("command failed").to_string())
    }

    /// Text für das Overlay
    pub fn message(&self) -> String {
        match self {
            CallErr::DaemonDown => DAEMON_DOWN.to_string(),
            CallErr::Timeout => "dictate did not answer in time".to_string(),
            CallErr::Cancelled => "Cancelled".to_string(),
            CallErr::Failed(m) => m.clone(),
        }
    }

    /// Art fürs Log (ohne Text)
    pub fn kind(&self) -> &'static str {
        match self {
            CallErr::DaemonDown => "daemon down",
            CallErr::Timeout => "timeout",
            CallErr::Cancelled => "cancelled",
            CallErr::Failed(_) => "refused",
        }
    }
}

impl std::fmt::Debug for CallErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CallErr({})", self.kind())
    }
}

/// Taste nach `gdk::Key::name()` (X-Keysym-Namen) samt Modifikatoren
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub logo: bool,
}

impl Mods {
    /// Nur Shift oder nichts: sonst ist es kein Aktionskürzel (Super ist beim Öffnen oft noch gehalten)
    pub fn plain(self) -> bool {
        !self.ctrl && !self.alt && !self.logo
    }
}

/// Bildlauf in der Antwort (führt das GTK-Panel aus)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scroll {
    LineUp,
    LineDown,
    PageUp,
    PageDown,
    Top,
    Bottom,
}

/// Art eines bedienbaren Elements
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// Zeile der Aktionsliste
    Row,
    Primary,
    Secondary,
    Ghost,
}

/// Ein bedienbares Element des aktuellen Zustands (Knopf oder Zeile), in Reihenfolge für Tab
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub label: String,
    /// Tasten-Chip (`Enter`, `Esc`, `c`, …)
    pub key: Option<String>,
    pub kind: ItemKind,
    pub enabled: bool,
    /// Links in der Knopfzeile (Back, Show changes)
    pub left: bool,
}

pub fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Abstand des Panels zur Unterkante (und höchstens so weit zur Oberkante) beim Hochschieben, logische Pixel
const EDGE: f64 = 16.0;

/// Lage des eigenen schwebenden Fensters auf seinem Ausgang (logische Pixel)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Oberkante der Kachel in der Ansicht des Arbeitsbereichs (Ursprung oben links am Ausgang)
    pub top: f64,
    /// Kachel minus Fenster (Rahmen von niri)
    pub frame: f64,
    /// Logische Höhe des Ausgangs
    pub output_height: f64,
}

/// Verschiebung nach oben (negativ), damit ein Fenster der Höhe `height` unten in den Ausgang passt; `None`: passt
/// schon. Nie nach unten; die Oberkante bleibt mindestens bei `EDGE` (oder wo sie schon höher steht)
pub fn shift_into_view(p: &Placement, height: i32) -> Option<f64> {
    let tile = f64::from(height) + p.frame;
    let bottom = p.top + tile;
    let limit = p.output_height - EDGE;
    if bottom <= limit + 0.5 {
        return None;
    }
    let top = (limit - tile).max(EDGE.min(p.top));
    let dy = top - p.top;
    (dy < -0.5).then_some(dy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `CallErr` moved here from `dictate-ui::diag_panel` (block 10a): the replies, the log kind (never the text) and
    /// the expired-session mark behave as before
    #[test]
    fn call_errors_keep_their_replies_kinds_and_texts() {
        assert_eq!(CallErr::from_reply(&json!({"ok": false, "cancelled": true})), CallErr::Cancelled);
        assert_eq!(CallErr::from_reply(&json!({"ok": false, "error": "no way"})), CallErr::Failed("no way".into()));
        assert_eq!(CallErr::from_reply(&json!({"ok": false})), CallErr::Failed("command failed".into()));
        assert_eq!(CallErr::DaemonDown.message(), DAEMON_DOWN);
        assert_eq!(CallErr::Timeout.message(), "dictate did not answer in time");
        assert_eq!(CallErr::Cancelled.message(), "Cancelled");
        assert_eq!(CallErr::Failed("unit foo".into()).message(), "unit foo");
        let secret = CallErr::Failed("window title of a secret".into());
        assert_eq!(secret.kind(), "refused");
        assert_eq!(format!("{secret:?}"), "CallErr(refused)", "Debug names the kind, never the text");
        assert!(CallErr::Failed("Unknown or expired diagnosis, collect again".into()).unknown_session());
        assert!(!CallErr::Failed("something else".into()).unknown_session());
        assert!(!CallErr::DaemonDown.unknown_session());
    }

    #[test]
    fn shifts_up_only_by_the_overflow() {
        let p = Placement { top: 150.0, frame: 0.0, output_height: 899.0 };
        // passt (Unterkante 150 + 700 = 850 ≤ 883)
        assert_eq!(shift_into_view(&p, 700), None);
        assert_eq!(shift_into_view(&p, 733), None);
        // ragt hinaus: genau um den Überstand hoch
        assert_eq!(shift_into_view(&p, 800), Some(-67.0));
        // mit Rahmen zählt die Kachel
        assert_eq!(shift_into_view(&Placement { frame: 4.0, ..p }, 800), Some(-71.0));
        // höher als der Ausgang: Oberkante bei EDGE, nie darüber
        assert_eq!(shift_into_view(&p, 1000), Some(EDGE - 150.0));
        // steht schon höher als EDGE: nie nach unten
        assert_eq!(shift_into_view(&Placement { top: 4.0, ..p }, 1000), None);
        // bereits am Rand nach einem früheren Schieben: nichts mehr
        assert_eq!(shift_into_view(&Placement { top: 83.0, ..p }, 800), None);
    }
}
