//! Virtual scrolling measured in rows.
//!
//! egui's `ScrollArea` works in pixels with `f32`, which stops telling single pixels apart
//! past 16.7 million (about 760,000 rows). Here the position is an `f64` in rows and only
//! the visible ones are turned into pixels, so it doesn't matter how many there are.

use std::ops::Range;

use eframe::egui::{CursorIcon, Id, Rect, Sense, Ui, pos2, vec2};

use crate::theme::palette;

const BAR: f32 = 10.0;
const MIN_HANDLE: f32 = 28.0;

#[derive(Clone, Copy, Debug, Default)]
pub struct VirtualScroll {
    /// First visible row; the fractional part is the fraction already scrolled.
    top: f64,
    x: f32,
    /// Rows that fit whole, according to the last frame.
    page: usize,
    /// Distance between the mouse and the start of the thumb being dragged.
    grab: f32,
}

#[derive(Clone, Debug)]
pub struct Viewport {
    /// Content area, without the bars.
    pub rect: Rect,
    pub rows: Range<usize>,
    pub x: f32,
    first_y: f32,
    row_height: f32,
}

impl Viewport {
    pub fn row_rect(&self, row: usize) -> Rect {
        // Only visible rows are subtracted: the difference is small and exact in f32.
        let y = self.first_y + (row - self.rows.start) as f32 * self.row_height;
        Rect::from_min_size(
            pos2(self.rect.left(), y),
            vec2(self.rect.width(), self.row_height),
        )
    }

    pub fn row_at(&self, y: f32) -> Option<usize> {
        let offset = ((y - self.first_y) / self.row_height).floor();
        let row = self.rows.start + offset.max(0.0) as usize;
        (self.rect.y_range().contains(y) && self.rows.contains(&row)).then_some(row)
    }
}

impl VirtualScroll {
    pub fn page(&self) -> usize {
        self.page.max(1)
    }

    pub fn top(&self) -> f64 {
        self.top
    }

    pub fn set_top(&mut self, row: f64) {
        self.top = row;
    }

    pub fn scroll_to_end(&mut self) {
        // It's clamped to the real maximum in the next `show`.
        self.top = f64::MAX;
    }

    /// Scrolls just enough for the row to be fully visible.
    pub fn reveal(&mut self, row: usize) {
        let row = row as f64;
        let page = self.page() as f64;
        if row < self.top {
            self.top = row;
        } else if row + 1.0 > self.top + page {
            self.top = row + 1.0 - page;
        }
    }

    #[cfg(test)]
    pub fn x(&self) -> f32 {
        self.x
    }

    /// Scrolls horizontally just enough to see a stretch. `covered` is the width hidden on the
    /// left by the pinned columns.
    pub fn reveal_x(&mut self, start: f32, end: f32, covered: f32, width: f32) {
        if start < self.x + covered {
            self.x = start - covered;
        } else if end > self.x + width {
            // If the stretch doesn't fit whole, its start wins.
            self.x = (end - width).min(start - covered);
        }
    }

    /// Handles the wheel and the bars, draws them and returns the rows to paint.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        id: Id,
        rect: Rect,
        row_height: f32,
        total: usize,
        content_width: f32,
    ) -> Viewport {
        let mut inner = rect;
        let horizontal = content_width > rect.width() - BAR;
        if horizontal {
            inner.max.y -= BAR;
        }
        let vertical = total as f32 * row_height > inner.height();
        if vertical {
            inner.max.x -= BAR;
        }
        let rows_fit = f64::from((inner.height() / row_height).max(0.0));
        self.page = rows_fit as usize;

        if ui.rect_contains_pointer(rect) {
            let delta = ui.input(|i| i.smooth_scroll_delta());
            self.top = self.top.min(total as f64) - f64::from(delta.y / row_height);
            self.x -= delta.x;
        }
        let max_top = (total as f64 - rows_fit).max(0.0);
        let max_x = (content_width - inner.width()).max(0.0);
        self.top = self.top.clamp(0.0, max_top);
        self.x = self.x.clamp(0.0, max_x);

        if vertical {
            let track = Rect::from_min_max(
                pos2(inner.right(), rect.top()),
                pos2(rect.right(), inner.bottom()),
            );
            let ratio = (rows_fit / total as f64) as f32;
            let at = if max_top > 0.0 {
                (self.top / max_top) as f32
            } else {
                0.0
            };
            if let Some(at) = self.bar(ui, id.with("v"), track, true, ratio, at) {
                self.top = f64::from(at) * max_top;
            }
        }
        if horizontal {
            let track = Rect::from_min_max(
                pos2(rect.left(), inner.bottom()),
                pos2(inner.right(), rect.bottom()),
            );
            let ratio = inner.width() / content_width;
            let at = if max_x > 0.0 { self.x / max_x } else { 0.0 };
            if let Some(at) = self.bar(ui, id.with("h"), track, false, ratio, at) {
                self.x = at * max_x;
            }
        }

        let first = self.top.floor();
        let start = first as usize;
        let end = ((self.top + rows_fit).ceil() as usize).min(total);
        let first_y = inner.top() - ((self.top - first) * f64::from(row_height)) as f32;
        Viewport {
            rect: inner,
            rows: start..end.max(start),
            x: self.x.round(),
            // Aligned to the pixel: text doesn't jitter while scrolling.
            first_y: first_y.round(),
            row_height,
        }
    }

    /// Draws a bar and returns the new position (0–1) if the user moves it.
    fn bar(
        &mut self,
        ui: &Ui,
        id: Id,
        track: Rect,
        vertical: bool,
        ratio: f32,
        at: f32,
    ) -> Option<f32> {
        let (start, length) = if vertical {
            (track.top(), track.height())
        } else {
            (track.left(), track.width())
        };
        let handle = (length * ratio).clamp(MIN_HANDLE.min(length), length);
        let free = (length - handle).max(1.0);
        let offset = start + at * free;

        let response = ui
            .interact(track, id, Sense::drag())
            .on_hover_cursor(CursorIcon::Default);
        let mut moved = None;
        let mut offset_now = offset;
        if let Some(pos) = response.interact_pointer_pos() {
            let pointer = if vertical { pos.y } else { pos.x };
            if response.drag_started() {
                let inside = (offset..=offset + handle).contains(&pointer);
                self.grab = if inside {
                    pointer - offset
                } else {
                    handle / 2.0
                };
            }
            let new = ((pointer - self.grab - start) / free).clamp(0.0, 1.0);
            offset_now = start + new * free;
            moved = Some(new);
        }

        let p = palette(ui);
        let color = if response.dragged() || response.hovered() {
            p.muted
        } else {
            p.line
        };
        let thickness = BAR - 4.0;
        let rect = if vertical {
            Rect::from_min_size(
                pos2(track.left() + 2.0, offset_now),
                vec2(thickness, handle),
            )
        } else {
            Rect::from_min_size(pos2(offset_now, track.top() + 2.0), vec2(handle, thickness))
        };
        ui.painter().rect_filled(rect, thickness / 2.0, color);
        moved
    }
}
