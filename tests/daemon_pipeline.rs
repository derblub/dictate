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

//! Pipeline im Daemon (Mock-Session): Sprachbefehle und `keys`/„rückgängig“, Profilwahl per `app` samt Sprache und
//! Leerzeichen, Verlauf an/aus, `history_clear` und der Befehl `commands`.
mod daemon_common;

use daemon_common::*;
use dictate::config::{Config, ProfileCfg};
use dictate::protocol::{Event, State};
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Ein Diktat: `finish` liefert `raw`; Ergebnis (text, keys, raw) aus dem `final`-Event.
fn dictate(h: &Harness, s: &mut Sub, app: Option<&str>, raw: &str) -> (String, Vec<String>, String) {
    *h.ctl.finish_text.lock().unwrap() = Some(raw.to_string());
    let r = match app {
        Some(a) => h.req(&json!({"cmd": "start", "app": a}).to_string()),
        None => h.req(r#"{"cmd":"start"}"#),
    };
    assert_eq!(r["ok"], true, "{r}");
    h.cmd("stop");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    s.until_state(State::Idle);
    match ev.last().unwrap().clone() {
        Event::Final { text, keys, raw, cancelled: false, .. } => (text, keys, raw),
        e => panic!("unexpected {e:?}"),
    }
}

fn ready(cfg: Config) -> (Harness, Sub) {
    let h = Harness::start(cfg);
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    (h, s)
}

fn terminal() -> ProfileCfg {
    ProfileCfg {
        name: "terminal".into(),
        match_class: vec!["Alacritty".into(), "kitty".into()],
        punctuation: "strip".into(),
        capitalize_first: false,
        trailing_space: false,
        language: "en".into(),
        ..ProfileCfg::default()
    }
}

#[test]
fn commands_and_undo_keys() {
    let (h, mut s) = ready(quick_cfg());
    let (text, keys, raw) = dictate(&h, &mut s, None, "Hallo Komma wie geht's Fragezeichen neuer Absatz Gruß");
    assert_eq!(text, "Hallo, wie geht's?\n\nGruß ");
    assert!(keys.is_empty());
    assert_eq!(raw, "Hallo Komma wie geht's Fragezeichen neuer Absatz Gruß");

    // „rückgängig“ löscht das vorige Diktat samt Leerzeichen
    let (text, keys, _) = dictate(&h, &mut s, None, "Rückgängig.");
    assert_eq!(text, "");
    assert_eq!(keys, vec!["BackSpace".to_string(); "Hallo, wie geht's?\n\nGruß ".chars().count()]);
    // ein zweites Mal gibt es nichts mehr zu löschen
    let (_, keys, _) = dictate(&h, &mut s, None, "undo that");
    assert!(keys.is_empty());

    // abgebrochene Sitzungen ändern die gemerkte Länge nicht
    dictate(&h, &mut s, None, "Kurz.");
    *h.ctl.finish_text.lock().unwrap() = Some("Viel längerer Text, der verworfen wird.".into());
    h.cmd("start");
    h.cmd("cancel");
    s.until(|e| matches!(e, Event::Final { cancelled: true, .. }));
    s.until_state(State::Idle);
    let (_, keys, _) = dictate(&h, &mut s, None, "rückgängig");
    assert_eq!(keys.len(), "Kurz. ".len());
}

#[test]
fn voice_commands_can_be_switched_off() {
    let mut cfg = quick_cfg();
    cfg.features.voice_commands = false;
    let (h, mut s) = ready(cfg);
    let (text, keys, _) = dictate(&h, &mut s, None, "Hallo Komma Welt");
    assert_eq!((text.as_str(), keys.len()), ("Hallo Komma Welt ", 0));
    let (text, keys, _) = dictate(&h, &mut s, None, "rückgängig");
    assert_eq!((text.as_str(), keys.len()), ("rückgängig ", 0));
}

#[test]
fn profile_by_app_with_language_and_trailing_space() {
    let mut cfg = quick_cfg();
    cfg.profiles = vec![terminal(), ProfileCfg { name: "default".into(), capitalize_first: true, ..ProfileCfg::default() }];
    cfg.typing.trailing_space = true;
    let (h, mut s) = ready(cfg);

    let (text, _, _) = dictate(&h, &mut s, Some("Alacritty"), "Git commit, minus m Version v1.2.");
    assert_eq!(text, "git commit minus m Version v1.2");
    assert_eq!(*h.ctl.language.lock().unwrap(), Some(Some("en".to_string())));

    // anderes Fenster: Profil „default“, Sprache aus der Konfiguration, Leerzeichen aus dem Profil
    let (text, _, _) = dictate(&h, &mut s, Some("firefox"), "hallo Welt.");
    assert_eq!(text, "Hallo Welt. ");
    assert_eq!(*h.ctl.language.lock().unwrap(), Some(None));

    // Profil-Schalter aus: kein Profil
    h.req(r#"{"cmd":"set_config","config":{"features":{"profiles":false}}}"#);
    let (text, _, _) = dictate(&h, &mut s, Some("kitty"), "Git status.");
    assert_eq!(text, "Git status. ");
    assert_eq!(*h.ctl.language.lock().unwrap(), Some(None));
}

#[test]
fn window_capture_buffers_audio_until_focus_even_if_stopped_early() {
    let mut cfg = quick_cfg();
    cfg.profiles = vec![terminal()];
    let (h, mut sub) = ready(cfg);

    let stream = UnixStream::connect(&h.sock).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut conn = BufReader::new(stream);
    writeln!(conn.get_mut(), r#"{{"cmd":"window_start"}}"#).unwrap();
    let mut line = String::new();
    conn.read_line(&mut line).unwrap();
    let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["focus_pending"], true);
    assert_eq!(h.ctl.live_recordings.load(Ordering::SeqCst), 1);

    // Level events are produced by capture while the app ID is still pending.
    let events = sub.until(|e| matches!(e, Event::Level { .. }));
    assert!(!events.iter().any(|e| matches!(e, Event::Partial { .. })));
    assert_eq!(*h.ctl.language.lock().unwrap(), None);
    h.cmd("stop");
    assert_eq!(h.ctl.live_recordings.load(Ordering::SeqCst), 0);
    writeln!(conn.get_mut(), r#""Alacritty""#).unwrap();

    let events = sub.until(|e| matches!(e, Event::Final { .. }));
    assert!(matches!(events.last(), Some(Event::Final { cancelled: false, audio_ms, .. }) if *audio_ms >= 100));
    assert_eq!(h.ctl.language.lock().unwrap().as_ref().and_then(Option::as_deref), Some("en"));
    sub.until_state(State::Idle);

    // Closing an unresolved connection is also safe after cancellation.
    let mut abandoned = UnixStream::connect(&h.sock).unwrap();
    writeln!(abandoned, r#"{{"cmd":"window_start"}}"#).unwrap();
    let mut reader = BufReader::new(&abandoned);
    line.clear();
    reader.read_line(&mut line).unwrap();
    h.cmd("cancel");
    drop(abandoned);
    let events = sub.until(|e| matches!(e, Event::Final { .. }));
    assert!(matches!(events.last(), Some(Event::Final { cancelled: true, .. })));
    assert_eq!(h.ctl.live_recordings.load(Ordering::SeqCst), 0);
}

#[test]
fn history_on_off_and_clear() {
    let (h, mut s) = ready(quick_cfg());
    // aus (Default): nichts geschrieben
    dictate(&h, &mut s, Some("kitty"), "Geheim.");
    assert!(!h.history_path().exists());
    assert_eq!(h.req(r#"{"cmd":"history"}"#), json!({"ok": true, "entries": []}));

    let r = h.req(r#"{"cmd":"set_config","config":{"features":{"history":true},"history":{"max_entries":2}}}"#);
    assert_eq!(r["ok"], true, "{r}");
    dictate(&h, &mut s, Some("kitty"), "Eins Punkt");
    dictate(&h, &mut s, None, "Zwei.");
    dictate(&h, &mut s, None, "Hallo Komma Welt.");
    // leere Ergebnisse und „rückgängig“ landen nicht im Verlauf
    dictate(&h, &mut s, None, "alles löschen");
    dictate(&h, &mut s, None, "rückgängig");
    let mode = std::fs::metadata(h.history_path()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let r = h.req(r#"{"cmd":"history","limit":10}"#);
    let e = r["entries"].as_array().unwrap();
    assert_eq!(e.len(), 2, "{r}");
    assert_eq!(e[0]["text"], "Hallo, Welt.");
    assert_eq!(e[0]["raw"], "Hallo Komma Welt.");
    assert_eq!(e[0]["app"], "");
    assert_eq!(e[1]["text"], "Zwei.");
    assert!(e[0]["ts"].as_str().unwrap().ends_with('Z'));
    assert_eq!(h.req(r#"{"cmd":"history","limit":1}"#)["entries"].as_array().unwrap().len(), 1);

    assert_eq!(h.req(r#"{"cmd":"history_clear"}"#), json!({"ok": true}));
    assert!(!h.history_path().exists());
    assert_eq!(h.req(r#"{"cmd":"history"}"#), json!({"ok": true, "entries": []}));

    // wieder aus: Datei bleibt unangetastet, Liste leer
    dictate(&h, &mut s, Some("kitty"), "Neu.");
    assert_eq!(h.req(r#"{"cmd":"history"}"#)["entries"][0]["app"], "kitty");
    h.req(r#"{"cmd":"set_config","config":{"features":{"history":false}}}"#);
    dictate(&h, &mut s, None, "Nicht gespeichert.");
    assert_eq!(h.req(r#"{"cmd":"history"}"#), json!({"ok": true, "entries": []}));
    let content = std::fs::read_to_string(h.history_path()).unwrap();
    assert_eq!(content.lines().count(), 1);
    assert!(!content.contains("Nicht gespeichert"));
}

#[test]
fn repeated_short_dictations_release_capture_and_reuse_one_session() {
    let mut cfg = quick_cfg();
    cfg.features.history = true;
    cfg.history.max_entries = 4;
    let (mut h, mut s) = ready(cfg);
    for _ in 0..128 {
        let (text, keys, _) = dictate(&h, &mut s, None, "Öl 🇦🇹");
        assert_eq!(text, "Öl 🇦🇹 ");
        assert!(keys.is_empty());
        assert_eq!(h.ctl.live_recordings.load(Ordering::SeqCst), 0);
    }
    assert_eq!(h.ctl.loads.load(Ordering::SeqCst), 1);
    assert_eq!(h.ctl.peak_sessions.load(Ordering::SeqCst), 1);
    assert_eq!(h.req(r#"{"cmd":"history"}"#)["entries"].as_array().unwrap().len(), 4);
    h.cmd("shutdown");
    h.join().unwrap();
    assert_eq!(h.ctl.live_sessions.load(Ordering::SeqCst), 0);
}

#[test]
fn history_defaults_are_off_and_seven_days() {
    let c = Config::default();
    assert!(!c.features.history, "the history is off by default");
    assert_eq!(c.history.retention_days, 7);
    assert_eq!(c.history.max_entries, 200);
    // eine Datei ohne den Schlüssel ergibt ebenfalls 7 Tage
    let c = Config::from_toml("[history]\nmax_entries = 50\n").unwrap();
    assert_eq!(c.history.retention_days, 7);
    // Bereich: 0 bis 3650
    for (days, ok) in [(0, true), (3650, true), (3651, false)] {
        let mut c = Config::default();
        c.history.retention_days = days;
        assert_eq!(c.validate().is_ok(), ok, "{days}");
    }
    let mut c = Config::default();
    c.history.retention_days = 4000;
    assert_eq!(c.validate().unwrap_err().field, "history.retention_days");
}

#[test]
fn history_off_never_creates_a_file_or_a_directory() {
    let (h, mut s) = ready(quick_cfg());
    dictate(&h, &mut s, Some("kitty"), "Geheim eins.");
    dictate(&h, &mut s, None, "Geheim zwei.");
    assert_eq!(h.req(r#"{"cmd":"history","query":"geheim"}"#), json!({"ok": true, "entries": []}));
    assert_eq!(h.req(r#"{"cmd":"history_delete","id":"0000000000000000"}"#), json!({"ok": true, "deleted": false}));
    assert_eq!(h.req(r#"{"cmd":"history_clear"}"#), json!({"ok": true}));
    let dir = h.history_path().parent().unwrap().to_path_buf();
    assert!(!h.history_path().exists());
    let names: Vec<_> = std::fs::read_dir(&dir).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
    assert!(names.iter().all(|n| n.to_string_lossy() != "history.jsonl" && !n.to_string_lossy().contains("history")), "{names:?}");
}

#[test]
fn history_search_delete_and_retention_through_the_daemon() {
    use std::time::{SystemTime, UNIX_EPOCH};
    let stamp = |age_days: u64| dictate::pipeline::history::timestamp(SystemTime::now() - std::time::Duration::from_secs(age_days * 86_400 + 60));
    let line = |ts: String, raw: &str, text: &str| json!({"ts": ts, "app": "x", "raw": raw, "text": text}).to_string();
    let ctl = std::sync::Arc::new(Ctl::default());
    // vorhandene Datei: ein Eintrag von vor 10 Tagen, einer von vor 3 Tagen
    *ctl.state_files.lock().unwrap() =
        vec![("history.jsonl".into(), format!("{}\n{}\n", line(stamp(10), "alt roh", "Alt ist abgelaufen"), line(stamp(3), "neu roh", "Neu bleibt")))];
    let mut cfg = quick_cfg();
    cfg.features.history = true;
    let h = Harness::start_with(cfg, ctl);
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    // schon beim Start ist der abgelaufene Eintrag von der Platte
    let file = std::fs::read_to_string(h.history_path()).unwrap();
    assert!(file.contains("Neu bleibt") && !file.contains("Alt ist abgelaufen"), "{file}");
    assert_eq!(std::fs::metadata(h.history_path()).unwrap().permissions().mode() & 0o777, 0o600);

    dictate(&h, &mut s, Some("kitty"), "Hallo Anna Punkt");
    dictate(&h, &mut s, None, "Das Wetter ist schön");
    let all = h.req(r#"{"cmd":"history"}"#);
    assert_eq!(all["entries"].as_array().unwrap().len(), 3, "{all}");
    // Suche: Groß/klein egal, Treffer im Rohtext und im Text, neueste zuerst
    let hit = h.req(r#"{"cmd":"history","query":"ANNA"}"#);
    let e = hit["entries"].as_array().unwrap();
    assert_eq!(e.len(), 1, "{hit}");
    assert_eq!(e[0]["raw"], "Hallo Anna Punkt");
    assert_eq!(h.req(r#"{"cmd":"history","query":"neu roh"}"#)["entries"].as_array().unwrap().len(), 1, "raw");
    assert_eq!(h.req(r#"{"cmd":"history","query":"wetter","limit":1}"#)["entries"].as_array().unwrap().len(), 1);
    assert!(h.req(r#"{"cmd":"history","query":"zzzz"}"#)["entries"].as_array().unwrap().is_empty());
    assert_eq!(h.req(r#"{"cmd":"history","query":""}"#), all, "an empty query is the plain list");

    // einen Eintrag löschen
    let id = hit["entries"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(h.req(&json!({"cmd": "history_delete", "id": id}).to_string()), json!({"ok": true, "deleted": true}));
    assert_eq!(h.req(&json!({"cmd": "history_delete", "id": id}).to_string()), json!({"ok": true, "deleted": false}));
    assert_eq!(h.req(r#"{"cmd":"history"}"#)["entries"].as_array().unwrap().len(), 2);
    assert!(!std::fs::read_to_string(h.history_path()).unwrap().contains("Hallo Anna"));

    // Aufbewahrung kürzer stellen: 1 Tag lässt den Eintrag von vor 3 Tagen sofort von der Platte gehen
    let r = h.req(r#"{"cmd":"set_config","config":{"history":{"retention_days":1}}}"#);
    assert_eq!(r["ok"], true, "{r}");
    let file = std::fs::read_to_string(h.history_path()).unwrap();
    assert!(!file.contains("Neu bleibt") && file.contains("Wetter"), "{file}");
    assert_eq!(h.req(r#"{"cmd":"set_config","config":{"history":{"retention_days":4000}}}"#)["ok"], false);

    // Verlauf aus: vorhandene Einträge werden weiter nach der Aufbewahrung gekürzt, aber nichts wird mehr gelesen/geschrieben
    h.req(r#"{"cmd":"set_config","config":{"features":{"history":false}}}"#);
    dictate(&h, &mut s, None, "Nicht gespeichert");
    assert!(!std::fs::read_to_string(h.history_path()).unwrap().contains("Nicht gespeichert"));
    let _ = UNIX_EPOCH;
    // Ungültige Anfragen
    assert_eq!(h.req(r#"{"cmd":"history_delete"}"#)["ok"], false);
}

#[test]
fn commands_table_command() {
    let (h, _s) = ready(quick_cfg());
    let r = h.req(r#"{"cmd":"commands"}"#);
    assert_eq!(r["ok"], true);
    let c = r["commands"].as_array().unwrap();
    assert_eq!(c[0], json!({"de": "neue Zeile", "en": "new line", "effect": "Line break"}));
    assert!(c.iter().any(|e| e["en"] == "undo that"));
}

#[test]
fn undo_only_works_in_the_same_app_and_without_history_it_reports() {
    let (h, mut s) = ready(quick_cfg());
    // ohne vorheriges Diktat: nichts getippt, kurzer Fehler
    *h.ctl.finish_text.lock().unwrap() = Some("undo that".into());
    h.req(r#"{"cmd":"start"}"#);
    h.cmd("stop");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    s.until_state(State::Idle);
    assert!(ev.iter().any(|e| matches!(e, Event::Error { msg, .. } if msg == "Nothing to undo")), "{ev:?}");
    match ev.last().unwrap() {
        Event::Final { text, keys, .. } => assert!(text.is_empty() && keys.is_empty()),
        e => panic!("{e:?}"),
    }
    // Diktat in kitty, „rückgängig“ in firefox: wird als Wort getippt, nichts gelöscht
    dictate(&h, &mut s, Some("kitty"), "Hallo.");
    let (text, keys, _) = dictate(&h, &mut s, Some("firefox"), "rückgängig");
    assert_eq!((text.as_str(), keys.len()), ("rückgängig ", 0));
    // das Wort ist jetzt das letzte Diktat (firefox): dort wirkt „rückgängig“ wieder, auf genau dieses Wort
    let (text, keys, _) = dictate(&h, &mut s, Some("firefox"), "rückgängig");
    assert_eq!((text.as_str(), keys.len()), ("", "rückgängig ".chars().count()));
}

#[test]
fn undo_is_limited_to_2000_keys() {
    let (h, mut s) = ready(quick_cfg());
    dictate(&h, &mut s, None, &"a".repeat(2500));
    let (_, keys, _) = dictate(&h, &mut s, None, "rückgängig");
    assert_eq!(keys.len(), 2000);
}

/// Diktat in die Eingabezeile der Befehlspalette (`target: palette`, PLAN-palette.md Aufgaben 8/9): das final geht
/// wie immer an die Abonnenten, wird aber nicht in den Verlauf geschrieben und gilt nicht als getippt (ein folgendes
/// „rückgängig“ im Fenster löscht nichts). Ein Diktat ins Fenster danach landet wieder im Verlauf.
#[test]
fn palette_dictation_is_not_kept_in_the_history() {
    let (h, mut s) = ready(quick_cfg());
    assert_eq!(h.req(r#"{"cmd":"set_config","config":{"features":{"history":true}}}"#)["ok"], true);
    let palette = |s: &mut Sub, line: &str, raw: &str| {
        *h.ctl.finish_text.lock().unwrap() = Some(raw.to_string());
        assert_eq!(h.req(line)["ok"], true);
        h.cmd("stop");
        let ev = s.until(|e| matches!(e, Event::Final { .. }));
        s.until_state(State::Idle);
        match ev.last().unwrap().clone() {
            Event::Final { text, cancelled: false, .. } => text,
            e => panic!("unexpected {e:?}"),
        }
    };
    assert_eq!(palette(&mut s, r#"{"cmd":"start","app":"kitty","target":"palette"}"#, "Firefox öffnen."), "Firefox öffnen. ");
    assert_eq!(palette(&mut s, r#"{"cmd":"toggle","target":"palette"}"#, "Lauter."), "Lauter. ");
    assert!(!h.history_path().exists(), "palette input is never stored");
    assert_eq!(h.req(r#"{"cmd":"history"}"#), json!({"ok": true, "entries": []}));
    // nichts getippt: „rückgängig“ hat nichts zu löschen
    let (text, keys, _) = dictate(&h, &mut s, Some("kitty"), "rückgängig");
    assert_eq!((text.as_str(), keys.len()), ("", 0));
    // Diktat ins Fenster: wie bisher im Verlauf
    dictate(&h, &mut s, Some("kitty"), "Ins Fenster.");
    let e = h.req(r#"{"cmd":"history"}"#)["entries"].as_array().unwrap().clone();
    assert_eq!(e.len(), 1);
    assert_eq!(e[0]["text"], "Ins Fenster.");
}
