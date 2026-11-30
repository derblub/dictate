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

//! Verlauf, Suche und Löschen schreiben nie Diktattexte oder Suchbegriffe ins Log, auch nicht mit `DICTATE_DEBUG` und auf
//! Stufe TRACE (F3, `PLAN-features.md`). Eigenes Test-Binary, weil der Test das Log des Prozesses mitschneidet (Vorlage:
//! `daemon_voice_log.rs`). Die Einträge liegen schon in der Datei (`state_files`), statt diktiert zu werden: ein
//! Fensterdiktat darf mit `DICTATE_DEBUG` ins Log, das Lesen, Suchen, Löschen und Kürzen nicht. Gegenprobe: das Log ist
//! nicht leer und trägt die Meldung zum Start.

mod daemon_common;

use daemon_common::*;
use serde_json::json;
use std::io::Write;
use std::sync::{Mutex, OnceLock};

static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());

struct LogWriter;

impl Write for LogWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        LOG.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn capture_logs() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let sub = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_ansi(false).with_writer(|| LogWriter).finish();
        tracing::subscriber::set_global_default(sub).expect("kein anderer Subscriber in diesem Test-Binary");
    });
}

fn log() -> String {
    String::from_utf8_lossy(&LOG.lock().unwrap()).to_string()
}

#[test]
fn history_text_and_search_terms_never_reach_the_log_even_with_debug() {
    // nur dieser Test läuft in diesem Binary; vor dem Start des Daemons gesetzt
    std::env::set_var("DICTATE_DEBUG", "1");
    capture_logs();
    let line = |age_secs: u64, tag: &str| {
        let ts = dictate::pipeline::history::timestamp(std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs));
        json!({"ts": ts, "app": format!("{tag}appmarker"), "raw": format!("{tag}rawmarker eins"), "text": format!("{tag}textmarker eins")}).to_string()
    };
    let ctl = std::sync::Arc::new(Ctl::default());
    // ein abgelaufener Eintrag (schon der Start nimmt ihn von der Platte) und zwei frische
    let file = format!("{}\n{}\n{}\n", line(30 * 86_400, "expired"), line(3600, "kept"), line(60, "newer"));
    *ctl.state_files.lock().unwrap() = vec![("history.jsonl".into(), file)];
    let mut cfg = quick_cfg();
    cfg.features.history = true;
    let h = Harness::start_with(cfg, ctl);
    h.wait_state("idle");
    assert!(!std::fs::read_to_string(h.history_path()).unwrap().contains("expiredtextmarker"), "pruned at start");

    let found = h.req(r#"{"cmd":"history","query":"searchmarker keptrawmarker"}"#);
    assert!(found["entries"].as_array().unwrap().is_empty(), "{found}");
    let found = h.req(r#"{"cmd":"history","query":"KEPTTEXTMARKER"}"#);
    let entries = found["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{found}");
    let all = h.req(r#"{"cmd":"history"}"#);
    assert_eq!(all["entries"].as_array().unwrap().len(), 2, "{all}");
    let id = entries[0]["id"].as_str().unwrap().to_string();
    assert_eq!(h.req(&json!({"cmd": "history_delete", "id": id}).to_string())["deleted"], true);
    // eine Anfrage mit falschem Typ: die Fehlermeldung nennt den Suchbegriff nicht
    let bad = h.req(r#"{"cmd":"history","query":["badsearchmarker"]}"#);
    assert!(!bad.to_string().contains("badsearchmarker"), "{bad}");
    // eine Einstellungsänderung kürzt die Datei erneut; danach alles löschen
    assert_eq!(h.req(r#"{"cmd":"set_config","config":{"history":{"retention_days":2}}}"#)["ok"], true);
    assert_eq!(h.req(r#"{"cmd":"history_clear"}"#)["ok"], true);

    let log = log();
    assert!(log.contains("daemon ready"), "the capture is empty: {log}");
    for marker in ["expired", "kepttextmarker", "keptrawmarker", "newertextmarker", "newerrawmarker", "searchmarker", "badsearchmarker", "appmarker"] {
        assert!(!log.contains(marker), "{marker} is in the log:\n{log}");
    }
}
