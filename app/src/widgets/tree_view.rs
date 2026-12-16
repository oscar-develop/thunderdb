//! Virtualized tree. The data comes from a `TreeSource`, which already knows which rows are visible.

use std::borrow::Cow;
use std::ops::Range;

use eframe::egui::{Color32, Id, Key, Modifiers, Rect, Ui, pos2, vec2};

use super::icons;
use super::list::{ListSpec, ListState, paint_line};
use crate::theme::{self, palette};

const ROW: f32 = 24.0;
const INDENT: f32 = 16.0;
const TAG: f32 = 52.0;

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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeEvent {
    /// Whoever receives the event expands the row, loading its children first if needed.
    Toggle(usize),
    Open(usize),
    Copy(usize),
}

pub struct TreeOutput {
    pub event: Option<TreeEvent>,
    /// Rows drawn in this frame.
    pub rows: Range<usize>,
    pub response: eframe::egui::Response,
}

pub fn tree_view(
    ui: &mut Ui,
    id: Id,
    state: &mut ListState,
    source: &dyn TreeSource,
) -> TreeOutput {
    let p = palette(ui);
    let spec = ListSpec::fill(ui, ROW, source.len());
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
        let mut text = Rect::from_min_max(
            pos2(left, rect.top()),
            pos2(rect.right() - 8.0, rect.bottom()),
        );
        let used = paint_line(painter, text, &item.detail, theme::small(), p.muted, true);
        if used > 0.0 {
            text.max.x -= used + 12.0;
        }
        paint_line(painter, text, &item.label, theme::body(), p.ink, false);
    });

    let event = event(ui, state, source, &out);
    TreeOutput {
        event,
        rows: out.viewport.rows,
        response: out.response,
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
