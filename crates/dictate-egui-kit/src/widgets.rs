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

//! Bausteine des Einstellungsfensters: Felder, Chips, Knöpfe, Slider, Pixel-Meter und Pixel-Säulen. Farben nur über
//! [`th`] (Rollen der Noctalia-Palette), Ecken nach Lesart L42 ([`CHIP`], [`CONTROL`]).

use crate::theme::*;
use egui::emath::Numeric;
use egui::{pos2, vec2, Color32, CornerRadius, FontFamily, Layout, Margin, Rect, Response, RichText, Sense, Stroke, StrokeKind, TextStyle, Ui, Vec2};

/// The languages that a user chooses from, for dictation and for answers: code and name.
pub const LANGUAGES: [(&str, &str); 14] = [
    ("de", "German"),
    ("en", "English"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("it", "Italian"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("cs", "Czech"),
    ("sv", "Swedish"),
    ("tr", "Turkish"),
    ("ru", "Russian"),
    ("uk", "Ukrainian"),
    ("auto", "Detect automatically"),
];

pub fn settings_language(ui: &Ui) {
    ui.ctx().accesskit_node_builder(egui::accesskit_root_id(), |node| node.set_language("en"));
}

pub fn tab_list(ui: &Ui) {
    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| node.set_role(egui::Role::TabList));
}

pub fn tab_state(response: &Response, label: &str, active: bool) {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Tab, response.enabled(), label));
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.clear_toggled();
        node.set_selected(active);
    });
}

fn heading(response: Response, title: &str, level: usize) {
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_role(egui::Role::Heading);
        node.set_label(title);
        node.set_level(level);
        node.clear_value();
    });
}

/// Keep the visible label as the source of the announcement. AccessKit compares consecutive trees.
pub fn announce(response: &Response) {
    response.ctx.accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
}

pub fn page_header(ui: &mut Ui, title: &str, intro: &str) {
    heading(ui.label(text(title, Size::Title, fam_title(), th().surface_text)), title, 0);
    ui.add_space(4.0);
    ui.add(egui::Label::new(secondary(intro)).wrap());
    ui.add_space(32.0);
}

/// The part of the window that messages outside the page may take at most
const MESSAGES_PART: f32 = 0.25;

/// Messages above or below the page: as high as they are, but at most a quarter of the window, and then with a scroll bar of
/// their own. So the page and its buttons stay usable however long a message is. `what` stands for the text: another one
/// starts at its top.
pub fn messages<R>(ui: &mut Ui, what: impl std::hash::Hash + std::fmt::Debug, add: impl FnOnce(&mut Ui) -> R) -> R {
    let max = ui.ctx().content_rect().height() * MESSAGES_PART;
    // not limited by the height that the messages had in the last frame
    let place = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), max));
    let area = egui::ScrollArea::vertical().id_salt(("messages", egui::IdSalt::new(what))).max_height(max).auto_shrink([false, true]);
    ui.scope_builder(egui::UiBuilder::new().max_rect(place), |ui| area.show(ui, add).inner).inner
}

/// Gruppe: Label (0,8 em, Gewicht 600, Nebentext; L40), darunter der Inhalt, danach 32 px Abstand. Keine Kästen.
pub fn group<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    heading(ui.label(group_label(label)), label, 1);
    ui.add_space(8.0);
    let r = add(ui);
    ui.add_space(32.0);
    r
}

// Only the controls drawn inside the field belong to it. Keep IDs, never their values.
fn field_controls() -> egui::Id {
    egui::Id::unique("dictate-field-controls")
}

fn field_control(response: &Response, error: bool) {
    if error {
        crate::reveal::refused_control(response);
        response.ctx.accesskit_node_builder(response.id, |node| node.set_invalid(egui::accesskit::Invalid::True));
    }
    if response.ctx.has_accesskit_node(response.id) {
        response.ctx.data_mut(|d| {
            if let Some(ids) = d.get_temp_mut_or_default::<Option<Vec<(egui::Id, bool)>>>(field_controls()) {
                ids.push((response.id, error));
            }
        });
    }
}

/// Feld mit Label (1 em, Nebentext) darüber, optionalem Hinweis und Fehlermeldung (0,85 em) darunter.
pub fn field<R>(ui: &mut Ui, label: &str, hint: Option<&str>, err: Option<&str>, add: impl FnOnce(&mut Ui, bool) -> R) -> R {
    let top = ui.label(secondary(label));
    ui.add_space(0.0);
    let active = ui.ctx().has_accesskit_node(top.id);
    let previous = active.then(|| ui.data_mut(|d| d.get_temp_mut_or_default::<Option<Vec<(egui::Id, bool)>>>(field_controls()).replace(Vec::new())));
    let r = ui.label_inputs_by(top.id, |ui| add(ui, err.is_some()));
    if let Some(previous) = previous {
        let ids = ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<Option<Vec<(egui::Id, bool)>>>(field_controls()), previous));
        let ids = ids.unwrap_or_default();
        let single = ids.len() == 1;
        for (id, bad) in ids {
            let error = err.filter(|_| single || bad);
            ui.ctx().accesskit_node_builder(id, |node| {
                // A placeholder or a unit like "ms" must not override the field name.
                if single || node.label().is_none() {
                    node.clear_label();
                    node.set_labelled_by(vec![top.id.accesskit_id()]);
                }
                if error.is_some() && !bad {
                    node.set_invalid(egui::accesskit::Invalid::True);
                }
                if let Some(description) = error.or(hint) {
                    if let Some(selected) = node.description() {
                        node.set_description(format!("{selected} {description}"));
                    } else {
                        node.set_description(description);
                    }
                }
            });
        }
    }
    if let Some(h) = hint {
        ui.add(egui::Label::new(small(h)).wrap());
    }
    if let Some(e) = err {
        ui.add_space(0.0);
        let message = field_error(ui, e).rect;
        crate::reveal::refused_field(ui, top.rect, message);
    }
    ui.add_space(16.0);
    r
}

/// What is wrong with a field, in red below it. A refused save scrolls there ([`crate::reveal`]).
pub fn field_error(ui: &mut Ui, msg: &str) -> Response {
    let r = ui.add(egui::Label::new(text(msg, Size::Small, FontFamily::Proportional, th().error)).wrap());
    // The action bar announces a refused save once. The field exposes the same message as its description.
    crate::layout_log::note(ui, || "field.error".into(), &r);
    crate::reveal::refused_at(ui, r.rect);
    r
}

/// Rahmen eines Feldes wird rot, wenn ein Fehler anliegt.
fn error_scope<R>(ui: &mut Ui, error: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    let out = ui.scope(|ui| {
        if error {
            let w = &mut ui.style_mut().visuals.widgets;
            for s in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
                s.bg_stroke = Stroke::new(1.0, th().error_stroke);
            }
            ui.style_mut().visuals.selection.stroke = Stroke::new(1.0, th().error_stroke);
        }
        add(ui)
    });
    if error {
        crate::reveal::refused_at(ui, out.response.rect);
    }
    out.inner
}

fn editor(ui: &mut Ui, error: bool, add: impl FnOnce(&mut Ui) -> Response) -> Response {
    let response = error_scope(ui, error, add);
    field_control(&response, error);
    response
}

pub fn text_edit(ui: &mut Ui, val: &mut String, error: bool, width: f32) -> Response {
    editor(ui, error, |ui| ui.add(egui::TextEdit::singleline(val).desired_width(width).margin(Margin::symmetric(16, 10))))
}

/// Wie [`text_edit`], bei leerem Feld mit grauem Platzhalter `hint` (etwa der Vorgabewert, der dann gilt).
pub fn text_edit_hint(ui: &mut Ui, val: &mut String, hint: &str, error: bool, width: f32) -> Response {
    editor(ui, error, |ui| {
        ui.add(egui::TextEdit::singleline(val).hint_text(RichText::new(hint).color(th().soft)).desired_width(width).margin(Margin::symmetric(16, 10)))
    })
}

/// Wie [`mono_edit`], bei leerem Feld mit grauem Platzhalter `hint`.
pub fn mono_edit_hint(ui: &mut Ui, val: &mut String, hint: &str, error: bool, width: f32) -> Response {
    editor(ui, error, |ui| ui.add(mono_field(val, hint, width)))
}

fn mono_field<'t>(val: &'t mut String, hint: &str, width: f32) -> egui::TextEdit<'t> {
    egui::TextEdit::singleline(val)
        .font(TextStyle::Monospace)
        .hint_text(RichText::new(hint).color(th().soft))
        .desired_width(width)
        .margin(Margin::symmetric(16, 10))
}

/// [`mono_edit_hint`] that shows dots while `hides` says so of its content, which may be a secret then.
///
/// The field takes its input while it is drawn, and [`egui::TextEdit::password`] counts from the next frame on. So the content is
/// judged here each time the field lays it out, which it does after every single change. A frame in which it was a secret at any
/// moment gives nothing to the clipboard, to PRIMARY or to assistive programs, and leaves nothing to undo.
pub fn secret_edit_hint(ui: &mut Ui, val: &mut String, hint: &str, hides: fn(&str) -> bool, error: bool, width: f32) -> Response {
    conditional_edit(ui, val, hint, hides, error, width, TextStyle::Monospace)
}

/// Use the normal body font for model names and the address font for endpoints.
pub fn conditional_edit(ui: &mut Ui, val: &mut String, hint: &str, hides: fn(&str) -> bool, error: bool, width: f32, style: TextStyle) -> Response {
    let before = hides(val);
    let mut secret = before;
    let sent = ui.output(|o| (o.commands.len(), o.events.len()));
    let mut layouter = |ui: &Ui, content: &dyn egui::TextBuffer, _: f32| {
        let hidden = hides(content.as_str());
        secret |= hidden;
        let shown = if hidden { dots(content.as_str()) } else { content.as_str().to_owned() };
        // as the field does it without a layouter; the placeholder colour stands for the one of the field
        let font = style.resolve(ui.style());
        let line_height = ui.fonts_mut(|f| f.row_height(&font)) + ui.spacing().extra_text_line_spacing;
        let mut job = egui::text::LayoutJob::simple_singleline(shown, font, Color32::PLACEHOLDER);
        job.keep_trailing_whitespace = true;
        job.sections.iter_mut().for_each(|s| s.format.line_height = Some(line_height));
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let mut out = error_scope(ui, error, |ui| mono_field(val, hint, width).font(style.clone()).password(before).layouter(&mut layouter).show(ui));
    field_control(&out.response, error);
    if secret || hides(val) {
        ui.output_mut(|o| {
            o.commands.truncate(sent.0);
            o.events.truncate(sent.1);
        });
        ui.ctx().accesskit_node_builder(out.response.id, |node| {
            node.set_role(egui::Role::PasswordInput);
            node.set_value(dots(val));
        });
        out.state.clear_undoer();
    }
    out.response.response
}

fn dots(s: &str) -> String {
    "•".repeat(s.chars().count())
}

/// Warnung unter einem Feld: nicht blockierend, daher hellgrau statt rot. `msg` is a whole sentence.
pub fn field_warning(ui: &mut Ui, msg: &str) {
    ui.add(egui::Label::new(text(msg, Size::Small, FontFamily::Proportional, th().text)).wrap());
}

pub fn mono_edit(ui: &mut Ui, val: &mut String, error: bool, width: f32) -> Response {
    editor(ui, error, |ui| ui.add(egui::TextEdit::singleline(val).font(TextStyle::Monospace).desired_width(width).margin(Margin::symmetric(16, 10))))
}

pub fn text_area(ui: &mut Ui, val: &mut String, rows: usize, error: bool, width: f32) -> Response {
    editor(ui, error, |ui| ui.add(egui::TextEdit::multiline(val).desired_rows(rows).desired_width(width).margin(Margin::symmetric(16, 12))))
}

/// Zahlenfeld (Ziehen oder Tippen) mit Einheit. `limits` are those of the program that reads the setting, never narrower ones:
/// the field moves a value outside of them to the nearest one as soon as it is drawn.
pub fn number<N: Numeric, L: Numeric>(ui: &mut Ui, val: &mut N, (min, max): (L, L), suffix: &str, error: bool) -> Response {
    editor(ui, error, |ui| {
        ui.scope(|ui| {
            ui.spacing_mut().button_padding = vec2(16.0, 10.0);
            ui.spacing_mut().interact_size.y = 40.0;
            ui.add_sized([160.0, 40.0], egui::DragValue::new(val).range(min..=max).suffix(suffix.to_string()).speed(1.0))
        })
        .inner
    })
}

/// Escape clears egui's focus before the menu closes. Return to the opener so the next Tab continues in the form.
pub fn combo_state(menu: &egui::InnerResponse<Option<()>>, picked: bool, selection: Option<&str>) {
    let r = &menu.response;
    if menu.inner.is_some() && (picked || r.ctx.input(|i| i.key_pressed(egui::Key::Escape))) {
        r.request_focus();
    }
    let open = egui::ComboBox::is_open(&r.ctx, r.id);
    r.ctx.accesskit_node_builder(r.id, |node| {
        node.set_expanded(open);
        if let Some(value) = selection {
            node.set_description(format!("Selected: {value}."));
        }
    });
}

/// Dropdown mit Auswahl aus `(wert, anzeige)`.
pub fn combo(ui: &mut Ui, id: &str, val: &mut String, options: &[(String, String)], width: f32, error: bool) -> bool {
    let mut current = options.iter().find(|(v, _)| v == val).map(|(_, l)| l.clone()).unwrap_or_else(|| val.clone());
    if current.is_empty() {
        current = "Choose…".into();
    }
    let mut changed = false;
    editor(ui, error, |ui| {
        ui.spacing_mut().button_padding = vec2(16.0, 10.0);
        let menu = egui::ComboBox::from_id_salt(id).width(width).selected_text(body(&current)).show_ui(ui, |ui| {
            ui.spacing_mut().button_padding = vec2(12.0, 6.0);
            for (v, l) in options {
                if ui.selectable_label(val == v, body(l.clone())).clicked() {
                    *val = v.clone();
                    changed = true;
                    ui.close();
                }
            }
        });
        let selected = if changed { options.iter().find(|(v, _)| v == val).map(|(_, l)| l.as_str()) } else { Some(current.as_str()) };
        combo_state(&menu, changed, selected);
        menu.response
    });
    changed
}

/// Ein Chip. Gewählt: Rahmen Akzent, Fläche Akzent 10 %, Text Akzent. Hover: Rahmen Akzent 40 %.
pub fn chip(ui: &mut Ui, label: &str, selected: bool) -> Response {
    draw_chip(ui, label, selected, true)
}

/// The same appearance for a read-only status, without an inert Tab stop.
pub fn status_chip(ui: &mut Ui, label: &str) {
    draw_chip(ui, label, true, false);
}

fn draw_chip(ui: &mut Ui, label: &str, selected: bool, interactive: bool) -> Response {
    let color = if selected { th().chip_text } else { th().soft };
    let galley = egui::WidgetText::from(text(label, Size::Body, FontFamily::Proportional, color)).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Button,
    );
    let size = galley.size() + vec2(24.0, 16.0);
    let (rect, resp) = ui.allocate_exact_size(size, if interactive { Sense::click() } else { Sense::hover() });
    if interactive {
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, resp.enabled(), selected, label));
    } else {
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, label));
    }
    let stroke = if selected {
        th().accent
    } else if resp.hovered() {
        th().accent_a(HOVER_STROKE)
    } else {
        th().line
    };
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, CHIP, th().accent_a(CHIP_FILL));
    }
    p.rect_stroke(rect, CHIP, Stroke::new(1.0, stroke), StrokeKind::Inside);
    p.galley(rect.center() - galley.size() / 2.0, galley, color);
    focus_ring(ui, &resp, rect, CHIP);
    resp
}

/// Fokusring 3 px außerhalb, Ecken der Form plus Abstand
fn focus_ring(ui: &Ui, resp: &Response, rect: Rect, corners: CornerRadius) {
    if resp.has_focus() {
        ui.painter().rect_stroke(rect.expand(3.0), grown(corners, 3.0), Stroke::new(2.0, th().accent), StrokeKind::Outside);
    }
}

/// Ein/Aus als Chip mit zwei Beschriftungen.
pub fn toggle(ui: &mut Ui, val: &mut bool, on: &str, off: &str) -> bool {
    toggle_chip(ui, val, on, off).clicked()
}

/// Wie [`toggle`], mit der Antwort des Chips (für das Lage-Log)
pub fn toggle_chip(ui: &mut Ui, val: &mut bool, on: &str, off: &str) -> Response {
    let r = chip(ui, if *val { on } else { off }, *val);
    if r.clicked() {
        *val = !*val;
    }
    field_control(&r, false);
    ui.ctx().accesskit_node_builder(r.id, |node| {
        node.set_role(egui::Role::Switch);
        node.set_toggled((*val).into());
    });
    r
}

/// Auswahl aus mehreren Chips.
pub fn chips(ui: &mut Ui, val: &mut String, options: &[(&str, String)]) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        for (v, l) in options {
            if chip(ui, l, val == v).clicked() && val != v {
                *val = v.to_string();
                changed = true;
            }
        }
    });
    changed
}

/// Slider: Spur 8 px rund in Linienfarbe, Füllung Akzent, Daumen 24 px rund. Gibt `true` bei Änderung.
pub fn slider(ui: &mut Ui, label: &str, val: &mut f64, (min, max): (f64, f64), step: f64, width: f32) -> bool {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click_and_drag());
    use egui::accesskit::{Action, ActionData};
    use egui::Key;
    let focused = resp.has_focus();
    if focused {
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() }));
    }
    let requested = ui.input(|input| {
        let direct = input
            .accesskit_action_requests(resp.id, Action::SetValue)
            .filter_map(|r| match r.data {
                Some(ActionData::NumericValue(v)) if v.is_finite() => Some(v),
                _ => None,
            })
            .last();
        let key = |k| if focused { input.num_presses(k) } else { 0 };
        let up = key(Key::ArrowRight) + key(Key::ArrowUp) + input.num_accesskit_action_requests(resp.id, Action::Increment);
        let down = key(Key::ArrowLeft) + key(Key::ArrowDown) + input.num_accesskit_action_requests(resp.id, Action::Decrement);
        direct.or_else(|| {
            if key(Key::Home) > 0 {
                Some(min)
            } else if key(Key::End) > 0 {
                Some(max)
            } else {
                (up != down).then_some(*val + (up as f64 - down as f64) * step)
            }
        })
    });
    let pointer = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()).map(|pos| {
        let t = ((pos.x - rect.left() - 12.0) / (rect.width() - 24.0)).clamp(0.0, 1.0) as f64;
        min + t * (max - min)
    });
    let mut changed = false;
    if let Some(v) = pointer.or(requested).filter(|_| resp.enabled()) {
        let v = if step > 0.0 { (v / step).round() * step } else { v };
        let v = v.clamp(min, max);
        if (v - *val).abs() > f64::EPSILON {
            *val = v;
            changed = true;
        }
    }
    if changed {
        resp.mark_changed();
    }
    resp.widget_info(|| egui::WidgetInfo::slider(resp.enabled(), *val, label));
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        node.set_min_numeric_value(min);
        node.set_max_numeric_value(max);
        node.set_numeric_value_step(step);
        if resp.enabled() {
            node.add_action(Action::SetValue);
            if *val < max {
                node.add_action(Action::Increment);
            }
            if *val > min {
                node.add_action(Action::Decrement);
            }
        }
    });
    let t = ((*val - min) / (max - min)).clamp(0.0, 1.0) as f32;
    let cx = rect.left() + 12.0 + t * (rect.width() - 24.0);
    let rail = Rect::from_center_size(rect.center(), vec2(rect.width(), 8.0));
    let p = ui.painter();
    p.rect_filled(rail, CornerRadius::same(4), th().line);
    p.rect_filled(Rect::from_min_max(rail.min, pos2(cx, rail.max.y)), CornerRadius::same(4), th().accent);
    p.circle_filled(pos2(cx, rect.center().y), 12.0, th().accent);
    if resp.has_focus() || resp.dragged() {
        p.circle_stroke(pos2(cx, rect.center().y), 15.0, Stroke::new(2.0, th().accent_a(HOVER_STROKE)));
    }
    changed
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Primary,
    Secondary,
}

fn button(ui: &mut Ui, label: &str, kind: Kind, enabled: bool) -> Response {
    let color = match kind {
        Kind::Primary if !enabled => th().disabled_button().1,
        Kind::Primary => th().on_accent,
        Kind::Secondary => th().surface_text,
    };
    let px = 12.0;
    let rich: RichText = text(label, Size::Body, FontFamily::Proportional, color);
    let galley = egui::WidgetText::from(rich).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, TextStyle::Button);
    let size = galley.size() + vec2(48.0, 2.0 * px);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let resp = if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled && resp.enabled(), label));
    let fade = if enabled { 1.0 } else { 0.3 };
    let p = ui.painter();
    match kind {
        // Gefüllter Knopf wie bei Material 3 ohne Glühen und Schatten; Hover als Zustandsschicht `on_primary` 8 %
        Kind::Primary => {
            p.rect_filled(rect, CONTROL, if enabled { th().accent } else { th().disabled_button().0 });
            if enabled && resp.hovered() {
                p.rect_filled(rect, CONTROL, with_alpha(th().button_hover, STATE_LAYER));
            }
        }
        Kind::Secondary => {
            let c = if enabled && resp.hovered() { th().accent_a(HOVER_STROKE) } else { th().line };
            p.rect_stroke(rect, CONTROL, Stroke::new(1.0, c.gamma_multiply(fade)), StrokeKind::Inside);
        }
    }
    p.galley(rect.center() - galley.size() / 2.0, galley, if kind == Kind::Primary { color } else { color.gamma_multiply(fade) });
    if enabled {
        if let Kind::Primary = kind {
            if resp.has_focus() {
                p.rect_stroke(rect.expand(3.0), grown(CONTROL, 3.0), Stroke::new(2.0, th().text), StrokeKind::Outside);
            }
        } else {
            focus_ring(ui, &resp, rect, CONTROL);
        }
    }
    resp
}

pub fn primary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    button(ui, label, Kind::Primary, enabled)
}

pub fn secondary_button(ui: &mut Ui, label: &str) -> Response {
    button(ui, label, Kind::Secondary, true)
}

/// Kleiner Textknopf für Tabellenzeilen (Löschen, Kopieren).
pub fn link_button(ui: &mut Ui, label: &str) -> Response {
    let r = ui.add(
        egui::Button::new(text(label, Size::Small, FontFamily::Proportional, th().text))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .min_size(vec2(0.0, 40.0)),
    );
    focus_ring(ui, &r, r.rect, CONTROL);
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Ein einzelner Pixel (Quadrat), etwa als Zustandspunkt
pub fn pixel(ui: &mut Ui, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_pixel(ui, rect, color);
    resp
}

fn paint_pixel(ui: &Ui, rect: Rect, color: Color32) {
    ui.painter().rect_filled(rect, CornerRadius::same(1), color);
}

/// Pixel-Meter: 8 Zellen, Zelle 8 px auf 11 px Raster, gefüllt Akzent, leer Text 12 %.
pub fn pixel_meter(ui: &mut Ui, label: &str, frac: f32) -> Response {
    let (cells, size, pitch) = (8usize, 8.0, 11.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(pitch * cells as f32 - (pitch - size), size), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, label));
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        node.set_min_numeric_value(0.0);
        node.set_max_numeric_value(100.0);
        node.set_numeric_value((frac.clamp(0.0, 1.0) * 100.0).round() as f64);
    });
    let filled = (frac.clamp(0.0, 1.0) * cells as f32).round() as usize;
    for i in 0..cells {
        let r = Rect::from_min_size(rect.min + vec2(i as f32 * pitch, 0.0), Vec2::splat(size));
        paint_pixel(ui, r, if i < filled { th().accent } else { th().px_off() });
    }
    resp
}

/// Zustände der Pixel-Säulen.
#[derive(Clone, Copy, PartialEq)]
pub enum ColsMode {
    /// Zellen füllen sich nach dem Pegel (`0..=1`), mit `speech` im Akzent
    Level { frac: f32, speech: bool },
    /// Alles leer, die unterste Zelle der letzten Säule im Akzent
    Waiting,
}

/// Pixel-Säulen: 5 Säulen à 3 Zellen, Zelle 8 px auf 11 px Raster.
pub fn pixel_cols(ui: &mut Ui, mode: ColsMode) -> Response {
    let (cols, rows, size, pitch) = (5usize, 3usize, 8.0, 11.0);
    let w = pitch * cols as f32 - (pitch - size);
    let h = pitch * rows as f32 - (pitch - size);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let weights = [0.6f32, 0.85, 1.0, 0.8, 0.65];
    for (c, weight) in weights.iter().enumerate() {
        let filled = match mode {
            ColsMode::Level { frac, .. } => {
                let n = (frac.clamp(0.0, 1.0) * rows as f32 * weight + 0.5) as usize;
                n.min(rows).max(usize::from(frac > 0.08 && c == 2))
            }
            ColsMode::Waiting => 0,
        };
        for r in 0..rows {
            let x = rect.left() + c as f32 * pitch;
            let y = rect.bottom() - size - r as f32 * pitch;
            let cell = Rect::from_min_size(pos2(x, y), Vec2::splat(size));
            let color = match mode {
                ColsMode::Level { speech, .. } if r < filled => {
                    if speech {
                        th().accent
                    } else {
                        th().px_rest()
                    }
                }
                ColsMode::Waiting if c == cols - 1 && r == 0 => th().accent,
                _ => th().px_off(),
            };
            paint_pixel(ui, cell, color);
        }
    }
    resp
}

/// Trennlinie zwischen Tabellenzeilen: 1 px in Linienfarbe.
pub fn hairline(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, th().line);
}

/// Liste von Texten mit Entfernen-Knopf und „Hinzufügen“.
pub fn string_list(ui: &mut Ui, items: &mut Vec<String>, add_label: &str, remove_label: &str, mono: bool, width: f32) -> bool {
    string_list_marked(ui, items, add_label, remove_label, mono, width, None)
}

/// Wie [`string_list`]; der Eintrag `bad` (Index aus der Fehlermeldung des Daemons) bekommt den roten Rahmen.
pub fn string_list_marked(ui: &mut Ui, items: &mut Vec<String>, add_label: &str, remove_label: &str, mono: bool, width: f32, bad: Option<usize>) -> bool {
    string_list_flagged(ui, items, add_label, remove_label, mono, width, |i| bad == Some(i))
}

/// Wie [`string_list`]; jeder Eintrag, für den `bad(index)` gilt, bekommt den roten Rahmen (mehrere zugleich).
pub fn string_list_flagged(
    ui: &mut Ui,
    items: &mut Vec<String>,
    add_label: &str,
    remove_label: &str,
    mono: bool,
    width: f32,
    bad: impl Fn(usize) -> bool,
) -> bool {
    let mut changed = false;
    let mut remove = None;
    // in the smallest window the button beside the field needs its place too
    let width = width.min(ui.available_width() - 96.0);
    for (i, item) in items.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let err = bad(i);
            let r = if mono { mono_edit(ui, item, err, width) } else { text_edit(ui, item, err, width) };
            let item_label = match add_label {
                "Add term" => "Term",
                "Add phrase" => "Phrase",
                "Add app_id" => "Application ID",
                _ => "Entry",
            };
            let name = format!("{item_label} {}", i + 1);
            changed |= r.accessible_name(&name).changed();
            if link_button(ui, remove_label).accessible_name(format!("{remove_label} {}", name.to_lowercase())).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        items.remove(i);
        changed = true;
    }
    let add = secondary_button(ui, add_label);
    crate::layout_log::note(ui, || "list.add".into(), &add);
    if add.clicked() {
        items.push(String::new());
        changed = true;
    }
    changed
}

/// Kopfzeile einer Seite mit Ein/Aus-Chip rechts neben dem Text.
pub fn feature_switch(ui: &mut Ui, val: &mut bool, name: &str) {
    ui.horizontal(|ui| {
        let r = toggle_chip(ui, val, "Enabled", "Disabled").accessible_name(name);
        crate::layout_log::note(ui, || "feature_switch".into(), &r);
    });
    ui.add_space(24.0);
}

/// Zelle fester Mindestgröße (Tabellenspalte).
pub fn cell<R>(ui: &mut Ui, size: Vec2, layout: Layout, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.set_min_size(size);
        add(ui)
    })
    .inner
}

/// Ecken einer um `by` vergrößerten Form (Fokusring)
fn grown(c: CornerRadius, by: f32) -> CornerRadius {
    let g = |r: u8| (f32::from(r) + by).round().min(255.0) as u8;
    CornerRadius { nw: g(c.nw), ne: g(c.ne), sw: g(c.sw), se: g(c.se) }
}

/// Zelle des Pixelzeichens von dictate
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GlyphCell {
    /// Text 12 % (im SVG Weiß mit `fill-opacity` 0.12)
    Off,
    /// Text 50 % (0.5)
    Rest,
    /// Akzent (im SVG der Verlauf `url(#g)`)
    Accent,
}

/// Pixelzeichen von dictate (Vorlage V3): dieselben 5 × 3 Zellen wie `assets/logo/glyph-on-dark.svg` (Test
/// `logo_follows_the_svg`), aber aus Rollen gezeichnet statt als festes Bild, damit es zu jedem Schema passt. Das
/// Programm-Icon bleibt das SVG (Icons werden nicht umgefärbt).
pub const GLYPH: [[GlyphCell; 5]; 3] = {
    use GlyphCell::{Accent as A, Off as O, Rest as R};
    [[O, O, O, O, O], [R, R, R, A, R], [O, O, O, O, O]]
};

/// Maße des Lockups in `assets/logo/lockup-on-dark.svg` (Einheiten des SVG): Zelle, Raster, Ecken, Höhe des Zeichens,
/// Abstand zur Wortmarke, Schriftgröße (Gewicht 600), Grundlinie und Laufweite der Wortmarke
pub mod lockup {
    pub const CELL: f32 = 20.0;
    pub const PITCH: f32 = 26.0;
    pub const RADIUS: f32 = 2.0;
    pub const HEIGHT: f32 = 72.0;
    pub const GAP: f32 = 40.0;
    pub const FONT: f32 = 84.0;
    pub const BASELINE: f32 = 62.0;
    pub const TRACKING: f32 = -2.0;
}

/// Logo: Pixelzeichen `height` hoch, daneben die Wortmarke „dictate“ als Text in der Titelschrift (Gewicht 600), in
/// den Verhältnissen des Lockups (Schriftgröße, Abstand und Grundlinie relativ zur Höhe des Zeichens)
pub fn logo(ui: &mut Ui, height: f32) -> Response {
    let k = height / lockup::HEIGHT;
    let cols = GLYPH[0].len() as f32;
    let glyph_w = (cols * lockup::PITCH - (lockup::PITCH - lockup::CELL)) * k;
    let rich = RichText::new("dictate").font(egui::FontId::new(lockup::FONT * k, fam_title())).color(th().text).extra_letter_spacing(lockup::TRACKING * k);
    let galley = egui::WidgetText::from(rich).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, TextStyle::Body);
    // Grundlinie der ersten Zeile innerhalb der Galley
    let baseline = galley.rows.first().map_or(galley.size().y, |r| r.pos.y + r.row.glyphs.first().map_or(r.row.size.y, |g| g.pos.y));
    let text_dy = lockup::BASELINE * k - baseline;
    let top_extra = (-text_dy).max(0.0);
    let h = (top_extra + height).max(top_extra + text_dy + galley.size().y);
    let (rect, resp) = ui.allocate_exact_size(vec2(glyph_w + lockup::GAP * k + galley.size().x, h), Sense::hover());
    let p = ui.painter();
    let top = rect.top() + top_extra;
    for (r, row) in GLYPH.iter().enumerate() {
        for (c, cell) in row.iter().enumerate() {
            let min = pos2(rect.left() + c as f32 * lockup::PITCH * k, top + r as f32 * lockup::PITCH * k);
            let color = match cell {
                GlyphCell::Off => th().px_off(),
                GlyphCell::Rest => th().px_rest(),
                GlyphCell::Accent => th().accent,
            };
            p.rect_filled(Rect::from_min_size(min, Vec2::splat(lockup::CELL * k)), lockup::RADIUS * k, color);
        }
    }
    p.galley(pos2(rect.left() + glyph_w + lockup::GAP * k, top + text_dy), galley, th().text);
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wert eines Attributs in einem SVG-Element (nur für die eigenen, einfachen Dateien unter `assets/logo/`)
    fn attr<'a>(el: &'a str, name: &str) -> Option<&'a str> {
        let key = format!(" {name}=\"");
        let i = el.find(&key)? + key.len();
        Some(&el[i..i + el[i..].find('"')?])
    }

    #[test]
    fn controls_expose_their_labels_states_and_field_errors() {
        use egui::{
            accesskit::{Invalid, Live, Toggled},
            Role,
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut typed = "kept".to_owned();
        let mut enabled = true;
        let mut frame = |error| {
            let output = ctx.run_ui(Default::default(), |ui| {
                settings_language(ui);
                heading(ui.label("Settings"), "Settings", 0);
                field(ui, "Name", Some("Hint"), error, |ui, bad| {
                    text_edit_hint(ui, &mut typed, "Example", bad, 200.0);
                });
                field(ui, "History", None, None, |ui, _| toggle(ui, &mut enabled, "On", "Off"));
                primary_button(ui, "Apply", false);
                status_chip(ui, "Installed");
                if let Some(message) = error {
                    announce(&ui.label(message));
                }
            });
            let tree = output.platform_output.accesskit_update.unwrap();
            let node = |role| &tree.nodes.iter().find(|(_, n)| n.role() == role).unwrap().1;
            let label = |text| tree.nodes.iter().find(|(_, n)| n.role() == Role::Label && n.value() == Some(text)).unwrap().0;
            assert_eq!(node(Role::Window).language(), Some("en"));
            assert_eq!(node(Role::Heading).label(), Some("Settings"));
            assert_eq!(node(Role::TextInput).labelled_by(), &[label("Name")]);
            assert_eq!(node(Role::TextInput).description(), error.or(Some("Hint")));
            assert_eq!(node(Role::TextInput).invalid(), error.map(|_| Invalid::True));
            assert_eq!(node(Role::Switch).labelled_by(), &[label("History")]);
            assert_eq!(node(Role::Switch).toggled(), Some(Toggled::True));
            assert_eq!(node(Role::Switch).invalid(), None);
            assert_eq!(node(Role::Button).label(), Some("Apply"));
            assert!(node(Role::Button).is_disabled());
            assert!(tree
                .nodes
                .iter()
                .any(|(_, n)| n.role() == Role::Label && n.value() == Some("Installed") && !n.supports_action(egui::accesskit::Action::Focus)));
            tree.nodes.iter().filter(|(_, n)| n.live() == Some(Live::Polite)).map(|(id, _)| *id).collect::<Vec<_>>()
        };
        let alert = frame(Some("Duplicate"));
        assert_eq!(alert.len(), 1);
        assert_eq!(frame(Some("Duplicate")), alert);
        assert!(frame(None).is_empty());
        assert_eq!(typed, "kept");
    }

    #[test]
    fn repeated_controls_are_named_without_using_typed_content() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut terms = vec!["first".to_string(), "second".to_string()];
        let mut active = false;
        let output = ctx.run_ui(Default::default(), |ui| {
            feature_switch(ui, &mut active, "Vocabulary");
            string_list_marked(ui, &mut terms, "Add term", "Remove", false, 360.0, Some(1));
        });
        let tree = output.platform_output.accesskit_update.unwrap();
        let named = |name| &tree.nodes.iter().find(|(_, n)| n.label() == Some(name)).unwrap().1;
        assert_eq!(named("Vocabulary").role(), egui::Role::Switch);
        assert_eq!(named("Term 1").role(), egui::Role::TextInput);
        assert_eq!(named("Term 2").invalid(), Some(egui::accesskit::Invalid::True));
        assert_eq!(named("Remove term 2").role(), egui::Role::Button);
    }

    #[test]
    fn download_meter_reports_its_model_and_percentage_without_announcing_each_tick() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let out = ctx.run_ui(Default::default(), |ui| {
            pixel_meter(ui, "Download example", 0.427);
        });
        let tree = out.platform_output.accesskit_update.unwrap();
        let (_, node) = tree.nodes.iter().find(|(_, n)| n.role() == egui::Role::ProgressIndicator).unwrap();
        assert_eq!(node.label(), Some("Download example"));
        assert_eq!((node.min_numeric_value(), node.numeric_value(), node.max_numeric_value()), (Some(0.0), Some(43.0), Some(100.0)));
        assert_eq!(node.live(), None);
    }

    #[test]
    fn closed_combo_describes_the_selection_and_the_field_hint() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let options: [(String, String); 2] = [("de".into(), "German".into()), ("en".into(), "English".into())];
        for (code, name) in &options {
            let mut selected: String = code.clone();
            let out = ctx.run_ui(Default::default(), |ui| {
                field(ui, "Language", Some("Hint"), None, |ui, error| combo(ui, "language", &mut selected, &options, 300.0, error));
            });
            let tree = out.platform_output.accesskit_update.unwrap();
            let (_, node) = tree.nodes.iter().find(|(_, n)| n.role() == egui::Role::ComboBox).unwrap();
            assert_eq!(node.description().unwrap(), format!("Selected: {name}. Hint"));
            assert_eq!(node.is_expanded(), Some(false));
        }
    }

    #[test]
    fn escape_and_keyboard_selection_return_focus_to_the_combo() {
        use egui::{Event, Key, Role};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut value = "de".to_string();
        let mut frame = |key: Option<Key>| {
            let events =
                key.into_iter().map(|key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }).collect();
            let out = ctx.run_ui(egui::RawInput { events, focused: true, ..Default::default() }, |ui| {
                let _ = ui.button("Before");
                combo(ui, "language", &mut value, &[("de".into(), "German".into()), ("en".into(), "English".into())], 300.0, false);
                let _ = ui.button("After");
            });
            let tree = out.platform_output.accesskit_update.unwrap();
            let (id, node) = tree.nodes.iter().find(|(_, n)| n.role() == Role::ComboBox).unwrap();
            let after = tree.nodes.iter().find(|(_, n)| n.label() == Some("After")).unwrap().0;
            let expected = if value == "de" { "Selected: German." } else { "Selected: English." };
            assert_eq!(node.description(), Some(expected));
            (tree.focus == *id, tree.focus == after, node.is_expanded())
        };
        frame(None);
        frame(Some(Key::Tab));
        frame(Some(Key::Tab));
        assert_eq!(frame(None), (true, false, Some(false)));
        frame(Some(Key::Space));
        assert_eq!(frame(None).2, Some(true));
        frame(Some(Key::Escape));
        assert_eq!(frame(None), (true, false, Some(false)));
        frame(Some(Key::Space));
        frame(None);
        frame(Some(Key::Tab));
        frame(None);
        frame(Some(Key::Tab));
        frame(None);
        frame(Some(Key::Space));
        assert_eq!(frame(None), (true, false, Some(false)));
        frame(Some(Key::Tab));
        assert!(frame(None).1);
        assert_eq!(value, "en");
    }

    #[test]
    fn opacity_accepts_keys_and_screen_reader_actions_and_releases_tab() {
        use egui::{
            accesskit::{Action, ActionData, ActionRequest, Role, TreeId},
            Event, Key,
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut value = 0.5;
        let mut frame = |event: Option<Event>| {
            let input = egui::RawInput { focused: true, events: event.into_iter().collect(), ..Default::default() };
            let output = ctx.run_ui(input, |ui| {
                slider(ui, "Opacity", &mut value, (0.0, 1.0), 0.05, 320.0);
                let _ = ui.button("Next");
            });
            let tree = output.platform_output.accesskit_update.unwrap();
            let (id, node) = tree.nodes.into_iter().find(|(_, n)| n.role() == Role::Slider).unwrap();
            assert_eq!(node.label(), Some("Opacity"));
            assert_eq!(node.numeric_value_step(), Some(0.05));
            assert_eq!(node.numeric_value(), Some(value));
            (id, tree.focus == id, (value * 100.0).round() as i32)
        };
        let key = |key| Some(Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
        let (id, _, _) = frame(None);
        let set = |v| {
            Some(Event::AccessKitActionRequest(ActionRequest {
                action: Action::SetValue,
                target_tree: TreeId::ROOT,
                target_node: id,
                data: Some(ActionData::NumericValue(v)),
            }))
        };
        frame(key(Key::Tab));
        assert_eq!(frame(None), (id, true, 50));
        assert_eq!(frame(key(Key::ArrowRight)), (id, true, 55));
        assert_eq!(frame(key(Key::ArrowDown)), (id, true, 50));
        assert_eq!(frame(key(Key::End)), (id, true, 100));
        assert_eq!(frame(key(Key::ArrowUp)), (id, true, 100));
        assert_eq!(frame(key(Key::Home)), (id, true, 0));
        assert_eq!(frame(key(Key::Tab)), (id, false, 0));
        assert_eq!(frame(key(Key::ArrowLeft)).2, 0);
        assert_eq!(frame(set(0.57)).2, 55);
        assert_eq!(frame(set(f64::NAN)).2, 55);
        assert_eq!(frame(set(2.0)).2, 100);
    }

    #[test]
    fn logo_follows_the_svg() {
        for svg in [include_str!("../../../assets/logo/glyph-on-dark.svg"), include_str!("../../../assets/logo/lockup-on-dark.svg")] {
            let mut grid = vec![];
            for el in svg.split('<').filter(|e| e.starts_with("rect ")) {
                let num = |n: &str| attr(el, n).unwrap().parse::<f32>().unwrap();
                assert_eq!((num("width"), num("height"), num("rx")), (lockup::CELL, lockup::CELL, lockup::RADIUS));
                let (c, r) = (num("x") / lockup::PITCH, num("y") / lockup::PITCH);
                assert!(c.fract() == 0.0 && r.fract() == 0.0, "Zelle auf dem Raster: {el}");
                let cell = match (attr(el, "fill"), attr(el, "fill-opacity")) {
                    (Some("url(#g)"), None) => GlyphCell::Accent,
                    (_, Some("0.12")) => GlyphCell::Off,
                    (_, Some("0.5")) => GlyphCell::Rest,
                    other => panic!("unbekannte Zelle {other:?}"),
                };
                grid.push((r as usize, c as usize, cell));
            }
            let want: Vec<_> = GLYPH.iter().enumerate().flat_map(|(r, row)| row.iter().enumerate().map(move |(c, &x)| (r, c, x))).collect();
            assert_eq!(grid, want);
        }
        let lockup_svg = include_str!("../../../assets/logo/lockup-on-dark.svg");
        let t = lockup_svg.split('<').find(|e| e.starts_with("text ")).unwrap();
        let num = |n: &str| attr(t, n).unwrap().parse::<f32>().unwrap();
        let glyph_w = GLYPH[0].len() as f32 * lockup::PITCH - (lockup::PITCH - lockup::CELL);
        assert_eq!(num("x") - glyph_w, lockup::GAP);
        assert_eq!((num("y"), num("font-size"), num("letter-spacing")), (lockup::BASELINE, lockup::FONT, lockup::TRACKING));
        assert_eq!(attr(t, "font-weight"), Some("600"), "Titelschrift");
        assert!(t.ends_with(">dictate"), "Wortmarke klein geschrieben");
        assert_eq!(GLYPH.len() as f32 * lockup::PITCH - (lockup::PITCH - lockup::CELL), lockup::HEIGHT);
    }
}
