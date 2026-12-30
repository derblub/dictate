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

//! Scrolls a page to what the user has to see: the element that has just got the keyboard focus, and the field that a refused save
//! names. A page can be higher than its window, so without this the Tab key walks out of sight and a refusal has no visible cause.

use egui::{style::ScrollAnimation, vec2, Id, Rect, Ui};

/// What stands above and below an element comes into view with it: its label, and the message under a refused field.
const AROUND_FOCUS: f32 = 24.0;
const BELOW_ERROR: f32 = 64.0;
/// So much of a field comes into view at most: all of it, or else the refused entry of a list with the message below the list, or
/// else the entry alone
const AT_ONCE: f32 = 280.0;

fn mark() -> Id {
    Id::unique("dictate-first-refused-field")
}

/// Notes that a refused field or its message is at `rect` in this frame. The first one on the page counts.
pub fn refused_at(ui: &Ui, rect: Rect) {
    ui.data_mut(|d| {
        d.get_temp_mut_or_insert_with(mark(), || Some(rect));
    });
}

/// Keep the first editable control next to the rectangle marked by the error scope.
pub(crate) fn refused_control(response: &egui::Response) {
    if response.enabled() {
        response.ctx.data_mut(|d| {
            d.get_temp_mut_or_insert_with(mark(), || Some(response.id));
        });
    }
}

/// The same for a whole field, from its `label` to the `message` below it.
pub fn refused_field(ui: &Ui, label: Rect, message: Rect) {
    let field = label.union(message);
    ui.data_mut(|d| {
        let first = d.get_temp_mut_or_insert_with(mark(), || Some(message));
        // not if an earlier field is the first one
        let Some(entry) = first.filter(|r| field.y_range().contains(r.center().y)) else { return };
        *first = [field, entry.union(message), entry].into_iter().find(|r| r.height() <= AT_ONCE).or(Some(entry));
    });
}

/// The state of one scrolling page.
#[derive(Default)]
pub struct Reveal {
    focus: Option<Id>,
    /// Height of the bar below the page when it was looked at last
    bar: f32,
    /// A save has just been refused
    refused: bool,
    /// The refused field was shown last, not the focus
    at_error: bool,
    /// What was shown last was still in view in the last frame. Otherwise the user has scrolled away from it.
    in_view: bool,
    /// The page was scrolled in the last frame. Its elements still are where they were, and scrolling again would add up.
    scrolled: bool,
    /// The bar has grown meanwhile: look again when the page has moved
    again: bool,
}

impl Reveal {
    /// A save was refused: the next frame that draws the field scrolls to it.
    pub fn refused(&mut self) {
        self.refused = true;
    }

    /// Call it inside the scroll area, after its content. `bar` is the height of what stands below the page. When that grows, it
    /// must not cover what was in view, and nothing else moves the page.
    pub fn show(&mut self, ui: &Ui, bar: f32) {
        let error = ui.data_mut(|d| d.remove_temp::<Option<Rect>>(mark()).flatten());
        let control = ui.data_mut(|d| d.remove_temp::<Option<Id>>(mark()).flatten());
        if self.refused {
            if let Some(id) = control.filter(|&id| on_page(ui, id).is_some_and(|r| error.is_some_and(|e| e.contains(r.center())))) {
                ui.memory_mut(|m| m.request_focus(id));
            }
        }
        let focus = ui.memory(|m| m.focused());
        let grown = bar > std::mem::replace(&mut self.bar, bar) + 0.5;
        let moved = std::mem::replace(&mut self.focus, focus) != focus;
        let refused = std::mem::take(&mut self.refused);
        if refused {
            self.at_error = error.is_some();
        } else if moved {
            self.at_error = false;
        }
        let error = error.filter(|_| self.at_error);
        let shown = error.or_else(|| focus.and_then(|id| on_page(ui, id)));
        let was_in_view = std::mem::replace(&mut self.in_view, shown.is_some_and(|r| ui.clip_rect().y_range().contains(r.center().y)));
        let scrolled = std::mem::take(&mut self.scrolled);
        let again = std::mem::take(&mut self.again) || grown && was_in_view;
        if again && scrolled && !refused && !moved {
            self.again = true;
            ui.ctx().request_repaint();
            return;
        }
        let Some(shown) = shown.filter(|_| refused || moved || again) else { return };
        let rect = match error {
            Some(r) => Rect::from_min_max(r.min - vec2(0.0, AROUND_FOCUS), r.max + vec2(0.0, BELOW_ERROR)),
            None => shown.expand(AROUND_FOCUS),
        };
        (self.in_view, self.scrolled) = (true, true);
        ui.scroll_to_rect_animation(rect, None, ScrollAnimation::none());
    }
}

/// Where the element `id` is, if it belongs to the page and not to a menu, to what stands beside the page or to the bar below it.
fn on_page(ui: &Ui, id: Id) -> Option<Rect> {
    let r = ui.ctx().read_response(id)?;
    let page = ui.clip_rect();
    // what is drawn below the page keeps its place, a hidden field of the page is drawn nowhere
    let below = r.interact_rect.is_positive() && r.interact_rect.center().y > page.bottom();
    (r.layer_id == ui.layer_id() && page.x_range().contains(r.rect.center().x) && !below).then_some(r.rect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Event, Key};

    /// A page of 40 fields beside a list and above a bar of `bar` px. The field `bad` is refused.
    struct Window {
        ctx: egui::Context,
        page: Reveal,
        bar: f32,
        bad: Option<usize>,
        /// Where each field was in the last frame, and the part of the window that shows the page
        fields: Vec<egui::Response>,
        beside: Vec<egui::Response>,
        clip: Rect,
        /// Where the page begins, above the window once it is scrolled
        offset: f32,
    }

    impl Window {
        fn new() -> Window {
            let ctx = egui::Context::default();
            let clip = Rect::NOTHING;
            let mut w = Window { ctx, page: Reveal::default(), bar: 80.0, bad: None, fields: vec![], beside: vec![], clip, offset: 0.0 };
            w.frame(vec![]);
            w
        }

        fn frame(&mut self, events: Vec<Event>) {
            let size = vec2(600.0, 400.0);
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)), events, focused: true, ..Default::default() };
            let ctx = self.ctx.clone();
            let mut full = ctx.run_ui(input, |ui| {
                let area = |l: f32, t: f32, r: f32, b: f32| egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(l, t), pos2(r, b)));
                let split = size.y - self.bar;
                self.beside = ui.scope_builder(area(0.0, 0.0, 100.0, size.y), |ui| (0..3).map(|i| ui.button(format!("page {i}"))).collect()).inner;
                ui.scope_builder(area(120.0, 0.0, size.x, split), |ui| {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        self.fields.clear();
                        for i in 0..40 {
                            let mut s = String::new();
                            let r = crate::widgets::text_edit(ui, &mut s, self.bad == Some(i), 200.0);
                            self.fields.push(r);
                        }
                        self.clip = ui.clip_rect();
                        self.offset = ui.min_rect().top();
                        self.page.show(ui, self.bar);
                    });
                });
                ui.scope_builder(area(120.0, split, size.x, size.y), |ui| ui.button("Apply"));
            });
            full.textures_delta.clear();
        }

        fn key(&mut self, key: Key, shift: bool) {
            let modifiers = if shift { egui::Modifiers::SHIFT } else { Default::default() };
            self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
            self.settle();
        }

        /// Turns the wheel over the page, up with a positive `by`.
        fn scroll(&mut self, by: f32) {
            let phase = egui::TouchPhase::Move;
            self.frame(vec![Event::PointerMoved(pos2(300.0, 60.0))]);
            self.frame(vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, by),
                modifiers: Default::default(),
                phase,
                source: egui::MouseWheelSource::Wheel,
            }]);
            for _ in 0..60 {
                self.frame(vec![]);
            }
        }

        /// The focus moves with one frame, the page after it.
        fn settle(&mut self) {
            for _ in 0..4 {
                self.frame(vec![]);
            }
        }

        fn in_view(&self, field: usize) -> bool {
            self.clip.y_range().contains(self.fields[field].rect.top()) && self.clip.y_range().contains(self.fields[field].rect.bottom())
        }
    }

    #[test]
    fn the_page_follows_the_tab_key_both_ways() {
        let mut w = Window::new();
        let top = w.offset;
        for _ in 0..3 {
            w.key(Key::Tab, false);
        }
        assert!(w.beside[2].has_focus() && w.offset == top, "what stands beside the page does not move it");
        for i in 0..40 {
            w.key(Key::Tab, false);
            assert!(w.fields[i].has_focus() && w.in_view(i), "field {i}");
        }
        let bottom = w.offset;
        w.key(Key::Tab, false);
        assert!(!w.fields[39].has_focus() && w.offset == bottom, "the button below the page does not move it");
        for i in (0..40).rev() {
            w.key(Key::Tab, true);
            assert!(w.fields[i].has_focus() && w.in_view(i), "back to field {i}");
        }
    }

    #[test]
    fn a_refused_field_comes_into_view_once() {
        let mut w = Window::new();
        w.fields[2].request_focus();
        w.settle();
        w.bad = Some(30);
        w.page.refused();
        w.settle();
        assert!(w.in_view(30) && !w.in_view(2));
        assert!(w.fields[30].has_focus(), "the next keystroke must reach the refused control");
        // the message in the bar takes room from the page: the field stays in view
        w.bar = 200.0;
        w.settle();
        assert!(w.in_view(30));
        // from then on the user is free to go elsewhere
        w.key(Key::Tab, false);
        assert!(w.fields[31].has_focus());
        w.fields[5].request_focus();
        w.settle();
        assert!(w.in_view(5) && !w.in_view(30));
        w.bar = 260.0;
        w.settle();
        assert!(w.in_view(5));
    }

    /// The user reads another part of the page while the bar gets higher: the page stays where it is, for the refused field and
    /// for the focus.
    #[test]
    fn a_growing_bar_does_not_pull_the_page_back() {
        for refused in [true, false] {
            let mut w = Window::new();
            if refused {
                w.bad = Some(30);
                w.page.refused();
            } else {
                w.fields[30].request_focus();
            }
            w.settle();
            assert!(w.in_view(30));
            w.scroll(2000.0);
            let top = w.offset;
            assert!(!w.in_view(30));
            w.bar = 200.0;
            w.settle();
            assert_eq!(w.offset, top, "refused: {refused}");
            // back at the field, the bar must not cover it again
            w.scroll(-2000.0);
            w.fields[39].request_focus();
            w.settle();
            w.bar = 260.0;
            w.settle();
            assert!(w.in_view(39));
        }
    }

    #[test]
    fn a_refusal_without_a_field_leaves_the_page_alone() {
        let mut w = Window::new();
        let top = w.offset;
        w.page.refused();
        w.settle();
        w.bad = Some(30);
        w.settle();
        assert_eq!(w.offset, top, "a field that is wrong while the user types does not move the page either");
    }
}
