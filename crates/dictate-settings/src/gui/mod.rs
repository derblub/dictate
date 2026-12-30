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

//! Einstellungsfenster `dictate-settings` (egui/eframe).

pub mod downloads;
pub mod dto;
pub use dictate_models::verification as model_verification;
pub mod net;
pub mod pages;
mod setting;
pub mod split;
pub mod store;
pub mod tool_window;
// theme, fonts and widgets of the settings window are shared through `dictate-egui-kit` (phase 1, block 7)
pub use dictate_egui_kit::{layout_log, reveal, theme, widgets};

use dictate_models as models;
use downloads::{DlState, Job, Progress};
use dto::Settings;
use net::{reply_error, Msg, Net, Tag};
use reveal::Reveal;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};
use theme::*;
use tool_window::{Tool, ToolWindow};
use widgets::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    General,
    Audio,
    Model,
    Recognition,
    Overlay,
    Commands,
    Vocabulary,
    Profiles,
    Ai,
    Tools,
    History,
    About,
}

impl Page {
    pub const ALL: [Page; 12] = [
        Page::General,
        Page::Audio,
        Page::Model,
        Page::Recognition,
        Page::Overlay,
        Page::Commands,
        Page::Vocabulary,
        Page::Profiles,
        Page::Ai,
        Page::Tools,
        Page::History,
        Page::About,
    ];

    /// Names of pages whose settings have a window of their own now. The panels and the palette still ask for them.
    const MOVED: [(&'static str, Page); 3] = [("actions", Page::Tools), ("palette", Page::Tools), ("diagnose", Page::Tools)];

    pub fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Audio => "Audio",
            Page::Model => "Model",
            Page::Recognition => "Recognition",
            Page::Overlay => "Overlay",
            Page::Commands => "Voice commands",
            Page::Vocabulary => "Vocabulary",
            Page::Profiles => "Profiles",
            Page::Ai => "AI",
            Page::Tools => "Tools",
            Page::History => "History",
            Page::About => "About",
        }
    }

    /// Name für `--page` (erstes Wort der Bezeichnung, klein)
    pub fn arg(self) -> String {
        self.label().to_lowercase().split(' ').next().unwrap_or_default().to_string()
    }

    pub fn from_arg(s: &str) -> Option<Page> {
        let moved = Page::MOVED.into_iter().find(|(name, _)| *name == s).map(|(_, p)| p);
        moved.or_else(|| Page::ALL.into_iter().find(|p| p.arg() == s))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DaemonEngine {
    pub engine: String,
    pub fallback: bool,
    pub cuda_unavailable: bool,
    pub reason: String,
    pub model: String,
}

impl DaemonEngine {
    pub fn from_value(v: &Value) -> Option<Self> {
        let engine = v.get("engine").and_then(Value::as_str)?.trim();
        if engine.is_empty() {
            return None;
        }
        Some(DaemonEngine {
            engine: engine.to_string(),
            fallback: v.get("fallback").and_then(Value::as_bool).unwrap_or(false),
            cuda_unavailable: v.get("cuda_unavailable").and_then(Value::as_bool).unwrap_or(false),
            reason: v.get("reason").and_then(Value::as_str).unwrap_or_default().to_string(),
            model: v.get("model").and_then(Value::as_str).unwrap_or_default().to_string(),
        })
    }
}

#[derive(Clone, Debug)]
pub struct Source {
    pub name: String,
    pub description: String,
    pub is_default: bool,
}

/// Stand der Selbstprüfung eines Katalogeintrags
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verify {
    /// Wird geprüft oder wartet darauf
    Pending,
    Done(model_verification::Verdict),
}

#[derive(Clone, Debug)]
pub struct Installed {
    pub file: String,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct CatalogItem {
    pub id: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub note: String,
    pub spec: Option<&'static models::CatalogEntry>,
}

impl CatalogItem {
    pub fn from_entry(entry: &'static models::CatalogEntry) -> Self {
        let (url, sha256) = match entry.files {
            [file] => (file.url.into(), file.sha256.into()),
            _ => (String::new(), String::new()),
        };
        Self { id: entry.id.into(), url, sha256, size: entry.disk_bytes(), note: entry.note.into(), spec: Some(entry) }
    }

    pub fn builtin() -> Vec<Self> {
        models::CATALOG.iter().map(Self::from_entry).collect()
    }

    fn from_reply(reply: &Value) -> Vec<Self> {
        let Some(items) = reply.get("catalog").and_then(Value::as_array) else { return Vec::new() };
        let mut catalog: Vec<_> = items
            .iter()
            .filter_map(|item| {
                let string = |key| item.get(key).and_then(Value::as_str).unwrap_or_default();
                let id = string("id");
                let url = string("url");
                let sha256 = string("sha256");
                if id.is_empty() || models::find(id).is_some_and(|entry| entry.files.len() > 1) {
                    return None;
                }
                let spec = models::find(id).filter(|entry| matches!(entry.files, [file] if file.url == url && file.sha256.eq_ignore_ascii_case(sha256)));
                Some(Self {
                    id: id.into(),
                    url: url.into(),
                    sha256: sha256.into(),
                    size: item.get("size").and_then(Value::as_u64).unwrap_or_default(),
                    note: string("note").into(),
                    spec,
                })
            })
            .collect();
        catalog.extend(models::CATALOG.iter().filter(|entry| entry.files.len() > 1).map(Self::from_entry));
        catalog
    }

    pub fn target_name(&self) -> Option<String> {
        if self.spec.is_some_and(|entry| entry.files.len() > 1) {
            return Some(self.id.clone());
        }
        downloads::file_name_from_url(&self.url)
    }

    pub fn has_checksum(&self) -> bool {
        self.spec.is_some_and(|entry| entry.files.len() > 1) || downloads::sha256_valid(&self.sha256)
    }
}

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    /// Kennung für `history_delete`
    pub id: String,
    pub ts: String,
    pub app: String,
    pub raw: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    None,
    Ok(String),
    Err(String),
}

pub struct DlEntry {
    pub progress: Progress,
    pub job: Option<Job>,
}

type ConfigJob = Box<dyn FnOnce() -> Msg + Send>;

pub struct App {
    jobs: Option<std::sync::mpsc::Sender<ConfigJob>>,
    revision: u64,
    pub ctx: egui::Context,
    pub net: Net,
    rx: Receiver<Msg>,
    pub page: Page,
    pub saved: Settings,
    pub edited: Settings,
    /// Whether the settings were read at least once, from the files or from the daemon. Until then this window holds nobody's
    /// configuration, only defaults, and nothing can be edited ([`App::set_loaded`])
    pub loaded: bool,
    pub online: bool,
    pub applying: bool,
    /// The file that the settings were loaded from without a daemon ([`store::source`])
    source: Option<PathBuf>,
    /// What the running `set_config` asks for
    sent: Option<Settings>,
    /// Why dictation works without the AI settings, from the daemon (`get_config`) or from the files
    ai_off: Option<String>,
    /// Why the settings could not be read when they were last asked for
    unreadable: Option<String>,
    /// Whether this window had the focus in the last frame
    focused: bool,
    /// Height of the bar with Apply, as drawn last
    bar_height: f32,
    /// Keeps the keyboard focus in view, in the page and in the sidebar, and brings a refused field into view
    reveal: Reveal,
    reveal_nav: Reveal,
    /// The page whose entry in the sidebar was brought into view last
    nav_shown: Option<Page>,
    pub daemon_state: String,
    /// Runtime speech engine choice and reason reported by the daemon in `get_config` (E6)
    pub daemon_engine: Option<DaemonEngine>,
    pub encoder_upgrade: Option<String>,
    automatic_download: bool,
    automatic_download_error: Option<&'static str>,
    next_engine_poll: Option<Instant>,
    upgrade_running: bool,
    pub errors: HashMap<String, String>,
    pub status: Status,
    pub config_path: PathBuf,
    /// The preview of the new files on the page General
    split: split::Split,
    pub sources: Vec<Source>,
    pub installed: Vec<Installed>,
    pub catalog: Vec<CatalogItem>,
    pub history: Vec<HistoryEntry>,
    /// Befehlstabelle vom Daemon (de, en, effect); `None` = statische Tabelle der Seite
    pub commands: Option<Vec<[String; 3]>>,
    pub level_db: f32,
    pub speech: bool,
    /// Fehler des Daemons während der Pegelmessung (z. B. Quelle nicht zu öffnen)
    pub meter_error: Option<String>,
    meter_on: bool,
    meter_sent: Instant,
    pub downloads: HashMap<String, DlEntry>,
    /// Selbstprüfung vorhandener Katalogdateien je Katalog-ID: nur Einträge, die beim Start installiert, aber ohne
    /// Nachweis waren
    pub verify: HashMap<&'static str, Verify>,
    /// The settings windows of the tools, which are other programs, in the order of [`Tool::ALL`]
    tool_windows: [ToolWindow; 4],
    pub profile_sel: usize,
    pub confirm_clear: bool,
    /// Why the history could not be read, searched or deleted; stands on its page until a request succeeds
    pub history_error: Option<String>,
    /// Why a link of the page About did not open
    pub link_error: Option<String>,
    /// Seite History: Suchfeld (geht nur an den Daemon, wird nie gespeichert) und Anzeige „text“ oder „raw“
    pub history_query: String,
    pub history_show: String,
    /// Palette und Schrift; färbt im laufenden Fenster um (L43)
    theme: theme::Live,
}

impl App {
    // Serialize the private helper calls. Only their completions touch the form, on the event loop.
    fn start_jobs(&mut self) {
        let (send, receive) = channel::<ConfigJob>();
        let (tx, ctx) = (self.net.sender(), self.ctx.clone());
        std::thread::Builder::new()
            .name("settings-files".into())
            .spawn(move || {
                while let Ok(job) = receive.recv() {
                    if tx.send(job()).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .expect("settings worker");
        self.jobs = Some(send);
    }

    fn background<F>(&mut self, work: impl FnOnce() -> F + Send + 'static)
    where
        F: FnOnce(&mut App) + Send + 'static,
    {
        // Headless form tests drive each result directly. The real window always starts the queue.
        #[cfg(test)]
        if self.jobs.is_none() {
            work()(self);
            return;
        }
        let jobs = self.jobs.as_ref().expect("settings worker started");
        if jobs.send(Box::new(move || Msg::Config(Box::new(work())))).is_err() {
            self.applying = false;
            self.status = Status::Err("The settings worker is unavailable. Your edits are still here.".into());
        }
    }

    pub fn new(cc: &eframe::CreationContext<'_>, sock: PathBuf, start_page: Option<Page>) -> App {
        let mut app = Self::with_context(cc.egui_ctx.clone(), sock, start_page.unwrap_or(Page::General));
        app.start_jobs();
        app.tool_windows = Tool::ALL.map(|t| ToolWindow::new(t, tool_window::session()));
        let path = app.config_path.clone();
        app.background(move || {
            crate::config::load_defaults();
            let start = start_page.unwrap_or_else(|| default_start_page(&path));
            move |app: &mut App| {
                app.page = start;
                app.net.spawn_subscriber();
            }
        });
        // Nur hier, nie in `with_context` (Tests): die Prüfung liest und beschreibt das echte Modellverzeichnis
        app.automatic_download = dictate_model_download::helper::automatic(&models::models_dir());
        app.start_verification_in(models::CATALOG, models::models_dir());
        app
    }

    /// Prüft vorhandene Katalogdateien ohne Nachweis im Hintergrund gegen die Prüfsummen des Katalogs und schreibt die
    /// Nachweise (`model_verification::verify_installed_in`); die Silero-VAD (885 KB) ist sofort fertig. Läuft
    /// einmal je Fenster: ein Fehlschlag (anderer SHA-256, nicht schreibbar) löst keine neue Prüfung aus.
    pub fn start_verification_in(&mut self, entries: &'static [models::CatalogEntry], dir: PathBuf) {
        let pending: Vec<&'static models::CatalogEntry> = entries.iter().filter(|entry| model_verification::needs_verification(entry, &dir)).collect();
        if pending.is_empty() {
            return;
        }
        for entry in &pending {
            self.verify.insert(entry.id, Verify::Pending);
        }
        let (tx, ctx) = (self.net.sender(), self.ctx.clone());
        let spawned = std::thread::Builder::new().name("dictate-verify".into()).spawn(move || {
            // Im Hintergrund, ohne ein laufendes Diktat zu stören: nice 10 nur für diesen Thread (Linux: je Thread)
            // SAFETY: setpriority mit `who` = 0 betrifft den aufrufenden Thread und hat keine Zeigerargumente.
            unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10) };
            let cancel = std::sync::atomic::AtomicBool::new(false);
            model_verification::verify_installed_in(entries, &dir, &cancel, |entry, verdict| {
                if tx.send(Msg::Verified(entry.id, verdict)).is_ok() {
                    ctx.request_repaint();
                }
            });
        });
        if spawned.is_err() {
            // Ohne Thread bleibt es bei „Unverified“ statt ewig „Verifying…“
            self.verify.clear();
        }
    }

    pub fn with_context(ctx: egui::Context, sock: PathBuf, start_page: Page) -> App {
        let theme = theme::Live::start(&ctx);
        let (tx, rx) = channel();
        let net = Net::new(sock, tx, ctx.clone());
        App {
            jobs: None,
            revision: 0,
            ctx,
            net,
            rx,
            page: start_page,
            saved: Settings::default(),
            edited: Settings::default(),
            loaded: false,
            online: false,
            applying: false,
            source: None,
            sent: None,
            ai_off: None,
            unreadable: None,
            focused: false,
            bar_height: 80.0,
            reveal: Reveal::default(),
            reveal_nav: Reveal::default(),
            nav_shown: None,
            daemon_state: String::new(),
            daemon_engine: None,
            encoder_upgrade: None,
            automatic_download: false,
            automatic_download_error: None,
            next_engine_poll: None,
            upgrade_running: false,
            errors: HashMap::new(),
            status: Status::None,
            config_path: store::config_path(),
            split: split::Split::default(),
            sources: Vec::new(),
            installed: Vec::new(),
            catalog: CatalogItem::builtin(),
            history: Vec::new(),
            commands: None,
            level_db: -80.0,
            speech: false,
            meter_error: None,
            meter_on: false,
            meter_sent: Instant::now(),
            downloads: HashMap::new(),
            verify: HashMap::new(),
            // tests start no program of the machine that they run on
            tool_windows: Tool::ALL.map(|t| ToolWindow::new(t, dictate_gtk_kit::programs::Programs::with_dirs([]))),
            profile_sel: 0,
            confirm_clear: false,
            history_error: None,
            link_error: None,
            history_query: String::new(),
            history_show: "text".into(),
            theme,
        }
    }

    pub fn dirty(&self) -> bool {
        self.edited != self.saved
    }

    pub fn err(&self, path: &str) -> Option<String> {
        self.errors.get(path).cloned()
    }

    /// Index des Listeneintrags, an dem der Fehler hängt (`actions.terminal_classes.2` → 2).
    pub fn err_index(&self, path: &str) -> Option<usize> {
        error_index(&self.errors, path)
    }

    /// Fehler an `path` oder an einem Element darunter (`actions.terminal_classes` trifft auch
    /// `actions.terminal_classes.2`, nicht aber `actions.terminal_classes_x`).
    pub fn err_under(&self, path: &str) -> Option<String> {
        error_under(&self.errors, path)
    }

    fn set_loaded(&mut self, s: Settings) {
        if self.loaded && s.ai != self.saved.ai {
            // changed in the window of the AI settings: what was wrong with them may be right now
            let before = self.errors.len();
            self.errors.retain(|k, _| !is_ai_field(k));
            if self.errors.len() != before {
                self.status = Status::None;
            }
        }
        if self.unreadable.take().is_some() {
            self.status = Status::None;
        }
        if self.loaded {
            // what the user has changed and not saved yet stays, everything else follows the daemon
            Settings::take_over(&mut self.saved, &mut self.edited, s);
        } else {
            (self.saved, self.edited) = (s.clone(), s);
        }
        self.loaded = true;
    }

    /// Neither the files nor the daemon gave the settings. What was read before stays; without it the pages stay locked.
    fn set_unreadable(&mut self, why: String) {
        self.status = Status::Err(why.clone());
        self.unreadable = Some(why);
    }

    /// What dictation refused about the AI settings, each with its field. No page here shows these fields.
    pub fn ai_errors(&self) -> Vec<String> {
        let mut out: Vec<String> = self.errors.iter().filter(|(k, _)| is_ai_field(k)).map(|(_, m)| m.clone()).collect();
        out.sort();
        out
    }

    pub fn tool_window(&self, tool: Tool) -> &ToolWindow {
        &self.tool_windows[tool as usize]
    }

    /// Opens the settings window of `tool` for the files that this window shows.
    pub fn open_tool(&mut self, tool: Tool) {
        let (tx, ctx) = (self.net.sender(), self.ctx.clone());
        self.tool_windows[tool as usize].open(&self.config_path, &self.net.sock, move |ok| {
            if tx.send(Msg::ToolWindowClosed(tool, ok)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    /// Takes over what another window or an editor has changed meanwhile. Changes that are not saved yet stay.
    fn refresh(&mut self) {
        self.tool_windows.iter_mut().for_each(ToolWindow::look);
        // nothing was asked for yet
        if self.applying || !self.loaded && self.unreadable.is_none() {
            return;
        }
        if self.online {
            self.net.request(Tag::GetConfig, json!({"cmd":"get_config"}));
            return;
        }
        // a file that is gone is no reason to show the defaults: this window still has what stood there ([`store::save`])
        if self.source.as_deref().is_some_and(|f| std::fs::symlink_metadata(f).is_err()) {
            return;
        }
        self.read_files();
    }

    /// Reads the settings without a daemon.
    fn read_files(&mut self) {
        self.revision += 1;
        let (revision, path) = (self.revision, self.config_path.clone());
        self.background(move || {
            let source = store::source(&path);
            let result = store::load(&path);
            move |app: &mut App| {
                if app.revision != revision {
                    return;
                }
                match result {
                    Ok(s) => {
                        (app.source, app.ai_off) = (source, s.ai_off.clone());
                        app.set_loaded(s);
                    }
                    Err(e) => app.set_unreadable(e),
                }
            }
        });
    }

    /// The reason that the AI settings are missing, for a page and a user it matters to.
    fn ai_notice(&self) -> Option<&str> {
        let f = &self.edited.features;
        self.ai_off.as_deref().filter(|_| matches!(self.page, Page::Ai | Page::Tools) || f.ai || f.actions)
    }

    /// What stands above every page: why the settings cannot be read, in full (the bar below cuts it), or why there is no AI.
    fn notice(&self) -> Option<&str> {
        self.unreadable.as_deref().or_else(|| self.ai_notice())
    }

    fn load_offline(&mut self) {
        self.read_files();
        self.catalog = CatalogItem::builtin();
        self.scan_models_dir();
    }

    /// Ohne Daemon: installierte Modelle direkt aus dem Verzeichnis lesen.
    fn scan_models_dir(&mut self) {
        if self.online {
            return;
        }
        self.installed = models::installed_in(&models::models_dir()).into_iter().map(|entry| Installed { file: entry.file, size: entry.size }).collect();
        self.add_installed_bundles();
    }

    fn add_installed_bundles(&mut self) {
        self.refresh_bundles(&models::models_dir());
    }

    fn refresh_bundles(&mut self, dir: &std::path::Path) {
        self.installed.retain(|entry| models::find(&entry.file).is_none_or(|item| item.files.len() <= 1));
        self.installed.extend(installed_bundles_in(dir));
        self.installed.sort_by(|a, b| a.file.cmp(&b.file));
    }

    fn on_connected(&mut self, on: bool) {
        self.revision += 1;
        let was = self.online;
        self.online = on;
        self.meter_on = false;
        if on {
            self.net.request(Tag::GetConfig, json!({"cmd":"get_config"}));
            self.net.request(Tag::Sources, json!({"cmd":"list_sources"}));
            self.net.request(Tag::Models, json!({"cmd":"list_models"}));
            self.enter_page();
        } else {
            self.daemon_state.clear();
            self.daemon_engine = None;
            self.encoder_upgrade = None;
            self.upgrade_running = false;
            self.next_engine_poll = None;
            if was || !self.loaded {
                self.load_offline();
            }
        }
    }

    /// Lädt den Verlauf neu, mit dem Suchbegriff des Feldes (leer = alles).
    pub fn request_history(&self) {
        let query = self.history_query.trim();
        let req = if query.is_empty() { json!({"cmd":"history","limit":200}) } else { json!({"cmd":"history","limit":200,"query":query}) };
        self.net.request(Tag::History, req);
    }

    /// Beim Betreten einer Seite nachladen, was sie braucht.
    pub fn enter_page(&mut self) {
        self.confirm_clear = false;
        if !self.online {
            return;
        }
        match self.page {
            Page::History => self.request_history(),
            Page::Model | Page::Profiles => self.net.request(Tag::Models, json!({"cmd":"list_models"})),
            Page::Commands => self.net.request(Tag::Commands, json!({"cmd":"commands"})),
            _ => {}
        }
    }

    pub fn goto(&mut self, p: Page) {
        if self.page != p {
            self.page = p;
            self.enter_page();
        }
    }

    pub fn apply(&mut self) {
        // Only one save can own the pending form.
        if !self.loaded || self.applying {
            return;
        }
        self.errors.clear();
        self.status = Status::None;
        if !self.edited.vocabulary.duplicate_rows().is_empty() {
            self.fail("Use each search text only once.".into(), Some("vocabulary.replacements".into()));
            return;
        }
        self.revision += 1;
        let unreadable = self.unreadable.take().is_some();
        if self.online {
            self.applying = true;
            self.sent = Some(self.edited.clone());
            self.net.request(Tag::Apply, self.edited.request(&self.saved));
        } else {
            self.applying = true;
            let (path, source) = (self.config_path.clone(), self.source.clone());
            let (saved, sent) = (self.saved.clone(), self.edited.clone());
            self.background(move || {
                let result = store::save(&path, source.as_deref(), &saved, &sent);
                move |app: &mut App| {
                    app.applying = false;
                    match result {
                        Ok(now) => {
                            // Only the values sent to the writer count as saved. Keep anything typed while it ran.
                            app.saved = sent;
                            app.set_loaded(now);
                            app.source = store::source(&path);
                            app.ai_off.clone_from(&app.saved.ai_off);
                            app.status = Status::Ok("Saved to the config file. Applies on the next daemon start.".into());
                        }
                        Err(e) => {
                            app.unreadable = (unreadable && e.field.is_none()).then(|| e.msg.clone());
                            app.fail(e.msg, e.field);
                        }
                    }
                }
            });
        }
    }

    pub fn revert(&mut self) {
        self.edited = self.saved.clone();
        self.errors.clear();
        self.status = Status::None;
        // a section with changes did not follow what has been saved elsewhere meanwhile
        self.refresh();
    }

    fn fail(&mut self, msg: String, field: Option<String>) {
        let Some(field) = field.filter(|f| !f.is_empty()) else {
            self.status = Status::Err(msg);
            return;
        };
        let key = normalize_path(&field);
        if key.starts_with("ai.") {
            let revision = self.revision;
            self.background(move || {
                let place = setting::place(&key);
                move |app: &mut App| {
                    if app.revision == revision {
                        app.show_failure(msg, field, key, place);
                    }
                }
            });
        } else {
            let place = setting::place(&key);
            self.show_failure(msg, field, key, place);
        }
    }

    fn show_failure(&mut self, msg: String, field: String, key: String, place: Option<(Option<Page>, String)>) {
        let (page, name) = place.unwrap_or_else(|| (None, field.clone()));
        // the answer of the daemon begins with the key, a check without a daemon names it apart
        let msg = format!("{name}: {}", msg.strip_prefix(&format!("{field}: ")).unwrap_or(&msg));
        // the user may have gone to another page before Apply
        if let Some(page) = page {
            self.goto(page);
            if let Some(i) = key.strip_prefix("profiles.").and_then(|k| k.split('.').next()?.parse().ok()) {
                self.profile_sel = i;
            }
            self.reveal.refused();
        }
        self.errors.insert(key, msg.clone());
        self.status = Status::Err(msg);
    }

    fn handle(&mut self, m: Msg) {
        match m {
            Msg::Config(done) => done(self),
            Msg::Connected(on) => self.on_connected(on),
            Msg::Event(v) => self.on_event(v),
            Msg::Reply { tag, res } => self.on_reply(tag, res),
            Msg::Download(p) => self.on_download(p),
            Msg::Verified(id, verdict) => {
                self.verify.insert(id, Verify::Done(verdict));
            }
            Msg::ToolWindowClosed(tool, ok) => {
                self.tool_windows[tool as usize].closed(ok);
                self.refresh();
            }
        }
    }

    fn on_event(&mut self, v: Value) {
        match v.get("event").and_then(Value::as_str) {
            Some("state") => {
                let next = v.get("state").and_then(Value::as_str).unwrap_or("").to_string();
                let settled = self.daemon_state == "loading" && matches!(next.as_str(), "idle" | "error");
                self.daemon_state = next;
                if settled && self.online {
                    self.net.request(Tag::GetConfig, json!({"cmd":"get_config"}));
                }
            }
            Some("level") => {
                self.level_db = v.get("db").and_then(Value::as_f64).unwrap_or(-80.0) as f32;
                self.speech = v.get("speech").and_then(Value::as_bool).unwrap_or(false);
                self.meter_error = None;
            }
            Some("error") if self.meter_on => {
                self.meter_error = v.get("msg").and_then(Value::as_str).map(str::to_string);
            }
            _ => {}
        }
    }

    fn update_engine_status(&mut self, v: &Value) {
        self.update_engine_status_in(v, &models::models_dir());
    }

    fn update_engine_status_in(&mut self, v: &Value, dir: &std::path::Path) {
        self.daemon_engine = v.get("engine").and_then(DaemonEngine::from_value);
        let upgrade = &v["parakeet_upgrade"];
        self.encoder_upgrade = upgrade["label"].as_str().map(str::to_owned);
        let running = upgrade["running"] == true;
        if self.upgrade_running && !running {
            self.refresh_bundles(dir);
        }
        self.upgrade_running = running;
        let watch_device = v["config"]["parakeet_device"] == "cuda" && self.daemon_engine.as_ref().is_some_and(|e| e.engine.starts_with("Parakeet"));
        self.next_engine_poll =
            (running || watch_device || v["engine"]["pending"] == true).then(|| Instant::now() + Duration::from_secs(if running { 1 } else { 3 }));
    }

    fn on_reply(&mut self, tag: Tag, res: Result<Value, String>) {
        let v = match res {
            Ok(v) => v,
            Err(e) => {
                match tag {
                    Tag::Apply => {
                        self.applying = false;
                        self.fail(e, None);
                    }
                    Tag::Reload => self.status = Status::Err(e),
                    Tag::EngineStatus => self.next_engine_poll = Some(Instant::now() + Duration::from_secs(5)),
                    Tag::GetConfig if !self.loaded => self.set_unreadable(e),
                    Tag::History | Tag::HistoryDelete | Tag::HistoryClear => self.history_failed(tag, e),
                    Tag::Sources | Tag::Models if self.online => self.list_failed(e),
                    _ => {}
                }
                return;
            }
        };
        let failure = reply_error(&v);
        match tag {
            // Polling progress must never replace unsaved changes in the form.
            Tag::EngineStatus => self.update_engine_status(&v),
            Tag::GetConfig => match (failure, v.get("config")) {
                (Some((m, _)), _) if !self.loaded => self.set_unreadable(m),
                (Some((m, _)), _) => self.status = Status::Err(m),
                (None, Some(c)) => {
                    self.revision += 1;
                    let (revision, config) = (self.revision, c.clone());
                    self.background(move || {
                        let result = Settings::from_value(config);
                        move |app: &mut App| {
                            if app.revision != revision {
                                return;
                            }
                            match result {
                                Ok(s) => {
                                    if let Some(p) = v.get("path").and_then(Value::as_str) {
                                        app.config_path = PathBuf::from(p);
                                    }
                                    app.update_engine_status(&v);
                                    app.ai_off = v.get("ai_off").and_then(Value::as_str).map(Into::into);
                                    app.set_loaded(s);
                                }
                                Err(e) if !app.loaded => app.set_unreadable(format!("bad config from daemon: {e}")),
                                Err(e) => app.status = Status::Err(format!("bad config from daemon: {e}")),
                            }
                        }
                    });
                }
                _ if !self.loaded => self.set_unreadable("the daemon answers without its settings".into()),
                _ => {}
            },
            // a refusal stays in view, and the window shows what dictation still has
            Tag::Reload => {
                if let Some((m, _)) = failure {
                    self.status = Status::Err(m);
                } else {
                    self.net.request(Tag::GetConfig, json!({"cmd":"get_config"}));
                }
            }
            Tag::Apply => {
                self.applying = false;
                match failure {
                    Some((m, f)) => self.fail(m, f),
                    None => {
                        self.saved = self.sent.take().unwrap_or_else(|| self.edited.clone());
                        // the daemon may have taken over more, such as a change of the file by hand
                        self.net.request(Tag::GetConfig, json!({"cmd":"get_config"}));
                        let model = v.get("reload").and_then(Value::as_str) == Some("model");
                        self.status = Status::Ok(if model { "Applied. The model is reloading." } else { "Applied." }.into());
                    }
                }
            }
            Tag::Sources | Tag::Models if failure.is_some() => self.list_failed(failure.map(|(m, _)| m).unwrap_or_default()),
            Tag::History | Tag::HistoryDelete | Tag::HistoryClear if failure.is_some() => {
                self.history_failed(tag, failure.map(|(m, _)| m).unwrap_or_default());
            }
            Tag::Sources => {
                self.sources = v
                    .get("sources")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .map(|s| Source {
                                name: s.get("name").and_then(Value::as_str).unwrap_or("").into(),
                                description: s.get("description").and_then(Value::as_str).unwrap_or("").into(),
                                is_default: s.get("default").and_then(Value::as_bool).unwrap_or(false),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
            }
            Tag::Models => {
                let s = |x: &Value, k: &str| x.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                let n = |x: &Value, k: &str| x.get(k).and_then(Value::as_u64).unwrap_or(0);
                self.installed = v
                    .get("installed")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(|i| Installed { file: s(i, "file"), size: n(i, "size") }).collect())
                    .unwrap_or_default();
                self.add_installed_bundles();
                self.catalog = CatalogItem::from_reply(&v);
            }
            Tag::History => {
                self.history_error = None;
                self.history = v
                    .get("entries")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .map(|e| {
                                let g = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                                HistoryEntry { id: g("id"), ts: g("ts"), app: g("app"), raw: g("raw"), text: g("text") }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
            }
            Tag::Commands => {
                // ältere Daemons kennen den Befehl nicht: dann bleibt die statische Tabelle
                self.commands = v
                    .get("commands")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(|e| ["de", "en", "effect"].map(|k| e.get(k).and_then(Value::as_str).unwrap_or("").to_string())).collect());
            }
            Tag::HistoryClear => {
                self.history.clear();
                self.history_error = None;
                self.confirm_clear = false;
                // the page shows what is there now, not what should be
                self.request_history();
            }
            Tag::HistoryDelete => self.request_history(),
        }
    }

    /// The list stays as it is: what could not be deleted is still on the disk.
    fn history_failed(&mut self, tag: Tag, why: String) {
        self.confirm_clear = false;
        self.history_error = Some(match tag {
            Tag::HistoryClear => format!("The history was not cleared: {why}"),
            Tag::HistoryDelete => format!("The entry was not deleted: {why}"),
            _ => format!("The history cannot be read: {why}"),
        });
    }

    /// A list for the page (microphones, models) did not come. An error that is already in view may be about a save and stays.
    fn list_failed(&mut self, why: String) {
        if !matches!(self.status, Status::Err(_)) {
            self.status = Status::Err(why);
        }
    }

    fn on_download(&mut self, p: Progress) {
        let finished = !matches!(p.state, DlState::Running | DlState::Waiting);
        let done = matches!(p.state, DlState::Done)
            || (finished && p.id == models::PARAKEET_INT8_ID && models::is_entry_installed_in(models::find(&p.id).unwrap(), &models::models_dir()));
        if let Some(e) = self.downloads.get_mut(&p.id) {
            e.progress = p;
            if finished {
                e.job = None;
            }
        }
        if done {
            if self.online {
                self.net.request(Tag::Models, json!({"cmd":"list_models"}));
                self.net.request(Tag::GetConfig, json!({"cmd":"get_config"}));
            } else {
                self.scan_models_dir();
            }
        }
    }

    pub fn start_download(&mut self, c: &CatalogItem) {
        self.start_download_in(c, downloads::models_dir());
    }

    pub fn start_download_in(&mut self, c: &CatalogItem, dir: PathBuf) {
        // Wie die Seite „Model“: nichts herunterladen, was diese Fassung nicht ausführen kann
        if let Some(reason) = c.spec.and_then(|entry| models::engine_unavailable_here(entry.engine)) {
            self.downloads.insert(
                c.id.clone(),
                DlEntry {
                    progress: Progress { id: c.id.clone(), done: 0, total: c.size, state: DlState::Failed(format!("Not available: {reason}")) },
                    job: None,
                },
            );
            return;
        }
        let job = match c.spec {
            Some(entry) if entry.files.len() > 1 => {
                downloads::start_entry(entry, self.edited.parakeet_device == "cuda", dir, self.net.sender(), self.ctx.clone())
            }
            _ => downloads::start(c.id.clone(), c.url.clone(), c.sha256.clone(), c.size, dir, self.net.sender(), self.ctx.clone()),
        };
        let total = c.spec.map_or(c.size, |entry| entry.disk_bytes_for(models::Memory::system().prefers_fp32(), self.edited.parakeet_device == "cuda"));
        self.downloads.insert(c.id.clone(), DlEntry { progress: Progress { id: c.id.clone(), done: 0, total, state: DlState::Running }, job: Some(job) });
    }

    /// Startet fehlende Downloads aus `entries` in `dir` über `downloads::start` bzw. `start_entry`.
    pub fn start_entries_in(&mut self, entries: &[&'static models::CatalogEntry], dir: &std::path::Path) -> Vec<&'static str> {
        let mut started = Vec::new();
        for &entry in entries {
            if models::is_entry_installed_in(entry, dir) || self.downloads.get(entry.id).is_some_and(|e| e.job.is_some()) {
                continue;
            }
            self.start_download_in(&CatalogItem::from_entry(entry), dir.to_path_buf());
            started.push(entry.id);
        }
        started
    }

    /// Startet fehlende Downloads für Vorgabemodell und Silero-VAD in `dir`.
    pub fn start_default_downloads_in(&mut self, dir: &std::path::Path) -> Vec<&'static str> {
        let missing = models::missing_default_entries_in(dir);
        self.start_entries_in(&missing, dir)
    }

    /// Startet fehlende Downloads für Vorgabemodell und Silero-VAD im Standardverzeichnis.
    pub fn start_default_downloads(&mut self) -> Vec<&'static str> {
        self.start_default_downloads_in(&downloads::models_dir())
    }

    /// Pegel nur messen, solange die Audio-Seite sichtbar und der Daemon da ist.
    fn manage_meter(&mut self, ctx: &egui::Context) {
        let visible = ctx.input(|i| i.viewport().minimized != Some(true)) && self.page == Page::Audio && self.online;
        if visible {
            // Der Daemon schließt das Mikrofon nach 60 s von selbst, deshalb vorher erneuern
            if !self.meter_on || self.meter_sent.elapsed() > Duration::from_secs(45) {
                self.net.meter(true);
                self.meter_on = true;
                self.meter_sent = Instant::now();
                self.level_db = -80.0;
                self.speech = false;
                self.meter_error = None;
            }
            ctx.request_repaint_after(Duration::from_secs(46));
        } else if self.meter_on {
            self.net.meter(false);
            self.meter_on = false;
        }
    }
}

/// Startseite ohne `--page`: `Model`, solange das konfigurierte Modell oder Silero-VAD fehlen.
pub fn default_start_page(config_path: &std::path::Path) -> Page {
    let cfg = store::load(config_path).unwrap_or_default();
    if models::configured_paths_present(&models::expand_tilde(&cfg.model), &models::expand_tilde(&cfg.vad_model)) {
        Page::General
    } else {
        Page::Model
    }
}

/// Erkennung der Download-Ordner anhand der Komponenten, ohne die Dateien beim Anzeigen zu hashen.
fn installed_bundles_in(dir: &std::path::Path) -> Vec<Installed> {
    models::CATALOG
        .iter()
        .filter(|entry| entry.files.len() > 1 && models::is_entry_installed_in(entry, dir))
        .map(|entry| {
            let optional = models::FP32_ENCODER
                .iter()
                .filter_map(|file| dir.join(entry.id).join(file.name).symlink_metadata().ok().filter(|m| m.is_file()).map(|m| m.len()))
                .sum::<u64>();
            Installed { file: entry.id.into(), size: entry.base_bytes() + optional }
        })
        .collect()
}

/// A field of the AI settings, or all of them
fn is_ai_field(path: &str) -> bool {
    path == "ai" || path.starts_with("ai.")
}

/// `profiles[2].name` -> `profiles.2.name`
pub fn normalize_path(p: &str) -> String {
    p.replace('[', ".").replace(']', "")
}

/// Siehe [`App::err_index`]; `errors` hat Schlüssel nach [`normalize_path`].
fn error_index(errors: &HashMap<String, String>, path: &str) -> Option<usize> {
    let prefix = format!("{path}.");
    errors.keys().find_map(|k| k.strip_prefix(&prefix).and_then(|rest| rest.parse().ok()))
}

/// Siehe [`App::err_under`].
fn error_under(errors: &HashMap<String, String>, path: &str) -> Option<String> {
    errors.get(path).cloned().or_else(|| {
        let prefix = format!("{path}.");
        errors.iter().filter(|(k, _)| k.starts_with(&prefix)).min_by(|a, b| a.0.cmp(b.0)).map(|(_, m)| m.clone())
    })
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(m) = self.rx.try_recv() {
            self.handle(m);
        }
        if self.online && self.page == Page::Model {
            if let Some(next) = self.next_engine_poll {
                if Instant::now() >= next {
                    self.next_engine_poll = None;
                    self.net.request(Tag::EngineStatus, json!({"cmd":"get_config"}));
                } else {
                    ctx.request_repaint_after(next.saturating_duration_since(Instant::now()));
                }
            }
        }
        // back from another window, perhaps the one of the AI settings
        let focused = ctx.input(|i| i.focused);
        if focused && !self.focused {
            self.refresh();
        }
        self.focused = focused;
        self.theme.poll(ctx);
        self.manage_meter(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl App {
    fn draw(&mut self, ui: &mut egui::Ui) {
        use egui::{Frame, Margin, Panel};
        settings_language(ui);
        Panel::left("sidebar")
            .exact_size(240.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(th().sidebar).inner_margin(Margin { left: 0, right: 0, top: 32, bottom: 24 }))
            .show(ui, |ui| self.sidebar(ui));

        if !self.online {
            Panel::top("banner").show_separator_line(false).frame(Frame::new().fill(th().raised).inner_margin(Margin::symmetric(48, 12))).show(ui, |ui| {
                ui.horizontal(|ui| {
                    pixel(ui, 8.0, th().soft);
                    let changes = if self.loaded { " Changes apply on the next start." } else { "" };
                    ui.label(body(format!("Daemon not running.{changes}")));
                });
            });
        }

        if let Some(why) = self.notice().map(str::to_string) {
            Panel::top("ai_off").show_separator_line(false).frame(Frame::new().fill(th().raised).inner_margin(Margin::symmetric(48, 12))).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    // next to the first line
                    ui.vertical(|ui| {
                        ui.add_space(6.0);
                        pixel(ui, 8.0, th().error_stroke);
                    });
                    messages(ui, why.clone(), |ui| {
                        let text = ui.add(egui::Label::new(body(why)).wrap());
                        layout_log::note(ui, || "ai_off".into(), &text);
                    });
                });
            });
        }

        egui::CentralPanel::default().frame(Frame::new().fill(th().surface)).show(ui, |ui| {
            let full = ui.max_rect();
            // Auf About gibt es nichts zu speichern
            let bar = if self.page == Page::About { 0.0 } else { self.bar_height };
            let split = full.bottom() - bar;
            let area = |id: &str, top: f32, bottom: f32| {
                let rect = egui::Rect::from_min_max(egui::pos2(full.left() + 48.0, top), egui::pos2(full.right() - 48.0, bottom.max(top)));
                egui::UiBuilder::new().id_salt(id).max_rect(rect)
            };
            // the page before the bar, so that the Tab key goes through the fields first and not from the sidebar to Apply
            ui.scope_builder(area("page", full.top() + 40.0, split), |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    // not `set_max_width(720.0)`: in a narrower window that makes the page wider than its place
                    ui.set_width(ui.available_width().min(720.0));
                    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
                        node.set_role(egui::Role::TabPanel);
                        node.set_label(self.page.label());
                    });
                    self.page_content(ui);
                    self.reveal.show(ui, bar);
                    ui.add_space(24.0);
                });
            });
            // `bar` and not the page: a click on About in the sidebar comes before this, one in the page may leave it
            if bar > 0.0 {
                let r = ui.scope_builder(area("actions", split, full.bottom()), |ui| {
                    ui.add_space(16.0);
                    hairline(ui);
                    ui.add_space(8.0);
                    self.action_bar(ui);
                    ui.add_space(16.0);
                });
                let height = r.response.rect.height();
                if (height - self.bar_height).abs() > 0.5 {
                    self.bar_height = height;
                    ui.ctx().request_repaint();
                }
            }
        });
        layout_log::flush();
        self.theme.painted(ui);
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(0.0);
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            // Logo nach Vorlage V3: Pixelzeichen aus Rollen, Wortmarke als Text (keine Versalien mehr)
            logo(ui, 16.0);
        });
        ui.add_space(24.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut go = None;
        // in a low window the pages scroll, and the line with the state of the daemon keeps its place below them
        let (c, label) = if self.online {
            (th().accent, format!("{} {}", "Daemon running", if self.daemon_state.is_empty() { String::new() } else { format!("({})", self.daemon_state) }))
        } else {
            (th().soft, "Daemon stopped".to_string())
        };
        let label = label.trim().to_owned();
        let status = ui.painter().layout(label.clone(), egui::FontId::proportional(Size::Small.px()), th().soft, ui.available_width() - 48.0);
        let height = (ui.available_height() - (status.size().y + 6.0).max(36.0)).max(40.0);
        egui::ScrollArea::vertical().id_salt("nav").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
            tab_list(ui);
            for p in Page::ALL {
                let item = sidebar_item(ui, p.label(), self.page == p);
                layout_log::note(ui, || format!("nav:{}", p.arg()), &item);
                if self.page == p && self.nav_shown.replace(p) != Some(p) {
                    // clear of the edge, where the list fades out
                    ui.scroll_to_rect_animation(item.rect.expand(16.0), None, egui::style::ScrollAnimation::none());
                }
                if item.clicked() {
                    go = Some(p);
                }
            }
            self.reveal_nav.show(ui, 0.0);
            ui.add_space(6.0);
        });
        if let Some(p) = go {
            self.goto(p);
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            // The bottom-up layout needs the full height before it places the horizontal row.
            ui.spacing_mut().interact_size.y = status.size().y.max(ui.spacing().interact_size.y);
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                ui.add_space(0.0);
                pixel(ui, 8.0, c);
                announce(&ui.add(egui::Label::new(small(label)).wrap()));
            });
        });
    }

    fn action_bar(&mut self, ui: &mut egui::Ui) {
        // in full and above the buttons: its end often says what to do. While nothing is loaded, it stands above the page
        if let (Status::Err(m), true) = (&self.status, self.loaded) {
            messages(ui, m, |ui| {
                let r = ui.add(egui::Label::new(text(m, Size::Small, egui::FontFamily::Proportional, th().error)).wrap());
                announce(&r);
                layout_log::note(ui, || "status.error".into(), &r);
            });
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let dirty = self.dirty();
            let apply = primary_button(ui, "Apply", dirty && !self.applying);
            layout_log::note(ui, || "apply".into(), &apply);
            if apply.clicked() {
                self.apply();
            }
            let revert = ui.add_enabled_ui(dirty, |ui| secondary_button(ui, "Revert")).inner;
            layout_log::note(ui, || "revert".into(), &revert);
            if revert.clicked() {
                self.revert();
            }
            match self.status.clone() {
                Status::Err(_) => {}
                Status::Ok(m) if !dirty => {
                    pixel(ui, 8.0, th().accent);
                    announce(&ui.label(small(m)));
                }
                _ if dirty => {
                    pixel(ui, 8.0, th().soft);
                    announce(&ui.label(small("Unsaved changes")));
                }
                _ => {}
            }
        });
    }

    fn page_content(&mut self, ui: &mut egui::Ui) {
        if !self.loaded && self.page != Page::About {
            if self.unreadable.is_some() {
                let intro = "The settings could not be read, so there is nothing to show or to change here. The reason is above. As soon as it is corrected, this page shows the settings when you come back to this window.";
                page_header(ui, self.page.label(), intro);
                let again = secondary_button(ui, "Try again");
                layout_log::note(ui, || "unreadable.again".into(), &again);
                if again.clicked() {
                    self.refresh();
                }
            } else {
                ui.label(secondary("Loading settings…"));
            }
            return;
        }
        match self.page {
            Page::General => pages::general::show(self, ui),
            Page::Audio => pages::audio::show(self, ui),
            Page::Model => pages::model::show(self, ui),
            Page::Recognition => pages::recognition::show(self, ui),
            Page::Overlay => pages::overlay::show(self, ui),
            Page::Commands => pages::commands::show(self, ui),
            Page::Vocabulary => pages::vocabulary::show(self, ui),
            Page::Profiles => pages::profiles::show(self, ui),
            Page::Ai => pages::ai::show(self, ui),
            Page::Tools => pages::tools::show(self, ui),
            Page::History => pages::history::show(self, ui),
            Page::About => pages::about::show(self, ui),
        }
    }
}

/// Seitenleisten-Eintrag wie `.dp-row` im Panel von `dictate-ui`: Zeile 40 px, 12 px eingerückt, Ecken 8; aktiv und
/// beim Hover Akzent 16 % darunter und Text statt Nebentext, aktiv dazu ein 7-px-Akzentpixel vor dem Text.
fn sidebar_item(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    // Keep the text between the marker and the right inset, including at double font size.
    let width = ui.available_width();
    let title = ui.painter().layout(label.to_owned(), egui::FontId::proportional(Size::Body.px()), th().soft, (width - 55.0).max(1.0));
    let (cell, resp) = ui.allocate_exact_size(egui::vec2(width, (title.size().y + 4.0).max(40.0)), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    tab_state(&resp, label, active);
    let rect = cell.shrink2(egui::vec2(12.0, 0.0));
    let t = th();
    let p = ui.painter();
    let hot = active || resp.hovered();
    if hot {
        p.rect_filled(rect, CONTROL, t.accent_a(ROW_FILL));
    }
    let x = cell.left() + 24.0;
    if active {
        let px = egui::Rect::from_center_size(egui::pos2(x + 3.5, rect.center().y), egui::vec2(7.0, 7.0));
        p.rect_filled(px, egui::CornerRadius::same(1), t.accent);
    }
    let color = if hot { t.text } else { t.soft };
    p.galley_with_override_text_color(egui::pos2(x + 19.0, rect.center().y - title.size().y / 2.0), title, color);
    if resp.has_focus() {
        p.rect_stroke(rect, CONTROL, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn model_reply_adds_builtin_bundle_and_keeps_legacy_downloads() {
        let reply = json!({"catalog": [
            {"id":"legacy", "url":"https://example.test/legacy.bin", "sha256":"", "size":5},
            {"id":"parakeet-tdt-0.6b-v3-int8", "url":"https://example.test/ignored.bin"}
        ]});
        let catalog = CatalogItem::from_reply(&reply);
        assert_eq!(catalog.len(), 2);
        let legacy = &catalog[0];
        assert!(!legacy.has_checksum());
        assert_eq!(legacy.target_name().as_deref(), Some("legacy.bin"));
        let bundle = &catalog[1];
        assert!(bundle.has_checksum());
        assert_eq!(bundle.target_name().as_deref(), Some("parakeet-tdt-0.6b-v3-int8"));
        assert_eq!(bundle.spec.unwrap().files.len(), 4);
        assert_eq!(bundle.size, bundle.spec.unwrap().disk_bytes());
        assert!(CatalogItem::from_reply(&json!({"ok":false})).is_empty());
    }

    #[test]
    fn installed_bundle_needs_every_expected_component() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-installed-bundle-{}", std::process::id())));
        let entry = models::find("parakeet-tdt-0.6b-v3-int8").unwrap();
        let target = dir.join(entry.id);
        let stage = dir.join(format!(".{}.part-1-0", entry.id));
        std::fs::create_dir_all(&stage).unwrap();
        for file in entry.files {
            std::fs::File::create(stage.join(file.name)).unwrap().set_len(file.size).unwrap();
        }
        assert!(installed_bundles_in(&dir).is_empty());
        std::fs::rename(stage, &target).unwrap();
        assert_eq!(installed_bundles_in(&dir)[0].file, entry.id);
        let vocab = target.join("vocab.txt");
        std::fs::write(&vocab, b"wrong size").unwrap();
        assert!(installed_bundles_in(&dir).is_empty());
        std::fs::remove_file(vocab).unwrap();
        assert!(installed_bundles_in(&dir).is_empty());
    }

    #[test]
    fn list_errors_reach_the_field_and_the_entry() {
        // so meldet der Daemon Fehler in Listen (`Config::validate`), so legt `fail` sie ab
        let errors: HashMap<String, String> =
            [(normalize_path("actions.terminal_classes[7]"), "empty".to_string()), (normalize_path("profiles[1].match_class[0]"), "empty class".to_string())]
                .into();
        assert_eq!(error_under(&errors, "actions.terminal_classes").as_deref(), Some("empty"));
        assert_eq!(error_index(&errors, "actions.terminal_classes"), Some(7));
        assert_eq!(error_under(&errors, "profiles.1.match_class").as_deref(), Some("empty class"));
        assert_eq!(error_index(&errors, "profiles.1.match_class"), Some(0));
        assert_eq!(error_under(&errors, "profiles.0.match_class"), None);
        assert_eq!(error_under(&errors, "actions.terminal"), None, "only whole path segments match");
        assert_eq!(error_index(&errors, "actions.prompts"), None);
    }

    #[test]
    fn every_page_opens_by_name() {
        for p in Page::ALL {
            assert_eq!(Page::from_arg(p.label().to_lowercase().split(' ').next().unwrap()), Some(p));
        }
        assert_eq!(Page::from_arg("actions"), Some(Page::Tools));
        assert_eq!(Page::from_arg("palette"), Some(Page::Tools));
        assert_eq!(Page::from_arg("diagnose"), Some(Page::Tools));
        assert_eq!(Page::from_arg("voice"), Some(Page::Commands));
    }

    /// What could not be deleted stays in the list, and the page says why, also when the daemon does not answer at all.
    #[test]
    fn a_history_that_was_not_cleared_stays_in_view() {
        let dir = TestDir::new("dictate-history-error");
        for refused in [Ok(json!({"ok": false, "error": "Permission denied"})), Err("no answer".to_string())] {
            let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::History);
            let mut settings = Settings::default();
            settings.features.history = true;
            app.set_loaded(settings);
            app.online = true;
            app.on_reply(Tag::History, Ok(json!({"ok": true, "entries": [{"id": "1", "ts": "", "app": "", "raw": "a", "text": "a"}]})));
            app.confirm_clear = true;
            for tag in [Tag::HistoryClear, Tag::HistoryDelete, Tag::History] {
                app.on_reply(tag, refused.clone());
                assert_eq!((app.history.len(), app.confirm_clear), (1, false));
                let page = drawn(&mut app, pages::history::show);
                assert!(page.contains(app.history_error.as_ref().unwrap()), "{page}");
            }
            app.on_reply(Tag::HistoryClear, Ok(json!({"ok": true})));
            assert!(app.history.is_empty() && app.history_error.is_none());
        }
    }

    /// The answer of the daemon after a save may hold more than this window asked for (a file changed by hand): that is taken
    /// over, and what the user has changed in the meantime stays unsaved in the form.
    #[test]
    fn a_new_state_of_the_daemon_keeps_only_unsaved_changes() {
        let dir = TestDir::new("dictate-merge");
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
        app.set_loaded(Settings::default());
        app.edited.threads = 5;
        app.sent = Some(app.edited.clone());
        app.edited.typing.trailing_space = !app.saved.typing.trailing_space;
        app.on_reply(Tag::Apply, Ok(json!({"ok": true, "reload": "live"})));
        let mut now = app.saved.clone();
        assert_eq!(now.threads, 5);
        assert_eq!(app.edited.changes(&app.saved).keys().collect::<Vec<_>>(), ["typing"]);
        now.typing.delay_ms = 9;
        now.language = "en".into();
        app.on_reply(Tag::GetConfig, Ok(json!({"ok": true, "config": now.to_value()})));
        assert_eq!((app.edited.language.as_str(), app.edited.threads), ("en", 5));
        // the section with the change waits: its request names what the change started from, so the daemon keeps the 9
        let r = app.edited.request(&app.saved);
        assert_eq!(r["config"].as_object().unwrap().keys().collect::<Vec<_>>(), ["typing"]);
        assert_eq!(r["config"]["typing"]["delay_ms"], r["base"]["typing"]["delay_ms"]);
        assert_eq!(crate::config::merge_changes(&r["base"], &r["config"], &json!({"typing": now.typing})).unwrap()["typing"]["delay_ms"], 9);
        assert_ne!(app.edited.typing.trailing_space, app.saved.typing.trailing_space);
    }

    /// A look at the files while rows are being filled in: a row without a name, a second one with the same name and the order
    /// of new rows stay as they are, whether nothing has changed, another section or the same one.
    #[test]
    fn a_look_at_the_files_keeps_rows_that_are_being_filled_in() {
        let dir = TestDir::new("dictate-unfinished-rows");
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::Vocabulary);
        app.config_path = dir.join("config.toml");
        let file = |language: &str, terms: &str| {
            let text = format!("language = \"{language}\"\n[vocabulary]\nterms = [{terms}]\nreplacements = {{ m = \"1\" }}\n");
            std::fs::write(dir.join("config.toml"), text).unwrap();
        };
        file("it", "");
        app.on_connected(false);
        for (from, to) in [("z", "2"), ("m", "3"), ("", "4"), ("a", "5")] {
            app.edited.vocabulary.replacements.push((from.into(), to.into()));
        }
        let rows = app.edited.vocabulary.replacements.clone();
        app.refresh();
        assert_eq!(app.edited.vocabulary.replacements, rows, "nothing has changed");
        file("en", "");
        app.refresh();
        assert_eq!((app.edited.language.as_str(), &app.edited.vocabulary.replacements), ("en", &rows), "another section has changed");
        file("en", "\"theirs\"");
        app.refresh();
        assert_eq!(app.edited.vocabulary.replacements, rows, "the same section has changed");

        // saving keeps what the other one has written in the same section, and so does a revert
        app.edited.vocabulary.replacements.retain(|(from, _)| from == "a" || from == "z");
        app.apply();
        assert!(matches!(app.status, Status::Ok(_)), "{:?}", app.status);
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!((&app.saved.vocabulary.terms, &app.saved.vocabulary.replacements), (&vec!["theirs".into()], &vec![pair("a", "5"), pair("z", "2")]));
        app.edited.vocabulary.terms.push("mine".into());
        file("en", "\"later\"");
        app.refresh();
        assert_eq!(app.edited.vocabulary.terms, ["theirs", "mine"]);
        app.revert();
        assert_eq!((&app.edited.vocabulary.terms, app.dirty()), (&vec!["later".into()], false), "the file as it is now");
    }

    /// The text that `page` draws.
    pub(super) fn drawn(app: &mut App, page: fn(&mut App, &mut egui::Ui)) -> String {
        fn collect(shape: &egui::Shape, out: &mut String) {
            match shape {
                egui::Shape::Text(t) => *out += &format!("{}\n", t.galley.text()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let mut out = String::new();
        for _ in 0..2 {
            let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(860.0, 6000.0));
            let mut full = app.ctx.clone().run_ui(egui::RawInput { screen_rect: Some(rect), ..Default::default() }, |ui| page(app, ui));
            full.textures_delta.clear(); // nothing is painted here
            out.clear();
            full.shapes.iter().for_each(|c| collect(&c.shape, &mut out));
        }
        out
    }

    /// The page AI shows what holds, but no key and no path of one, also if the key stands where the path or the address belongs.
    #[test]
    fn no_page_shows_a_key_in_the_wrong_place() {
        let dir = TestDir::new("dictate-key-place");
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::Ai);
        app.config_path = dir.join("config.toml");
        let ai = "[features]\nai = true\n[ai]\npreset = \"custom\"\nprovider = \"openai\"\n";
        // the model as well: an older version saved a key there
        let wrong = "api_key_file = \"sk-PRIVATE-1\"\nendpoint = \"https://ai.example/v1?key=sk-PRIVATE-2\"\nmodel = \"sk-PRIVATE-3\"\n";
        std::fs::write(&app.config_path, format!("{ai}{wrong}")).unwrap();
        app.on_connected(false);
        let page = drawn(&mut app, pages::ai::show);
        assert!(page.contains("ai.example") && page.contains("looks like an API key") && !page.contains("PRIVATE"), "{page}");
        assert!(app.err("ai").is_none() && matches!(app.status, Status::None));
    }

    /// The window of the AI settings writes `ai.toml` while this one is open: the next look at the files takes it over, also
    /// for the page Profiles, and keeps what is not saved here. This window never writes it.
    #[test]
    fn what_the_ai_window_saves_appears_here() {
        let dir = TestDir::new("dictate-ai-follows");
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::Ai);
        app.config_path = dir.join("config.toml");
        std::fs::write(&app.config_path, "language = \"it\"\n[ai]\nprovider = \"anthropic\"\npreset = \"anthropic\"\n").unwrap();
        app.on_connected(false);
        app.edited.features.ai = true;
        app.fail("is required".into(), Some("ai.model".into()));
        assert_eq!(app.ai_errors(), ["AI settings, Model: is required"]);
        assert!(drawn(&mut app, pages::ai::show).contains("AI settings, Model: is required"));
        app.refresh();
        assert_eq!(app.ai_errors().len(), 1, "nothing has changed yet");

        let ai = "schema_version = 2\nprovider = \"openai\"\npreset = \"openai\"\nmodel = \"m\"\nmodes = { mine = \"Do it.\" }\n";
        std::fs::write(dir.join("ai.toml"), ai).unwrap();
        app.handle(Msg::ToolWindowClosed(Tool::Text, true));
        assert!(app.edited.mode_names().contains(&"mine".to_string()) && drawn(&mut app, pages::ai::show).contains("api.openai.com"));
        assert!(app.edited.features.ai && app.dirty(), "the change here is still there and not saved");
        assert!(app.ai_errors().is_empty() && matches!(app.status, Status::None), "the reason of the refusal is gone");
        app.apply();
        assert!(matches!(app.status, Status::Ok(_)), "{:?}", app.status);
        assert_eq!(std::fs::read_to_string(dir.join("ai.toml")).unwrap(), ai);

        // a mistake in the file is named and changes nothing here, and the message goes with the mistake
        let good = std::fs::read_to_string(&app.config_path).unwrap();
        std::fs::write(&app.config_path, "threads = 999\n").unwrap();
        app.refresh();
        assert!(matches!(app.status, Status::Err(_)) && app.edited.language == "it");
        std::fs::write(&app.config_path, &good).unwrap();
        app.refresh();
        assert!(matches!(app.status, Status::None));
        // a file that is gone does not turn the window into the defaults
        std::fs::remove_file(&app.config_path).unwrap();
        app.refresh();
        assert_eq!((app.saved.language.as_str(), app.edited.language.as_str()), ("it", "it"));
    }

    /// Without the program the page says so, and the switch works all the same.
    #[test]
    fn without_the_ai_program_the_page_says_what_is_missing() {
        let dir = TestDir::new("dictate-ai-missing");
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::Ai);
        app.config_path = dir.join("config.toml");
        app.on_connected(false);
        assert!(drawn(&mut app, pages::ai::show).contains("dictate-text is not installed"));
        app.open_tool(Tool::Text);
        assert!(!app.tool_window(Tool::Text).is_open());
        assert!(drawn(&mut app, pages::tools::show).contains("dictate-actions is not installed"));
        app.edited.features.ai = true;
        app.apply();
        assert!(store::load(&app.config_path).unwrap().features.ai, "{:?}", app.status);
    }

    /// A lost `ai.toml` is no mistake that stops the window, but it says why the AI does nothing: with the text of the daemon,
    /// and without one from the files.
    #[test]
    fn the_window_says_why_ai_is_off() {
        let dir = TestDir::new("dictate-ai-off");
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
        app.config_path = dir.join("config.toml");
        std::fs::write(&app.config_path, "[features]\nai = true\n[ai]\nprovider = \"anthropic\"\n").unwrap();
        app.on_connected(false);
        assert_eq!(app.ai_notice(), None);

        std::fs::write(dir.join("ai.toml.lock"), "written once").unwrap();
        app.load_offline();
        let why = app.ai_notice().unwrap().to_string();
        assert!(why.contains(&dir.join("ai.toml").display().to_string()) && why.contains("ai.toml.lock"), "{why}");
        assert!(matches!(app.status, Status::None), "and the rest works");

        // who does not use AI reads it on its page only
        app.edited.features.ai = false;
        assert_eq!(app.ai_notice(), None);
        app.page = Page::Ai;
        assert_eq!(app.ai_notice(), Some(why.as_str()));
        (app.page, app.edited.features.actions) = (Page::General, true);
        assert_eq!(app.ai_notice(), Some(why.as_str()));

        let config = app.saved.to_value();
        app.on_reply(Tag::GetConfig, Ok(json!({"ok": true, "config": config, "ai_off": "AI is off: because"})));
        assert_eq!(app.ai_notice(), Some("AI is off: because"));
        app.on_reply(Tag::GetConfig, Ok(json!({"ok": true, "config": config})));
        assert_eq!(app.ai_notice(), None);
    }

    #[test]
    fn progress_poll_preserves_unsaved_model_and_ends_on_completion() {
        let dir = TestDir::new("dictate-progress");
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::Model);
        app.edited.model = "not-yet-applied".into();
        let entry = models::find(models::PARAKEET_INT8_ID).unwrap();
        let target = dir.join(entry.id);
        std::fs::create_dir(&target).unwrap();
        for file in entry.files {
            std::fs::File::create(target.join(file.name)).unwrap().set_len(file.size).unwrap();
        }
        app.installed = installed_bundles_in(&dir);
        assert_eq!(app.installed[0].size, entry.base_bytes());
        for file in models::FP32_ENCODER {
            std::fs::File::create(target.join(file.name)).unwrap().set_len(file.size).unwrap();
        }
        for running in [true, false, false] {
            let reply = json!({"config": {}, "parakeet_upgrade":{"label":"fp32","running":running}});
            if running {
                app.on_reply(Tag::EngineStatus, Ok(reply));
            } else {
                app.update_engine_status_in(&reply, &dir);
                assert_eq!(app.installed.len(), 1);
                assert_eq!(app.installed[0].size, entry.base_bytes() + models::FP32_BYTES);
                // Repeated terminal replies must not trigger another scan.
                let _ = std::fs::remove_file(target.join(models::FP32_ENCODER[0].name));
            }
            assert_eq!(app.next_engine_poll.is_some(), running);
            assert_eq!(app.encoder_upgrade.as_deref(), Some("fp32"));
            assert_eq!(app.edited.model, "not-yet-applied");
        }
    }

    #[test]
    fn builtin_catalog_loads_without_daemon() {
        let builtin = CatalogItem::builtin();
        assert_eq!(builtin.len(), models::CATALOG.len());
        for (item, entry) in builtin.iter().zip(models::CATALOG) {
            assert_eq!(item.id, entry.id);
            assert_eq!(item.size, entry.disk_bytes());
            assert!(item.has_checksum(), "{}", item.id);
            assert!(item.target_name().is_some(), "{}", item.id);
            assert_eq!(item.spec.map(|s| s.id), Some(entry.id));
        }

        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-gui-offline-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
        app.config_path = dir.join("config.toml");
        assert_eq!(app.catalog.len(), models::CATALOG.len());
        app.catalog.clear();
        app.on_connected(false);
        assert!(app.loaded);
        assert!(!app.online);
        assert_eq!(app.catalog.len(), models::CATALOG.len());
        assert!(app.catalog.iter().any(|item| item.id == models::default_model_id()));
        assert!(app.catalog.iter().any(|item| item.id == models::SILERO_VAD_ID));
    }

    #[test]
    fn start_entries_in_downloads_model_and_vad_over_downloads_start() {
        use sha2::{Digest, Sha256};
        use std::io::{Read, Write};

        let serve = |body: Vec<u8>| -> u16 {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf);
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = stream.write_all(&body);
                }
            });
            port
        };
        let sha_hex = |b: &[u8]| -> String { b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join("") };
        let digest = |b: &[u8]| -> &'static str { Box::leak(sha_hex(&Sha256::digest(b)).into_boxed_str()) };

        let p1 = serve(b"encoder".to_vec());
        let p2 = serve(b"vocab".to_vec());
        let pv = serve(b"silero-vad".to_vec());
        let bundle_entry: &'static models::CatalogEntry = Box::leak(Box::new(models::CatalogEntry {
            id: "default-bundle-fixture",
            files: Box::leak(Box::new([
                models::CatalogFile {
                    name: "encoder-model.int8.onnx",
                    url: Box::leak(format!("http://127.0.0.1:{p1}/encoder-model.int8.onnx").into_boxed_str()),
                    sha256: digest(b"encoder"),
                    size: 7,
                },
                models::CatalogFile {
                    name: "vocab.txt",
                    url: Box::leak(format!("http://127.0.0.1:{p2}/vocab.txt").into_boxed_str()),
                    sha256: digest(b"vocab"),
                    size: 5,
                },
            ])),
            // Ein Ordner mit mehreren Dateien wie Parakeet, aber ohne dessen Engine: der Download läuft in jeder Fassung
            engine: models::Engine::Whisper,
            ..*models::find(models::PARAKEET_INT8_ID).unwrap()
        }));
        let vad_entry: &'static models::CatalogEntry = Box::leak(Box::new(models::CatalogEntry {
            id: "silero-fixture",
            files: Box::leak(Box::new([models::CatalogFile {
                name: "ggml-silero-fixture.bin",
                url: Box::leak(format!("http://127.0.0.1:{pv}/ggml-silero-fixture.bin").into_boxed_str()),
                sha256: digest(b"silero-vad"),
                size: 10,
            }])),
            ..*models::default_vad_entry()
        }));

        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-gui-default-dl-{}", std::process::id())));
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::Model);
        let entries = [bundle_entry, vad_entry];
        assert_eq!(app.start_entries_in(&entries, &dir), vec!["default-bundle-fixture", "silero-fixture"]);
        // Solange beide laufen, startet ein zweiter Aufruf nichts doppelt.
        assert!(app.start_entries_in(&entries, &dir).is_empty());

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(msg) = app.rx.recv_timeout(Duration::from_millis(50)) {
                app.handle(msg);
            }
            let finished = entries.iter().all(|e| matches!(app.downloads.get(e.id), Some(d) if matches!(d.progress.state, DlState::Done) && d.job.is_none()));
            if finished {
                break;
            }
        }
        for entry in entries {
            let dl = app.downloads.get(entry.id).unwrap();
            assert!(matches!(dl.progress.state, DlState::Done), "{}: {:?}", entry.id, dl.progress.state);
            assert!(dl.job.is_none());
            assert!(models::is_entry_installed_in(entry, &dir), "{}", entry.id);
        }
        assert!(dir.join(bundle_entry.id).join(".dictate-verified.json").is_file());
        assert!(dir.join(".ggml-silero-fixture.bin.dictate-verified.json").is_file());
        assert!(app.start_entries_in(&entries, &dir).is_empty());

        // Sind Vorgabemodell und Silero-VAD schon vorhanden, startet auch start_default_downloads_in nichts.
        for entry in [models::default_entry(), models::default_vad_entry()] {
            let base = if entry.files.len() > 1 {
                let sub = dir.join(entry.id);
                std::fs::create_dir_all(&sub).unwrap();
                sub
            } else {
                dir.to_path_buf()
            };
            for file in entry.files {
                std::fs::File::create(base.join(file.name)).unwrap().set_len(file.size).unwrap();
            }
        }
        assert!(app.start_default_downloads_in(&dir).is_empty());
    }

    #[test]
    fn default_start_page_opens_model_until_configured_models_exist() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-gui-start-page-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        let model = dir.join("model.bin");
        let vad = dir.join("vad.bin");
        let cfg = dir.join("config.toml");
        std::fs::write(&cfg, format!("model = \"{}\"\nvad_model = \"{}\"\n", model.display(), vad.display())).unwrap();
        assert_eq!(default_start_page(&cfg), Page::Model);
        std::fs::write(&model, b"model").unwrap();
        assert_eq!(default_start_page(&cfg), Page::Model);
        std::fs::write(&vad, b"vad").unwrap();
        assert_eq!(default_start_page(&cfg), Page::General);
    }

    #[test]
    fn startup_check_verifies_existing_files_and_reports_each_entry() {
        use sha2::Digest as _;
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-gui-selfcheck-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        let body: &[u8] = b"a model that was downloaded before the receipts existed";
        let file = models::CatalogFile {
            name: "ggml-selfcheck.bin",
            url: "https://huggingface.co/fixture",
            sha256: Box::leak(model_verification::hex(&sha2::Sha256::digest(body)).into_boxed_str()),
            size: body.len() as u64,
        };
        let entries: &'static [models::CatalogEntry] =
            Box::leak(Box::new([models::CatalogEntry { id: "selfcheck", files: Box::leak(Box::new([file])), ..*models::find("silero-v5.1.2").unwrap() }]));
        std::fs::write(dir.join(file.name), body).unwrap();

        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::Model);
        app.start_verification_in(entries, dir.to_path_buf());
        assert_eq!(app.verify.get("selfcheck"), Some(&Verify::Pending), "the label says Verifying until the thread reports");
        let rx_msg = app.rx.recv_timeout(Duration::from_secs(10)).expect("the check reports back");
        app.handle(rx_msg);
        assert_eq!(app.verify.get("selfcheck"), Some(&Verify::Done(model_verification::Verdict::Verified)));
        assert!(model_verification::verified_against(&dir.join(file.name), &entries[0]));

        // Ein zweites Fenster (oder ein Neustart) hasht nichts mehr: kein Eintrag wartet
        let mut again = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::Model);
        again.start_verification_in(entries, dir.to_path_buf());
        assert!(again.verify.is_empty());
    }

    #[test]
    fn parakeet_download_is_refused_without_onnx() {
        if models::onnx_available() {
            return;
        }
        let mut app = App::with_context(egui::Context::default(), PathBuf::from("/nonexistent/dictate.sock"), Page::Model);
        let parakeet = CatalogItem::from_entry(models::find(models::PARAKEET_INT8_ID).unwrap());
        app.start_download_in(&parakeet, std::env::temp_dir().join("dictate-never-created"));
        let entry = &app.downloads[models::PARAKEET_INT8_ID];
        assert!(entry.job.is_none());
        assert!(matches!(&entry.progress.state, DlState::Failed(m) if m.contains("no ONNX support")));
    }

    /// One frame of the smallest window. Returns what is drawn: each shape and the part of the window in which it shows.
    fn frame(app: &mut App, events: Vec<egui::Event>) -> Vec<egui::epaint::ClippedShape> {
        let screen_rect = Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(820.0, 560.0)));
        let input = egui::RawInput { screen_rect, events, focused: true, ..Default::default() };
        let mut full = app.ctx.clone().run_ui(input, |ui| app.draw(ui));
        full.textures_delta.clear();
        full.shapes
    }

    /// The focus moves with one frame, the page after it, and once more if the bar has grown.
    fn settle(app: &mut App) -> Vec<egui::epaint::ClippedShape> {
        (0..6).map(|_| frame(app, vec![])).last().unwrap()
    }

    fn small_window(page: Page) -> (TestDir, App) {
        let dir = TestDir::new(&format!("dictate-small-{}", page.arg()));
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), page);
        let mut s = Settings::default();
        s.vocabulary.terms = (0..40).map(|i| format!("term {i}")).collect();
        s.vocabulary.replacements = vec![("a".into(), "b".into()), ("".into(), "c".into())];
        s.blocklist = (0..20).map(|i| format!("phrase {i}")).collect();
        s.typing.keyboard_only_app_ids = vec!["one".into(), "two".into()];
        s.actions.terminal_classes = (0..20).map(|i| format!("terminal-{i}")).collect();
        s.profiles = (0..3).map(|i| dto::Profile { name: format!("p{i}"), match_class: vec!["a".into(), "b".into()], ..Default::default() }).collect();
        app.set_loaded(s);
        settle(&mut app);
        (dir, app)
    }

    #[test]
    fn history_exposes_only_the_focused_entry_as_tab_scrolls() {
        let (_dir, mut app) = small_window(Page::History);
        app.ctx.enable_accesskit();
        app.online = true;
        app.edited.features.history = true;
        app.history = (1..=12)
            .map(|i| HistoryEntry {
                id: i.to_string(),
                ts: "2026-01-02T03:04".into(),
                app: format!("Editor-{i:02}"),
                text: format!("Example-{i:02}"),
                raw: format!("Original-{i:02}"),
            })
            .collect();
        let tree = |app: &mut App| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(820.0, 560.0))),
                focused: true,
                ..Default::default()
            };
            app.ctx.clone().run_ui(input, |ui| app.draw(ui)).platform_output.accesskit_update.unwrap()
        };
        settle(&mut app);
        let first = format!("{:?}", tree(&mut app));
        assert!(!first.contains("Example-") && !first.contains("Original-") && !first.contains("Editor-12"));
        let mut read = Vec::new();
        for _ in 0..80 {
            frame(&mut app, vec![egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
            settle(&mut app);
            let update = tree(&mut app);
            let Some((_, focus)) = update.nodes.iter().find(|(id, _)| *id == update.focus) else { continue };
            if !focus.label().is_some_and(|l| l.starts_with("History entry ")) {
                let exposed = format!("{update:?}");
                assert!(!exposed.contains("Example-") && !exposed.contains("Original-"));
                continue;
            }
            let number = read.len() + 1;
            assert!(focus.label().unwrap().ends_with(&format!("2026-01-02 03:04 Editor-{number:02}")));
            assert_eq!(focus.description().unwrap(), format!("Example-{number:02}"));
            let exposed = format!("{update:?}");
            // The focused row may have both a description and a selectable text run.
            assert!(!exposed.replace(&format!("Example-{number:02}"), "").contains("Example-"));
            assert!(!exposed.contains("Original-"));
            read.push(number);
            if number == app.history.len() {
                app.history_show = "raw".into();
                let raw = format!("{:?}", tree(&mut app));
                assert!(raw.contains("Original-12") && !raw.contains("Example-") && !raw.contains("Editor-01"));
                break;
            }
        }
        assert_eq!(read.len(), app.history.len());
    }

    #[test]
    fn sidebar_reserves_space_for_wrapped_titles_and_status() {
        let (_dir, mut app) = small_window(Page::Commands);
        app.online = true;
        app.daemon_state = "waiting for the next command ".repeat(2);
        let shapes = settle(&mut app);
        let status = shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with("Daemon running") => Some(t),
                _ => None,
            })
            .expect("daemon status");
        assert!(status.galley.rows.len() > 1);
        let bounds = status.visual_bounding_rect();
        assert!(bounds.right() <= 240.0 && bounds.bottom() <= 540.0, "{bounds:?}");
        let _ = app.ctx.run_ui(Default::default(), |ui| {
            ui.set_width(240.0);
            let item = sidebar_item(ui, &"Voice commands ".repeat(5), true);
            assert!(item.rect.height() > 40.0);
        });
    }

    #[test]
    fn every_page_has_a_named_tab_with_its_selection_state() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let output = ctx.run_ui(Default::default(), |ui| {
            tab_list(ui);
            for page in Page::ALL {
                sidebar_item(ui, page.label(), page == Page::Audio);
            }
        });
        let tree = output.platform_output.accesskit_update.unwrap();
        let tabs: Vec<_> = tree.nodes.iter().filter(|(_, n)| n.role() == egui::Role::Tab).map(|(_, n)| (n.label(), n.is_selected())).collect();
        // The flat update comes from an IdMap. Its iteration order is independent of the tab order.
        assert_eq!(tabs.len(), Page::ALL.len());
        for page in Page::ALL {
            assert!(tabs.contains(&(Some(page.label()), Some(page == Page::Audio))), "{}", page.label());
        }
    }

    /// The way out stands at the end of a message, so the line at the bottom shows all of it, also in the smallest window, and the buttons
    /// stay in the window.
    #[test]
    fn a_long_message_at_the_bottom_is_shown_in_full() {
        fn texts(s: &egui::Shape, out: &mut Vec<(String, bool, egui::Rect)>) {
            match s {
                egui::Shape::Text(t) => out.push((t.galley.text().into(), t.galley.elided, t.visual_bounding_rect())),
                egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        let (_dir, mut app) = small_window(Page::General);
        let low = app.bar_height;
        let m = format!("{} is gone, nothing saved. Put it back, or delete the other file too and open this window again", "/a/long/path".repeat(12));
        app.status = Status::Err(m.clone());
        let mut found = Vec::new();
        settle(&mut app).iter().for_each(|c| texts(&c.shape, &mut found));
        assert!(app.bar_height > low, "the bar grows with the message");
        for wanted in [m.as_str(), "Apply"] {
            let (_, elided, place) = found.iter().find(|(t, ..)| t == wanted).expect(wanted);
            assert!(!elided && place.bottom() <= 560.0 && place.right() <= 820.0, "{wanted}: {place:?}");
        }
    }

    /// However long the messages are, above the page and below it: the page keeps its place and the buttons stay in the window. The
    /// message scrolls by itself, and the next one starts at its top.
    #[test]
    fn a_very_long_message_leaves_the_page_usable() {
        fn texts(s: &egui::Shape, clip: egui::Rect, out: &mut Vec<(String, egui::Rect, egui::Rect)>) {
            match s {
                egui::Shape::Text(t) => out.push((t.galley.text().into(), t.visual_bounding_rect(), clip)),
                egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, clip, out)),
                _ => {}
            }
        }
        let drawn = |shapes: &[egui::epaint::ClippedShape], wanted: &str| {
            let mut found = Vec::new();
            shapes.iter().for_each(|c| texts(&c.shape, c.clip_rect, &mut found));
            let (_, place, clip) = found.into_iter().find(|(t, ..)| t.starts_with(wanted)).expect(wanted);
            (place, clip)
        };
        let (_dir, mut app) = small_window(Page::General);
        app.ai_off = Some(format!("above {}", "word ".repeat(2000)));
        app.page = Page::Ai;
        app.status = Status::Err(format!("below {}", "word ".repeat(2000)));
        let shapes = settle(&mut app);
        let most = 560.0 / 4.0;
        for wanted in ["above", "below"] {
            let (place, clip) = drawn(&shapes, wanted);
            assert!(place.height() > 560.0 && clip.height() <= most + 8.0, "{wanted}: {place:?} in {clip:?}");
            assert!(place.top() >= clip.top() - 1.0, "{wanted} starts at its top");
        }
        let (apply, _) = drawn(&shapes, "Apply");
        assert!(apply.bottom() <= 560.0, "{apply:?}");
        assert!(app.bar_height < 560.0 / 2.0, "the page keeps more than half of the window: {}", app.bar_height);
        // the wheel over the message moves the message
        let top = drawn(&shapes, "below").0.top();
        let at = egui::pos2(500.0, 560.0 - app.bar_height + 60.0);
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -120.0),
            modifiers: Default::default(),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        };
        frame(&mut app, vec![egui::Event::PointerMoved(at)]);
        frame(&mut app, vec![wheel]);
        // egui spreads the wheel over several frames, and the rest would move the next message
        (0..10).for_each(|_| drop(settle(&mut app)));
        let shapes = settle(&mut app);
        assert!(drawn(&shapes, "below").0.top() < top - 50.0);
        // another message starts at its top
        app.status = Status::Err(format!("other {}", "word ".repeat(2000)));
        let shapes = settle(&mut app);
        let (place, clip) = drawn(&shapes, "other");
        assert!(place.top() >= clip.top() - 1.0);
    }

    /// Whether something is drawn in view, inside the page, for which `find` gives a place.
    fn on_the_page(app: &App, shapes: &[egui::epaint::ClippedShape], find: &dyn Fn(&egui::Shape) -> Option<egui::Rect>) -> bool {
        fn any(s: &egui::Shape, ok: &dyn Fn(&egui::Shape) -> bool) -> bool {
            ok(s) || matches!(s, egui::Shape::Vec(v) if v.iter().any(|s| any(s, ok)))
        }
        let page = egui::Rect::from_min_max(egui::pos2(240.0, 0.0), egui::pos2(820.0, 560.0 - app.bar_height));
        shapes.iter().any(|c| any(&c.shape, &|s| find(s).is_some_and(|r| page.intersect(c.clip_rect).contains_rect(r))))
    }

    /// Whatever dictation refuses, Apply leads to the field: to its page, to the profile and to the entry of a list. Also when the
    /// user has gone to another page meanwhile.
    #[test]
    fn a_refused_save_shows_the_field_in_the_smallest_window() {
        // the setting, and whether a field with a red frame has to be in view (a choice between chips has none)
        let fields = [
            ("language", Page::General, false),
            ("region", Page::General, false),
            ("typing.delay_ms", Page::General, true),
            ("typing.output", Page::General, false),
            ("typing.keyboard_only_app_ids[1]", Page::General, true),
            ("support_url", Page::General, true),
            ("max_gain_db", Page::Audio, true),
            ("model", Page::Model, true),
            ("vad_model", Page::Model, true),
            ("threads", Page::Model, true),
            ("idle_unload_s", Page::Model, true),
            ("step_ms", Page::Recognition, true),
            ("commit_silence_ms", Page::Recognition, true),
            ("max_phrase_ms", Page::Recognition, true),
            ("final_beam_size", Page::Recognition, true),
            ("max_listen_s", Page::Recognition, true),
            ("initial_prompt", Page::Recognition, true),
            ("blocklist[15]", Page::Recognition, true),
            ("overlay.position", Page::Overlay, false),
            ("overlay.max_width", Page::Overlay, true),
            ("overlay.opacity", Page::Overlay, false),
            ("overlay.bottom_margin", Page::Overlay, true),
            ("history.max_entries", Page::History, true),
            ("history.retention_days", Page::History, true),
            ("vocabulary.terms[25]", Page::Vocabulary, true),
            ("vocabulary.replacements", Page::Vocabulary, true),
            ("profiles[2].name", Page::Profiles, true),
            ("profiles[1].match_class[1]", Page::Profiles, true),
            ("profiles[2].punctuation", Page::Profiles, false),
            ("profiles[2].language", Page::Profiles, true),
            ("profiles[2].model", Page::Profiles, true),
            ("profiles[2].ai_mode", Page::Profiles, false),
            ("ai.model", Page::Ai, false),
            ("actions.terminal_classes[12]", Page::Tools, true),
        ];
        let mut wrong = vec![];
        for (field, page, framed) in fields {
            let from = if page == Page::Vocabulary { Page::General } else { Page::Vocabulary };
            let (_dir, mut app) = small_window(from);
            app.on_reply(Tag::Apply, Ok(json!({"ok": false, "error": format!("{field}: REFUSED"), "field": field})));
            let shapes = settle(&mut app);
            let message = |s: &egui::Shape| match s {
                egui::Shape::Text(t) if t.galley.text().ends_with("REFUSED") => Some(t.visual_bounding_rect()),
                _ => None,
            };
            let red = |s: &egui::Shape| match s {
                egui::Shape::Rect(r) if r.stroke.color == th().error_stroke => Some(r.rect),
                _ => None,
            };
            let seen = on_the_page(&app, &shapes, if framed { &red } else { &message });
            // the message calls the setting as the page does
            let Status::Err(shown) = app.status.clone() else { panic!("{field}: {:?}", app.status) };
            let name = shown.strip_suffix(": REFUSED").unwrap();
            let label = name.split(", ").filter(|p| !p.starts_with("Profile ") && !p.starts_with("entry ")).collect::<Vec<_>>().join(", ");
            let labelled = drawn(&mut app, |app, ui| app.page_content(ui)).lines().any(|l| l == label);
            if page != Page::Ai && !labelled || app.err_under(&normalize_path(field)) != Some(shown.clone()) {
                wrong.push(format!("{field}: {shown:?} names no field of the page"));
            }
            if app.page != page || !seen || page == Page::Profiles && !field.contains(&format!("[{}]", app.profile_sel)) {
                wrong.push(format!("{field}: page {:?}, in view: {seen}", app.page));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn regression_duplicate_rows_survive_apply() {
        let dir = TestDir::new("duplicate-replacements");
        for online in [false, true] {
            let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
            app.config_path = dir.join("config.toml");
            let text = "[vocabulary.replacements]\nalias = \"Alpha\"\n";
            std::fs::write(&app.config_path, text).unwrap();
            app.on_connected(false);
            app.online = online;
            app.edited.vocabulary.replacements.push(("alias".into(), "Beta".into()));
            app.apply();
            assert!(app.err("vocabulary.replacements").is_some());
            assert_eq!(app.edited.vocabulary.replacements.len(), 2);
            assert!(!app.applying);
            assert_eq!(std::fs::read_to_string(&app.config_path).unwrap(), text);
        }
    }

    /// A replacement without a search text is refused as any other empty entry, with and without a daemon, and nothing is saved.
    #[test]
    fn a_replacement_without_a_search_text_is_refused() {
        let dir = TestDir::new("dictate-empty-replacement");
        for empty in ["", "  "] {
            let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
            app.config_path = dir.join("config.toml");
            let text = "[vocabulary.replacements]\na = \"b\"\n";
            std::fs::write(&app.config_path, text).unwrap();
            app.on_connected(false);
            app.edited.vocabulary.replacements.push((empty.into(), "c".into()));
            let sent = app.edited.request(&app.saved);
            assert_eq!(sent["config"]["vocabulary"]["replacements"][empty], "c", "the daemon gets the row and refuses it");
            app.apply();
            assert_eq!((app.page, app.err("vocabulary.replacements").is_some()), (Page::Vocabulary, true), "{:?}", app.status);
            assert_eq!(app.edited.vocabulary.replacements.len(), 2, "the row stays");
            assert_eq!(std::fs::read_to_string(&app.config_path).unwrap(), text);
        }
    }

    /// Dictation does not start without the `dictate.toml` that it has written. Whoever has the window open then reads all of the
    /// reason, with the ways out, and a save does not write the old file again.
    #[test]
    fn a_lost_dictate_file_is_explained_in_full() {
        let dir = TestDir::new("dictate-lost-own-file");
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
        app.config_path = dir.join("config.toml");
        std::fs::write(&app.config_path, "threads = 3\n").unwrap();
        app.on_connected(false);
        app.edited.threads = 5;
        std::fs::write(dir.join("dictate.toml.lock"), "written once").unwrap();
        app.refresh();
        let why = app.notice().unwrap().to_string();
        assert!(why.contains("dictate.toml is missing. Put it back, or delete") && why.contains("dictate.toml.lock too"), "{why}");
        assert_eq!((app.saved.threads, app.edited.threads), (3, 5), "what was read and changed before stays");
        app.apply();
        assert!(matches!(&app.status, Status::Err(e) if e.contains("dictate.toml is missing") && e.contains("Nothing saved")), "{:?}", app.status);
        assert!(app.notice().is_some(), "the reason stays in full after a refused save");
        assert_eq!(std::fs::read_to_string(&app.config_path).unwrap(), "threads = 3\n");
        std::fs::remove_file(dir.join("dictate.toml.lock")).unwrap();
        app.revert();
        assert_eq!((app.notice(), app.saved.threads, app.edited.threads), (None, 3, 3));
    }

    /// Text on the screen, one line for each piece.
    fn on_screen(app: &mut App) -> String {
        fn collect(shape: &egui::Shape, out: &mut String) {
            match shape {
                egui::Shape::Text(t) => *out += &format!("{}\n", t.galley.text()),
                egui::Shape::Vec(all) => all.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let mut out = String::new();
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 860.0)));
        let mut full = app.ctx.clone().run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| app.draw(ui));
        full.textures_delta.clear(); // nothing is painted here
        full.shapes.iter().for_each(|s| collect(&s.shape, &mut out));
        out
    }

    /// The settings could not be read when the window was opened, neither from the files nor from the daemon: what it holds then is
    /// nobody's configuration. Nothing can be edited, and the first state that is read counts as a whole. Before, the defaults
    /// counted as read: a term added to the empty list replaced the list in the repaired file.
    #[test]
    fn a_window_that_has_read_nothing_replaces_nothing() {
        const GOOD: &str =
            "threads = 3\nblocklist = [\"one\", \"two\"]\n[vocabulary]\nterms = [\"Tokio\"]\n[[profiles]]\nname = \"mail\"\nmatch_class = [\"thunderbird\"]\n";
        type Step = fn(&std::path::Path);
        let cases: [(&str, Step, Step); 4] = [
            (
                "dictate.toml is missing",
                |d| {
                    std::fs::write(d.join("config.toml"), "threads = 1\n").unwrap();
                    std::fs::write(d.join("dictate.toml.lock"), "written once").unwrap();
                },
                |d| std::fs::write(d.join("dictate.toml"), format!("schema_version = 2\n{GOOD}")).unwrap(),
            ),
            (
                "dictate.toml has a mistake",
                |d| {
                    std::fs::write(d.join("config.toml"), "threads = 1\n").unwrap();
                    std::fs::write(d.join("dictate.toml"), format!("schema_version = 2\n{GOOD}threads = = 1\n")).unwrap();
                },
                |d| std::fs::write(d.join("dictate.toml"), format!("schema_version = 2\n{GOOD}")).unwrap(),
            ),
            (
                "config.toml has a mistake",
                |d| std::fs::write(d.join("config.toml"), format!("{GOOD}threads = = 1\n")).unwrap(),
                |d| std::fs::write(d.join("config.toml"), GOOD).unwrap(),
            ),
            (
                // not `chmod 000`, which does not keep root out
                "config.toml cannot be read",
                |d| std::fs::create_dir(d.join("config.toml")).unwrap(),
                |d| {
                    std::fs::remove_dir(d.join("config.toml")).unwrap();
                    std::fs::write(d.join("config.toml"), GOOD).unwrap();
                },
            ),
        ];
        for (case, damage, repair) in cases {
            for daemon in [false, true] {
                let what = format!("{case}, repaired {}", if daemon { "with the daemon running again" } else { "without a daemon" });
                let dir = TestDir::new("dictate-read-nothing");
                let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::Vocabulary);
                app.config_path = dir.join("config.toml");
                damage(dir.path());
                app.on_connected(false);

                let shown = on_screen(&mut app);
                assert!(!app.loaded && app.notice().is_some(), "{what}");
                assert!(shown.contains("could not be read") && !shown.contains("Loading") && !shown.contains("Changes apply"), "{what}: {shown}");
                assert!(!shown.contains("Replacements"), "{what}: a field to edit");
                app.apply();
                assert!(!matches!(app.status, Status::Ok(_)), "{what}: {:?}", app.status);
                app.refresh();
                assert!(!app.loaded && app.notice().is_some(), "{what}: a second look changes nothing");

                repair(dir.path());
                if daemon {
                    let config = store::load(&app.config_path).unwrap().to_value();
                    app.on_connected(true);
                    let path = app.config_path.display().to_string();
                    app.on_reply(Tag::GetConfig, Ok(json!({"ok": true, "config": config, "path": path, "schema": 2})));
                } else {
                    app.refresh();
                }
                assert!(app.loaded && app.notice().is_none() && !app.dirty(), "{what}");
                assert_eq!((app.saved.blocklist.len(), app.saved.vocabulary.terms.len(), app.saved.profiles.len(), app.saved.threads), (2, 1, 1, 3), "{what}");
                assert!(on_screen(&mut app).contains("Replacements"), "{what}");

                app.edited.blocklist.push("three".into());
                app.edited.vocabulary.terms.push("Serde".into());
                if daemon {
                    let sent = app.edited.request(&app.saved)["config"].clone();
                    assert_eq!((&sent["blocklist"], &sent["vocabulary"]["terms"]), (&json!(["one", "two", "three"]), &json!(["Tokio", "Serde"])), "{what}");
                    assert!(sent.get("profiles").is_none(), "{what}: {sent}");
                } else {
                    app.apply();
                    assert!(matches!(app.status, Status::Ok(_)), "{what}: {:?}", app.status);
                    let now = store::load(&app.config_path).unwrap();
                    assert_eq!(
                        (now.blocklist.join(" "), now.vocabulary.terms.join(" "), now.profiles.len(), now.threads),
                        ("one two three".into(), "Tokio Serde".into(), 1, 3),
                        "{what}"
                    );
                }
            }
        }
    }

    /// The same when the daemon is there and does not give its settings, or something that this window cannot read.
    #[test]
    fn a_daemon_that_gives_no_settings_locks_the_window() {
        let answers = [
            Err("the daemon does not answer".to_string()),
            Ok(json!({"ok": false, "error": "no settings here"})),
            Ok(json!({"ok": true})),
            Ok(json!({"ok": true, "config": {"threads": "many"}})),
        ];
        for answer in answers {
            let dir = TestDir::new("dictate-daemon-no-settings");
            let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::Vocabulary);
            app.config_path = dir.join("config.toml");
            app.on_connected(true);
            assert!(on_screen(&mut app).contains("Loading"));
            app.on_reply(Tag::GetConfig, answer.clone());
            let shown = on_screen(&mut app);
            assert!(!app.loaded && app.notice().is_some() && shown.contains("could not be read") && !shown.contains("Replacements"), "{answer:?}: {shown}");
            app.on_reply(Tag::GetConfig, Ok(json!({"ok": true, "config": {"blocklist": ["one"]}})));
            assert!(app.loaded && app.notice().is_none() && !app.dirty() && matches!(app.status, Status::None), "{answer:?}: {:?}", app.status);
            assert_eq!(app.saved.blocklist, ["one"]);

            // a window that has read them once keeps them
            app.on_reply(Tag::GetConfig, answer.clone());
            assert!(app.loaded && on_screen(&mut app).contains("Replacements"), "{answer:?}");
        }
    }

    /// A refusal reads the same from the daemon, which begins with the key of its file, and from the check without a daemon.
    #[test]
    fn a_refusal_names_the_field_and_counts_from_one() {
        let dir = TestDir::new("dictate-refusal-names");
        let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
        app.config_path = dir.join("config.toml");
        std::fs::write(&app.config_path, "blocklist = [\"a\"]\n").unwrap();
        app.on_connected(false);
        app.edited.blocklist.push(String::new());
        app.apply();
        let expected = Status::Err("Blocklist, entry 2: must not be empty".into());
        assert_eq!((&app.status, app.page), (&expected, Page::Recognition));
        app.on_reply(Tag::Apply, Ok(json!({"ok": false, "error": "blocklist[1]: must not be empty", "field": "blocklist[1]"})));
        assert_eq!(app.status, expected);
        for (field, name) in [
            ("profiles[2].match_class[0]", "Profile 3, App IDs, entry 1"),
            ("profiles[0].name", "Profile 1, Name"),
            ("actions.terminal_classes[7]", "Terminal classes, entry 8"),
            ("ai.api_key_file", "AI settings, API key file"),
            ("ai.mode_models.to_de", "AI settings, Mode to_de, model"),
            ("palette.model", "Palette settings, Model"),
            ("of.a.later.version[3]", "of.a.later.version[3]"),
        ] {
            app.on_reply(Tag::Apply, Ok(json!({"ok": false, "error": format!("{field}: is wrong"), "field": field})));
            assert_eq!(app.status, Status::Err(format!("{name}: is wrong")));
        }
        // the whole list, changed here and in the file
        app.goto(Page::General);
        app.on_reply(Tag::Apply, Ok(json!({"ok": false, "error": "profiles: is wrong", "field": "profiles"})));
        assert_eq!((&app.status, app.page), (&Status::Err("Profiles: is wrong".into()), Page::Profiles));
        // no setting, only a message
        app.on_reply(Tag::Apply, Ok(json!({"ok": false, "error": "busy"})));
        assert_eq!(app.status, Status::Err("busy".into()));
    }

    /// Every number of the configuration at the lowest or at the highest value that dictation takes, found by asking its check.
    fn numbers_at_their_limits(highest: bool) -> Vec<(String, Value)> {
        let defaults = crate::config::defaults().config.clone();
        let mut connection = crate::config::Connection::open().unwrap();
        let mut valid = |at: &str, v: &Value| {
            let mut c = defaults.clone();
            *c.pointer_mut(at).unwrap() = v.clone();
            connection.request::<Value>(dictate_protocol::window::Request::Validate(c)).is_ok()
        };
        let mut found = vec![];
        let mut open = vec![(String::new(), &defaults)];
        while let Some((at, v)) = open.pop() {
            if let Value::Object(m) = v {
                open.extend(m.iter().map(|(k, v)| (format!("{at}/{k}"), v)));
            } else if let Some(mut good) = v.as_u64() {
                let mut refused = if highest { u64::from(u32::MAX) } else { 0 };
                if valid(&at, &json!(refused)) {
                    good = refused;
                }
                while good.abs_diff(refused) > 1 {
                    let mid = good.min(refused) + good.abs_diff(refused) / 2;
                    *(if valid(&at, &json!(mid)) { &mut good } else { &mut refused }) = mid;
                }
                assert!(good < u64::from(u32::MAX), "{at} has no upper limit");
                found.push((at, json!(good)));
            } else if v.is_number() {
                let (end, beyond) = if highest { (1.0, 1.01) } else { (0.0, -0.01) };
                assert!(valid(&at, &json!(end)) && !valid(&at, &json!(beyond)), "{at}");
                found.push((at, json!(end)));
            }
        }
        found
    }

    /// The fields offer exactly what dictation takes. A wider one would offer what is refused, and a narrower one would change a
    /// valid number as soon as its page is drawn, which the next Apply saves.
    #[test]
    fn number_fields_offer_exactly_what_dictation_takes() {
        for highest in [false, true] {
            let numbers = numbers_at_their_limits(highest);
            let settings = serde_json::to_value(Settings::default()).unwrap();
            // these have a field in this window; the others are only passed through
            let fields = numbers.iter().filter(|(at, v)| {
                settings.pointer(at).is_some() && v.is_u64() && !["/ai", "/actions", "/palette", "/diagnose"].iter().any(|p| at.starts_with(p))
            });
            let (dir, mut far) = (TestDir::new("dictate-number-limits"), settings.clone());
            let fields: Vec<_> = fields.collect();
            assert_eq!(fields.len(), 13, "{fields:?}");
            for (at, _) in &fields {
                *far.pointer_mut(at).unwrap() = if highest { json!(u32::MAX) } else { json!(0) };
            }
            let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
            app.set_loaded(serde_json::from_value(far).unwrap());
            show_all_pages(&mut app);
            let shown = app.edited.to_value(); // a field takes a value beyond its limits to the nearest one
            for (at, v) in fields {
                assert_eq!(shown.pointer(at), Some(v), "{at}");
            }
        }
    }

    fn show_all_pages(app: &mut App) {
        for page in Page::ALL {
            app.goto(page);
            for _ in 0..2 {
                let screen_rect = Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(860.0, 6000.0)));
                let mut full = app.ctx.clone().run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| app.draw(ui));
                full.textures_delta.clear();
            }
        }
    }

    /// Valid numbers at their limits stay as they are when all pages have been looked at and another setting is applied, without
    /// the daemon (the window writes the file) and with it (the daemon merges what the window sends).
    #[test]
    fn looking_and_applying_changes_no_other_setting() {
        for own in ["config.toml", "dictate.toml"] {
            for highest in [false, true] {
                let dir = TestDir::new("dictate-limits-apply");
                let config = dir.join("config.toml");
                let mut sections = std::collections::BTreeMap::<&str, String>::new();
                let numbers = numbers_at_their_limits(highest);
                for (at, v) in &numbers {
                    let (section, key) = at[1..].split_once('/').unwrap_or(("", &at[1..]));
                    *sections.entry(section).or_default() += &format!("{key} = {v}\n");
                }
                let mut text = if own == "config.toml" { String::new() } else { "schema_version = 2\n".into() };
                for (section, lines) in &sections {
                    // `dictate.toml` holds the settings of dictation only
                    if own == "config.toml" || !["ai", "actions", "palette", "diagnose"].contains(section) {
                        text += &if section.is_empty() { lines.clone() } else { format!("[{section}]\n{lines}") };
                    }
                }
                std::fs::write(dir.join(own), text).unwrap();
                let before = store::load(&config).unwrap();
                let mut app = App::with_context(egui::Context::default(), dir.join("missing.sock"), Page::General);
                app.config_path = config.clone();
                app.on_connected(false);
                show_all_pages(&mut app);
                assert!(!app.dirty(), "{own}: {:?}\n{:?}", app.saved, app.edited);

                app.edited.typing.trailing_space ^= true;
                let mut expected = before.clone();
                expected.typing.trailing_space ^= true;
                let r = app.edited.request(&app.saved);
                // the window writes every setting as dictation does, or a change would look like one on both sides
                assert_eq!(Settings::from_value(before.to_value()).unwrap().to_value(), before.to_value(), "{own}");
                let section = |c: &Settings| json!({"typing": c.to_value()["typing"]});
                assert_eq!(crate::config::merge_changes(&r["base"], &r["config"], &section(&before)), Ok(section(&expected)), "{own}");
                app.apply();
                assert!(matches!(app.status, Status::Ok(_)), "{:?}", app.status);
                let after = store::load(&config).unwrap();
                assert_eq!(after, expected, "{own}");
                if own == "config.toml" {
                    let json = after.to_value();
                    numbers.iter().for_each(|(at, v)| assert_eq!(json.pointer(at), Some(v), "{at}"));
                }
            }
        }
    }

    /// In the smallest window the Tab key never leads out of sight, neither in the sidebar nor in a page, forwards or backwards.
    #[test]
    fn the_focus_stays_in_view_in_the_smallest_window() {
        let mut hidden = vec![];
        for page in Page::ALL {
            let (_dir, mut app) = small_window(page);
            for shift in [false, true] {
                let modifiers = if shift { egui::Modifiers::SHIFT } else { Default::default() };
                let mut seen = std::collections::HashSet::new();
                for step in 0..150 {
                    frame(&mut app, vec![egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers }]);
                    settle(&mut app);
                    let Some(r) = app.ctx.memory(|m| m.focused()).and_then(|id| app.ctx.read_response(id)) else { continue };
                    if !seen.insert(r.id) {
                        break;
                    }
                    if !r.interact_rect.contains_rect(r.rect.shrink(1.0)) {
                        hidden.push(format!("{page:?}, shift {shift}, step {step}: {:?} shows {:?}", r.rect, r.interact_rect));
                    }
                }
                assert!(seen.len() >= Page::ALL.len(), "{page:?}: {} elements", seen.len());
            }
        }
        assert!(hidden.is_empty(), "{hidden:#?}");
    }

    /// The window can open with a page whose entry is below the edge: it is in view all the same, above the line with the state.
    #[test]
    fn the_entry_of_the_open_page_is_in_view() {
        for page in [Page::General, Page::History, Page::About] {
            let (_dir, mut app) = small_window(page);
            let shapes = settle(&mut app);
            let place = |text: &str| {
                shapes.iter().find_map(|c| match &c.shape {
                    egui::Shape::Text(t) if t.galley.text() == text && t.pos.x < 240.0 => {
                        let r = t.visual_bounding_rect();
                        c.clip_rect.contains_rect(r).then_some(r)
                    }
                    _ => None,
                })
            };
            let (entry, state) = (place(page.label()), place("Daemon stopped"));
            assert!(entry.is_some_and(|e| state.is_some_and(|s| e.bottom() < s.top() && s.bottom() <= 560.0)), "{page:?}: {entry:?} {state:?}");
        }
    }
}
