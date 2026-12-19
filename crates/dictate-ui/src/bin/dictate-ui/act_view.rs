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

//! View of the text actions in the panel (PLAN-wayland.md 3.3 and 6d point 2), content per state of the automaton
//! `ui::panel`; the shell of the window is `dictate-gtk-panel` (phase 1, block 9c of `PLAN-phase-1-core-split.md` split
//! it from this view, which was part of `panel.rs` before). Like `diag_view.rs` and `pal_view.rs`.
//!
//! Text der Markierung und der Antwort nie loggen.

use crate::link::Msg;
use crate::panel::{chip, clear, clickable, hbox, label, markup, vbox, PanelUi, Source, UiEv, NO_HYPHENS};
use crate::ui::markdown::{self, Block};
use crate::ui::panel::{noun, plural, ItemKind, Panel, Phase, Source as TextSource};
use gtk::prelude::*;
use gtk::{glib, pango};
use std::collections::HashMap;
use std::time::Duration;
use tracing::debug;

impl PanelUi {
    /// Inhalt der Textaktionen ganz neu aufbauen
    pub fn render(&mut self, p: &Panel) {
        let phase_changed = self.begin(Source::Actions, format!("{:?}", p.phase));
        if p.phase != Phase::Working {
            self.stop_secs();
        }
        let title = match (p.phase, &p.action) {
            (Phase::Working | Phase::Result, Some(a)) => a.label.clone(),
            (Phase::Error, Some(a)) if p.err.as_ref().is_some_and(|e| e.retry) => a.label.clone(),
            _ => match p.source {
                TextSource::Selection => "Text actions",
                TextSource::Question => "Ask",
                TextSource::Clipboard => "Explain clipboard",
            }
            .to_string(),
        };
        self.set_title(&title);
        match p.phase {
            Phase::Closed => {}
            Phase::Grabbing => {
                let what = match p.source {
                    TextSource::Selection => "Reading the selection…",
                    TextSource::Question => "Checking the question…",
                    TextSource::Clipboard => "Reading the clipboard…",
                };
                self.body.append(&label(what, &["dp-soft"]));
            }
            Phase::Select => self.render_select(p),
            Phase::Working => self.render_working(p),
            Phase::Result => self.render_result(p),
            Phase::Error => self.render_error(p),
        }
        if self.lock_off() && p.phase != Phase::Closed {
            let l = label(
                &format!("Lock detection is off: the {} and the answer are not cleared when the screen locks.", noun(p.source)),
                &["dp-meta", "dp-error"],
            );
            l.set_margin_top(12);
            self.body.append(&l);
            debug!("panel: lock detection off notice shown");
        }
        self.render_buttons(p);
        if let Some(h) = &self.hint {
            h.set_text(&select_hint(p));
        }
        // Beim Zustandswechsel passt sich die Höhe an; beim Start der Arbeit schrumpft sie nicht (die Antwort wächst
        // gleich wieder hinein)
        self.finish(p.active.as_deref(), phase_changed, phase_changed && p.phase != Phase::Working);
    }

    fn render_select(&mut self, p: &Panel) {
        let Some(g) = &p.grab else { return };
        let soft = self.palette.on_surface_variant.hex();
        let info = if p.source == TextSource::Question {
            format!("<b>Your question</b><span foreground=\"{soft}\">, {}</span>", plural(g.chars, "character", "characters"))
        } else {
            let from = match p.source {
                TextSource::Clipboard => " from the clipboard".to_string(),
                _ => p.target.app_id.as_deref().map(|a| format!(" from {a}")).unwrap_or_default(),
            };
            format!(
                "<b>{}</b><span foreground=\"{soft}\">, {}{}</span>",
                plural(g.chars, "character", "characters"),
                plural(g.lines, "line", "lines"),
                markdown::esc(&from)
            )
        };
        self.body.append(&markup(&info, &[]));
        if !g.any_allowed() && !g.secret.is_empty() {
            let b = vbox(8);
            b.add_css_class("dp-secret");
            b.set_margin_top(16);
            b.append(&label("Nothing was sent", &["dp-strong"]));
            for k in &g.secret {
                b.append(&label(&secret_name(k), &["dp-error"]));
            }
            let why = match (p.source, g.cloud) {
                (TextSource::Question, _) => format!(
                    "Your AI server is in the cloud ({}), so a question with a secret is not sent. Ask again without the secret, or switch to a local server.",
                    g.host
                ),
                (TextSource::Clipboard, _) => format!(
                    "Your AI server is in the cloud ({}), so clipboard text with a secret is not sent. Copy the text without the secret, or switch to a local server.",
                    g.host
                ),
                (TextSource::Selection, true) => format!(
                    "Your AI server is in the cloud ({}), so actions are off for selections with secrets. Select the text without the secret, or switch to a local server.",
                    g.host
                ),
                (TextSource::Selection, false) => {
                    "Actions are off for selections with secrets (Settings › Actions › Privacy). Select the text without the secret.".to_string()
                }
            };
            b.append(&label(&why, &["dp-soft"]));
            self.body.append(&b);
            return;
        }
        let where_ = if g.cloud {
            format!("Sends to <b>{}</b> when you pick an action", markdown::esc(&g.host))
        } else {
            format!("Runs on <b>{}</b>", markdown::esc(&g.host))
        };
        let w = markup(&where_, &["dp-soft"]);
        w.set_margin_top(4);
        self.body.append(&w);
        if !g.secret.is_empty() {
            let names: Vec<String> = g.secret.iter().map(|k| secret_name(k)).collect();
            let l = label(&format!("Contains: {}. It stays on this machine.", names.join(", ")), &["dp-soft"]);
            l.set_margin_top(4);
            self.body.append(&l);
        }
        let pv = vbox(4);
        pv.add_css_class("dp-preview");
        pv.set_margin_top(16);
        pv.append(&label(&g.preview, &[]));
        let shown = g.preview.lines().count() as u64;
        if g.lines > shown {
            pv.append(&label(&plural(g.lines - shown, "more line", "more lines"), &["dp-meta"]));
        }
        self.body.append(&pv);
        if g.actions.is_empty() {
            self.body.append(&label("No actions configured. Open Settings › Actions.", &["dp-soft"]));
        }
        let items = p.items();
        for (replace, head) in [(false, "Answer in this panel"), (true, "Replace the selection")] {
            let list: Vec<_> = g.actions.iter().filter(|a| a.replaces() == replace).collect();
            if list.is_empty() {
                continue;
            }
            let base = group_model(&list);
            let h = hbox(8);
            h.add_css_class("dp-group");
            let hl = label(&head.to_uppercase(), &[]);
            hl.set_hexpand(true);
            h.append(&hl);
            h.append(&label(&base, &["dp-meta"]));
            self.body.append(&h);
            for a in list {
                let id = format!("action:{}", a.name);
                let Some(it) = items.iter().find(|i| i.id == id) else { continue };
                let row = hbox(16);
                row.add_css_class("dp-row");
                if !it.enabled {
                    row.add_css_class("disabled");
                }
                row.append(&chip(&a.key));
                let l = label(&a.label, &[]);
                l.set_hexpand(true);
                l.set_valign(gtk::Align::Center);
                row.append(&l);
                if !a.allowed {
                    row.append(&label("Blocked", &["dp-meta"]));
                } else if !a.model.is_empty() && a.model != base {
                    row.append(&label(&a.model, &["dp-meta"]));
                }
                if it.enabled {
                    clickable(&row, &id, &self.tx);
                }
                self.items.insert(id, row.clone().upcast());
                self.body.append(&row);
            }
        }
        let l = label(&select_hint(p), &["dp-meta"]);
        l.set_margin_top(16);
        self.body.append(&l);
        self.hint = Some(l);
    }

    /// Frage der Palette über der Antwort: eine Zeile, gekürzt, damit klar ist, worauf geantwortet wird (Lua
    /// `question_line`)
    fn question_line(&self, p: &Panel) {
        if p.source != TextSource::Question || p.question.trim().is_empty() {
            return;
        }
        let mut q = p.question.split_whitespace().collect::<Vec<_>>().join(" ");
        if q.chars().count() > 160 {
            let mut cut: String = q.chars().take(157).collect();
            cut.push('…');
            dictate_guard::wipe(&mut q);
            q = cut;
        }
        let l = label(&q, &["dp-soft"]);
        l.set_margin_bottom(16);
        self.body.append(&l);
        dictate_guard::wipe(&mut q);
    }

    fn render_working(&mut self, p: &Panel) {
        let Some(a) = &p.action else { return };
        let g = p.grab.as_ref();
        self.question_line(p);
        let title = if a.replaces() || a.name.starts_with("mode:") {
            format!("Rewriting {}", plural(g.map_or(0, |g| g.chars), "character", "characters"))
        } else if p.text.is_empty() {
            "Waiting for the answer".to_string()
        } else {
            "Answering".to_string()
        };
        let row = hbox(16);
        let t = label(&title, &["dp-soft"]);
        t.set_hexpand(true);
        row.append(&t);
        let secs = label("", &["dp-meta"]);
        row.append(&secs);
        self.body.append(&row);
        self.secs = Some(secs);
        self.update_secs(p);
        self.start_secs();
        let doc = vbox(0);
        doc.set_margin_top(16);
        self.body.append(&doc);
        self.doc = Some(doc);
        self.fill_doc(p, true);
    }

    /// Sekunden im Kopf (Sekundentakt)
    pub fn update_secs(&self, p: &Panel) {
        if let (Some(l), Some(t0)) = (&self.secs, p.run_started) {
            let host = p.grab.as_ref().map(|g| g.host.as_str()).unwrap_or("");
            l.set_text(&format!("{host} · {} s", t0.elapsed().as_secs()));
        }
    }

    fn render_result(&mut self, p: &Panel) {
        self.question_line(p);
        let replace = p.result_output.as_deref() == Some("replace");
        let head = if replace {
            label(if !p.diff.is_empty() && p.show_marks { "NEW TEXT, CHANGES MARKED" } else { "NEW TEXT" }, &["dp-group-accent"])
        } else {
            let model =
                p.action.as_ref().map(|a| a.model.clone()).filter(|m| !m.is_empty()).or_else(|| p.grab.as_ref().map(|g| g.model.clone())).unwrap_or_default();
            markup(&format!("Answer from <b>{}</b>", markdown::esc(&model)), &["dp-soft"])
        };
        self.body.append(&head);
        let doc = vbox(0);
        doc.set_margin_top(16);
        self.body.append(&doc);
        self.doc = Some(doc);
        self.fill_doc(p, false);
        if p.truncated {
            self.body.append(&label("Cut at the length limit.", &["dp-meta"]));
        } else if let Some(n) = &p.note {
            self.body.append(&label(n, &["dp-meta"]));
        }
        if replace {
            let app = p.target.app_id.clone().unwrap_or_else(|| "the window".into());
            let hint = match p.replace_blocker() {
                Some(why) => why.to_string(),
                None => format!("Replaces the selection in {app}. Keep that window focused after the panel closes."),
            };
            let l = label(&hint, &["dp-meta"]);
            l.set_margin_top(12);
            self.body.append(&l);
        }
        if let Some(n) = &p.notice {
            let l = label(n, &["dp-error"]);
            l.set_margin_top(12);
            self.body.append(&l);
        }
    }

    fn render_error(&mut self, p: &Panel) {
        let Some(e) = &p.err else { return };
        let t = label(&e.title, &[if e.neutral { "dp-strong" } else { "dp-error" }]);
        self.body.append(&t);
        if let Some(b) = &e.body {
            let l = label(b, &["dp-soft"]);
            l.set_margin_top(8);
            self.body.append(&l);
        }
    }

    fn render_buttons(&mut self, p: &Panel) {
        let left = hbox(8);
        let right = hbox(8);
        left.set_hexpand(true);
        for it in p.items().into_iter().filter(|i| i.kind != ItemKind::Row) {
            let b = self.button(&it);
            if it.left {
                left.append(&b);
            } else {
                right.append(&b);
            }
        }
        if p.phase == Phase::Working {
            let hint = if p.text.is_empty() { "Esc stops and keeps your selection." } else { "The answer appears as it arrives." };
            left.append(&label(hint, &["dp-meta"]));
        }
        self.footer.append(&left);
        self.footer.append(&right);
    }

    /// Hervorhebung der Textaktionen setzen (ohne Neuaufbau, auch der Hinweis der Auswahl)
    pub fn highlight(&self, p: &Panel) {
        if let Some(h) = &self.hint {
            h.set_text(&select_hint(p));
        }
        self.highlight_active(p.active.as_deref());
    }

    /// Antwort neu füllen (Streaming oder Ergebnis); wer am Ende stand, bleibt am Ende
    fn fill_doc(&mut self, p: &Panel, streaming: bool) {
        let Some(doc) = self.doc.clone() else { return };
        clear(&doc);
        let look = self.look();
        let replace = p.result_output.as_deref() == Some("replace");
        if replace && !streaming {
            let m = if !p.diff.is_empty() && p.show_marks { markdown::marked_markup(&p.diff, &look) } else { markdown::esc(&p.text) };
            doc.append(&markup(&m, &["dp-doc"]));
            return;
        }
        let mut prev_item = false;
        for b in markdown::parse(&p.text) {
            let is_item = matches!(b, Block::Item { .. });
            let w: gtk::Widget = match &b {
                Block::Gap => {
                    let g = vbox(0);
                    g.set_size_request(-1, 12);
                    g.upcast()
                }
                Block::Code { text, index } => {
                    let row = hbox(8);
                    row.add_css_class("dp-code");
                    row.set_margin_top(8);
                    row.set_margin_bottom(8);
                    let t = markdown::esc(if text.is_empty() { " " } else { text });
                    let l = markup(&format!("<span {NO_HYPHENS}>{t}</span>"), &["dp-mono"]);
                    l.set_wrap_mode(pango::WrapMode::Char);
                    l.set_hexpand(true);
                    row.append(&l);
                    if !streaming {
                        let id = format!("copy_block:{index}");
                        let done = self.copied.borrow().contains_key(index);
                        let c = label(if done { "Copied" } else { "Copy" }, &["dp-copy"]);
                        c.set_valign(gtk::Align::Start);
                        clickable(&c, &id, &self.tx);
                        self.items.insert(id, c.clone().upcast());
                        row.append(&c);
                    }
                    row.upcast()
                }
                Block::Item { level, marker, spans } => {
                    let row = hbox(8);
                    row.set_margin_start(*level as i32 * 24);
                    if prev_item {
                        row.set_margin_top(4);
                    }
                    let m = label(marker, &["dp-marker"]);
                    m.set_valign(gtk::Align::Start);
                    row.append(&m);
                    let l = markup(&markdown::spans_markup(spans, &look), &["dp-doc"]);
                    l.set_hexpand(true);
                    row.append(&l);
                    row.upcast()
                }
                Block::Heading(spans) => markup(&markdown::spans_markup(spans, &look), &["dp-doc", "dp-heading"]).upcast(),
                Block::Quote(spans) => markup(&markdown::spans_markup(spans, &look), &["dp-doc", "dp-quote"]).upcast(),
                Block::Para(spans) => markup(&markdown::spans_markup(spans, &look), &["dp-doc"]).upcast(),
            };
            prev_item = is_item;
            doc.append(&w);
        }
    }

    /// Streaming: nur die Antwort neu
    pub fn stream(&mut self, p: &Panel) {
        let adj = self.scroller.vadjustment();
        let follow = adj.value() + adj.page_size() >= adj.upper() - 4.0;
        if self.doc.is_none() || p.phase != Phase::Working {
            return self.render(p);
        }
        self.fill_doc(p, true);
        self.fit(false);
        if follow {
            let a = adj.clone();
            glib::idle_add_local_once(move || a.set_value(a.upper() - a.page_size()));
        }
    }

    /// Codeblock `index` kopiert: „Copied“ für 1,5 s
    pub fn block_copied(&mut self, index: usize, p: &Panel) {
        let tx = self.tx.clone();
        let copied = self.copied.clone();
        let id = glib::timeout_add_local_once(Duration::from_millis(1500), move || {
            copied.borrow_mut().remove(&index);
            let _ = tx.send_blocking(Msg::Panel(UiEv::Tick));
        });
        if let Some(old) = self.copied.borrow_mut().insert(index, id) {
            old.remove();
        }
        self.render(p);
    }

    pub fn copied_shown(&self) -> bool {
        !self.copied.borrow().is_empty()
    }
}

/// Hinweis unter den Aktionen: was die hervorgehobene Aktion sendet
fn select_hint(p: &Panel) -> String {
    let Some(g) = &p.grab else { return String::new() };
    match p.active.as_deref().and_then(|id| id.strip_prefix("action:")).and_then(|n| g.actions.iter().find(|a| a.name == n)) {
        Some(a) if g.cloud => format!("Click an action or press its key. {} sends {}.", a.label, plural(g.chars, "character", "characters")),
        Some(a) => format!("Click an action or press its key. {} runs on {}.", a.label, g.host),
        None => "Click an action or press its key.".to_string(),
    }
}

/// Beschreibung einer Geheimnis-Art (`secrets::describe`), sonst die Kennung lesbar gemacht
fn secret_name(kind: &str) -> String {
    match dictate_guard::secrets::describe(kind) {
        Some(d) => d.to_string(),
        None => {
            let s = kind.replace('_', " ");
            let mut c = s.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

fn group_model(list: &[&crate::ui::panel::ActionInfo]) -> String {
    let mut count: HashMap<&str, usize> = HashMap::new();
    let mut best = ("", 0);
    for a in list {
        let n = count.entry(a.model.as_str()).or_default();
        *n += 1;
        if *n > best.1 {
            best = (a.model.as_str(), *n);
        }
    }
    best.0.to_string()
}
