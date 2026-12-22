//! Virtualized list with selection and keyboard. The table, the tree and the viewers build on it.

use eframe::egui::{
    Event, EventFilter, FontId, Id, Key, Modifiers, Painter, Pos2, Rect, Response, Sense, Ui,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};

use super::scroll::{Viewport, VirtualScroll};
use crate::theme::palette;

#[derive(Default)]
pub struct ListState {
    pub scroll: VirtualScroll,
    pub selected: Option<usize>,
}

pub struct ListOutput {
    pub viewport: Viewport,
    pub response: Response,
    /// Row clicked and the mouse position.
    pub clicked: Option<(usize, Pos2)>,
    /// Double click or Enter.
    pub opened: Option<usize>,
    pub copy: bool,
}

pub struct ListSpec {
    pub rect: Rect,
    pub row_height: f32,
    pub total: usize,
    pub content_width: f32,
    /// Paints the background of the selected row and the one under the mouse.
    pub highlight: bool,
    /// The list also reports drags (for choosing text inside the rows).
    pub drag: bool,
}

impl ListSpec {
    /// List that fills all the available space, without horizontal scrolling.
    pub fn fill(ui: &Ui, row_height: f32, total: usize) -> Self {
        Self {
            rect: ui.available_rect_before_wrap(),
            row_height,
            total,
            content_width: 0.0,
            highlight: true,
            drag: false,
        }
    }
}

impl ListState {
    /// Handles the input and calls `draw` once per visible row.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        id: Id,
        spec: &ListSpec,
        mut draw: impl FnMut(&Painter, &Viewport, usize),
    ) -> ListOutput {
        let total = spec.total;
        ui.allocate_rect(spec.rect, Sense::hover());
        // The list may have shrunk since the last frame.
        self.selected = self.selected.filter(|s| *s < total);

        let has_focus = ui.memory(|m| m.has_focus(id));
        let (mut opened, mut copy) = (None, false);
        if has_focus {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    EventFilter {
                        vertical_arrows: true,
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                );
            });
            if let Some(row) = self.keyboard(ui, total) {
                self.selected = Some(row);
                self.scroll.reveal(row);
            }
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                opened = self.selected;
            }
            copy = ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy)));
        }

        let viewport = self.scroll.show(
            ui,
            id.with("scroll"),
            spec.rect,
            spec.row_height,
            total,
            spec.content_width,
        );
        let sense = if spec.drag {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let response = ui.interact(viewport.rect, id, sense);
        let mut clicked = None;
        if let Some(pos) = response.interact_pointer_pos()
            && (response.clicked() || response.secondary_clicked())
        {
            response.request_focus();
            if let Some(row) = viewport.row_at(pos.y) {
                self.selected = Some(row);
                clicked = Some((row, pos));
                if response.double_clicked() {
                    opened = Some(row);
                }
            }
        }

        let painter = ui.painter_at(viewport.rect);
        let hovered = response.hover_pos().and_then(|p| viewport.row_at(p.y));
        let p = palette(ui);
        for row in viewport.rows.clone() {
            if spec.highlight {
                let rect = viewport.row_rect(row);
                // Inset and rounded; the bar on the left tells the chosen row from the one under
                // the mouse also without colour.
                let shape = rect.shrink2(vec2(3.0, 1.0));
                if self.selected == Some(row) {
                    painter.rect_filled(shape, 6.0, p.selection);
                    let bar = Rect::from_min_size(
                        shape.min + vec2(0.0, 4.0),
                        vec2(3.0, shape.height() - 8.0),
                    );
                    painter.rect_filled(bar, 1.5, p.accent);
                } else if hovered == Some(row) {
                    painter.rect_filled(shape, 6.0, p.raised);
                }
            }
            draw(&painter, &viewport, row);
        }
        ListOutput {
            viewport,
            response,
            clicked,
            opened,
            copy,
        }
    }

    fn keyboard(&self, ui: &Ui, total: usize) -> Option<usize> {
        let last = total.checked_sub(1)?;
        let page = self.scroll.page();
        let at = self.selected;
        ui.input_mut(|i| {
            let mut press = |key| i.consume_key(Modifiers::NONE, key);
            if press(Key::ArrowDown) {
                Some(at.map_or(0, |r| r + 1))
            } else if press(Key::ArrowUp) {
                Some(at.map_or(0, |r| r.saturating_sub(1)))
            } else if press(Key::PageDown) {
                Some(at.unwrap_or(0) + page)
            } else if press(Key::PageUp) {
                Some(at.unwrap_or(0).saturating_sub(page))
            } else if press(Key::Home) {
                Some(0)
            } else if press(Key::End) {
                Some(last)
            } else {
                None
            }
        })
        .map(|row| row.min(last))
    }
}

/// Single-line text clipped to the width. Only what can be seen is laid out, so
/// a value of several megabytes costs the same as a short one.
pub fn line_job(text: &str, font: FontId, color: eframe::egui::Color32, width: f32) -> LayoutJob {
    let max_chars = (width / 3.0).max(1.0) as usize + 1;
    let mut shown = String::with_capacity(max_chars.min(text.len()));
    for c in text.chars().take(max_chars) {
        shown.push(match c {
            '\n' => '↵',
            '\t' => ' ',
            c if c.is_control() => '·',
            c => c,
        });
    }
    let mut job = LayoutJob::single_section(shown, TextFormat::simple(font, color));
    job.wrap = TextWrapping::truncate_at_width(width.max(1.0));
    job.break_on_newline = false;
    job
}

/// Same as `line_job`, centred vertically inside `rect`.
pub fn paint_line(
    painter: &Painter,
    rect: Rect,
    text: &str,
    font: FontId,
    color: eframe::egui::Color32,
    align_right: bool,
) -> f32 {
    if rect.width() < 4.0 || text.is_empty() {
        return 0.0;
    }
    let galley = painter.layout_job(line_job(text, font, color, rect.width()));
    let size = galley.size();
    let x = if align_right {
        rect.right() - size.x
    } else {
        rect.left()
    };
    let y = rect.center().y - size.y / 2.0;
    painter.galley(
        Pos2::new(x.max(rect.left()).round(), y.round()),
        galley,
        color,
    );
    size.x
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use std::ops::Range;

    const TOTAL: usize = 10_000_000;

    #[test]
    fn ten_million_rows_stay_exact_and_only_visible_ones_are_drawn() {
        let id = Id::unique("list");
        let mut h = Harness::builder()
            .with_size(eframe::egui::vec2(300.0, 400.0))
            .build_ui_state(
                move |ui, (list, drawn): &mut (ListState, Range<usize>)| {
                    let spec = ListSpec::fill(ui, 20.0, TOTAL);
                    let out = list.show(ui, id, &spec, |_, view, row| {
                        // Contiguous rows exactly 20 points apart, also at the end of the list.
                        let next = view.row_rect(row + 1).top();
                        assert_eq!(next - view.row_rect(row).top(), 20.0);
                    });
                    *drawn = out.viewport.rows;
                },
                (ListState::default(), 0..0),
            );
        h.run_steps(2);
        assert!(h.state().1.len() <= 21, "{:?}", h.state().1);

        h.hover_at(Pos2::new(100.0, 50.0));
        h.drag_at(Pos2::new(100.0, 50.0));
        h.drop_at(Pos2::new(100.0, 50.0));
        h.run_steps(2);
        assert!(h.state().0.selected.is_some_and(|row| row < 5));

        h.key_press(Key::End);
        h.run_steps(2);
        assert_eq!(h.state().0.selected, Some(TOTAL - 1));
        assert_eq!(h.state().1.end, TOTAL);

        // One row up and down doesn't move the view.
        let top = h.state().0.scroll.top();
        h.key_press(Key::ArrowUp);
        h.run_steps(2);
        assert_eq!(h.state().0.selected, Some(TOTAL - 2));
        assert_eq!(h.state().0.scroll.top(), top);

        h.key_press(Key::Home);
        h.run_steps(2);
        assert_eq!(h.state().0.selected, Some(0));
        assert_eq!(h.state().1.start, 0);
    }
}
