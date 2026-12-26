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

//! Verlauf: eine JSON-Zeile je Diktat (`ts`, `app`, `raw`, `text`) in `$XDG_STATE_HOME/dictate/history.jsonl`
//! (Standard `~/.local/state/dictate/history.jsonl`), Datei 0600, Verzeichnis 0700.
//!
//! Geschrieben wird nur, wenn `features.history` an ist; das prüft der Aufrufer. Ist der Verlauf aus, legt dieses Modul
//! nie etwas an (nur Löschen und Kürzen einer vorhandenen Datei gibt es auch dann).
//!
//! Aufbewahrung ([`Policy`]): höchstens `max_entries` Einträge und, wenn `retention_days > 0`, nur Einträge, die jünger
//! sind. Gekürzt wird beim Start, beim Anhängen, bei jedem Lesen, bei Änderung der Einstellung und in einem Zeitgeber
//! des Daemons; jedes Umschreiben läuft atomar über eine temporäre Datei (0600) und `rename`, bleibt nach einem Abbruch
//! also die alte Datei. Bleibt kein Eintrag übrig, wird die Datei entfernt. Die Uhr wird übergeben (Tests).
//!
//! Die Suche ist eine Teilzeichenkette ohne Beachtung der Groß-/Kleinschreibung über `raw` und `text`. Weder
//! Suchbegriff noch Einträge verlassen dieses Modul in ein Log.

use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Standardpfad nach XDG.
pub fn default_path() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("dictate/history.jsonl")
}

/// Wie lange und wie viele Einträge bleiben (aus `history.max_entries` und `history.retention_days`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub max_entries: usize,
    /// 0 = keine zeitliche Grenze, nur `max_entries`
    pub retention_days: u32,
}

impl Policy {
    /// Frühester Zeitpunkt (Sekunden seit 1970), der noch gilt; `None` ohne zeitliche Grenze.
    fn cutoff(&self, now: SystemTime) -> Option<i64> {
        (self.retention_days > 0).then(|| epoch_secs(now) - i64::from(self.retention_days) * 86_400)
    }
}

fn epoch_secs(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

/// Zeitstempel in UTC, RFC 3339 mit Sekunden (`2026-10-22T18:04:05Z`).
pub fn timestamp(t: SystemTime) -> String {
    let secs = epoch_secs(t);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Tage seit 1970-01-01 → Datum (Howard Hinnant, civil_from_days)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Gegenstück zu [`timestamp`]: `YYYY-MM-DDTHH:MM:SS` mit `Z` oder Versatz `±HH:MM`; `None` bei allem anderen.
pub fn parse_timestamp(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |a: usize, z: usize| -> Option<i64> { s.get(a..z)?.bytes().all(|c| c.is_ascii_digit()).then(|| s[a..z].parse().ok())? };
    let (y, m, d, hh, mm, ss) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    // Zeitzone: nach den Sekunden ein optionaler Bruchteil, dann `Z` oder ±HH:MM
    let mut rest = &s[19..];
    if let Some(r) = rest.strip_prefix('.') {
        rest = r.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let offset = match rest {
        "Z" => 0,
        o if o.len() == 6 && (o.starts_with('+') || o.starts_with('-')) && o.as_bytes()[3] == b':' => {
            let (oh, om) = (num_of(&o[1..3])?, num_of(&o[4..6])?);
            let v = oh * 3600 + om * 60;
            if o.starts_with('-') {
                -v
            } else {
                v
            }
        }
        _ => return None,
    };
    // Datum → Tage seit 1970 (Howard Hinnant, days_from_civil)
    let y2 = y - i64::from(m <= 2);
    let era = y2.div_euclid(400);
    let yoe = y2.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss - offset)
}

fn num_of(s: &str) -> Option<i64> {
    s.bytes().all(|c| c.is_ascii_digit()).then(|| s.parse().ok())?
}

/// Kennung eines Eintrags: FNV-1a über die Zeile, 16 Hexziffern. Steht nicht in der Datei, sondern ergibt sich beim Lesen
/// (ältere Dateien brauchen keine Umstellung). Zwei Zeilen mit demselben Inhalt teilen sich die Kennung.
fn line_id(line: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in line.trim().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Zeile → (Zeitpunkt, Wert); `None` bei kaputten Zeilen (werden beim Umschreiben verworfen).
fn parse_line(line: &str) -> Option<(Option<i64>, Value)> {
    let v: Value = serde_json::from_str(line).ok().filter(Value::is_object)?;
    let ts = v.get("ts").and_then(Value::as_str).and_then(parse_timestamp);
    Some((ts, v))
}

#[derive(Default)]
struct State {
    /// Anzahl gültiger Einträge und Zeitpunkt des ältesten; `None` = noch nicht gelesen
    known: Option<(usize, Option<i64>)>,
}

pub struct History {
    path: PathBuf,
    /// Merkt Zahl und ältesten Zeitpunkt, damit ein Anhängen ohne Kürzen die Datei nicht lesen muss.
    state: Mutex<State>,
}

impl History {
    pub fn new(path: PathBuf) -> History {
        History { path, state: Mutex::new(State::default()) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn tmp_path(&self) -> PathBuf {
        self.path.with_extension("jsonl.tmp")
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Hängt einen Eintrag an und kürzt danach nach `policy`.
    pub fn append(&self, app: Option<&str>, raw: &str, text: &str, policy: Policy, now: SystemTime) -> Result<()> {
        let line = json!({"ts": timestamp(now), "app": app.unwrap_or(""), "raw": raw, "text": text}).to_string();
        if let Some(dir) = self.path.parent() {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let known = self.state().known;
        // Beim ersten Mal die vorhandenen Einträge zählen (vor dem Anhängen)
        let (count, oldest) = match known {
            Some(k) => k,
            None => self.scan(),
        };
        // `O_NOFOLLOW`: a symlink in place of the file is an error, never a write to its target (review of block 10b-1, F1: the
        // folder is shared with other units and this daemon is not sandboxed)
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&self.path)
            .with_context(|| format!("opening {}", self.path.display()))?;
        // eine schon vorhandene Datei mit weiteren Rechten wird enger gestellt (am geöffneten Handle, nie am Pfad)
        f.set_permissions(std::fs::Permissions::from_mode(0o600)).with_context(|| format!("setting permissions of {}", self.path.display()))?;
        writeln!(f, "{line}")?;
        drop(f);
        let new = (count + 1, oldest.or(Some(epoch_secs(now))));
        self.state().known = Some(new);
        self.prune(policy, now)
    }

    /// Zahl und ältester Zeitpunkt der gültigen Einträge in der Datei (fehlt sie: 0).
    fn scan(&self) -> (usize, Option<i64>) {
        let Ok(s) = std::fs::read_to_string(&self.path) else {
            return (0, None);
        };
        let mut oldest: Option<i64> = None;
        let mut n = 0;
        for (ts, _) in s.lines().filter_map(parse_line) {
            n += 1;
            // ein Eintrag ohne lesbare Zeit gilt als der älteste
            let t = ts.unwrap_or(i64::MIN);
            oldest = Some(oldest.map_or(t, |o| o.min(t)));
        }
        (n, oldest)
    }

    /// Entfernt abgelaufene Einträge und kürzt auf `max_entries`; schreibt nur, wenn sich etwas ändert. Eine
    /// liegengebliebene temporäre Datei eines abgebrochenen Umschreibens wird mit entfernt. Legt nie eine Datei an.
    pub fn prune(&self, policy: Policy, now: SystemTime) -> Result<()> {
        // ein Abbruch vor `rename` hinterließ vielleicht eine Kopie des Textes: sie geht in jedem Fall weg
        match std::fs::remove_file(self.tmp_path()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => tracing::warn!("cannot remove the temporary history file: {e}"),
            _ => {}
        }
        let max = policy.max_entries.max(1);
        let cutoff = policy.cutoff(now);
        let known = self.state().known;
        let (count, oldest) = match known {
            Some(k) => k,
            None => {
                let k = self.scan();
                self.state().known = Some(k);
                k
            }
        };
        let expired = cutoff.is_some_and(|c| oldest.is_some_and(|o| o < c));
        if count <= max && !expired {
            return Ok(());
        }
        let s = std::fs::read_to_string(&self.path).with_context(|| format!("reading {}", self.path.display()))?;
        let mut keep: Vec<&str> = s
            .lines()
            .filter_map(|l| {
                let (ts, _) = parse_line(l)?;
                // Einträge ohne lesbare Zeit zählen bei gesetzter Aufbewahrung als abgelaufen
                match cutoff {
                    Some(c) if ts.is_none_or(|t| t < c) => None,
                    _ => Some(l),
                }
            })
            .collect();
        if keep.len() > max {
            keep.drain(..keep.len() - max);
        }
        self.replace(&keep, false)
    }

    /// Schreibt `lines` atomar als neue Datei (0600); ohne Zeilen wird die Datei entfernt. `abort_before_rename` ist
    /// der Prüfhaken der Tests für einen Abbruch mitten im Umschreiben.
    fn replace(&self, lines: &[&str], abort_before_rename: bool) -> Result<()> {
        // a regular file in place of the link would hide that the texts behind it are still there, also from `clear`
        self.refuse_link()?;
        if lines.is_empty() {
            return self.remove();
        }
        let tmp = self.tmp_path();
        let result = (|| -> Result<()> {
            // A leftover of a crash goes first (`remove_file` does not follow a symlink), then the file is created new, so a
            // planted file or symlink is never written through (review of block 10b-1, F1); the mode is 0600 from the start.
            match std::fs::remove_file(&tmp) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
            let mut f = std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&tmp)?;
            for l in lines {
                writeln!(f, "{l}")?;
            }
            f.sync_all()?;
            anyhow::ensure!(!abort_before_rename, "aborted before rename");
            // once more: the rewrite took a while, and `rename` would put the new file in place of a link
            self.refuse_link()?;
            std::fs::rename(&tmp, &self.path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
            // Zähler neu lesen: die Datei ist unverändert, aber der Stand im Speicher ist nicht mehr sicher
            self.state().known = None;
            return result.with_context(|| format!("rewriting {}", self.path.display()));
        }
        let oldest = lines.iter().filter_map(|l| parse_line(l)).map(|(ts, _)| ts.unwrap_or(i64::MIN)).min();
        self.state().known = Some((lines.len(), oldest));
        Ok(())
    }

    /// Einträge, neueste zuerst, höchstens `limit`; mit nicht leerer `query` nur Treffer in `raw` oder `text`. Kürzt vorher
    /// nach `policy` (der Verlauf kann also beim Lesen kürzer werden). Jeder Eintrag trägt eine `id` für
    /// [`History::delete`]. Fehlt die Datei, ist die Liste leer; kaputte Zeilen werden übersprungen. A file that is there and cannot
    /// be read is an error, never an empty list.
    pub fn entries(&self, query: &str, limit: usize, policy: Policy, now: SystemTime) -> Result<Vec<Value>> {
        if let Err(e) = self.prune(policy, now) {
            tracing::warn!("cannot trim the history: {e:#}");
        }
        let Some(s) = self.read()? else { return Ok(Vec::new()) };
        let q = query.trim().to_lowercase();
        let cutoff = policy.cutoff(now);
        let found = s
            .lines()
            .rev()
            .filter_map(|l| {
                let (ts, mut v) = parse_line(l)?;
                // auch ein Eintrag, der zwischen Kürzen und Lesen ablief (oder sich nicht kürzen ließ), wird nie gezeigt
                if cutoff.is_some_and(|c| ts.is_none_or(|t| t < c)) {
                    return None;
                }
                if !q.is_empty() && !["raw", "text"].iter().any(|k| v.get(*k).and_then(Value::as_str).is_some_and(|t| t.to_lowercase().contains(&q))) {
                    return None;
                }
                v["id"] = json!(line_id(l));
                Some(v)
            })
            .take(limit)
            .collect();
        Ok(found)
    }

    /// The text of the file, `None` if there is none.
    fn read(&self) -> Result<Option<String>> {
        match std::fs::read_to_string(&self.path) {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => {
                // what was counted without reading the file is not its state
                self.state().known = None;
                Err(e).with_context(|| format!("reading {}", self.path.display()))
            }
        }
    }

    /// Löscht den Eintrag mit dieser `id` (alle Zeilen mit gleichem Inhalt); `false`, wenn es ihn nicht gibt.
    pub fn delete(&self, id: &str) -> Result<bool> {
        let Some(s) = self.read()? else { return Ok(false) };
        let keep: Vec<&str> = s.lines().filter(|l| parse_line(l).is_some() && line_id(l) != id).collect();
        let before = s.lines().filter(|l| parse_line(l).is_some()).count();
        if keep.len() == before {
            return Ok(false);
        }
        self.replace(&keep, false)?;
        Ok(true)
    }

    /// Deletes everything on request of the user. `Ok` only if nothing is left on the disk: neither the file nor a temporary one, and no
    /// file behind a symlink, which is not followed.
    pub fn clear(&self) -> Result<()> {
        self.refuse_link()?;
        self.remove()?;
        for p in [&self.path, &self.tmp_path()] {
            match std::fs::symlink_metadata(p) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("checking that {} is gone", p.display())),
                Ok(_) => anyhow::bail!("{} is still there", p.display()),
            }
        }
        Ok(())
    }

    /// An error if a symlink stands in place of the file. Nothing is deleted then, neither the link nor what is behind it.
    fn refuse_link(&self) -> Result<()> {
        if std::fs::symlink_metadata(&self.path).is_ok_and(|m| m.file_type().is_symlink()) {
            anyhow::bail!("{} is a symbolic link, nothing was deleted. Delete the file behind it and the link yourself", self.path.display());
        }
        Ok(())
    }

    /// Löscht die Datei samt einer liegengebliebenen temporären (fehlt sie, ist das kein Fehler).
    fn remove(&self) -> Result<()> {
        self.state().known = None;
        // both are tried, also after an error
        let gone = |p: &Path| match std::fs::remove_file(p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).with_context(|| format!("removing {}", p.display())),
            _ => Ok(()),
        };
        let tmp = gone(&self.tmp_path());
        // once more, directly before the file goes: a link in its place stays
        let file = self.refuse_link().and_then(|()| gone(&self.path));
        tmp.and(file)
    }

    /// Zeitgeber des Daemons: wie lange es höchstens dauert, bis ein abgelaufener Eintrag von der Platte verschwindet.
    pub const SWEEP_EVERY: Duration = Duration::from_secs(3600);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::os::unix::fs::MetadataExt;

    const DAY: u64 = 86_400;

    /// Not created: the history creates it.
    fn temp() -> TestDir {
        TestDir::at(std::env::temp_dir().join(format!("dictate-hist-{}-{:?}", std::process::id(), std::thread::current().id())))
    }

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    /// Ein Zeitpunkt, an dem die Tests „heute“ sind
    const T0: u64 = 1_800_000_000;

    fn pol(max: usize, days: u32) -> Policy {
        Policy { max_entries: max, retention_days: days }
    }

    fn texts(h: &History, q: &str, limit: usize, p: Policy, now: SystemTime) -> Vec<String> {
        h.entries(q, limit, p, now).unwrap().iter().map(|e| e["text"].as_str().unwrap().to_string()).collect()
    }

    #[test]
    fn append_list_truncate_clear() {
        let d = temp();
        let h = History::new(d.join("state/dictate/history.jsonl"));
        let now = at(T0);
        assert!(h.entries("", 10, pol(3, 0), now).unwrap().is_empty());
        assert!(!h.path().exists(), "reading creates nothing");
        for i in 0..5 {
            h.append(Some("kitty"), &format!("raw {i}"), &format!("text {i}"), pol(3, 0), now).unwrap();
        }
        let e = h.entries("", 10, pol(3, 0), now).unwrap();
        assert_eq!(e.len(), 3);
        assert_eq!(e[0]["text"], "text 4");
        assert_eq!(e[2]["raw"], "raw 2");
        assert_eq!(e[0]["app"], "kitty");
        assert_eq!(h.entries("", 1, pol(3, 0), now).unwrap().len(), 1);
        let mode = std::fs::metadata(h.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dmode = std::fs::metadata(h.path().parent().unwrap()).unwrap().permissions().mode() & 0o777;
        assert_eq!(dmode, 0o700);
        h.clear().unwrap();
        assert!(!h.path().exists());
        h.clear().unwrap();
    }

    #[test]
    fn truncates_only_when_over_the_limit() {
        let d = temp();
        let h = History::new(d.join("h/history.jsonl"));
        let now = at(T0);
        for i in 0..3 {
            h.append(None, "r", &format!("t{i}"), pol(3, 7), now).unwrap();
        }
        assert_eq!(std::fs::read_to_string(h.path()).unwrap().lines().count(), 3);
        // solange nichts über dem Limit liegt und nichts abläuft, wird die Datei nicht neu geschrieben
        let ino = std::fs::metadata(h.path()).unwrap().ino();
        h.append(None, "r", "t3", pol(5, 7), now).unwrap();
        assert_eq!(std::fs::metadata(h.path()).unwrap().ino(), ino, "append without truncation keeps the same file");
        assert_eq!(h.entries("", 100, pol(5, 7), now).unwrap().len(), 4);
        h.append(None, "r", "t4", pol(5, 7), now).unwrap();
        h.append(None, "r", "t5", pol(5, 7), now).unwrap();
        let e = h.entries("", 100, pol(5, 7), now).unwrap();
        assert_eq!((e.len(), e[0]["text"].as_str()), (5, Some("t5")));
        let ino = std::fs::metadata(h.path()).unwrap().ino();
        h.append(None, "r", "t6", pol(6, 7), now).unwrap();
        assert_eq!(std::fs::metadata(h.path()).unwrap().ino(), ino);
        h.clear().unwrap();
        h.append(None, "r", "n0", pol(2, 7), now).unwrap();
        assert_eq!(h.entries("", 100, pol(2, 7), now).unwrap().len(), 1);
        // eine bestehende Datei wird beim ersten Anhängen mitgezählt
        let h2 = History::new(h.path().to_path_buf());
        h2.append(None, "r", "n1", pol(2, 7), now).unwrap();
        h2.append(None, "r", "n2", pol(2, 7), now).unwrap();
        assert_eq!(texts(&h2, "", 100, pol(2, 7), now), ["n2", "n1"]);
    }

    #[test]
    fn opening_tightens_the_mode_to_0600() {
        let d = temp();
        let h = History::new(d.join("h/history.jsonl"));
        std::fs::create_dir_all(h.path().parent().unwrap()).unwrap();
        std::fs::write(h.path(), "").unwrap();
        std::fs::set_permissions(h.path(), std::fs::Permissions::from_mode(0o644)).unwrap();
        h.append(None, "r", "t", pol(5, 7), at(T0)).unwrap();
        assert_eq!(std::fs::metadata(h.path()).unwrap().permissions().mode() & 0o777, 0o600);
    }

    /// A symlink in place of the history file is refused and its target stays as it was (content and mode): the folder is
    /// shared with other units, and this daemon writes there without a sandbox (review of block 10b-1, F1).
    #[test]
    fn a_symlink_in_place_of_the_history_file_is_not_followed() {
        let d = temp();
        let h = History::new(d.join("h/history.jsonl"));
        std::fs::create_dir_all(h.path().parent().unwrap()).unwrap();
        let victim = d.join("victim.txt");
        std::fs::write(&victim, "precious\n").unwrap();
        std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::os::unix::fs::symlink(&victim, h.path()).unwrap();
        let e = h.append(None, "raw", "dictated text", pol(5, 7), at(T0)).unwrap_err();
        assert!(format!("{e:#}").contains("opening"), "{e:#}");
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious\n");
        assert_eq!(std::fs::metadata(&victim).unwrap().permissions().mode() & 0o777, 0o644);
        assert!(std::fs::symlink_metadata(h.path()).unwrap().file_type().is_symlink());
    }

    /// A symlink in place of the temporary file of a rewrite is removed, not written through; the victim stays as it was.
    #[test]
    fn a_symlink_in_place_of_the_temp_file_is_not_followed() {
        let d = temp();
        let h = History::new(d.join("h/history.jsonl"));
        seeded(&h, &[30, 0]);
        let victim = d.join("victim.txt");
        std::fs::write(&victim, "precious\n").unwrap();
        std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o644)).unwrap();
        let tmp = h.path().with_extension("jsonl.tmp");
        std::os::unix::fs::symlink(&victim, &tmp).unwrap();
        // the rewrite itself (as `delete` and a prune with expired entries do it), not only the removal in `prune`
        let line = r#"{"ts":"2026-12-21T06:00:00Z","app":"","raw":"a","text":"b"}"#;
        h.replace(&[line], false).unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious\n");
        assert_eq!(std::fs::metadata(&victim).unwrap().permissions().mode() & 0o777, 0o644);
        assert!(!tmp.exists());
        assert_eq!(std::fs::metadata(h.path()).unwrap().permissions().mode() & 0o777, 0o600);
    }

    /// Schreibt Einträge im Abstand von Tagen vor `T0` (Alter in Tagen, ältester zuerst)
    fn seeded(h: &History, ages_days: &[u64]) {
        for (i, a) in ages_days.iter().enumerate() {
            h.append(Some("app"), &format!("raw {i}"), &format!("text {i}"), pol(1000, 0), at(T0 - a * DAY)).unwrap();
        }
    }

    #[test]
    fn expired_entries_go_on_prune_append_and_read() {
        let d = temp();
        let h = History::new(d.join("h/history.jsonl"));
        seeded(&h, &[20, 9, 6, 1]);
        // Start: ein frischer Prozess kürzt die vorhandene Datei
        let h = History::new(h.path().to_path_buf());
        h.prune(pol(200, 7), at(T0)).unwrap();
        let file = std::fs::read_to_string(h.path()).unwrap();
        assert_eq!(file.lines().count(), 2, "{file}");
        assert_eq!(std::fs::metadata(h.path()).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!h.path().with_extension("jsonl.tmp").exists());

        // knapp innerhalb der Frist bleibt, knapp danach geht (Uhr eingespeist): der Eintrag „6 Tage“ ist 7 Tage alt bei +1 Tag
        assert_eq!(texts(&h, "", 10, pol(200, 7), at(T0 + DAY - 1)), ["text 3", "text 2"]);
        assert_eq!(texts(&h, "", 10, pol(200, 7), at(T0 + DAY + 1)), ["text 3"], "reading drops what expired");
        assert_eq!(std::fs::read_to_string(h.path()).unwrap().lines().count(), 1, "and rewrites the file");

        // Anhängen später kürzt ebenfalls
        h.append(None, "r", "fresh", pol(200, 7), at(T0 + 9 * DAY)).unwrap();
        assert_eq!(texts(&h, "", 10, pol(200, 7), at(T0 + 9 * DAY)), ["fresh"]);

        // alles abgelaufen: die Datei verschwindet ganz
        h.prune(pol(200, 7), at(T0 + 30 * DAY)).unwrap();
        assert!(!h.path().exists());
    }

    #[test]
    fn retention_zero_keeps_by_count_only() {
        let d = temp();
        let h = History::new(d.join("h/history.jsonl"));
        seeded(&h, &[400, 300, 2]);
        assert_eq!(texts(&h, "", 10, pol(200, 0), at(T0)), ["text 2", "text 1", "text 0"]);
        assert_eq!(texts(&h, "", 10, pol(2, 0), at(T0)), ["text 2", "text 1"], "max_entries still applies");
    }

    #[test]
    fn entries_without_a_readable_time_expire_when_retention_is_set() {
        let d = temp();
        let h = History::new(d.join("h/history.jsonl"));
        std::fs::create_dir_all(h.path().parent().unwrap()).unwrap();
        std::fs::write(h.path(), "{\"ts\":\"garbage\",\"app\":\"\",\"raw\":\"a\",\"text\":\"old\"}\nnot json\n").unwrap();
        assert_eq!(texts(&h, "", 10, pol(200, 0), at(T0)), ["old"]);
        assert!(h.entries("", 10, pol(200, 7), at(T0)).unwrap().is_empty());
        assert!(!h.path().exists(), "nothing valid is left, so the file goes");
    }

    #[test]
    fn search_matches_raw_and_text_ignores_case_and_limits() {
        let d = temp();
        let h = History::new(d.join("h/history.jsonl"));
        let now = at(T0);
        h.append(None, "hallo anna", "Hello Anna.", pol(200, 7), now).unwrap();
        h.append(None, "git status", "git status", pol(200, 7), now).unwrap();
        h.append(None, "anna ruft an", "Anna calls.", pol(200, 7), now).unwrap();
        h.append(None, "ÄPFEL", "apples", pol(200, 7), now).unwrap();
        assert_eq!(texts(&h, "ANNA", 10, pol(200, 7), now), ["Anna calls.", "Hello Anna."], "newest first, in raw and in text");
        assert_eq!(texts(&h, "hallo", 10, pol(200, 7), now), ["Hello Anna."], "raw only");
        assert_eq!(texts(&h, "hello", 10, pol(200, 7), now), ["Hello Anna."], "text only");
        assert_eq!(texts(&h, "anna", 1, pol(200, 7), now), ["Anna calls."], "limit");
        assert_eq!(texts(&h, "äpfel", 10, pol(200, 7), now), ["apples"], "non-ASCII case");
        assert_eq!(texts(&h, "  Status  ", 10, pol(200, 7), now), ["git status"], "trimmed");
        assert!(texts(&h, "zzz", 10, pol(200, 7), now).is_empty());
        assert_eq!(h.entries("", 10, pol(200, 7), now).unwrap().len(), 4, "an empty query lists everything");
        assert_eq!(h.entries("   ", 10, pol(200, 7), now).unwrap().len(), 4);
    }

    #[test]
    fn a_crash_before_rename_keeps_the_old_file() {
        let d = temp();
        let h = History::new(d.join("h/history.jsonl"));
        seeded(&h, &[1, 0]);
        let before = std::fs::read(h.path()).unwrap();
        let err = h.replace(&["{\"ts\":\"2026-01-01T00:00:00Z\",\"raw\":\"x\",\"text\":\"x\"}"], true).unwrap_err();
        assert!(format!("{err:#}").contains("aborted"), "{err:#}");
        assert_eq!(std::fs::read(h.path()).unwrap(), before, "the old file is intact");
        assert!(!h.path().with_extension("jsonl.tmp").exists(), "no copy of the text is left behind");
        // der Zähler wurde neu gelesen: danach geht alles normal weiter
        h.append(None, "r", "after", pol(200, 7), at(T0)).unwrap();
        assert_eq!(h.entries("", 10, pol(200, 7), at(T0)).unwrap().len(), 3);
    }

    #[test]
    fn a_stale_temp_file_is_removed_and_the_rewrite_is_0600() {
        let d = temp();
        let h = History::new(d.join("h/history.jsonl"));
        seeded(&h, &[30, 0]);
        let tmp = h.path().with_extension("jsonl.tmp");
        std::fs::write(&tmp, "stale secret").unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).unwrap();
        h.prune(pol(200, 7), at(T0)).unwrap();
        assert!(!tmp.exists());
        assert_eq!(std::fs::metadata(h.path()).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(h.path().parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        // auch wenn nichts zu kürzen ist (und die Datei fehlt), räumt `prune` sie weg
        std::fs::write(&tmp, "stale secret").unwrap();
        h.prune(pol(200, 7), at(T0)).unwrap();
        assert!(!tmp.exists());
        // und `clear` ebenfalls
        std::fs::write(&tmp, "stale secret").unwrap();
        h.clear().unwrap();
        assert!(!tmp.exists() && !h.path().exists());
    }

    /// What cannot be read or deleted is an error: the list of the user must not look empty while the texts are still on the disk.
    #[test]
    fn what_cannot_be_read_or_deleted_is_an_error() {
        let d = temp();
        let h = History::new(d.join("h/history.jsonl"));
        let now = at(T0);
        // a directory in the place of the file fails for every user, also for root
        std::fs::create_dir_all(h.path()).unwrap();
        assert!(h.entries("", 10, pol(200, 7), now).is_err());
        assert!(h.delete("0000000000000000").is_err());
        assert!(h.clear().is_err());
        std::fs::remove_dir(h.path()).unwrap();
        h.append(None, "r", "t", pol(200, 7), now).unwrap();
        assert_eq!(texts(&h, "", 10, pol(200, 7), now), ["t"]);
        // the temporary file holds the same texts
        std::fs::create_dir(h.tmp_path()).unwrap();
        assert!(h.clear().is_err());
        assert!(!h.path().exists(), "the file itself goes nevertheless");
        std::fs::remove_dir(h.tmp_path()).unwrap();
        // behind a link the texts would stay
        let real = d.join("h/real.jsonl");
        std::fs::write(&real, "{}\n").unwrap();
        std::os::unix::fs::symlink(&real, h.path()).unwrap();
        assert!(h.clear().unwrap_err().to_string().contains("symbolic link"));
        assert!(real.exists() && h.path().is_symlink());
    }

    /// A history behind a symlink, with entries of these ages: the history, the file behind the link and what is in it.
    fn linked(d: &TestDir, ages_days: &[u64]) -> (History, PathBuf, String) {
        let h = History::new(d.join("h/history.jsonl"));
        seeded(&h, ages_days);
        let real = d.join("real.jsonl");
        std::fs::rename(h.path(), &real).unwrap();
        std::os::unix::fs::symlink(&real, h.path()).unwrap();
        let before = std::fs::read_to_string(&real).unwrap();
        (History::new(h.path().to_path_buf()), real, before)
    }

    /// Clear never reports success while the texts are still behind the link, also not after an entry was to be deleted.
    #[test]
    fn delete_and_then_clear_leave_a_link_alone() {
        // one entry left over, and none
        for ages in [&[1, 0][..], &[0]] {
            let d = temp();
            let (h, real, before) = linked(&d, ages);
            let id = h.entries("", 10, pol(200, 7), at(T0)).unwrap()[0]["id"].as_str().unwrap().to_string();
            assert!(h.delete(&id).unwrap_err().to_string().contains("symbolic link"));
            assert!(h.clear().unwrap_err().to_string().contains("symbolic link"));
            assert!(h.path().is_symlink());
            assert_eq!(std::fs::read_to_string(&real).unwrap(), before);
        }
    }

    /// The same after trimming, by age (some entries and all of them) and by number.
    #[test]
    fn trimming_and_then_clear_leave_a_link_alone() {
        for (ages, policy) in [(&[30, 0][..], pol(200, 7)), (&[30], pol(200, 7)), (&[1, 0], pol(1, 0))] {
            let d = temp();
            let (h, real, before) = linked(&d, ages);
            assert!(h.prune(policy, at(T0)).unwrap_err().to_string().contains("symbolic link"));
            h.entries("", 10, policy, at(T0)).unwrap();
            assert!(h.clear().unwrap_err().to_string().contains("symbolic link"));
            assert!(h.path().is_symlink());
            assert_eq!(std::fs::read_to_string(&real).unwrap(), before);
        }
    }

    #[test]
    fn delete_removes_one_entry_by_id() {
        let d = temp();
        let h = History::new(d.join("h/history.jsonl"));
        let now = at(T0);
        for t in ["a", "b", "c"] {
            h.append(None, t, t, pol(200, 7), now + Duration::from_secs(1)).unwrap();
        }
        let e = h.entries("", 10, pol(200, 7), now).unwrap();
        let id = e[1]["id"].as_str().unwrap().to_string();
        assert_eq!(e[1]["text"], "b");
        assert_eq!(id.len(), 16);
        assert!(h.delete(&id).unwrap());
        assert_eq!(texts(&h, "", 10, pol(200, 7), now), ["c", "a"]);
        assert!(!h.delete(&id).unwrap(), "already gone");
        assert!(!h.delete("0000000000000000").unwrap());
        assert_eq!(std::fs::metadata(h.path()).unwrap().permissions().mode() & 0o777, 0o600);
        // der letzte Eintrag: die Datei verschwindet
        for e in h.entries("", 10, pol(200, 7), now).unwrap() {
            assert!(h.delete(e["id"].as_str().unwrap()).unwrap());
        }
        assert!(!h.path().exists());
        assert!(!h.delete("x").unwrap(), "no file, no error");
    }

    #[test]
    fn timestamps() {
        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(timestamp(at(1_792_692_245)), "2026-10-22T18:04:05Z");
        assert_eq!(timestamp(at(951_782_400)), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn timestamps_round_trip_and_reject_garbage() {
        for s in [0, 951_782_400, 1_792_692_245, 4_102_444_800, 86_399, 1_800_000_000] {
            assert_eq!(parse_timestamp(&timestamp(at(s))), Some(s as i64), "{s}");
        }
        assert_eq!(parse_timestamp("2026-10-22T09:14:03+02:00"), parse_timestamp("2026-10-22T07:14:03Z"));
        assert_eq!(parse_timestamp("2026-10-22T09:14:03.250-01:30"), parse_timestamp("2026-10-22T10:44:03Z"));
        for bad in ["", "garbage", "2026-13-01T00:00:00Z", "2026-10-22T25:00:00Z", "2026-10-22T09:14:03", "2026-10-22T09:14:03+0200", "2026-10-22X09:14:03Z"] {
            assert_eq!(parse_timestamp(bad), None, "{bad}");
        }
    }
}
