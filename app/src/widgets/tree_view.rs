//! Virtualized tree. The data comes from a `TreeSource`, which already knows which rows are visible.

use std::borrow::Cow;
use std::ops::Range;

use eframe::egui::{Color32, Id, Key, Modifiers, Rect, Role, Sense, Ui, WidgetInfo, pos2, vec2};

use super::icons;
use super::list::{ListSpec, ListState, paint_line};
use crate::theme::{self, palette};

const ROW: f32 = 24.0;
const INDENT: f32 = 16.0;
const TAG: f32 = 52.0;
/// Side of the row's button.
const ACTION: f32 = 20.0;

pub struct TreeRow<'a> {
    pub label: Cow<'a, str>,
    /// Dimmed text on the right (count, expiry…).
    pub detail: Cow<'a, str>,
    /// Coloured label in front of the text, in a fixed-width column.
    pub tag: Option<(Cow<'a, str>, Color32)>,
    pub depth: usize,
    /// `Some` if it can be expanded, even if its children haven't been loaded yet.
    pub open: Option<bool>,
}

pub trait TreeSource {
    fn len(&self) -> usize;

    fn row(&self, index: usize) -> Option<TreeRow<'_>>;

    fn parent(&self, index: usize) -> Option<usize> {
        let depth = self.row(index)?.depth;
        (0..index)
            .rev()
            .find(|i| self.row(*i).is_some_and(|r| r.depth < depth))
    }

    /// Whether double click or Enter opens the row even if it has children (the arrow expands them).
    fn opens(&self, _index: usize) -> bool {
        false
    }

    /// Small button shown at the right of the row under the mouse: its accessible name and tooltip.
    fn action(&self, _index: usize) -> Option<Cow<'_, str>> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeEvent {
    /// Whoever receives the event expands the row, loading its children first if needed.
    Toggle(usize),
    Open(usize),
    Copy(usize),
    /// Click on the row's button (`TreeSource::action`).
    Action(usize),
}

pub struct TreeOutput {
    pub event: Option<TreeEvent>,
    /// Rows drawn in this frame.
    pub rows: Range<usize>,
    pub response: eframe::egui::Response,
    /// Row that received a right click in this frame (it is also selected).
    pub secondary: Option<usize>,
}

pub fn tree_view(
    ui: &mut Ui,
    id: Id,
    state: &mut ListState,
    source: &dyn TreeSource,
) -> TreeOutput {
    let p = palette(ui);
    let spec = ListSpec::fill(ui, ROW, source.len());
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let out = state.show(ui, id, &spec, |painter, view, row| {
        let Some(item) = source.row(row) else {
            return;
        };
        let rect = view.row_rect(row);
        let mut left = rect.left() + 8.0 + item.depth as f32 * INDENT;
        if let Some(open) = item.open {
            let icon = if open {
                &icons::CHEVRON_DOWN
            } else {
                &icons::CHEVRON_RIGHT
            };
            let at = Rect::from_min_size(pos2(left, rect.center().y - 6.0), vec2(12.0, 12.0));
            icons::paint(painter, at, icon, p.muted);
        }
        left += 18.0;
        if let Some((tag, color)) = &item.tag {
            let at = Rect::from_min_size(pos2(left, rect.top()), vec2(TAG - 6.0, rect.height()));
            paint_line(painter, at, tag, theme::small(), *color, false);
            left += TAG;
        }
        // What's on the right goes first: a very long name gets clipped, but doesn't cover it.
        // The row's button, when the mouse is over it, takes the right end.
        let button = pointer.is_some_and(|at| rect.contains(at)) && source.action(row).is_some();
        let right = if button { ACTION + 4.0 } else { 0.0 };
        let mut text = Rect::from_min_max(
            pos2(left, rect.top()),
            pos2(rect.right() - 8.0 - right, rect.bottom()),
        );
        let used = paint_line(painter, text, &item.detail, theme::small(), p.muted, true);
        if used > 0.0 {
            text.max.x -= used + 12.0;
        }
        paint_line(painter, text, &item.label, theme::body(), p.ink, false);
    });

    let mut event = event(ui, state, source, &out);
    // Drawn after the rows so it is on top of the list and takes its clicks.
    if let Some(at) = pointer
        && out.viewport.rect.contains(at)
        && let Some(row) = out.viewport.row_at(at.y)
        && let Some(label) = source.action(row)
    {
        let line = out.viewport.row_rect(row);
        let rect = Rect::from_center_size(
            pos2(line.right() - 4.0 - ACTION / 2.0, line.center().y),
            vec2(ACTION, ACTION),
        );
        let button = ui
            .interact(rect, id.with("action"), Sense::click())
            .on_hover_text(label.as_ref());
        button.widget_info(|| WidgetInfo::labeled(Role::Button, true, label.as_ref()));
        let painter = ui.painter_at(out.viewport.rect);
        let color = if button.hovered() {
            painter.rect_filled(rect, 4.0, p.hover);
            p.ink
        } else {
            p.muted
        };
        icons::paint(&painter, rect.shrink(3.0), &icons::TABLE, color);
        if button.clicked() {
            state.selected = Some(row);
            event = Some(TreeEvent::Action(row));
        }
    }
    let secondary = out
        .clicked
        .filter(|_| out.response.secondary_clicked())
        .map(|(row, _)| row);
    TreeOutput {
        event,
        rows: out.viewport.rows,
        response: out.response,
        secondary,
    }
}

fn event(
    ui: &Ui,
    state: &mut ListState,
    source: &dyn TreeSource,
    out: &super::list::ListOutput,
) -> Option<TreeEvent> {
    if let Some((row, pos)) = out.clicked
        && let Some(item) = source.row(row)
        && item.open.is_some()
    {
        let chevron = out.viewport.rect.left() + item.depth as f32 * INDENT + 24.0;
        if out.response.clicked() && pos.x <= chevron {
            return Some(TreeEvent::Toggle(row));
        }
    }
    if let Some(row) = out.opened
        && let Some(item) = source.row(row)
    {
        return Some(if item.open.is_some() && !source.opens(row) {
            TreeEvent::Toggle(row)
        } else {
            TreeEvent::Open(row)
        });
    }
    let row = state.selected?;
    if out.copy {
        return Some(TreeEvent::Copy(row));
    }
    if !out.response.has_focus() {
        return None;
    }
    let (left, right) = ui.input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::ArrowLeft),
            i.consume_key(Modifiers::NONE, Key::ArrowRight),
        )
    });
    let open = source.row(row)?.open;
    if (right && open == Some(false)) || (left && open == Some(true)) {
        return Some(TreeEvent::Toggle(row));
    }
    // ← on a collapsed row goes up to its parent, as in any file explorer.
    if left && let Some(parent) = source.parent(row) {
        state.selected = Some(parent);
        state.scroll.reveal(parent);
    }
    None
}
