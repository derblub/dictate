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

//! Textausgabe von `dictate-ui` ohne Wayland (PLAN-wayland.md 3.4, Block W2): Warteschlange der fertigen Texte,
//! Bereinigen, Zerlegen in Zeilen und Tasten, und die Entscheidung, auf welchem Weg geschrieben wird. Ausgeführt wird
//! im Ausgabe-Thread (`src/bin/dictate-ui/output.rs`).
//!
//! **Wege** (Entscheidungen 8 und 11): Aktiviert das Zielfeld die Eingabemethode (T3), wird der Text übergeben,
//! außer die `app_id` steht in `typing.keyboard_only_app_ids`. Sonst wird außerhalb von Terminals über die
//! Zwischenablage eingefügt (`typing.output = "paste"`), in Terminals und **im Zweifel** (Fokus oder `app_id` unbekannt,
//! Regel 4.8; Awesome fügte dann ein, Befund 1) mit der eigenen virtuellen Tastatur (T2) getippt. Zeilenumbrüche gehen
//! über die Eingabemethode im Text mit, getippt als Taste: in Terminals Return, sonst Shift+Return (Chatfelder, in denen
//! Return sendet). Ob die Zwischenablage wirklich benutzt wird, entscheidet der Ausgabe-Thread danach (Passwort darin,
//! Entscheidung 10: tippen).
//!
//! **One text, one way** (block 11c): text through the input method and keys of the virtual keyboard reach a program on two
//! ways without a common order, and nothing the field reports tells for certain that it handled a key: a busy field put the
//! second line before the line break, however quickly niri answered. So a text never uses both ([`Mix`]): with line breaks
//! it is handed over as a whole ([`one_commit`]; measured in GTK 4, Qt 6, Chromium and Firefox: right order, no Enter key),
//! with backspaces after it it is typed as a whole. The one exception is [`loses_line_breaks`].
//!
//! **Warteschlange** (Befunde 2, 3 und 12 aus 6b): ein Auftrag zur Zeit; Mod+Ctrl+E leert sie und bricht den laufenden
//! ab; ein `final`, das nach einem Abbruch einer laufenden Aufnahme noch kommt, wird verworfen. Aus `final.keys` gilt
//! nur `BackSpace` (nichts anderes aus dem Socket wird je eine Taste).

use std::collections::VecDeque;

/// Steuerzeichen entfernen: nur `\n` bleibt (Zeilenumbruch als Taste), Tab wird Leerzeichen (eine Tab-Taste
/// wechselte das Feld, in Terminals vervollständigte sie), `\r`, die übrigen C0-Zeichen, DEL und C1 fallen weg. Eine
/// Eingabemethode reicht Text roh an das Programm; in einem Terminal wäre z. B. ESC der Anfang einer Steuerfolge.
pub fn sanitize(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' => Some('\n'),
            '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// Stücke einer Ausgabe, deren Text beim Verwerfen überschrieben wird (diktierter Text, KI-Antworten beim Replace)
pub struct Pieces(pub Vec<Piece>);

impl std::ops::Deref for Pieces {
    type Target = [Piece];
    fn deref(&self) -> &[Piece] {
        &self.0
    }
}

impl Drop for Pieces {
    fn drop(&mut self) {
        for p in &mut self.0 {
            if let Piece::Text(t) = p {
                dictate_guard::wipe(t);
            }
        }
    }
}

/// Teil einer Ausgabe
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    /// Text ohne Steuerzeichen und ohne Zeilenumbruch
    Text(String),
    /// So viele Zeilenumbrüche hintereinander
    Newlines(usize),
    /// Rücktaste (aus `final.keys`, Sprachbefehl „rückgängig“)
    BackSpace,
}

/// Text (bereinigt) in Zeilen und Umbrüche, danach die erlaubten Tasten
pub fn pieces(text: &str, keys: &[String]) -> Vec<Piece> {
    let text = sanitize(text);
    let mut out = Vec::new();
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let line_end = rest.find('\n').unwrap_or(rest.len());
        if line_end > 0 {
            out.push(Piece::Text(rest[..line_end].to_string()));
        }
        rest = &rest[line_end..];
        let n = rest.len() - rest.trim_start_matches('\n').len();
        if n > 0 {
            out.push(Piece::Newlines(n));
            rest = &rest[n..];
        }
    }
    out.extend(allowed_keys(keys).map(|_| Piece::BackSpace));
    out
}

/// Nur `BackSpace` ist als Taste aus dem Socket erlaubt (`parse_keys` in init.lua)
pub fn allowed_keys(keys: &[String]) -> impl Iterator<Item = &String> {
    keys.iter().filter(|k| k.as_str() == "BackSpace")
}

/// Teilt `s` in Stücke von höchstens `max` Bytes, an Zeichengrenzen und möglichst nach einem Leerzeichen
/// (Wayland-Nachrichten haben eine feste Höchstgröße; `commit_string` trägt den Text in einer Nachricht)
pub fn split_bytes(s: &str, max: usize) -> Vec<&str> {
    assert!(max >= 4, "room for one UTF-8 char");
    let mut out = Vec::new();
    let mut rest = s;
    while rest.len() > max {
        let mut cut = max;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        // nach dem letzten Leerzeichen der zweiten Hälfte, sonst an der Zeichengrenze
        if let Some(sp) = rest[..cut].rfind(' ').filter(|&i| i + 1 > cut / 2) {
            cut = sp + 1;
        }
        out.push(&rest[..cut]);
        rest = &rest[cut..];
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// The commits of a text for the input method ([`split_bytes`]). None of them is a line break alone: Chromium turns a commit
/// of one character into a key press, and Enter sends in a chat (measured, block 11c)
pub fn commits(s: &str, max: usize) -> Vec<&str> {
    let mut out = split_bytes(s, max);
    if let [.., a, b] = out.as_mut_slice() {
        if *b == "\n" {
            // the last character before it goes along
            let cut = s.len() - 1 - a.chars().next_back().map_or(0, char::len_utf8);
            *a = &a[..a.len() - (s.len() - 1 - cut)];
            *b = &s[cut..];
        }
    }
    out
}

/// Weg einer Ausgabe
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Eingabemethode (T3)
    InputMethod,
    /// Über die Zwischenablage einfügen (Data-Control, `Ctrl+V` über T2)
    Paste,
    /// Eigene virtuelle Tastatur (T2)
    Keyboard,
}

impl Route {
    pub fn name(self) -> &'static str {
        match self {
            Route::InputMethod => "input-method",
            Route::Paste => "paste",
            Route::Keyboard => "keyboard",
        }
    }
}

/// Einstellungen der Ausgabe (aus `get_config` und dem Event `terminals`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutCfg {
    /// Pause nach jedem Anschlag von T2 (`typing.delay_ms`)
    pub delay_ms: u64,
    /// `typing.output = "paste"`
    pub paste: bool,
    pub keyboard_only: Vec<String>,
    /// `actions.terminal_classes` (`app_id` bzw. X11-Klasse unter XWayland)
    pub terminals: Vec<String>,
    /// `features.pause_media` (nicht die Ausgabe, kommt aber mit derselben Antwort von `get_config`)
    pub pause_media: bool,
}

impl Default for OutCfg {
    fn default() -> Self {
        // Use the wire defaults when an older daemon omits fields.
        let t = dictate_protocol::TypingCfg::default();
        OutCfg {
            delay_ms: t.delay_ms,
            paste: t.output == "paste",
            keyboard_only: t.keyboard_only_app_ids,
            terminals: dictate_protocol::default_terminals(),
            pause_media: dictate_protocol::DEFAULT_PAUSE_MEDIA,
        }
    }
}

impl OutCfg {
    /// Aus der Antwort von `get_config` (`config` als JSON); fehlende oder falsche Schlüssel behalten die Vorgabe
    pub fn from_config_json(c: &serde_json::Value) -> OutCfg {
        let mut o = OutCfg::default();
        let strings = |v: &serde_json::Value| -> Option<Vec<String>> {
            v.as_array().map(|a| a.iter().filter_map(|s| s.as_str()).map(str::to_string).filter(|s| !s.trim().is_empty()).collect())
        };
        if let Some(d) = c["typing"]["delay_ms"].as_u64() {
            o.delay_ms = d.min(dictate_protocol::TYPING_DELAY_MS.1);
        }
        if let Some(out) = c["typing"]["output"].as_str() {
            o.paste = out != "type";
        }
        if let Some(k) = strings(&c["typing"]["keyboard_only_app_ids"]) {
            o.keyboard_only = k;
        }
        if let Some(t) = strings(&c["actions"]["terminal_classes"]) {
            o.terminals = t;
        }
        if let Some(p) = c["features"]["pause_media"].as_bool() {
            o.pause_media = p;
        }
        o
    }
}

/// Was über das Zielfeld bekannt ist, wenn die Ausgabe beginnt
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Target {
    /// `app_id` des fokussierten Fensters (niri-IPC); `None`: unbekannt
    pub app_id: Option<String>,
    /// Die Eingabemethode ist für das fokussierte Feld aktiv
    pub im_active: bool,
    /// Die Eingabemethode meldet den Zweck `terminal` (`content_type`)
    pub im_terminal: bool,
}

/// Ist das Ziel ein Terminal? Liste ohne Groß/klein, oder der Zweck des Felds sagt es
pub fn is_terminal(t: &Target, cfg: &OutCfg) -> bool {
    t.im_terminal || t.app_id.as_deref().is_some_and(|a| cfg.terminals.iter().any(|c| c.eq_ignore_ascii_case(a)))
}

/// What an output consists of, as far as the order of its parts matters
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mix {
    /// Only text in one line, or only keys
    Single,
    /// Text with line breaks
    Lines,
    /// Text or line breaks followed by backspaces
    TextThenKeys,
}

/// The [`Mix`] of `pieces`
pub fn mix(pieces: &[Piece]) -> Mix {
    let text = pieces.iter().any(|p| matches!(p, Piece::Text(_)));
    let lines = pieces.iter().any(|p| matches!(p, Piece::Newlines(_)));
    let keys = pieces.contains(&Piece::BackSpace);
    match (text, lines, keys) {
        (true, _, true) | (_, true, true) => Mix::TextThenKeys,
        (true, true, false) => Mix::Lines,
        _ => Mix::Single,
    }
}

/// Does the input method take text and line breaks of this output as one text? Line breaks alone stay keys (Shift+Return)
/// outside terminals, see [`commits`]
pub fn one_commit(pieces: &[Piece], terminal: bool) -> bool {
    pieces.iter().any(|p| matches!(p, Piece::Text(_)) || (terminal && matches!(p, Piece::Newlines(_))))
}

/// Browsers in which a field of a web page loses the line breaks of a text from the input method: Firefox and what is built
/// on it hand the whole text to the page and put line breaks into the document that the editor Quill (used by chat programs)
/// throws away, so `one\ntwo` becomes `onetwo` (measured with Firefox 162 and Quill 2.0.3, block 11c). Other fields of
/// Firefox take it, but which one has the focus is not known here. A text with line breaks is pasted there. The other names
/// are those of their published desktop entries and Flatpak ids (`waterfox-default`, `Mullvad Browser`,
/// `app.zen_browser.zen`), not measured
fn loses_line_breaks(app_id: &str) -> bool {
    const NAMES: [&str; 8] = ["firefox", "librewolf", "waterfox", "floorp", "icecat", "torbrowser", "mullvadbrowser", "zenbrowser"];
    let a = app_id.to_ascii_lowercase();
    let plain = a.replace([' ', '-', '_'], "");
    NAMES.iter().any(|n| plain.contains(n)) || a == "zen" || a.starts_with("zen-")
}

/// Way of the text of an output. `after_keys`: the output before it went to the same window by keys just now, and the
/// window may still have to handle them (a commit of the input method would overtake them)
pub fn route(t: &Target, cfg: &OutCfg, mix: Mix, after_keys: bool) -> Route {
    let listed = |l: &[String]| t.app_id.as_deref().is_some_and(|a| l.iter().any(|c| c.eq_ignore_ascii_case(a)));
    let terminal = is_terminal(t, cfg);
    let input_method = t.im_active && !listed(&cfg.keyboard_only);
    let lost = mix == Mix::Lines && !terminal && t.app_id.as_deref().is_some_and(loses_line_breaks);
    if input_method && !lost {
        // The clipboard is not needed here: what must stay behind keys is typed (decision 11)
        return if after_keys || mix == Mix::TextThenKeys { Route::Keyboard } else { Route::InputMethod };
    }
    if cfg.paste && t.app_id.is_some() && !terminal && mix != Mix::TextThenKeys {
        // (a program inserts what it fetched when it gets to it: a backspace behind the paste could come first)
        Route::Paste
    } else {
        // Terminal, `typing.output = "type"` oder Ziel unbekannt: tippen
        Route::Keyboard
    }
}

/// Ein Auftrag der Warteschlange: ein fertiger Text samt Tasten
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub id: u64,
    pub text: String,
    pub keys: Vec<String>,
    /// Replace der Textaktionen: niri-ID des Fensters, in dem ersetzt wird (nur dort, nie in einem Terminal; die
    /// Ausgabe wartet begrenzt, bis niri den Fokus nach dem Schließen des Panels dorthin zurückgegeben hat)
    pub replace: Option<u64>,
    /// Confirmed dictation target, consumed by a single undo request.
    pub undo: Option<UndoTarget>,
}

/// Text eines Auftrags (Diktat, Antwort beim Replace) beim Verwerfen überschreiben (Durchsicht W3 N4)
impl Drop for Job {
    fn drop(&mut self) {
        dictate_guard::wipe(&mut self.text);
    }
}

impl Job {
    /// Zahlen fürs Log (nie der Text)
    pub fn describe(&self) -> String {
        format!("job {}: {} chars, {} keys", self.id, self.text.chars().count(), allowed_keys(&self.keys).count())
    }
}

/// Ergebnis von [`Queue::cancel`]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled {
    /// Laufender Auftrag, der abgebrochen werden muss
    pub running: Option<u64>,
    /// Verworfene wartende Aufträge
    pub dropped: usize,
}

/// Warteschlange der Ausgabe (ein Auftrag zur Zeit)
#[derive(Debug, Default)]
pub struct Queue {
    waiting: VecDeque<Job>,
    running: Option<u64>,
    /// Ein Abbruch kam, während eine Aufnahme lief: das nächste `final` verwerfen
    discard: bool,
    // The daemon measures text before delivery. Only the matching successful job authorizes undo.
    undo: Undo,
    next_id: u64,
}

#[derive(Debug, Default, PartialEq, Eq)]
enum Undo {
    #[default]
    None,
    Pending(u64, std::time::Instant),
    Ready(UndoTarget),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UndoTarget {
    window: u64,
    received: std::time::Instant,
}

impl UndoTarget {
    pub fn current(&self, focused: Option<u64>) -> bool {
        // Enforce the daemon's undo deadline again after waiting for modifiers.
        focused == Some(self.window) && self.received.elapsed() <= std::time::Duration::from_secs(30)
    }
}

impl Queue {
    pub fn forget_undo(&mut self) {
        self.undo = Undo::None;
    }

    pub fn new() -> Queue {
        Queue::default()
    }

    /// Eine neue Aufnahme beginnt: ein offenes Verwerfen gilt nicht mehr (kommt nach einem Abbruch kein `final`,
    /// soll das der neuen Aufnahme nicht verschluckt werden)
    pub fn recording_started(&mut self) {
        self.discard = false;
    }

    /// `final` des Daemons; liefert, ob ein Auftrag eingereiht wurde
    pub fn on_final(&mut self, text: &str, keys: &[String], cancelled: bool) -> bool {
        let discard = std::mem::take(&mut self.discard);
        if cancelled || (text.is_empty() && keys.is_empty()) {
            return false;
        }
        let previous = std::mem::take(&mut self.undo);
        let keys: Vec<String> = allowed_keys(keys).cloned().collect();
        if discard {
            return false;
        }
        let undo = match (sanitize(text).is_empty(), keys.is_empty(), previous) {
            (true, false, Undo::Ready(target)) => Some(target),
            (false, true, _) => None,
            _ => return false,
        };
        self.next_id += 1;
        if keys.is_empty() {
            self.undo = Undo::Pending(self.next_id, std::time::Instant::now());
        }
        self.waiting.push_back(Job { id: self.next_id, text: text.to_string(), keys, undo, replace: None });
        true
    }

    /// Letztes Diktat erneut ausgeben (`paste-last`): ein gewöhnlicher Textauftrag, ohne Tasten und ohne Replace
    pub fn push_text(&mut self, text: String) -> u64 {
        self.next_id += 1;
        // A replay moves the target only on successful delivery. Never extend the deadline.
        if let Undo::Pending(_, received) | Undo::Ready(UndoTarget { received, .. }) = self.undo {
            self.undo = Undo::Pending(self.next_id, received);
        }
        self.waiting.push_back(Job { id: self.next_id, text, keys: Vec::new(), undo: None, replace: None });
        self.next_id
    }

    /// Replace der Textaktionen einreihen (hinter laufende Diktate); liefert die Nummer des Auftrags
    pub fn push_replace(&mut self, text: String, window: u64) -> u64 {
        self.forget_undo();
        self.next_id += 1;
        self.waiting.push_back(Job { id: self.next_id, text, keys: Vec::new(), undo: None, replace: Some(window) });
        self.next_id
    }

    /// Mod+Ctrl+E: wartende Aufträge verwerfen, den laufenden abbrechen. `in_flight`: eine Aufnahme lief (lädt, hört
    /// zu oder schließt ab); dann wird das nächste `final` verworfen (Befund 3)
    pub fn cancel(&mut self, in_flight: bool) -> Cancelled {
        if matches!(self.undo, Undo::Pending(..)) {
            self.forget_undo();
        }
        let dropped = self.waiting.len();
        self.waiting.clear();
        if in_flight {
            self.discard = true;
        }
        Cancelled { running: self.running, dropped }
    }

    /// Takes back the job `id` if it still waits; `false`: it runs or is done
    pub fn take_back(&mut self, id: u64) -> bool {
        let before = self.waiting.len();
        self.waiting.retain(|j| j.id != id);
        self.waiting.len() < before
    }

    /// Nächster Auftrag, wenn keiner läuft
    pub fn take_next(&mut self) -> Option<Job> {
        if self.running.is_some() {
            return None;
        }
        let job = self.waiting.pop_front()?;
        self.running = Some(job.id);
        Some(job)
    }

    /// Auftrag `id` ist fertig (oder abgebrochen); erst jetzt darf der nächste beginnen (ein abgebrochenes Einfügen
    /// legt die Zwischenablage erst zurück, Befund 2)
    pub fn done(&mut self, id: u64, written_window: Option<u64>) {
        if self.running == Some(id) {
            if let Undo::Pending(pending, received) = self.undo {
                if pending == id {
                    self.undo = written_window.map_or(Undo::None, |window| Undo::Ready(UndoTarget { window, received }));
                }
            }
            self.running = None;
        }
    }

    pub fn running(&self) -> Option<u64> {
        self.running
    }

    /// Nichts läuft und nichts wartet
    pub fn idle(&self) -> bool {
        self.running.is_none() && self.waiting.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(k: &[&str]) -> Vec<String> {
        k.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn replace_jobs_queue_behind_dictation() {
        let mut q = Queue::new();
        assert!(q.on_final("Diktat", &[], false));
        let id = q.push_replace("Neu".into(), 7);
        let a = q.take_next().unwrap();
        assert_eq!(a.replace, None);
        assert!(q.take_next().is_none());
        q.done(a.id, Some(7));
        let b = q.take_next().unwrap();
        assert_eq!((b.id, b.replace, b.text.as_str()), (id, Some(7), "Neu"));
        // Abbruch verwirft auch ein wartendes Replace
        q.done(b.id, Some(7));
        q.push_replace("x".into(), 7);
        assert_eq!(q.cancel(false).dropped, 1);
    }

    #[test]
    fn sanitize_keeps_newlines_only() {
        assert_eq!(sanitize("a\tb\r\nc\u{1b}[31m\u{7f}\u{9b}d\u{0}"), "a b\nc[31md");
        assert_eq!(sanitize("Grüße „ok“ €"), "Grüße „ok“ €");
    }

    #[test]
    fn pieces_split_lines_and_keys() {
        let p = pieces("Hallo\n\nWelt\n", &keys(&["BackSpace", "Return", "ctrl+w", "BackSpace"]));
        assert_eq!(
            p,
            vec![Piece::Text("Hallo".into()), Piece::Newlines(2), Piece::Text("Welt".into()), Piece::Newlines(1), Piece::BackSpace, Piece::BackSpace]
        );
        assert_eq!(pieces("\nx", &[]), vec![Piece::Newlines(1), Piece::Text("x".into())]);
        assert_eq!(pieces("\u{1b}", &[]), vec![]);
        assert_eq!(pieces("a\r\nb", &[]), vec![Piece::Text("a".into()), Piece::Newlines(1), Piece::Text("b".into())]);
    }

    #[test]
    fn split_bytes_at_char_and_word_boundaries() {
        let s = "äöü ".repeat(500);
        let parts = split_bytes(&s, 1000);
        assert_eq!(parts.concat(), s);
        assert!(parts.iter().all(|p| p.len() <= 1000 && p.len() > 500));
        assert!(parts[..parts.len() - 1].iter().all(|p| p.ends_with(' ')));
        let long = "€".repeat(1000);
        let parts = split_bytes(&long, 10);
        assert_eq!(parts.concat(), long);
        assert!(parts.iter().all(|p| p.len() <= 9 && p.len() % 3 == 0));
        assert_eq!(split_bytes("kurz", 10), vec!["kurz"]);
        assert!(split_bytes("", 10).is_empty());
    }

    fn cfg() -> OutCfg {
        OutCfg { delay_ms: 12, paste: true, keyboard_only: keys(&["com.example.Broken"]), terminals: keys(&["Alacritty", "XTerm"]), pause_media: true }
    }

    fn target(app: Option<&str>, im: bool) -> Target {
        Target { app_id: app.map(str::to_string), im_active: im, im_terminal: false }
    }

    #[test]
    fn route_prefers_the_input_method() {
        let c = cfg();
        assert_eq!(route(&target(Some("firefox"), true), &c, Mix::Single, false), Route::InputMethod);
        assert_eq!(route(&target(Some("Alacritty"), true), &c, Mix::Single, false), Route::InputMethod);
        assert_eq!(route(&target(None, true), &c, Mix::Single, false), Route::InputMethod);
        // Ausnahme: nie T3, dann wie ohne Eingabemethode
        assert_eq!(route(&target(Some("com.example.broken"), true), &c, Mix::Single, false), Route::Paste);
    }

    #[test]
    fn route_without_input_method_types_in_terminals_and_in_doubt() {
        let mut c = cfg();
        assert_eq!(route(&target(Some("spotify"), false), &c, Mix::Single, false), Route::Paste);
        assert_eq!(route(&target(Some("xterm"), false), &c, Mix::Single, false), Route::Keyboard, "case-insensitive");
        assert_eq!(route(&target(None, false), &c, Mix::Single, false), Route::Keyboard, "unknown focus: type (Befund 1)");
        let t = Target { app_id: Some("unknown".into()), im_active: false, im_terminal: true };
        assert_eq!(route(&t, &c, Mix::Single, false), Route::Keyboard, "field says terminal");
        c.paste = false;
        assert_eq!(route(&target(Some("spotify"), false), &c, Mix::Single, false), Route::Keyboard);
    }

    /// Block 11c: whatever is known about the target, text and keys of one output never take two ways
    #[test]
    fn a_text_never_takes_two_ways() {
        let mut c = cfg();
        let lines = mix(&pieces("eins\nzwei", &[]));
        assert_eq!(lines, Mix::Lines);
        // the input method takes text and line breaks as one text, whether niri answered or not
        for app in [None, Some("chromium"), Some("Slack"), Some("Alacritty")] {
            assert_eq!(route(&target(app, true), &c, lines, false), Route::InputMethod, "{app:?}");
        }
        assert!(one_commit(&pieces("eins\nzwei", &[]), false));
        // no input method: pasted whole, or typed whole if the target is unknown
        assert_eq!(route(&target(Some("spotify"), false), &c, lines, false), Route::Paste);
        assert_eq!(route(&target(None, false), &c, lines, false), Route::Keyboard);
        // backspaces behind a text: typed, also where it would be pasted
        for text in ["eins", "eins\nzwei", "\n"] {
            let m = mix(&pieces(text, &keys(&["BackSpace"])));
            assert_eq!(m, Mix::TextThenKeys, "{text:?}");
            for app in [None, Some("firefox"), Some("spotify"), Some("Alacritty")] {
                for im in [false, true] {
                    assert_eq!(route(&target(app, im), &c, m, false), Route::Keyboard, "{app:?} {im}");
                }
            }
        }
        // one line, only keys or only line breaks: one way anyway
        for (text, k) in [("eins", vec![]), ("", keys(&["BackSpace", "BackSpace"])), ("\n\n", vec![])] {
            assert_eq!(mix(&pieces(text, &k)), Mix::Single, "{text:?}");
        }
        c.paste = false;
        assert_eq!(route(&target(Some("chromium"), true), &c, lines, false), Route::InputMethod);
    }

    #[test]
    fn no_commit_is_a_line_break_alone() {
        assert_eq!(commits("abcdefgh\n", 8), ["abcdefg", "h\n"]);
        assert_eq!(commits("abcdefä\n", 8), ["abcdef", "ä\n"]);
        assert_eq!(commits("abcdefgh\nx", 8), ["abcdefgh", "\nx"]);
        assert_eq!(commits("ab\n", 8), ["ab\n"]);
        for n in 1..60 {
            let text = "wort ".repeat(n) + "\n";
            let parts = commits(&text, 20);
            assert_eq!(parts.concat(), text);
            assert!(parts.iter().all(|p| *p != "\n" && !p.is_empty() && p.len() <= 20), "{n}");
        }
    }

    /// Line breaks without text are keys (Shift+Return), in a terminal part of the commit
    #[test]
    fn line_breaks_alone_are_keys() {
        assert!(!one_commit(&pieces("\n", &[]), false));
        assert!(one_commit(&pieces("\n", &[]), true));
        assert!(!one_commit(&pieces("", &keys(&["BackSpace"])), true));
    }

    /// The one exception from the input method: only text with line breaks, only Firefox and its relatives
    #[test]
    fn firefox_gets_line_breaks_by_paste() {
        let mut c = cfg();
        for app in [
            "firefox",
            "org.mozilla.firefox",
            "firefox-esr",
            "Firefox-Nightly",
            "librewolf",
            "io.gitlab.librewolf-community",
            "waterfox-default",
            "net.waterfox.waterfox",
            "floorp",
            "one.ablaze.floorp",
            "zen",
            "zen-beta",
            "app.zen_browser.zen",
            "Tor Browser",
            "org.torproject.torbrowser-launcher",
            "Mullvad Browser",
            "net.mullvad.MullvadBrowser",
            "icecat-default",
        ] {
            assert_eq!(route(&target(Some(app), true), &c, Mix::Lines, false), Route::Paste, "{app}");
            assert_eq!(route(&target(Some(app), true), &c, Mix::Single, false), Route::InputMethod, "{app}");
        }
        for app in ["chromium", "zenity", "org.nmap.Zenmap", "org.mozilla.vpn", "org.gnome.TextEditor", "thunderbird"] {
            assert_eq!(route(&target(Some(app), true), &c, Mix::Lines, false), Route::InputMethod, "{app}");
        }
        // the user wants no pasting: typed, never without its line breaks
        c.paste = false;
        assert_eq!(route(&target(Some("firefox"), true), &c, Mix::Lines, false), Route::Keyboard);
    }

    /// ... and without the clipboard where the field has an input method (decision 11)
    #[test]
    fn a_text_right_behind_keys_does_not_overtake_them() {
        let c = cfg();
        for app in [None, Some("firefox"), Some("chromium"), Some("Alacritty")] {
            assert_eq!(route(&target(app, true), &c, Mix::Single, true), Route::Keyboard, "{app:?}");
        }
        assert_eq!(route(&target(Some("Alacritty"), true), &c, Mix::Lines, true), Route::Keyboard);
        assert_eq!(route(&target(Some("spotify"), false), &c, Mix::Single, true), Route::Paste);
    }

    #[test]
    fn terminal_decision() {
        let c = cfg();
        assert!(is_terminal(&target(Some("alacritty"), false), &c));
        assert!(!is_terminal(&target(Some("Alacritty2"), false), &c));
        assert!(!is_terminal(&target(None, true), &c));
    }

    #[test]
    fn cfg_from_config_json() {
        let j = serde_json::json!({"typing": {"delay_ms": 3, "output": "type", "keyboard_only_app_ids": ["a", " "]},
            "actions": {"terminal_classes": ["foot"]}, "features": {"pause_media": false}});
        let o = OutCfg::from_config_json(&j);
        assert_eq!(o, OutCfg { delay_ms: 3, paste: false, keyboard_only: keys(&["a"]), terminals: keys(&["foot"]), pause_media: false });
        // älterer Daemon ohne die neuen Schlüssel: Vorgaben
        let old = OutCfg::from_config_json(&serde_json::json!({"typing": {"delay_ms": 12}}));
        assert!(old.paste && old.keyboard_only.is_empty() && old.terminals.iter().any(|t| t == "com.mitchellh.ghostty"));
        // an, solange der Daemon es nicht anders sagt (F2)
        assert!(old.pause_media);
        let empty = OutCfg::from_config_json(&serde_json::json!({}));
        assert_eq!(empty, old);
        let slow = OutCfg::from_config_json(&serde_json::json!({"typing": {"delay_ms": u64::MAX}}));
        assert_eq!(slow.delay_ms, 1000);
    }

    #[test]
    fn queue_runs_one_job_at_a_time() {
        let mut q = Queue::new();
        assert!(q.on_final("eins", &[], false));
        assert!(q.on_final("two", &[], false));
        assert!(!q.on_final("", &keys(&["Return"]), false), "no allowed key, no text");
        assert!(!q.on_final("weg", &[], true), "cancelled final");
        let a = q.take_next().unwrap();
        assert_eq!(a.text, "eins");
        assert_eq!(q.take_next(), None, "one at a time");
        q.done(a.id + 100, Some(7));
        assert_eq!(q.take_next(), None, "unknown id does not free the queue");
        q.done(a.id, Some(7));
        let b = q.take_next().unwrap();
        assert_eq!(b.text, "two");
        q.done(b.id, Some(7));
        assert!(q.idle());
    }

    #[test]
    fn cancel_clears_and_discards_the_late_final() {
        let mut q = Queue::new();
        q.on_final("a", &[], false);
        q.on_final("b", &[], false);
        let a = q.take_next().unwrap();
        // Abbruch während einer Aufnahme: laufender Auftrag abbrechen, wartender weg, spätes final verwerfen
        assert_eq!(q.cancel(true), Cancelled { running: Some(a.id), dropped: 1 });
        assert!(!q.on_final("spät", &[], false), "late final after cancel is discarded");
        // danach wieder normal
        assert!(q.on_final("neu", &[], false));
        q.done(a.id, Some(7));
        assert_eq!(q.take_next().unwrap().text, "neu");
    }

    #[test]
    fn only_a_waiting_job_is_taken_back() {
        let mut q = Queue::new();
        q.on_final("a", &[], false);
        let replace = q.push_replace("b".into(), 7);
        q.on_final("c", &[], false);
        let a = q.take_next().unwrap();
        assert!(!q.take_back(a.id), "it runs");
        assert!(q.take_back(replace) && !q.take_back(replace));
        q.done(a.id, Some(7));
        assert_eq!(q.take_next().unwrap().text, "c");
    }

    #[test]
    fn cancel_when_idle_does_not_swallow_the_next_final() {
        let mut q = Queue::new();
        assert_eq!(q.cancel(false), Cancelled { running: None, dropped: 0 });
        assert!(q.on_final("echt", &[], false));
        // Abbruch während der Aufnahme, aber das final kam nie: die nächste Aufnahme verliert ihr final nicht
        let mut q = Queue::new();
        q.cancel(true);
        q.recording_started();
        assert!(q.on_final("nächste", &[], false));
        // Reihenfolge Abbruch → final cancelled → neue Aufnahme → final: das echte bleibt
        let mut q = Queue::new();
        q.cancel(true);
        assert!(!q.on_final("", &[], true));
        assert!(q.on_final("bleibt", &[], false));
    }

    #[test]
    fn job_description_has_no_text() {
        let job = Job { id: 1, text: "Geheimer Satz".into(), keys: keys(&["BackSpace", "x"]), replace: None, undo: None };
        let d = job.describe();
        assert!(d.contains("13 chars, 1 keys") && !d.contains("Geheim"), "{d}");
    }

    #[test]
    fn undo_requires_a_current_confirmed_window() {
        let mut q = Queue::new();
        for window in [None, Some(41)] {
            q.on_final("sample", &[], false);
            let id = q.take_next().unwrap().id;
            q.done(id, window);
            assert_eq!(q.on_final("", &keys(&["BackSpace"]), false), window.is_some());
        }
        let mut target = q.take_next().unwrap().undo.unwrap();
        assert!(target.current(Some(41)));
        assert!(!target.current(None));
        assert!(!target.current(Some(42)));
        target.received -= std::time::Duration::from_secs(31);
        assert!(!target.current(Some(41)));
    }

    #[test]
    fn regression_stopped_output_cannot_undo() {
        let mut q = Queue::new();
        q.on_final("long text", &[], false);
        let id = q.take_next().unwrap().id;
        q.cancel(false);
        q.done(id, Some(7));
        q.on_final("", &keys(&["BackSpace"]), false);
        assert!(q.take_next().is_none());

        for written in [false, true] {
            q.on_final("next", &[], false);
            let next = q.take_next().unwrap().id;
            q.done(next, written.then_some(7));
            assert_eq!(q.on_final("", &keys(&["BackSpace"]), false), written);
            assert!(!q.on_final("", &keys(&["BackSpace"]), false));
        }
    }
}
