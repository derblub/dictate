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

//! Häufigkeit und Aktualität (Frecency) gewählter Ziele der Palette.
//!
//! **Was gespeichert wird:** je gewähltem Ziel genau eine Zeile `<Absicht>:<Ziel-ID>` (z. B.
//! `launch_app:firefox.desktop`, `open_project:/home/git/blub/dictate`) mit Zähler und der letzten Nutzung als
//! Unix-Zeit. **Nie Eingabetext:** weder was getippt noch was gesprochen wurde, und die Ziel-ID kommt aus den Quellen
//! (App-ID, Projektpfad, `app_id` eines Fensters, Name oder Nummer einer Arbeitsfläche aus dem Kontext), nicht aus der
//! Eingabe. Die Absicht muss aus dem Katalog stammen.
//!
//! **Datei:** `frecency.json` im Zustandsordner der Palette (`StateDirectory=dictate-palette`, sonst
//! `$XDG_STATE_HOME/dictate-palette`, Vorgabe `~/.local/state/dictate-palette`, [`default_path`]), Ordner 0700, Datei 0600,
//! JSON `{"version":1,"entries":{"<Schlüssel>":{"count":N,"last":T}}}`. Geschrieben wird atomar: Temp-Datei im selben Ordner
//! (0600), `fsync`, `rename`; ein Absturz hinterlässt die alte oder die neue Datei, nie eine halbe. Eine kaputte oder
//! unlesbare Datei ergibt eine leere Liste und eine Warnung (ohne Inhalt) im Log; der nächste Schreibvorgang ersetzt sie.
//! [`Frecency::clear`] löscht die Datei und alle Einträge.
//!
//! **Alte Dateien:** Bis zum Block 10b-2 lag die Datei neben `history.jsonl` im Ordner des Daemons (und bis W6 unter dem Namen
//! `palette.json`, dem Namen der Farbdatei von Noctalia). Die Palette sieht diesen Ordner nicht
//! (`InaccessiblePaths=-%S/dictate`) und fasst ihn nie an; der Daemon zieht eine alte Häufigkeit beim Start einmal herüber
//! und leert die alte Datei (`frecency_migration` im Hauptpaket, Bedingungen und Tests dort). Beginnt die Palette vor dem
//! Daemon, beginnt sie mit leerer Häufigkeit; hat der Daemon die Datei inzwischen angelegt, lädt der nächste Schreibvorgang
//! sie zuerst (siehe „Reload before writing“ unten).
//!
//! **Bewertung** ([`Frecency::score`]): `Zähler × Gewicht(Alter der letzten Nutzung)`. Gewicht: jünger als 4 Stunden ×4,
//! jünger als 1 Tag ×2, jünger als 1 Woche ×1, älter ×0,5 (wie `zoxide`, nur milder im Alter). Der Zähler wächst mit
//! jeder Wahl um 1, höchstens bis [`MAX_COUNT`]: eine Gewohnheit sättigt, damit ein Ziel, das vor Monaten hundertmal
//! gewählt wurde (Höchstwert 100 × 0,5 = 50), ein heute dreizehnmal gewähltes (13 × 4 = 52) nicht für immer verdrängt.
//! Mehr als [`FrecencySettings::max_entries`] (Vorgabe 500) Einträge: die mit der ältesten letzten Nutzung fliegen raus
//! (bei Gleichstand der mit dem kleineren Zähler).
//!
//! **Namen aus Awesome** (Vorlage E2 e in `PLAN-wayland.md` 6g): beim Laden werden Einträge von vor W5 auf die Namen
//! unter niri abgebildet ([`RENAMED`], z. B. `view_tag:3` → `view_workspace:3`; liegt beides vor, werden Zähler addiert
//! und die jüngere Zeit genommen), Einträge ohne Gegenstück verworfen ([`RETIRED`] und jede Absicht, die der Katalog
//! nicht mehr kennt). Das Format bleibt Version 1, damit eine ältere Fassung die Datei weiter liest; geschrieben wird
//! die abgebildete Liste beim nächsten [`Frecency::record`].
//!
//! **Reload before writing** (review of 10b-2, open point 3): the palette can start before the daemon has migrated the old
//! counts, so the file may change under a running store (the daemon links the migrated file into place). The store keeps the
//! [`Stamp`] (`dev`, `ino`, `len`, `mtime`) of what it last loaded or wrote; [`Frecency::record`] takes the `lstat` of the file
//! under the `io` lock first and, if it differs, reloads the file and applies the increment to the reloaded map. Both counts
//! are kept. The scores of a long-running store follow at the next [`Frecency::record`] (or the next start).
//!
//! **Leftover temporary files:** a crash inside the atomic write leaves `.frecency.json.tmp-<pid>-<n>` (0600, with target
//! ids) next to the file. [`Frecency::open`] and [`Frecency::clear`] unlink such names in the folder of the file, never
//! anything else: only a name of exactly that shape, only a regular file (`lstat`, so a link is left alone and never
//! followed), only one older than [`STALE_TEMP_AGE`] (a younger one may be a write in progress). Only the palette does this;
//! the daemon never removes anything there. A disabled store ([`FrecencySettings::enabled`] `= false`) touches nothing at open.
//!
//! **Aus** ([`FrecencySettings::enabled`] `= false`): nichts wird gelesen, gezählt oder geschrieben, [`Frecency::score`]
//! ist 0. Vorhandene Daten bleiben dabei unberührt (löschen nur über [`Frecency::clear`]).

use super::unix_now;
use crate::catalog;
use anyhow::{bail, Context, Result};
use dictate_socket::private_file::write_atomic;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

/// Vorgabe für die Obergrenze der Einträge.
pub const DEFAULT_MAX_ENTRIES: usize = 500;
/// Höchster Zählerstand je Ziel.
pub const MAX_COUNT: u32 = 100;
/// Längste Ziel-ID (Bytes); ein Pfad hat höchstens 4096.
pub const MAX_TARGET_BYTES: usize = 4096;
/// Format der Datei.
const FILE_VERSION: u32 = 1;
/// Größte gelesene Datei (500 Einträge mit langen Pfaden bleiben weit darunter).
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;

/// Einstellungen der Häufigkeit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrecencySettings {
    /// Aus = nichts lesen, zählen oder schreiben.
    pub enabled: bool,
    /// Obergrenze der Einträge (mindestens 1).
    pub max_entries: usize,
}

impl Default for FrecencySettings {
    fn default() -> FrecencySettings {
        FrecencySettings { enabled: true, max_entries: DEFAULT_MAX_ENTRIES }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    count: u32,
    /// Unix-Zeit der letzten Nutzung (Sekunden).
    last: i64,
}

#[derive(Serialize, Deserialize)]
struct Doc {
    version: u32,
    entries: BTreeMap<String, Entry>,
}

/// Name der Datei im Zustandsordner der Palette (`dictate-palette`).
pub const FILE_NAME: &str = "frecency.json";

/// Standardpfad: `frecency.json` im Zustandsordner der Palette ([`crate::state_dir`]: `$STATE_DIRECTORY` unter der Unit, sonst
/// `$XDG_STATE_HOME/dictate-palette`, sonst `~/.local/state/dictate-palette`). Ohne Zustandsordner (kein Home) bleibt nur
/// der Speicher: ein Pfad, den niemand schreiben kann.
pub fn default_path() -> PathBuf {
    crate::state_dir().unwrap_or_else(|| PathBuf::from("/nonexistent-dictate-palette")).join(FILE_NAME)
}

/// Der Schlüssel in der Datei: `<Absicht>:<Ziel-ID>`.
pub fn key(intent: &str, target: &str) -> String {
    format!("{intent}:{target}")
}

/// Gewicht nach Alter der letzten Nutzung in Sekunden (negativ = Zukunft zählt als jetzt).
pub fn weight(age_secs: i64) -> f64 {
    match age_secs {
        a if a < 4 * HOUR => 4.0,
        a if a < DAY => 2.0,
        a if a < WEEK => 1.0,
        _ => 0.5,
    }
}

/// Häufigkeit gewählter Ziele, aus mehreren Threads nutzbar.
pub struct Frecency {
    path: PathBuf,
    settings: FrecencySettings,
    entries: Mutex<HashMap<String, Entry>>,
    /// Ordnet die Schreibvorgänge (eine Wahl nach der anderen, der Stand der Datei ist immer der neueste), ohne die
    /// Abfragen der Bewertung (`entries`) während des `fsync` warten zu lassen. Hält auch den [`Stamp`] der Datei, den
    /// dieser Speicher zuletzt geladen oder geschrieben hat (`None` im Stamp = die Datei fehlte).
    io: Mutex<Option<Stamp>>,
}

/// Identity of the file as the store last saw it: device, inode, length and modification time (seconds and nanoseconds).
/// `None` means that the file did not exist. A different stamp means that someone else replaced or changed the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: (i64, i64),
}

impl Stamp {
    fn of(m: &std::fs::Metadata) -> Stamp {
        Stamp { dev: m.dev(), ino: m.ino(), len: m.len(), mtime: (m.mtime(), m.mtime_nsec()) }
    }
}

/// `lstat` of the file: a link is a stamp of its own and never followed. `Ok(None)` = missing.
fn lstat_stamp(path: &Path) -> std::io::Result<Option<Stamp>> {
    match std::fs::symlink_metadata(path) {
        Ok(m) => Ok(Some(Stamp::of(&m))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// A leftover temporary file younger than this may belong to a write in progress and stays.
pub const STALE_TEMP_AGE: Duration = Duration::from_secs(60);

impl Frecency {
    /// Öffnet die Datei unter `path` (liest sie, wenn `settings.enabled`). Fehlt sie, beginnt die Liste leer; ist sie
    /// kaputt, ebenfalls, mit Warnung.
    pub fn open(path: PathBuf, mut settings: FrecencySettings) -> Frecency {
        settings.max_entries = settings.max_entries.max(1);
        let (entries, stamp) = if settings.enabled {
            remove_stale_temp_files(&path, SystemTime::now());
            load_stamped(&path, settings.max_entries)
        } else {
            (HashMap::new(), None)
        };
        Frecency { path, settings, entries: Mutex::new(entries), io: Mutex::new(stamp) }
    }

    /// Wie [`Frecency::open`] mit dem Standardpfad ([`default_path`]).
    pub fn open_default(settings: FrecencySettings) -> Frecency {
        Frecency::open(default_path(), settings)
    }

    pub fn enabled(&self) -> bool {
        self.settings.enabled
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Entry>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Anzahl der Einträge.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bewertung eines Ziels zum Zeitpunkt `now` (Unix-Sekunden); 0, wenn unbekannt oder die Häufigkeit aus ist.
    pub fn score(&self, intent: &str, target: &str, now: i64) -> f64 {
        if !self.settings.enabled {
            return 0.0;
        }
        match self.lock().get(&key(intent, target)) {
            Some(e) => f64::from(e.count) * weight(now.saturating_sub(e.last)),
            None => 0.0,
        }
    }

    /// Bewertung zum Zeitpunkt jetzt.
    pub fn score_now(&self, intent: &str, target: &str) -> f64 {
        self.score(intent, target, unix_now())
    }

    /// Merkt sich, dass der User dieses Ziel gewählt hat, und schreibt die Datei. Aus = nichts. Ein Fehler beim Schreiben
    /// lässt den Zähler im Speicher stehen (die Reihenfolge stimmt bis zum Neustart) und kommt als `Err` zurück.
    /// Fehler bei der Prüfung (`intent` nicht im Katalog, leere oder zu lange oder mit Steuerzeichen versehene Ziel-ID)
    /// ändern nichts.
    pub fn record(&self, intent: &str, target: &str, now: i64) -> Result<()> {
        if !self.settings.enabled {
            return Ok(());
        }
        if catalog::spec(intent).is_none() {
            bail!("unknown intent {intent:?}");
        }
        if target.is_empty() || target.len() > MAX_TARGET_BYTES || target.chars().any(char::is_control) {
            bail!("invalid target id for {intent}");
        }
        let mut seen = self.io.lock().unwrap_or_else(|e| e.into_inner());
        // The file may have been replaced since this store last saw it (the daemon links the migrated counts into place):
        // take what is there first, so that the increment lands on it and nothing of it is lost.
        let mut missing = false;
        match lstat_stamp(&self.path) {
            Ok(now_stamp) if now_stamp != *seen => {
                let (fresh, stamp) = load_stamped(&self.path, self.settings.max_entries);
                *self.lock() = fresh;
                *seen = stamp;
                missing = now_stamp.is_none();
            }
            Ok(now_stamp) => missing = now_stamp.is_none(),
            Err(e) => tracing::warn!("palette: cannot look at {}: {e}; writing without a reload", self.path.display()),
        }
        let mut snapshot = self.bump(intent, target, now);
        if missing {
            // No file yet: it is created without replacing anything. The migration of the daemon links the old counts into
            // place the same way, and between the `lstat` above and this publish it may have won; then its counts are
            // loaded and the increment is applied to them (review of 10b-2, N5)
            #[cfg(test)]
            tests::between_lstat_and_publish(&self.path);
            match publish_new(&self.path, &snapshot) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let (fresh, stamp) = load_stamped(&self.path, self.settings.max_entries);
                    *self.lock() = fresh;
                    *seen = stamp;
                    snapshot = self.bump(intent, target, now);
                    save(&self.path, &snapshot)?;
                }
                Err(e) => return Err(e).with_context(|| format!("writing {}", self.path.display())),
            }
        } else {
            save(&self.path, &snapshot)?;
        }
        // The file is ours now; a failed `lstat` makes the next record reload, which is harmless.
        *seen = lstat_stamp(&self.path).ok().flatten();
        Ok(())
    }

    /// The increment of one choice on the counts in memory; the copy that is written
    fn bump(&self, intent: &str, target: &str, now: i64) -> HashMap<String, Entry> {
        let mut entries = self.lock();
        let e = entries.entry(key(intent, target)).or_insert(Entry { count: 0, last: now });
        e.count = e.count.saturating_add(1).min(MAX_COUNT);
        e.last = now;
        evict(&mut entries, self.settings.max_entries);
        entries.clone()
    }

    /// Löscht alle Einträge im Speicher und leert die Datei (ein leeres Dokument, nie ein fehlender Name, siehe unten). Eine alte Häufigkeit im Ordner des Daemons (`dictate`) fasst die
    /// Palette nicht an: sie sieht den Ordner nicht (`InaccessiblePaths=-%S/dictate`); der Daemon räumt sie beim Start ab
    /// (`frecency_migration` im Hauptpaket).
    ///
    /// Also unlinks the leftover temporary files of the writer ([`STALE_TEMP_AGE`], see the module documentation), so that a
    /// user who cleared the history has no target ids left on disk.
    pub fn clear(&self) -> Result<()> {
        let mut seen = self.io.lock().unwrap_or_else(|e| e.into_inner());
        self.lock().clear();
        remove_stale_temp_files(&self.path, SystemTime::now());
        // An empty document, not a missing file: the migration of the daemon links the old counts into place only where
        // the target is missing, so a removed file would bring the cleared history back from the daemon's folder
        // (review of 10b-2, N9)
        let result = save(&self.path, &HashMap::new());
        if result.is_ok() {
            *seen = lstat_stamp(&self.path).ok().flatten();
        }
        result
    }
}

fn evict(entries: &mut HashMap<String, Entry>, max: usize) {
    if entries.len() <= max {
        return;
    }
    let mut order: Vec<(i64, u32, String)> = entries.iter().map(|(k, e)| (e.last, e.count, k.clone())).collect();
    order.sort();
    for (_, _, k) in order.into_iter().take(entries.len() - max) {
        entries.remove(&k);
    }
}

/// Absichten von vor W5 (Awesome) und ihr Name unter niri.
pub const RENAMED: &[(&str, &str)] =
    &[("view_tag", "view_workspace"), ("move_window_to_tag", "move_window_to_workspace"), ("previous_tag", "previous_workspace")];
/// Ziel-IDs, die die Kennung eines Schlüsselworts sind und mit der Absicht umbenannt wurden: (neue Absicht, alt, neu).
const RENAMED_TARGETS: &[(&str, &str, &str)] = &[("previous_workspace", "previous_tag", "previous_workspace")];
/// Einträge ohne Gegenstück unter niri (Vorlagen E3, E4, E7), deren Absicht es noch gibt.
pub const RETIRED: &[&str] = &["toggle_window:sticky", "toggle_window:ontop", "show_widget:claude_usage"];

/// Bildet einen geladenen Schlüssel auf den Namen unter niri ab; `None` = verwerfen.
fn migrate(k: &str) -> Option<String> {
    let (intent, target) = k.split_once(':')?;
    let intent = RENAMED.iter().find(|(old, _)| *old == intent).map_or(intent, |(_, new)| new);
    let target = RENAMED_TARGETS.iter().find(|(i, old, _)| *i == intent && *old == target).map_or(target, |(_, _, new)| new);
    let k = key(intent, target);
    (catalog::spec(intent).is_some() && !RETIRED.contains(&k.as_str())).then_some(k)
}

/// Like [`load`], with the [`Stamp`] of the file that was read (taken from the open descriptor, so it describes exactly the
/// bytes that were parsed). A missing file gives `None`; one that cannot be read keeps the stamp of its `lstat`, so that the
/// next record does not read it again and again.
fn load_stamped(path: &Path, max: usize) -> (HashMap<String, Entry>, Option<Stamp>) {
    match read_limited(path) {
        Ok((Some(text), stamp)) => (parse(&text, path, max), stamp),
        Ok((None, _)) => (HashMap::new(), None),
        Err(e) => {
            tracing::warn!("palette: cannot read {}: {e}; starting with an empty history", path.display());
            (HashMap::new(), lstat_stamp(path).ok().flatten())
        }
    }
}

/// Parses the text of the file; broken → empty with a warning.
fn parse(text: &str, path: &Path, max: usize) -> HashMap<String, Entry> {
    match serde_json::from_str::<Doc>(text) {
        Ok(doc) if doc.version == FILE_VERSION => {
            let mut entries: HashMap<String, Entry> = HashMap::with_capacity(doc.entries.len());
            for (k, e) in doc.entries.into_iter().filter(|(k, _)| valid_key(k)) {
                let Some(k) = migrate(&k) else { continue };
                let e = Entry { count: e.count.clamp(1, MAX_COUNT), last: e.last.max(0) };
                entries
                    .entry(k)
                    .and_modify(|old| {
                        old.count = old.count.saturating_add(e.count).min(MAX_COUNT);
                        old.last = old.last.max(e.last);
                    })
                    .or_insert(e);
            }
            evict(&mut entries, max);
            entries
        }
        Ok(doc) => {
            tracing::warn!("palette: {} has format version {} (expected {FILE_VERSION}); starting with an empty history", path.display(), doc.version);
            HashMap::new()
        }
        Err(e) => {
            // nur Art und Stelle: die Meldung von serde zitiert bei falschem Typ den Wert (eine Ziel-ID)
            tracing::warn!(
                "palette: {} is not valid ({:?} error at line {} column {}); starting with an empty history",
                path.display(),
                e.classify(),
                e.line(),
                e.column()
            );
            HashMap::new()
        }
    }
}

/// `<Absicht>:<Ziel-ID>` mit nicht leerer Ziel-ID in den Grenzen.
fn valid_key(k: &str) -> bool {
    match k.split_once(':') {
        Some((intent, target)) => !intent.is_empty() && !target.is_empty() && target.len() <= MAX_TARGET_BYTES && !k.chars().any(char::is_control),
        None => false,
    }
}

/// Liest höchstens [`MAX_FILE_BYTES`]; `Ok((None, None))`, wenn die Datei fehlt. Der [`Stamp`] stammt vom geöffneten
/// Deskriptor (`fstat`), beschreibt also genau die gelesenen Bytes.
fn read_limited(path: &Path) -> Result<(Option<String>, Option<Stamp>)> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    // `O_NOFOLLOW`: the file is read only if it is the file itself. A link in its place (`ELOOP`) is a broken file like any
    // other that cannot be read: the history starts empty and the next write replaces the link, never what it points to
    // (review of 10b-2, N6; the stamp and the write path already use `lstat` and `rename`)
    let f = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((None, None)),
        Err(e) => return Err(e.into()),
    };
    let stamp = Stamp::of(&f.metadata()?);
    let mut bytes = Vec::new();
    f.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        bail!("file is larger than {MAX_FILE_BYTES} bytes");
    }
    Ok((Some(String::from_utf8(bytes)?), Some(stamp)))
}

/// Whether `name` is exactly a temporary name of the atomic writer for the file `file_name`:
/// `.<file_name>.tmp-<pid>-<counter>` with decimal digits only (see `dictate_socket::private_file`).
fn is_writer_temp_name(name: &str, file_name: &str) -> bool {
    let Some(rest) = name.strip_prefix('.').and_then(|r| r.strip_prefix(file_name)).and_then(|r| r.strip_prefix(".tmp-")) else {
        return false;
    };
    let Some((pid, n)) = rest.split_once('-') else { return false };
    let digits = |s: &str| !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit());
    digits(pid) && digits(n)
}

/// Unlinks the leftover temporary files of the writer next to `path` that are older than [`STALE_TEMP_AGE`] at `now`.
///
/// Only names of the exact shape of the writer, only regular files by `lstat` (a link, a folder or a pipe is left alone;
/// `unlink` never follows a link, and nothing is opened or read). Errors are counted, never explained with a name, and never
/// stop the caller: a store must open and clear even if the folder is odd.
fn remove_stale_temp_files(path: &Path, now: SystemTime) -> usize {
    let (Some(dir), Some(file_name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else { return 0 };
    let Ok(read) = std::fs::read_dir(dir) else { return 0 };
    let mut removed = 0;
    let mut failed = 0;
    for entry in read.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|n| is_writer_temp_name(n, file_name)) else { continue };
        let leftover = dir.join(name);
        let Ok(meta) = std::fs::symlink_metadata(&leftover) else { continue };
        if !meta.file_type().is_file() {
            continue;
        }
        let old_enough = meta.modified().ok().and_then(|m| now.duration_since(m).ok()).is_some_and(|age| age >= STALE_TEMP_AGE);
        if !old_enough {
            continue;
        }
        match std::fs::remove_file(&leftover) {
            Ok(()) => removed += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => failed += 1,
        }
    }
    if removed > 0 || failed > 0 {
        tracing::info!("palette: removed {removed} leftover temporary file(s) of the history, {failed} could not be removed");
    }
    removed
}

/// Creates the file with `entries` if it does not exist: the folder (0700, as `write_atomic` makes it) and a no-clobber
/// publish (`write_new`, `AlreadyExists` when the name is taken). Never replaces a file
fn publish_new(path: &Path, entries: &HashMap<String, Entry>) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let doc = Doc { version: FILE_VERSION, entries: entries.iter().map(|(k, e)| (k.clone(), *e)).collect() };
    let mut json = serde_json::to_string_pretty(&doc).map_err(std::io::Error::other)?;
    json.push('\n');
    dictate_socket::private_file::write_new(path, json.as_bytes())?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        dictate_socket::private_file::sync_dir(dir);
    }
    Ok(())
}

fn save(path: &Path, entries: &HashMap<String, Entry>) -> Result<()> {
    let doc = Doc { version: FILE_VERSION, entries: entries.iter().map(|(k, e)| (k.clone(), *e)).collect() };
    let mut json = serde_json::to_string_pretty(&doc)?;
    json.push('\n');
    write_atomic(path, json.as_bytes()).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::super::testutil::TempDir;
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    const NOW: i64 = 1_800_000_000;

    /// The action of a test at the seam
    type Hook = Box<dyn FnOnce(&Path)>;

    thread_local! {
        /// What a test does between the `lstat` of `record` (no file) and the publish of the new file
        static BETWEEN: std::cell::RefCell<Option<Hook>> = const { std::cell::RefCell::new(None) };
    }

    /// The seam of `record` (called from there under `cfg(test)`)
    pub(super) fn between_lstat_and_publish(path: &Path) {
        if let Some(f) = BETWEEN.with(|b| b.borrow_mut().take()) {
            f(path);
        }
    }

    fn open(t: &TempDir) -> Frecency {
        Frecency::open(t.join("state/dictate/frecency.json"), FrecencySettings::default())
    }

    fn with_max(t: &TempDir, max: usize) -> Frecency {
        Frecency::open(t.join("state/dictate/frecency.json"), FrecencySettings { enabled: true, max_entries: max })
    }

    fn mode(p: &Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn weights_follow_the_age_buckets() {
        assert_eq!(weight(-100), 4.0, "Zukunft zählt als jetzt");
        assert_eq!(weight(0), 4.0);
        assert_eq!(weight(4 * HOUR - 1), 4.0);
        assert_eq!(weight(4 * HOUR), 2.0);
        assert_eq!(weight(DAY - 1), 2.0);
        assert_eq!(weight(DAY), 1.0);
        assert_eq!(weight(WEEK - 1), 1.0);
        assert_eq!(weight(WEEK), 0.5);
        assert_eq!(weight(400 * DAY), 0.5);
    }

    #[test]
    fn score_is_count_times_age_weight() {
        let t = TempDir::new("frec-score");
        let f = open(&t);
        assert_eq!(f.score("launch_app", "firefox.desktop", NOW), 0.0);
        for i in 0..3 {
            f.record("launch_app", "firefox.desktop", NOW + i).unwrap();
        }
        let last = NOW + 2;
        assert_eq!(f.score("launch_app", "firefox.desktop", last), 12.0, "3 × 4");
        assert_eq!(f.score("launch_app", "firefox.desktop", last + 5 * HOUR), 6.0, "3 × 2");
        assert_eq!(f.score("launch_app", "firefox.desktop", last + 2 * DAY), 3.0, "3 × 1");
        assert_eq!(f.score("launch_app", "firefox.desktop", last + 30 * DAY), 1.5, "3 × 0,5");
        assert_eq!(f.score("launch_app", "other.desktop", last), 0.0);
        assert_eq!(f.score("open_project", "firefox.desktop", last), 0.0, "die Absicht gehört zum Schlüssel");
        assert_eq!(f.score("launch_app", "firefox.desktop", last - 1000), 12.0, "eine Uhr, die zurückspringt, schadet nicht");
        // jede Wahl setzt die letzte Nutzung neu
        f.record("launch_app", "firefox.desktop", last + 10 * DAY).unwrap();
        assert_eq!(f.score("launch_app", "firefox.desktop", last + 10 * DAY), 16.0);
        assert!(f.score_now("launch_app", "firefox.desktop") > 0.0);
    }

    #[test]
    fn recent_use_beats_old_habit_but_frequency_still_counts() {
        let t = TempDir::new("frec-rank");
        // ein altes, oft gewähltes Ziel: der Zähler steht schon am Höchstwert
        let path = t.write(
            "state/dictate/frecency.json",
            &serde_json::to_string(&Doc {
                version: 1,
                entries: BTreeMap::from([("launch_app:old.desktop".to_string(), Entry { count: MAX_COUNT, last: NOW - 90 * DAY })]),
            })
            .unwrap(),
        );
        let f = Frecency::open(path, FrecencySettings::default());
        f.record("launch_app", "old.desktop", NOW - 89 * DAY).unwrap();
        for _ in 0..13 {
            f.record("launch_app", "new.desktop", NOW - 60).unwrap();
        }
        f.record("launch_app", "once.desktop", NOW - 60).unwrap();
        let s = |id: &str| f.score("launch_app", id, NOW);
        assert_eq!(s("old.desktop"), 50.0, "der Zähler sättigt bei {MAX_COUNT}");
        assert!(s("new.desktop") > s("old.desktop"), "13 × 4 gegen 100 × 0,5");
        assert!(s("old.desktop") > s("once.desktop"));
    }

    #[test]
    fn persists_and_reloads() {
        let t = TempDir::new("frec-persist");
        {
            let f = open(&t);
            f.record("launch_app", "firefox.desktop", NOW).unwrap();
            f.record("launch_app", "firefox.desktop", NOW + 1).unwrap();
            f.record("open_project", "/home/git/blub/dictate", NOW + 2).unwrap();
        }
        let f = open(&t);
        assert_eq!(f.len(), 2);
        assert_eq!(f.score("launch_app", "firefox.desktop", NOW + 2), 8.0);
        assert_eq!(f.score("open_project", "/home/git/blub/dictate", NOW + 2), 4.0);
        let text = std::fs::read_to_string(f.path()).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["version"], 1);
        assert_eq!(v["entries"]["launch_app:firefox.desktop"], serde_json::json!({"count": 2, "last": NOW + 1}));
        assert_eq!(v["entries"].as_object().unwrap().len(), 2);
    }

    #[test]
    fn file_holds_only_target_ids_counts_and_times() {
        let t = TempDir::new("frec-privacy");
        let f = open(&t);
        f.record("launch_app", "firefox.desktop", NOW).unwrap();
        f.record("focus_window", "kitty", NOW).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(f.path()).unwrap()).unwrap();
        let mut top: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        top.sort();
        assert_eq!(top, ["entries", "version"]);
        for (_, e) in v["entries"].as_object().unwrap() {
            let mut fields: Vec<_> = e.as_object().unwrap().keys().cloned().collect();
            fields.sort();
            assert_eq!(fields, ["count", "last"]);
        }
    }

    #[test]
    fn rejects_unknown_intents_and_bad_targets() {
        let t = TempDir::new("frec-validate");
        let f = open(&t);
        assert!(f.record("rm_rf", "x", NOW).is_err());
        assert!(f.record("launch_app", "", NOW).is_err());
        assert!(f.record("launch_app", "a\nb", NOW).is_err());
        assert!(f.record("launch_app", &"x".repeat(MAX_TARGET_BYTES + 1), NOW).is_err());
        assert!(f.is_empty());
        assert!(!f.path().exists(), "nichts geschrieben");
        f.record("launch_app", &"x".repeat(MAX_TARGET_BYTES), NOW).unwrap();
        assert_eq!(f.len(), 1);
    }

    #[test]
    fn oldest_entries_are_evicted_over_the_limit() {
        let t = TempDir::new("frec-evict");
        let f = with_max(&t, 3);
        f.record("launch_app", "a.desktop", NOW).unwrap();
        f.record("launch_app", "b.desktop", NOW + 10).unwrap();
        f.record("launch_app", "c.desktop", NOW + 20).unwrap();
        f.record("launch_app", "d.desktop", NOW + 30).unwrap();
        assert_eq!(f.len(), 3);
        assert_eq!(f.score("launch_app", "a.desktop", NOW + 30), 0.0, "der älteste ist weg");
        assert!(f.score("launch_app", "b.desktop", NOW + 30) > 0.0);
        // `b` erneut gewählt: jetzt ist `c` der älteste
        f.record("launch_app", "b.desktop", NOW + 40).unwrap();
        f.record("launch_app", "e.desktop", NOW + 50).unwrap();
        assert_eq!(f.score("launch_app", "c.desktop", NOW + 50), 0.0);
        assert!(f.score("launch_app", "b.desktop", NOW + 50) > 0.0);
        assert_eq!(f.len(), 3);
        // bei Gleichstand der Zeit fliegt der mit dem kleineren Zähler raus
        // the guard lives to the end of the test: a temporary one would remove the directory at the end of this
        // statement, and the store would create it anew, never to be removed (phase 1, block 9c)
        let tie = TempDir::new("frec-evict-tie");
        let g = with_max(&tie, 2);
        g.record("launch_app", "x.desktop", NOW).unwrap();
        g.record("launch_app", "x.desktop", NOW).unwrap();
        g.record("launch_app", "y.desktop", NOW).unwrap();
        g.record("launch_app", "z.desktop", NOW).unwrap();
        assert!(g.score("launch_app", "x.desktop", NOW) > 0.0);
        assert_eq!(g.len(), 2);
        // die Obergrenze gilt auch beim Laden einer zu großen Datei
        let reopened = with_max(&t, 2);
        assert_eq!(reopened.len(), 2);
    }

    #[test]
    fn default_limit_is_500() {
        let t = TempDir::new("frec-500");
        let f = open(&t);
        // viele Einträge im Speicher anlegen, ohne 600-mal zu schreiben: über die Datei laden
        let entries: BTreeMap<String, Entry> = (0..600).map(|i| (format!("launch_app:app{i}.desktop"), Entry { count: 1, last: NOW + i })).collect();
        std::fs::create_dir_all(f.path().parent().unwrap()).unwrap();
        std::fs::write(f.path(), serde_json::to_string(&Doc { version: 1, entries }).unwrap()).unwrap();
        let f = open(&t);
        assert_eq!(f.len(), DEFAULT_MAX_ENTRIES);
        assert_eq!(f.score("launch_app", "app0.desktop", NOW + 600), 0.0);
        assert!(f.score("launch_app", "app599.desktop", NOW + 600) > 0.0);
        f.record("launch_app", "fresh.desktop", NOW + 700).unwrap();
        assert_eq!(f.len(), DEFAULT_MAX_ENTRIES);
        assert_eq!(f.score("launch_app", "app100.desktop", NOW + 700), 0.0, "der älteste Rest fliegt beim nächsten Schreiben raus");
    }

    #[test]
    fn writes_with_owner_only_permissions() {
        let t = TempDir::new("frec-perms");
        let f = open(&t);
        f.record("launch_app", "a.desktop", NOW).unwrap();
        assert_eq!(mode(f.path()), 0o600);
        assert_eq!(mode(f.path().parent().unwrap()), 0o700);
        // eine vorhandene Datei mit weiteren Rechten wird beim Schreiben ersetzt und damit enger
        std::fs::set_permissions(f.path(), std::fs::Permissions::from_mode(0o644)).unwrap();
        f.record("launch_app", "a.desktop", NOW + 1).unwrap();
        assert_eq!(mode(f.path()), 0o600);
    }

    #[test]
    fn write_is_atomic_via_temp_file_and_rename() {
        let t = TempDir::new("frec-atomic");
        let f = open(&t);
        f.record("launch_app", "a.desktop", NOW).unwrap();
        let first = std::fs::metadata(f.path()).unwrap().ino();
        f.record("launch_app", "b.desktop", NOW + 1).unwrap();
        let second = std::fs::metadata(f.path()).unwrap().ino();
        assert_ne!(first, second, "eine neue Datei ersetzt die alte (rename), die alte wird nicht überschrieben");
        let names: Vec<_> = std::fs::read_dir(f.path().parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["frecency.json"], "keine Temp-Reste");
        // Ein Leser sieht zu jedem Zeitpunkt eine vollständige Datei
        let path = f.path().to_path_buf();
        let reader = std::thread::spawn(move || {
            let mut seen = 0;
            for _ in 0..400 {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    serde_json::from_str::<serde_json::Value>(&text).expect("nie eine halbe Datei");
                    seen += 1;
                }
            }
            seen
        });
        for i in 0..60 {
            f.record("launch_app", &format!("w{i}.desktop"), NOW + 10 + i).unwrap();
        }
        assert!(reader.join().unwrap() > 0);
    }

    #[test]
    fn failed_write_keeps_the_old_file_and_leaves_no_temp_file() {
        // als root greift 0500 nicht
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let t = TempDir::new("frec-fail");
        let f = open(&t);
        f.record("launch_app", "a.desktop", NOW).unwrap();
        let before = std::fs::read(f.path()).unwrap();
        let dir = f.path().parent().unwrap().to_path_buf();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let err = f.record("launch_app", "b.desktop", NOW + 1);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(err.is_err());
        assert_eq!(std::fs::read(f.path()).unwrap(), before);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert!(f.score("launch_app", "b.desktop", NOW + 1) > 0.0, "der Zähler im Speicher bleibt");
    }

    #[test]
    fn corrupt_files_start_empty_and_are_replaced_on_the_next_write() {
        let bad: &[&str] = &[
            "",
            "not json",
            "{",
            "[]",
            "{\"version\":1}",
            "{\"version\":1,\"entries\":[1,2]}",
            "{\"version\":1,\"entries\":{\"launch_app:a\":{\"count\":\"x\",\"last\":1}}}",
            "{\"version\":1,\"entries\":{\"launch_app:a\":{\"count\":-1,\"last\":1}}}",
            "{\"version\":2,\"entries\":{}}",
            "\u{0}\u{0}\u{0}",
        ];
        for (i, content) in bad.iter().enumerate() {
            let t = TempDir::new(&format!("frec-corrupt{i}"));
            let path = t.write("state/dictate/frecency.json", content);
            let f = Frecency::open(path.clone(), FrecencySettings::default());
            assert!(f.is_empty(), "{content:?}");
            f.record("launch_app", "a.desktop", NOW).unwrap();
            assert_eq!(Frecency::open(path, FrecencySettings::default()).len(), 1, "{content:?}");
        }
        // Binärmüll (kein UTF-8)
        let t = TempDir::new("frec-corrupt-bin");
        let path = t.join("frecency.json");
        std::fs::write(&path, [0xff, 0xfe, 0x00, 0x80]).unwrap();
        assert!(Frecency::open(path, FrecencySettings::default()).is_empty());
        // ein Ordner statt einer Datei: unlesbar, kein Absturz
        let t = TempDir::new("frec-corrupt-dir");
        let path = t.mkdir("frecency.json");
        assert!(Frecency::open(path, FrecencySettings::default()).is_empty());
    }

    #[test]
    fn loading_drops_bad_entries_and_clamps_values() {
        let t = TempDir::new("frec-sanitize");
        let path = t.write(
            "frecency.json",
            r#"{"version":1,"entries":{
                "launch_app:ok.desktop":{"count":7,"last":100},
                "nocolon":{"count":1,"last":1},
                ":notarget":{"count":1,"last":1},
                "launch_app:":{"count":1,"last":1},
                "launch_app:huge":{"count":4000000000,"last":5},
                "launch_app:zero":{"count":0,"last":-5},
                "launch_app:ctl\u0007":{"count":1,"last":1}
            },"extra":true}"#,
        );
        let f = Frecency::open(path, FrecencySettings::default());
        assert_eq!(f.len(), 3);
        assert_eq!(f.score("launch_app", "ok.desktop", 100), 28.0);
        assert_eq!(f.score("launch_app", "huge", 5), f64::from(MAX_COUNT) * 4.0);
        assert_eq!(f.score("launch_app", "zero", 0), 4.0, "Zähler mindestens 1, Zeit nicht negativ");
    }

    /// Einträge von vor W5 heißen nach dem Laden wie unter niri; was es nicht mehr gibt, fällt weg (Vorlage E2 e).
    #[test]
    fn awesome_names_are_mapped_on_load() {
        let t = TempDir::new("frec-migrate");
        let path = t.write(
            "frecency.json",
            r#"{"version":1,"entries":{
                "view_tag:3":{"count":2,"last":100},
                "view_workspace:3":{"count":1,"last":200},
                "move_window_to_tag:2":{"count":4,"last":50},
                "previous_tag:previous_tag":{"count":3,"last":60},
                "set_layout:tile":{"count":9,"last":70},
                "toggle_window:sticky":{"count":1,"last":1},
                "toggle_window:ontop":{"count":1,"last":1},
                "toggle_window:floating":{"count":5,"last":80},
                "show_widget:claude_usage":{"count":1,"last":1},
                "show_widget:emoji":{"count":2,"last":90},
                "no_such_intent:x":{"count":1,"last":1},
                "view_tag:9":{"count":99,"last":10},
                "view_workspace:9":{"count":99,"last":5}
            }}"#,
        );
        let f = Frecency::open(path.clone(), FrecencySettings::default());
        assert_eq!(f.len(), 6, "{:?}", f.lock().keys().collect::<Vec<_>>());
        // zusammengeführt: Zähler addiert (gedeckelt), die jüngere Zeit
        assert_eq!(f.score("view_workspace", "3", 200), 3.0 * 4.0);
        assert_eq!(f.score("view_workspace", "9", 10), f64::from(MAX_COUNT) * 4.0);
        assert_eq!(f.score("move_window_to_workspace", "2", 50), 16.0);
        assert_eq!(f.score("previous_workspace", "previous_workspace", 60), 12.0);
        assert_eq!(f.score("toggle_window", "floating", 80), 20.0);
        assert_eq!(f.score("show_widget", "emoji", 90), 8.0);
        for (intent, target) in [("view_tag", "3"), ("set_layout", "tile"), ("toggle_window", "sticky"), ("show_widget", "claude_usage")] {
            assert_eq!(f.score(intent, target, 100), 0.0, "{intent}:{target}");
        }
        // der nächste Schreibvorgang legt nur die neuen Namen ab, Version 1 bleibt
        f.record("lock", "lock", 300).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&text).unwrap()["version"], 1, "{text}");
        for old in ["view_tag", "move_window_to_tag", "previous_tag", "set_layout", "sticky", "ontop", "claude_usage", "no_such_intent"] {
            assert!(!text.contains(old), "{old} in {text}");
        }
        assert!(text.contains("view_workspace:3") && text.contains("previous_workspace:previous_workspace"), "{text}");
        // die alten Namen sind keine gültigen Absichten mehr
        assert!(f.record("view_tag", "3", 300).is_err());
        for (old, new) in RENAMED {
            assert!(catalog::spec(old).is_none() && catalog::spec(new).is_some(), "{old} → {new}");
        }
    }

    #[test]
    fn clear_empties_the_entries_and_the_file() {
        let t = TempDir::new("frec-clear");
        let f = open(&t);
        f.record("launch_app", "a.desktop", NOW).unwrap();
        assert!(f.path().exists());
        f.clear().unwrap();
        assert!(f.is_empty());
        // review of 10b-2, N9: the file stays, with an empty document (its name keeps the migration of the daemon away)
        assert_eq!(std::fs::read_to_string(f.path()).unwrap().split_whitespace().collect::<String>(), r#"{"version":1,"entries":{}}"#);
        assert_eq!(mode(f.path()), 0o600);
        assert_eq!(f.score("launch_app", "a.desktop", NOW), 0.0);
        f.clear().unwrap();
        assert!(open(&t).is_empty());
        // a clear before anything was written makes the folder and the empty document
        let fresh = TempDir::new("frec-clear-fresh");
        let g = open(&fresh);
        g.clear().unwrap();
        assert!(g.path().exists() && open(&fresh).is_empty());
        // danach geht es weiter
        f.record("launch_app", "b.desktop", NOW).unwrap();
        assert_eq!(open(&t).len(), 1);
    }

    /// Review of 10b-2, N5: no file at `record`; between the `lstat` and the publish the migration of the daemon links its
    /// counts into place. The new file is created without replacing anything: the migrated counts and the increment both
    /// land, and no temporary file is left.
    #[test]
    fn a_file_that_wins_between_the_lstat_and_the_publish_is_not_replaced() {
        let t = TempDir::new("frec-race");
        let f = open(&t);
        assert!(!f.path().exists());
        BETWEEN.with(|b| {
            *b.borrow_mut() = Some(Box::new(|path| {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                dictate_socket::private_file::write_new(path, doc_text(&[("launch_app:old.desktop", 7, NOW - 100)]).as_bytes()).unwrap();
            }))
        });
        f.record("launch_app", "new.desktop", NOW).unwrap();
        assert_eq!(f.score("launch_app", "old.desktop", NOW - 100), 28.0, "the migrated count is kept in memory");
        let again = Frecency::open(f.path().to_path_buf(), FrecencySettings::default());
        assert_eq!(again.len(), 2, "both are on disk");
        assert_eq!(again.score("launch_app", "old.desktop", NOW - 100), 28.0);
        assert_eq!(again.score("launch_app", "new.desktop", NOW), 4.0);
        let names: Vec<_> = std::fs::read_dir(f.path().parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, [std::ffi::OsString::from(FILE_NAME)], "no temporary file is left");
        // the same without a race: the folder is made private and the file appears
        let u = TempDir::new("frec-first");
        let g = open(&u);
        g.record("launch_app", "x.desktop", NOW).unwrap();
        assert_eq!(mode(g.path()), 0o600);
        assert_eq!(mode(g.path().parent().unwrap()), 0o700);
    }

    /// Review of 10b-2, N6: a link in the place of the file is not read (`O_NOFOLLOW`): the history starts empty, and the
    /// next write replaces the link; what it pointed to is neither read nor changed.
    #[test]
    fn a_link_in_place_of_the_file_is_neither_read_nor_written_through() {
        let t = TempDir::new("frec-link");
        let path = t.join("state/dictate/frecency.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let target = t.join("elsewhere.json");
        let text = doc_text(&[("launch_app:secret.desktop", 9, NOW - 100)]);
        std::fs::write(&target, &text).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let f = Frecency::open(path.clone(), FrecencySettings::default());
        assert!(f.is_empty(), "the file behind the link is not read");
        assert_eq!(f.score("launch_app", "secret.desktop", NOW), 0.0);
        f.record("launch_app", "new.desktop", NOW).unwrap();
        assert!(!std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink(), "the link is replaced");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), text, "what it pointed to is untouched");
        assert_eq!(Frecency::open(path, FrecencySettings::default()).len(), 1);
    }

    fn doc_text(entries: &[(&str, u32, i64)]) -> String {
        let map: BTreeMap<String, Entry> = entries.iter().map(|(k, count, last)| (k.to_string(), Entry { count: *count, last: *last })).collect();
        serde_json::to_string(&Doc { version: 1, entries: map }).unwrap()
    }

    /// Sets the modification time of a file to `age` before now.
    fn age_file(path: &Path, age: Duration) {
        let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        f.set_modified(SystemTime::now() - age).unwrap();
    }

    /// Review of 10b-2, open point 3: the store opened while the file was missing; the daemon then links the migrated
    /// counts into place. The next `record` must keep both the migrated counts and the new one.
    #[test]
    fn record_reloads_a_file_that_appeared_after_open() {
        let t = TempDir::new("frec-reload-new");
        let f = open(&t);
        assert!(f.is_empty());
        // what the daemon's migration does: create the target in the palette folder (hard link of a finished temp file)
        let target = f.path().to_path_buf();
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        dictate_socket::private_file::write_new(&target, doc_text(&[("launch_app:old.desktop", 7, NOW - 100)]).as_bytes()).unwrap();
        f.record("launch_app", "new.desktop", NOW).unwrap();
        assert_eq!(f.score("launch_app", "old.desktop", NOW - 100), 28.0, "the migrated count is kept");
        assert_eq!(f.score("launch_app", "new.desktop", NOW), 4.0);
        let again = Frecency::open(target, FrecencySettings::default());
        assert_eq!(again.len(), 2, "both are on disk");
        assert_eq!(again.score("launch_app", "old.desktop", NOW - 100), 28.0);
    }

    /// The same for a file that another writer replaced or changed while the store was running, and for one that was
    /// removed (a clear by another instance): the store follows the file, it does not write its old snapshot over it.
    #[test]
    fn record_follows_a_file_that_was_replaced_changed_or_removed() {
        let t = TempDir::new("frec-reload-change");
        let f = open(&t);
        f.record("launch_app", "mine.desktop", NOW).unwrap();
        let path = f.path().to_path_buf();
        // replaced by a file with a new inode and a different content
        let other = path.with_file_name("other-writer");
        std::fs::write(&other, doc_text(&[("launch_app:theirs.desktop", 3, NOW - 50)])).unwrap();
        std::fs::rename(&other, &path).unwrap();
        f.record("launch_app", "mine.desktop", NOW + 1).unwrap();
        let on_disk = Frecency::open(path.clone(), FrecencySettings::default());
        assert_eq!(on_disk.score("launch_app", "theirs.desktop", NOW - 50), 12.0, "their entry survives");
        assert_eq!(on_disk.score("launch_app", "mine.desktop", NOW + 1), 4.0, "mine starts again from their file: one pick");
        // the same inode, changed in place (another length)
        std::fs::write(&path, doc_text(&[("launch_app:theirs.desktop", 3, NOW - 50), ("launch_app:more.desktop", 2, NOW - 40)])).unwrap();
        f.record("launch_app", "mine.desktop", NOW + 2).unwrap();
        let on_disk = Frecency::open(path.clone(), FrecencySettings::default());
        assert_eq!(on_disk.len(), 3);
        assert_eq!(on_disk.score("launch_app", "more.desktop", NOW - 40), 8.0);
        // removed: nothing of the old snapshot comes back except the new pick
        std::fs::remove_file(&path).unwrap();
        f.record("launch_app", "last.desktop", NOW + 3).unwrap();
        let on_disk = Frecency::open(path, FrecencySettings::default());
        assert_eq!(on_disk.len(), 1);
        assert_eq!(on_disk.score("launch_app", "last.desktop", NOW + 3), 4.0);
    }

    /// An unchanged file is not read again: counts that a failed write left in memory stay and are written with the next pick.
    #[test]
    fn record_does_not_reload_an_unchanged_file() {
        // as root 0500 does not hold
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let t = TempDir::new("frec-reload-same");
        let f = open(&t);
        f.record("launch_app", "a.desktop", NOW).unwrap();
        let dir = f.path().parent().unwrap().to_path_buf();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        assert!(f.record("launch_app", "b.desktop", NOW + 1).is_err());
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        f.record("launch_app", "c.desktop", NOW + 2).unwrap();
        let on_disk = Frecency::open(f.path().to_path_buf(), FrecencySettings::default());
        assert_eq!(on_disk.len(), 3, "the pick of the failed write is written with the next one");
    }

    /// Review of 10b-2, N2: leftover temporary files of the writer are removed at open and on clear, but only those of
    /// the exact shape, only regular files, only old ones, and nothing a link points to is touched.
    #[test]
    fn leftover_temporary_files_are_removed_at_open_and_on_clear() {
        let t = TempDir::new("frec-leftover");
        let dir = t.mkdir("state/dictate-palette");
        let path = dir.join("frecency.json");
        let old = Duration::from_secs(120);
        let leftover = |name: &str, age: Duration| {
            let p = dir.join(name);
            std::fs::write(&p, "{\"launch_app:secret-project\":1}").unwrap();
            age_file(&p, age);
            p
        };
        let stale = [leftover(".frecency.json.tmp-1234-0", old), leftover(".frecency.json.tmp-99999999-17", old)];
        let fresh = leftover(".frecency.json.tmp-1234-1", Duration::from_secs(5));
        // names that are not the writer's: stay, however old
        let foreign = [
            leftover(".frecency.json.tmp-", old),
            leftover(".frecency.json.tmp-1234", old),
            leftover(".frecency.json.tmp-12x4-1", old),
            leftover(".frecency.json.tmp-1234-1-2", old),
            leftover("frecency.json.tmp-1234-1", old),
            leftover(".frecency.json.bak", old),
            leftover(".other.json.tmp-1234-1", old),
            leftover("notes.txt", old),
        ];
        // a link with the shape of a leftover points to a file that must stay and must stay untouched
        let outside = t.write("outside/precious.txt", "keep me");
        age_file(&outside, old); // as old as a leftover: only the link check keeps the link
        let link = dir.join(".frecency.json.tmp-1234-2");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        // a folder with the shape stays, with what is in it
        let folder = t.mkdir("state/dictate-palette/.frecency.json.tmp-1234-3");
        std::fs::write(folder.join("inner"), "x").unwrap();

        let assert_untouched = |when: &str| {
            for p in &foreign {
                assert!(p.exists(), "{} was removed {when}", p.display());
            }
            assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep me", "{when}");
            assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "{when}");
            assert!(folder.join("inner").exists(), "{when}");
        };

        let f = Frecency::open(path.clone(), FrecencySettings::default());
        for p in &stale {
            assert!(!p.exists(), "{} is still there after open", p.display());
        }
        assert!(fresh.exists(), "a fresh one may be a write in progress");
        assert_untouched("at open");

        // a leftover that appears later is removed on clear, a fresh one still stays
        let later = leftover(".frecency.json.tmp-4321-9", old);
        f.record("launch_app", "a.desktop", NOW).unwrap();
        f.clear().unwrap();
        assert!(!later.exists(), "gone after clear");
        assert!(std::fs::read_to_string(&path).unwrap().contains(r#""entries": {}"#), "an empty document stays (N9)");
        assert!(fresh.exists(), "a fresh one stays on clear too");
        assert_untouched("on clear");
    }

    /// A disabled store touches nothing at open; an explicit clear still cleans.
    #[test]
    fn a_disabled_store_leaves_leftovers_alone_at_open() {
        let t = TempDir::new("frec-leftover-off");
        let dir = t.mkdir("state/dictate-palette");
        let p = dir.join(".frecency.json.tmp-1234-0");
        std::fs::write(&p, "x").unwrap();
        age_file(&p, Duration::from_secs(120));
        let f = Frecency::open(dir.join("frecency.json"), FrecencySettings { enabled: false, ..FrecencySettings::default() });
        assert!(p.exists());
        f.clear().unwrap();
        assert!(!p.exists());
    }

    #[test]
    fn writer_temp_names_are_recognised_exactly() {
        assert!(is_writer_temp_name(".frecency.json.tmp-1-0", "frecency.json"));
        assert!(!is_writer_temp_name(".frecency.json.tmp-1-0", "other.json"));
        assert!(!is_writer_temp_name(".frecency.json.tmp-1-", "frecency.json"));
        assert!(!is_writer_temp_name(".frecency.json.tmp--1", "frecency.json"));
        assert!(!is_writer_temp_name(".frecency.json.tmp-1_-1", "frecency.json"));
        assert!(!is_writer_temp_name(".frecency.json.tmp-1-1/..", "frecency.json"));
        assert!(!is_writer_temp_name("..frecency.json.tmp-1-1", "frecency.json"));
    }

    #[test]
    fn disabled_reads_counts_and_writes_nothing() {
        let t = TempDir::new("frec-off");
        {
            let f = open(&t);
            f.record("launch_app", "a.desktop", NOW).unwrap();
        }
        let before = std::fs::read(t.join("state/dictate/frecency.json")).unwrap();
        let f = Frecency::open(t.join("state/dictate/frecency.json"), FrecencySettings { enabled: false, ..FrecencySettings::default() });
        assert!(!f.enabled());
        assert!(f.is_empty(), "nichts gelesen");
        assert_eq!(f.score("launch_app", "a.desktop", NOW), 0.0);
        f.record("launch_app", "b.desktop", NOW).unwrap();
        assert!(f.is_empty());
        assert_eq!(std::fs::read(t.join("state/dictate/frecency.json")).unwrap(), before, "die Datei bleibt unberührt");
        // löschen geht trotzdem ausdrücklich
        f.clear().unwrap();
        assert!(std::fs::read_to_string(t.join("state/dictate/frecency.json")).unwrap().contains(r#""entries": {}"#), "an empty document (N9)");
    }

    #[test]
    fn concurrent_records_all_land() {
        let t = TempDir::new("frec-threads");
        let f = std::sync::Arc::new(open(&t));
        let handles: Vec<_> = (0..4)
            .map(|n| {
                let f = std::sync::Arc::clone(&f);
                std::thread::spawn(move || {
                    for i in 0..10 {
                        f.record("launch_app", &format!("t{n}-{i}.desktop"), NOW + i).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(f.len(), 40);
        assert_eq!(open(&t).len(), 40);
    }

    #[test]
    fn the_path_is_the_palette_folder_and_never_the_daemons() {
        let unit = Some(std::ffi::OsString::from("/var/lib/x/dictate-palette"));
        let user = Some(PathBuf::from("/home/u/.local/state"));
        assert_eq!(crate::state_dir_from(unit, user.clone()), Some(PathBuf::from("/var/lib/x/dictate-palette")));
        assert_eq!(crate::state_dir_from(None, user.clone()), Some(PathBuf::from("/home/u/.local/state/dictate-palette")));
        // a relative or empty value of the unit is not used
        assert_eq!(crate::state_dir_from(Some("rel".into()), user), Some(PathBuf::from("/home/u/.local/state/dictate-palette")));
        assert_eq!(crate::state_dir_from(None, None), None);
        let p = default_path();
        assert!(p.ends_with("frecency.json"), "{p:?}");
        assert!(!p.to_string_lossy().contains("/dictate/"), "never in the state folder of the daemon: {p:?}");
    }

    #[test]
    fn key_joins_intent_and_target() {
        assert_eq!(key("launch_app", "firefox.desktop"), "launch_app:firefox.desktop");
        assert_eq!(key("open_project", "/home/git/blub/dictate"), "open_project:/home/git/blub/dictate");
    }
}
