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

//! Einfügen über die Zwischenablage (`ext_data_control_v1`; PLAN-wayland.md 3.4, Spike S3, Entscheidungen 10 und 11).
//!
//! Ablauf: Zwischenablage mit **allen** Typen sichern (Bytes nur im Speicher, nie geloggt, nie an den Daemon),
//! Text mit dem Hinweis `x-kde-passwordManagerHint: secret` anbieten (Verläufe wie Noctalias lassen ihn aus), warten,
//! bis Mitleser fertig sind ([`SETTLE`]), `Ctrl+V` über die eigene virtuelle Tastatur, auf eine Abholung eines Texttyps
//! **nach** dem `Ctrl+V` warten (S3), dann alle gesicherten Typen in ihrer Reihenfolge zurücklegen. `dictate-ui` bedient
//! das Zurückgelegte weiter, bis ein anderes Programm die Zwischenablage übernimmt (endet der Anbieter, ist sie leer; S3).
//!
//! **What was in the clipboard before never lands in the field** (block 11c). The protocol does not say who fetches: a
//! history (`wl-paste --watch`, cliphist) and the field look the same, and a busy field handles the `Ctrl+V` whenever it
//! gets to it. If the old content were back by then, the field would insert that. Therefore ([`back_at`]):
//! - The `Ctrl+V` goes out only when nobody has fetched for [`SETTLE`], so histories have read by then.
//! - Without a fetch the old content does **not** come back after a deadline. The text stays in the clipboard until it is
//!   fetched, and the notice says so ([`Outcome::Unconfirmed`]).
//! - If somebody read along before the `Ctrl+V`, a fetch after it may be theirs once more: the text then stays for at least
//!   [`READER_HOLD`]. The output thread does not wait for that, it calls [`tick`] while it is idle.
//!
//! What remains: a history that reads for the first time later than [`SETTLE`] while the field is busy at the same moment,
//! or one that reads again while the field hangs for longer than [`READER_HOLD`]. The field then inserts the old content, and
//! the output counts as written. Holding every text for [`READER_HOLD`] would close the first case and is left out on purpose:
//! who copies something, dictates and pastes the copy by hand would get the dictated text once more for five seconds, also
//! with a history that skips the text because of the hint.
//!
//! **Nicht einfügen, sondern tippen** ([`Outcome::Fallback`]): wenn die Zwischenablage den Hinweis `secret` trägt
//! (Entscheidung 10: gelesen werden dann nur die Typenliste und der Hinweis, das Passwort nie, der Passwortmanager
//! behält Besitz und Ablauf), wenn der Hinweis nicht lesbar ist, ein Typ nicht in der Frist kommt, alles zusammen
//! größer als [`MAX_SAVED_BYTES`] ist oder das Angebot mehr Typen hat, als gemerkt werden (unvollständig zurücklegen
//! wäre schlimmer), wenn die Auswahl **während des Sicherns wechselt** (ein gerade kopiertes Passwort würde sonst
//! ungeprüft übernommen), wenn der Tastenzustand nicht lesbar ist (`Ctrl+V` nur ohne gehaltene Modifikatoren) oder
//! das Gerät fehlt.
//!
//! **Zurücklegen auf jedem Weg** vor dem `Ctrl+V`, auch bei Fehlern und bei Abbruch (Mod+Ctrl+E); nach dem `Ctrl+V` nur
//! wie oben (ein langsames Ziel holte sonst den alten Inhalt). War die Zwischenablage vorher leer, ist sie danach wieder
//! leer. Übernimmt ein anderes Programm die Zwischenablage, bevor zurückgelegt ist (der User kopiert etwas), bleibt dessen
//! Inhalt.

use crate::primary::{decode, TEXT_TYPES as PRIMARY_TYPES};
use crate::selection::{MAX_BYTES, TIMEOUT};
use crate::wl::{set_nonblocking, Held, Items, Saved, Secret, Vkbd, Wl, HINT, TEXT_TYPES};
use dictate_guard::SecretText;
use dictate_protocol::ACTIONS_MAX_CHARS;
use dictate_socket::panel::CLIPBOARD_PASSWORD;
use std::io::ErrorKind;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::debug;
use wayland_protocols::ext::data_control::v1::client::{ext_data_control_offer_v1::ExtDataControlOfferV1, ext_data_control_source_v1::ExtDataControlSourceV1};

/// Gesicherte Zwischenablage höchstens so groß (alle Typen zusammen, wie `paste.rs` unter X)
pub const MAX_SAVED_BYTES: usize = 32 * 1024 * 1024;
/// Frist für das Sichern aller Typen zusammen
const SAVE_TIMEOUT: Duration = Duration::from_secs(2);
/// Frist für das Lesen des Hinweises
const HINT_TIMEOUT: Duration = Duration::from_millis(500);
/// The `Ctrl+V` waits until nobody has fetched the text for this long (histories read a new selection right away, or start a
/// program that does)
const SETTLE: Duration = Duration::from_millis(300);
/// ... but at most this long after the offer (a program that reads in a loop never lets it settle)
const SETTLE_MAX: Duration = Duration::from_secs(2);
/// Ruhe nach der letzten Abholung (Programme holen oft mehrere Typen nacheinander)
pub const QUIET: Duration = Duration::from_millis(300);
/// So lange wartet die Ausgabe nach dem `Ctrl+V` auf die Abholung
pub const CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);
/// If another program read along before the `Ctrl+V`, the old content comes back no earlier than this after it
const READER_HOLD: Duration = Duration::from_secs(5);
/// While a text waits to be fetched, further texts are typed; after this long the window that did not fetch it counts as one
/// that never will (no text field had the focus), and pasting goes on. The old content stays saved
const WAITING_MAX: Duration = Duration::from_secs(30);

/// Ergebnis eines Einfügens
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Abgeholt; der alte Inhalt ist zurück oder kommt mit [`tick`]
    Pasted,
    /// Not fetched within [`CONFIRM_TIMEOUT`]: the text stays in the clipboard until it is, the old content comes back then
    Unconfirmed,
    /// Abgebrochen (zurückgelegt)
    Stopped,
    /// Nicht eingefügt, stattdessen tippen (Grund fürs Log, ohne Inhalt)
    Fallback(&'static str),
    /// Nicht eingefügt und auch nicht tippen (Grund für den Hinweis; zurückgelegt)
    Failed(String),
}

/// Ergebnis des `Ctrl+V`-Schritts
pub enum CtrlV {
    Sent,
    /// Another program took the clipboard over: a `Ctrl+V` would insert its content
    TakenOver,
    /// Tastenzustand nicht lesbar: nicht einfügen, tippen
    Unreadable,
    Stopped,
    /// Frist der Modifikatoren, Fokuswechsel oder Fehler: aufgeben
    Failed(String),
}

/// What was in the clipboard as far as another program would see it without dictate, if it is in our memory: put back, copied
/// by a text action, or saved while the text of a paste is offered. `None`: ask the compositor
fn in_memory(wl: &Wl) -> Option<Saved> {
    match (&wl.st.held, &wl.st.restored) {
        (Some(h), _) => Some(h.saved.clone()),
        (None, Some((_, items))) => Some(Some(items.iter().cloned().collect())),
        (None, None) => None,
    }
}

/// When the old content may come back. `sent`: when the `Ctrl+V` went out; `reader`: somebody fetched before it; `after`:
/// last fetch after it. `None`: not yet, nobody has fetched the text
fn back_at(sent: Instant, reader: bool, after: Option<Instant>) -> Option<Instant> {
    let quiet = after? + QUIET;
    Some(if reader { quiet.max(sent + READER_HOLD) } else { quiet })
}

/// When the `Ctrl+V` may go out. `before`: last fetch so far
fn settled_at(offered: Instant, before: Option<Instant>) -> Instant {
    (before.map_or(offered, |b| b.max(offered)) + SETTLE).min(offered + SETTLE_MAX)
}

/// The text of a paste went out with a `Ctrl+V` and nobody has fetched it so far
pub fn waiting(wl: &Wl) -> bool {
    wl.st.held.as_ref().is_some_and(|h| h.sent.is_some() && h.after.time().is_none())
}

/// Is the text of the paste still what the clipboard holds?
pub fn offered(wl: &Wl) -> bool {
    wl.st.held.is_some()
}

/// Put the old content back if it is time ([`back_at`]); returns when to ask again (`None`: nothing to do before the next
/// Wayland event)
pub fn tick(wl: &mut Wl) -> Option<Instant> {
    let h = wl.st.held.as_ref()?;
    let due = back_at(h.sent?, h.before.is_some(), h.after.time())?;
    if Instant::now() < due {
        return Some(due);
    }
    let since = |t: Option<Instant>| t.zip(h.sent).map_or(0, |(t, s)| t.saturating_duration_since(s).as_millis());
    debug!("clipboard: text last fetched {} ms after the Ctrl+V, somebody read along before it: {}", since(h.after.time()), h.before.is_some());
    restore(wl);
    None
}

/// Prüft und sichert die Zwischenablage; liefert sie und die Nummer der Auswahl. `Err(grund)`: nicht einfügen (tippen)
fn save(wl: &mut Wl) -> Result<(Saved, u64), &'static str> {
    // Ausstehende Ereignisse zuerst (eine gerade übernommene Auswahl, `cancelled` der eigenen)
    wl.roundtrip().map_err(|_| "wayland error")?;
    if !wl.st.selection_known {
        return Err("clipboard state unknown");
    }
    let seq = wl.st.selection_seq;
    // Gehört die Zwischenablage noch einer eigenen Quelle: die Bytes liegen schon im Speicher (aus der
    // eigenen Quelle zu lesen, während dieser Thread sie bedient, hinge bis zur Frist)
    if let Some(saved) = in_memory(wl) {
        debug!("clipboard: saved from our own memory ({} types)", saved.as_ref().map_or(0, Vec::len));
        return Ok((saved, seq));
    }
    let Some(sel) = wl.st.selection.clone() else { return Ok((None, seq)) };
    if sel.truncated {
        return Err("clipboard offers too many types");
    }
    if sel.types.iter().any(|t| t == HINT) {
        let v = read_offer(wl, &sel.offer, HINT, 64, Instant::now() + HINT_TIMEOUT).map_err(|_| "password hint unreadable")?;
        if wl.st.selection_seq != seq {
            return Err("clipboard changed while saving");
        }
        if v.0.trim_ascii() == b"secret" {
            return Err("clipboard holds a password");
        }
    }
    let deadline = Instant::now() + SAVE_TIMEOUT;
    let mut total = 0usize;
    let mut items = Vec::with_capacity(sel.types.len());
    for t in &sel.types {
        let d = read_offer(wl, &sel.offer, t, MAX_SAVED_BYTES - total, deadline)?;
        // Ein Wechsel mitten im Sichern (das alte Angebot ist dann zerstört, sein Lesen endet leer): nie übernehmen
        if wl.st.selection_seq != seq {
            return Err("clipboard changed while saving");
        }
        total += d.0.len();
        items.push((t.clone(), Arc::new(d)));
    }
    debug!("clipboard: saved {} types, {total} bytes", items.len());
    Ok((Some(items), seq))
}

/// `buf` um `extra` Bytes vergrößern; beim Umziehen wird der alte Speicher überschrieben (keine Kopien des Inhalts im
/// freigegebenen Speicher)
fn grow_wiping(buf: &mut Vec<u8>, extra: usize) {
    if buf.capacity() - buf.len() >= extra {
        return;
    }
    let want = (buf.len() + extra).max(buf.capacity() * 2).max(64 * 1024);
    let mut new = Vec::with_capacity(want);
    new.extend_from_slice(buf);
    dictate_guard::wipe_bytes(buf);
    *buf = new;
}

/// CLIPBOARD als Text lesen, **nur** für die Absicht `explain_clipboard` der Befehlspalette (Lesart L8): einziger
/// Aufrufer ist `Cmd::ReadClipboard` im Ausgabe-Thread, den nur `panel_link.rs` für die Quelle `clipboard` schickt (Test
/// `sources_stay_apart`). Grenzen wie bei PRIMARY (`actions::selection`: [`MAX_BYTES`], Frist [`TIMEOUT`]), Kodierung
/// wie dort. Trägt die Zwischenablage den Hinweis `x-kde-passwordManagerHint: secret`, wird nur er gelesen und
/// abgelehnt (Entscheidung 10). Gehört sie noch einer eigenen Quelle (zurückgelegt, Copy oder während eines Einfügens: dann
/// zählt das Gesicherte), kommt der Text aus dem
/// Speicher (aus der eigenen Quelle zu lesen, während dieser Thread sie bedient, hinge bis zur Frist). Ohne Inhalt oder
/// ohne Texttyp ist das Ergebnis leer (der Daemon antwortet „The clipboard is empty“). Inhalt nie loggen, nur Längen;
/// gesendet wird er erst nach der Vorschau (`act_run`).
pub fn read_clipboard_text(wl: &mut Wl) -> Result<SecretText, String> {
    wl.roundtrip().map_err(|e| format!("Cannot read the clipboard: {e}"))?;
    if wl.device.is_none() {
        return Err("Cannot read the clipboard: the compositor offers no data control".into());
    }
    if !wl.st.selection_known {
        return Err("Cannot read the clipboard: the compositor reports no clipboard".into());
    }
    let too_long = || format!("Text too long: more than {ACTIONS_MAX_CHARS} characters");
    let not_utf8 = |_| "The clipboard is not valid UTF-8 text".to_string();
    if let Some(own) = in_memory(wl) {
        let Some(items) = own else {
            debug!("clipboard: empty");
            return Ok(SecretText::new(String::new()));
        };
        if items.iter().any(|(t, v)| t == HINT && v.0.trim_ascii() == b"secret") {
            return Err(CLIPBOARD_PASSWORD.into());
        }
        let Some((mime, latin1, data)) = PRIMARY_TYPES.iter().find_map(|(m, l)| items.iter().find(|(t, _)| t == m).map(|(_, d)| (*m, *l, d.clone()))) else {
            debug!("clipboard: our own content has no text type");
            return Ok(SecretText::new(String::new()));
        };
        if data.0.len() > MAX_BYTES {
            return Err(too_long());
        }
        let text = decode(data.0.clone(), latin1).map_err(not_utf8)?;
        debug!("clipboard: {} bytes as {mime} from our own source", text.as_str().len());
        return Ok(text);
    }
    let seq = wl.st.selection_seq;
    let Some(sel) = wl.st.selection.clone() else {
        debug!("clipboard: empty");
        return Ok(SecretText::new(String::new()));
    };
    let deadline = Instant::now() + TIMEOUT;
    // der Hinweis wird immer gemerkt, auch bei abgeschnittener Typenliste (`wl::Offer::truncated`)
    if sel.types.iter().any(|t| t == HINT) {
        let v = read_offer(wl, &sel.offer, HINT, 64, deadline).map_err(|_| "Cannot read the clipboard: its password hint is unreadable".to_string())?;
        if v.0.trim_ascii() == b"secret" {
            return Err(CLIPBOARD_PASSWORD.into());
        }
    }
    let Some((mime, latin1)) = PRIMARY_TYPES.iter().copied().find(|(m, _)| sel.types.iter().any(|t| t == m)) else {
        debug!("clipboard: no text type among {} types", sel.types.len());
        return Ok(SecretText::new(String::new()));
    };
    let mut data = read_offer(wl, &sel.offer, mime, MAX_BYTES, deadline).map_err(|e| match e {
        "clipboard too large" => too_long(),
        "clipboard owner too slow" => format!("Cannot read the clipboard: no answer within {} s", TIMEOUT.as_secs()),
        other => format!("Cannot read the clipboard: {}", other.trim_start_matches("clipboard ")),
    })?;
    // Wechsel mitten im Lesen (das alte Angebot ist dann zerstört): nie einen halben Inhalt übergeben
    if wl.st.selection_seq != seq {
        return Err("The clipboard changed while reading it. Try again.".into());
    }
    let text = decode(std::mem::take(&mut data.0), latin1).map_err(not_utf8)?;
    debug!("clipboard: {} bytes as {mime}", text.as_str().len());
    Ok(text)
}

/// Einen Typ eines Angebots lesen, höchstens `limit` Bytes bis `deadline`, und dabei weiter verteilen. Einzige Stelle,
/// die ein Angebot empfängt; aufgerufen nur für CLIPBOARD (hier: Sichern beim Einfügen und [`read_clipboard_text`])
/// und PRIMARY (`primary.rs`), der Test `sources_stay_apart` in `primary.rs` hält das fest
pub fn read_offer(wl: &mut Wl, offer: &ExtDataControlOfferV1, mime: &str, limit: usize, deadline: Instant) -> Result<Secret, &'static str> {
    let mut fds = [0; 2];
    // SAFETY: Feld mit zwei Plätzen
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err("pipe failed");
    }
    // SAFETY: frisch angelegt, gehören niemandem sonst
    let (r, w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    set_nonblocking(r.as_raw_fd());
    offer.receive(mime.to_string(), w.as_fd());
    if wl.flush().is_err() {
        return Err("wayland error");
    }
    drop(w);
    let mut buf = Secret(Vec::new());
    let mut chunk = Secret(vec![0u8; 64 * 1024]);
    loop {
        // SAFETY: gültiger Deskriptor und Puffer
        let n = unsafe { libc::read(r.as_raw_fd(), chunk.0.as_mut_ptr().cast(), chunk.0.len()) };
        if n == 0 {
            return Ok(buf);
        }
        if n > 0 {
            let n = n as usize;
            if buf.0.len() + n > limit {
                return Err("clipboard too large");
            }
            grow_wiping(&mut buf.0, n);
            buf.0.extend_from_slice(&chunk.0[..n]);
            continue;
        }
        let e = std::io::Error::last_os_error();
        if e.kind() == ErrorKind::Interrupted {
            continue;
        }
        if e.kind() != ErrorKind::WouldBlock {
            return Err("clipboard read failed");
        }
        if Instant::now() >= deadline {
            return Err("clipboard owner too slow");
        }
        if wl.pump_with(deadline, Some(r.as_raw_fd())).is_err() {
            return Err("wayland error");
        }
    }
}

/// Eigene Quelle mit `items` als Auswahl setzen
fn offer(wl: &mut Wl, items: Items) -> Option<ExtDataControlSourceV1> {
    let (mgr, dev) = (wl.dc_mgr.as_ref()?, wl.device.as_ref()?);
    let src = mgr.create_data_source(&wl.qh, items.clone());
    for (t, _) in items.iter() {
        src.offer(t.clone());
    }
    dev.set_selection(Some(&src));
    Some(src)
}

/// Gesichertes zurücklegen (oder leeren, wenn sie leer war); `dictate-ui` bedient es danach weiter
fn restore(wl: &mut Wl) {
    let _ = wl.pump(Instant::now());
    // `None`: another program has taken the clipboard over meanwhile (`cancelled`, wl.rs), its content stays
    let Some(held) = wl.st.held.take() else { return };
    match held.saved {
        None => {
            if let Some(dev) = &wl.device {
                dev.set_selection(None);
            }
            debug!("clipboard: cleared again (was empty)");
        }
        Some(items) => {
            let n = items.len();
            let items: Items = Arc::new(items);
            if let Some(src) = offer(wl, items.clone()) {
                // Die vorige eigene Quelle (falls noch da) wird von `cancelled` aufgeräumt
                wl.st.restored = Some((src, items));
                debug!("clipboard: restored {n} types");
            }
        }
    }
    let _ = wl.flush();
}

/// Copy der Textaktionen: `text` als neue Zwischenablage anbieten, ohne Hinweis (Entscheidung 12: bewusstes Kopieren
/// darf in den Verlauf). `dictate-ui` bedient sie weiter, bis ein anderes Programm sie übernimmt; ein späteres Einfügen
/// sichert sie aus dem Speicher (wie Zurückgelegtes, `save`)
pub fn copy(wl: &mut Wl, text: SecretText) -> Result<(), String> {
    let data = Arc::new(Secret(text.as_str().as_bytes().to_vec()));
    drop(text);
    let items: Items = Arc::new(TEXT_TYPES.iter().map(|t| (t.to_string(), data.clone())).collect());
    let src = offer(wl, items.clone()).ok_or("the compositor offers no data control")?;
    // A copy on purpose replaces the clipboard: what a paste saved does not come back over it
    wl.st.held = None;
    // Die vorige eigene Quelle bekommt `cancelled` und wird dort freigegeben
    wl.st.restored = Some((src, items));
    wl.flush()?;
    debug!("clipboard: copied text offered as {} types", TEXT_TYPES.len());
    Ok(())
}

/// Text einfügen. `stopped()`: Mod+Ctrl+E kam; `ctrl_v()` wartet auf losgelassene Modifikatoren, prüft den Fokus und
/// sendet das `Ctrl+V` (oder sagt, warum nicht)
pub fn paste(wl: &mut Wl, text: &str, kbd: &mut Vkbd, stopped: &dyn Fn() -> bool, ctrl_v: &mut dyn FnMut(&mut Wl, &mut Vkbd) -> CtrlV) -> Outcome {
    if wl.device.is_none() {
        return Outcome::Fallback("no data control");
    }
    // A window that has not handled the `Ctrl+V` yet would insert the new text in place of the one before
    if waiting(wl) && wl.st.held.as_ref().and_then(|h| h.sent).is_some_and(|t| t.elapsed() < WAITING_MAX) {
        return Outcome::Fallback("the text before has not been fetched yet");
    }
    let (saved, seq) = match save(wl) {
        Ok(s) => s,
        Err(why) => return Outcome::Fallback(why),
    };
    if stopped() {
        return Outcome::Stopped;
    }
    // Letzte Prüfung vor der Übernahme: dieselbe Auswahl wie beim Sichern
    if let Err(e) = wl.roundtrip() {
        return Outcome::Failed(e);
    }
    if wl.st.selection_seq != seq {
        return Outcome::Fallback("clipboard changed while saving");
    }
    let text = Arc::new(Secret(text.as_bytes().to_vec()));
    let mut items: Vec<(String, Arc<Secret>)> = TEXT_TYPES.iter().map(|t| (t.to_string(), text.clone())).collect();
    items.push((HINT.into(), Arc::new(Secret(b"secret".to_vec()))));
    let Some(src) = offer(wl, Arc::new(items)) else { return Outcome::Fallback("no data control") };
    debug!("clipboard: offering the text of a paste");
    wl.st.held = Some(Held { src, saved, offered: Instant::now(), sent: None, before: None, after: Default::default() });
    let out = deliver(wl, kbd, stopped, ctrl_v);
    if wl.st.held.as_ref().is_some_and(|h| h.sent.is_none()) {
        // Kein Ctrl+V: sofort zurücklegen, auch nach einem Fehler (sonst bliebe der Text samt Hinweis in der Zwischenablage)
        restore(wl);
    } else {
        tick(wl);
    }
    out
}

/// Nach dem Anbieten: Mitleser abwarten, `Ctrl+V`, auf die Abholung warten
fn deliver(wl: &mut Wl, kbd: &mut Vkbd, stopped: &dyn Fn() -> bool, ctrl_v: &mut dyn FnMut(&mut Wl, &mut Vkbd) -> CtrlV) -> Outcome {
    const TAKEN: &str = "clipboard taken over by another program";
    const STEP: Duration = Duration::from_millis(20);
    if let Err(e) = wl.roundtrip() {
        return Outcome::Failed(e);
    }
    loop {
        let Some(h) = &wl.st.held else { return Outcome::Fallback(TAKEN) };
        if stopped() {
            return Outcome::Stopped;
        }
        let (now, at) = (Instant::now(), settled_at(h.offered, h.before));
        if now >= at {
            break;
        }
        if let Err(e) = wl.pump(at.min(now + STEP)) {
            return Outcome::Failed(e);
        }
    }
    match ctrl_v(wl, kbd) {
        CtrlV::Sent => {}
        CtrlV::TakenOver => return Outcome::Fallback(TAKEN),
        CtrlV::Unreadable => return Outcome::Fallback("modifier state unknown"),
        CtrlV::Stopped => return Outcome::Stopped,
        CtrlV::Failed(e) => return Outcome::Failed(e),
    }
    // Events are handled only in `pump`: nothing fetched after the Ctrl+V has been counted yet
    let sent = Instant::now();
    if let Some(h) = &mut wl.st.held {
        h.sent = Some(sent);
    }
    loop {
        let now = Instant::now();
        let Some(h) = &wl.st.held else {
            return Outcome::Failed("another program changed the clipboard before the window took the text".into());
        };
        match h.after.time() {
            Some(a) if now >= a + QUIET || now >= sent + CONFIRM_TIMEOUT => {
                return if stopped() { Outcome::Stopped } else { Outcome::Pasted };
            }
            // said also after a cancel: the text is still in the clipboard
            None if now >= sent + CONFIRM_TIMEOUT => return Outcome::Unconfirmed,
            _ => {}
        }
        if let Err(e) = wl.pump(now + STEP) {
            return Outcome::Failed(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Block 11c: the old content comes back only after a fetch, and later if somebody else reads along
    #[test]
    fn the_old_clipboard_comes_back_only_after_a_fetch() {
        let sent = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(back_at(sent, false, None), None, "no deadline");
        assert_eq!(back_at(sent, true, None), None, "no deadline");
        assert_eq!(back_at(sent, false, Some(sent + ms(50))), Some(sent + ms(50) + QUIET));
        assert_eq!(back_at(sent, true, Some(sent + ms(50))), Some(sent + READER_HOLD), "the fetch may be the history's");
        assert_eq!(back_at(sent, true, Some(sent + ms(7000))), Some(sent + ms(7000) + QUIET));
    }

    /// Histories read before the `Ctrl+V` goes out; one that reads in a loop does not hold it up for ever
    #[test]
    fn the_paste_waits_for_histories() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(settled_at(t, None), t + SETTLE);
        assert_eq!(settled_at(t, Some(t + ms(150))), t + ms(150) + SETTLE);
        assert_eq!(settled_at(t, Some(t + ms(1950))), t + SETTLE_MAX);
    }

    #[test]
    fn grow_keeps_content_and_reserves_ahead() {
        let mut b = Vec::new();
        grow_wiping(&mut b, 10);
        assert!(b.capacity() >= 64 * 1024);
        b.extend_from_slice(b"abc");
        let cap = b.capacity();
        grow_wiping(&mut b, 10);
        assert_eq!(b.capacity(), cap, "enough room: no move");
        grow_wiping(&mut b, cap);
        assert!(b.capacity() >= 3 + cap);
        assert_eq!(b, b"abc");
    }
}
