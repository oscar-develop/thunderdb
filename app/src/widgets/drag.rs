//! Picking up rows of a list with the mouse and dropping them elsewhere: a card that follows the
//! pointer, the mark of where it would go, and the rows gliding to their new place.

use eframe::egui::{
    self, Align2, Context, CursorIcon, Id, LayerId, Order, Painter, Rect, Response, Sense, Shadow,
    Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::theme::{self, Palette, palette};

/// How long a row takes to glide to its place.
const GLIDE: f32 = 0.18;
/// This close to the edge of the list, dragging scrolls it.
const EDGE: f32 = 44.0;
/// Opacity of a row left behind while its card is in the air.
pub const LEFT_BEHIND: f32 = 0.35;

/// What is being dragged, and where it was grabbed.
pub struct Carry<T> {
    pub what: T,
    grab: Vec2,
    size: Vec2,
}

impl<T> Carry<T> {
    /// `response` has just started to be dragged.
    pub fn new(ui: &Ui, response: &Response, what: T) -> Self {
        let origin = ui.input(|i| i.pointer.press_origin());
        let origin = origin.unwrap_or_else(|| response.rect.center());
        Self {
            what,
            grab: origin - response.rect.min,
            size: response.rect.size(),
        }
    }

    /// Where the card is now, under the pointer.
    pub fn rect(&self, ctx: &Context) -> Option<Rect> {
        let pointer = ctx.pointer_latest_pos()?;
        Some(Rect::from_min_size(pointer - self.grab, self.size))
    }
}

/// How a drag is going this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Moving,
    Dropped,
    Cancelled,
}

pub fn phase(ctx: &Context) -> Phase {
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        ctx.stop_dragging();
        Phase::Cancelled
    } else if ctx.input(|i| i.pointer.primary_down()) {
        ctx.set_cursor_icon(CursorIcon::Grabbing);
        Phase::Moving
    } else {
        Phase::Dropped
    }
}

/// Where to paint a row that takes up `rect`: when the list changes around it, it glides there.
/// Only inside the list's scroll area; `id` has to be the row's own, wherever it is.
pub fn glide(ui: &Ui, id: Id, rect: Rect) -> Rect {
    let top = ui.min_rect().top();
    let wanted = rect.top() - top;
    let y = ui
        .ctx()
        .animate_value_with_time(id.with("glide"), wanted, GLIDE);
    rect.translate(vec2(0.0, (y - wanted).round()))
}

/// The row was dropped with its card here: it glides from there.
pub fn land(ui: &Ui, id: Id, card: Rect) {
    let y = card.top() - ui.min_rect().top();
    ui.ctx().animate_value_with_time(id.with("glide"), y, 0.0);
}

/// Scrolls the list when something is held near its top or bottom edge.
pub fn edge_scroll(ui: &Ui) {
    let Some(pointer) = ui.ctx().pointer_latest_pos() else {
        return;
    };
    let area = ui.clip_rect();
    let into = |depth: f32| (depth / EDGE).clamp(0.0, 1.0);
    let up = into(area.top() + EDGE - pointer.y);
    let down = into(pointer.y - (area.bottom() - EDGE));
    let speed = (up - down) * 700.0 * ui.input(|i| i.stable_dt.min(0.05));
    if speed != 0.0 {
        ui.scroll_with_delta_animation(vec2(0.0, speed), egui::style::ScrollAnimation::none());
        ui.ctx().request_repaint();
    }
}

/// The card in the air, over everything else.
pub fn card(ui: &Ui, rect: Rect, paint: impl FnOnce(&Painter, Rect)) {
    let layer = LayerId::new(Order::Tooltip, Id::unique("carried-card"));
    let mut painter = ui.ctx().layer_painter(layer);
    let shadow = Shadow {
        offset: [0, 6],
        blur: 20,
        spread: 0,
        color: egui::Color32::from_black_alpha(if palette(ui).dark { 130 } else { 60 }),
    };
    painter.add(shadow.as_shape(rect, theme::RADIUS_CARD));
    painter.set_opacity(0.94);
    paint(&painter, rect);
}

/// Marks the group the card would fall into.
pub fn mark_group(ui: &Ui, rect: Rect) {
    let p: &Palette = palette(ui);
    ui.painter().rect(
        rect,
        f32::from(theme::RADIUS_CARD),
        p.accent.gamma_multiply(0.07),
        Stroke::new(1.5, p.accent),
        StrokeKind::Inside,
    );
}

/// The gap between `rects` the pointer is over: 0 is before the first.
pub fn gap(rects: &[Rect], y: f32) -> usize {
    rects.iter().filter(|r| r.center().y < y).count()
}

/// Marks a gap between `rects`.
pub fn mark_gap(ui: &Ui, rects: &[Rect], gap: usize) {
    let y = match gap.checked_sub(1).and_then(|i| rects.get(i)) {
        Some(above) => above.bottom() + 1.0,
        None => match rects.first() {
            Some(first) => first.top() - 1.0,
            None => return,
        },
    };
    // Over the first one it would be out of the list.
    let y = y.max(ui.clip_rect().top() + 4.0);
    let range = rects[0].x_range();
    let accent = palette(ui).accent;
    ui.painter().hline(range, y, Stroke::new(2.0, accent));
    ui.painter().circle_filled(pos2(range.min, y), 3.5, accent);
}

/// A place at the end of the list to drop what goes to no folder, when there is none in sight.
pub fn no_folder_strip(ui: &mut Ui, text: &str) -> Rect {
    let p = palette(ui);
    ui.add_space(6.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    ui.painter().rect_stroke(
        rect,
        f32::from(theme::RADIUS_CARD),
        Stroke::new(1.0, p.line),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        theme::small(),
        p.muted,
    );
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gap_changes_at_the_middle_of_each_group() {
        let rects: Vec<Rect> = [(0.0, 100.0), (100.0, 140.0)]
            .map(|(a, b)| Rect::from_min_max(pos2(0.0, a), pos2(10.0, b)))
            .to_vec();
        for (y, expected) in [(-5.0, 0), (40.0, 0), (60.0, 1), (110.0, 1), (130.0, 2)] {
            assert_eq!(gap(&rects, y), expected, "{y}");
        }
    }
}
