//! Tab bar (connections, queries…). Tabs are reordered by dragging and the right button opens
//! a menu with Duplicate (if the tab allows it) and Close.

use eframe::egui::{
    Color32, CornerRadius, CursorIcon, PointerButton, Rect, Role, ScrollArea, Sense, Stroke, Ui,
    WidgetInfo, pos2, scroll_area::ScrollBarVisibility, vec2,
};
use thunderdb_core::module::Icon;

use super::controls;
use super::icons;
use super::list::line_job;
use crate::i18n::{self, tr};
use crate::theme::{self, palette};

const HEIGHT: f32 = 40.0;
const MAX_TITLE: f32 = 200.0;
/// Gap between tabs.
const GAP: f32 = 2.0;

pub struct Tab<'a> {
    pub title: &'a str,
    /// Small line above the title: the database of a collection or a table.
    pub subtitle: Option<&'a str>,
    pub icon: Option<Icon>,
    /// Status dot next to the title.
    pub dot: Option<Color32>,
    /// Offers "Duplicate" in the right-click menu.
    pub duplicable: bool,
}

impl<'a> Tab<'a> {
    pub fn new(title: &'a str) -> Self {
        Self {
            title,
            subtitle: None,
            icon: None,
            dot: None,
            duplicable: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabEvent {
    Select(usize),
    Close(usize),
    Duplicate(usize),
    /// Dragged from `from` to `to` (final position, already without the tab in its old place).
    Move {
        from: usize,
        to: usize,
    },
}

pub fn tabs(ui: &mut Ui, salt: &str, items: &[Tab<'_>], active: usize) -> Option<TabEvent> {
    let p = palette(ui);
    let mut event = None;
    let bar = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), HEIGHT));
    ui.painter().rect_filled(bar, 0.0, p.panel);
    ui.painter()
        .hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, p.line));
    ScrollArea::horizontal()
        .id_salt(salt)
        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                let mut rects = Vec::with_capacity(items.len());
                let mut dragging = None;
                let mut dropped = None;
                for (i, tab) in items.iter().enumerate() {
                    let (rect, response, e) = one(ui, tab, i, i == active);
                    rects.push(rect);
                    if response.dragged() {
                        dragging = Some(i);
                    }
                    if response.drag_stopped() {
                        dropped = Some(i);
                    }
                    if let Some(e) = e {
                        event = Some(e);
                    }
                }
                let pointer = ui.input(|i| i.pointer.latest_pos());
                if let (Some(from), Some(pointer)) = (dragging.or(dropped), pointer) {
                    let slot = rects.iter().filter(|r| r.center().x < pointer.x).count();
                    let to = if slot > from { slot - 1 } else { slot };
                    if dragging.is_some() {
                        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                        if to != from {
                            let x = match slot {
                                0 => rects[0].left() - GAP / 2.0,
                                n => rects[n - 1].right() + GAP / 2.0,
                            };
                            let y = rects[from].y_range().shrink(6.0);
                            ui.painter().vline(x, y, Stroke::new(2.0, p.accent));
                        }
                    } else if to != from {
                        event = Some(TabEvent::Move { from, to });
                    }
                }
            });
        });
    event
}

/// Applies a `Move` to the list and keeps the same tab selected.
pub fn move_tab<T>(items: &mut Vec<T>, active: &mut usize, from: usize, to: usize) {
    if from >= items.len() || to >= items.len() || from == to {
        return;
    }
    let item = items.remove(from);
    items.insert(to, item);
    *active = if *active == from {
        to
    } else if from < *active && *active <= to {
        *active - 1
    } else if to <= *active && *active < from {
        *active + 1
    } else {
        *active
    };
}

fn one(
    ui: &mut Ui,
    tab: &Tab<'_>,
    index: usize,
    selected: bool,
) -> (Rect, eframe::egui::Response, Option<TabEvent>) {
    let p = palette(ui);
    let color = if selected { p.ink } else { p.muted };
    let galley = ui
        .painter()
        .layout_job(line_job(tab.title, theme::body(), color, MAX_TITLE));
    let sub = tab.subtitle.map(|s| {
        ui.painter()
            .layout_job(line_job(s, theme::small(), p.muted, MAX_TITLE))
    });
    let title = galley.size();
    let text_width = title.x.max(sub.as_ref().map_or(0.0, |s| s.size().x));
    let lead = if tab.icon.is_some() { 22.0 } else { 0.0 };
    let trail = if tab.dot.is_some() { 14.0 } else { 0.0 };
    let width = 12.0 + lead + text_width + trail + 32.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::click_and_drag());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, tab.title));
    let hovered = response.contains_pointer();
    let body = Rect::from_min_max(pos2(rect.left(), rect.top() + 4.0), rect.max);
    let corners = CornerRadius {
        nw: 9,
        ne: 9,
        sw: 0,
        se: 0,
    };

    let painter = ui.painter();
    if selected {
        painter.rect_filled(body, corners, p.bg);
        painter.rect_stroke(
            body,
            corners,
            Stroke::new(1.0, p.line),
            eframe::egui::StrokeKind::Inside,
        );
        // A line on top, in the brand colour, marks the open tab.
        painter.rect_filled(
            Rect::from_min_size(
                pos2(body.left() + 8.0, body.top()),
                vec2(body.width() - 16.0, 2.5),
            ),
            1.25,
            p.accent,
        );
        // No bottom border: the tab joins its content.
        painter.rect_filled(
            Rect::from_min_max(
                pos2(body.left() + 1.0, body.bottom() - 1.0),
                pos2(body.right() - 1.0, body.bottom()),
            ),
            0.0,
            p.bg,
        );
    } else if hovered || response.dragged() {
        painter.rect_filled(body.shrink2(vec2(0.0, 1.0)), corners, p.raised);
    }

    let mut x = rect.left() + 12.0;
    let y = body.center().y;
    if let Some(icon) = &tab.icon {
        let at = Rect::from_min_size(pos2(x, y - 8.0), vec2(16.0, 16.0));
        let tint = if selected { p.accent_ink } else { color };
        icons::paint(painter, at, icon, tint);
        x += lead;
    }
    let title_y = match &sub {
        Some(sub) => {
            let total = sub.size().y + title.y - 2.0;
            let top = (y - total / 2.0).round();
            painter.galley(pos2(x, top), sub.clone(), p.muted);
            top + sub.size().y - 2.0
        }
        None => (y - title.y / 2.0).round(),
    };
    painter.galley(pos2(x, title_y), galley, color);
    if let Some(dot) = tab.dot {
        painter.circle_filled(pos2(x + text_width + 9.0, y), 3.0, dot);
    }

    let close = Rect::from_center_size(pos2(rect.right() - 17.0, y), vec2(18.0, 18.0));
    let button = ui.interact(close, response.id.with("close"), Sense::click());
    button.widget_info(|| {
        let label = format!("{} {}", tr(i18n::CLOSE), tab.title);
        WidgetInfo::labeled(Role::Button, true, label)
    });
    if selected || hovered {
        if button.hovered() {
            ui.painter().circle_filled(close.center(), 9.0, p.hover);
        }
        icons::paint(ui.painter(), close.shrink(3.0), &icons::CLOSE, p.muted);
    }
    let mut menu = None;
    controls::context_menu(&response, |ui| {
        if tab.duplicable && ui.button(tr(i18n::DUPLICATE)).clicked() {
            menu = Some(TabEvent::Duplicate(index));
        }
        if ui.button(tr(i18n::CLOSE)).clicked() {
            menu = Some(TabEvent::Close(index));
        }
    });
    let event = if button.clicked() || response.clicked_by(PointerButton::Middle) {
        Some(TabEvent::Close(index))
    } else if response.clicked() {
        Some(TabEvent::Select(index))
    } else {
        menu
    };
    (rect, response, event)
}

#[cfg(test)]
mod tests {
    use super::move_tab;

    #[test]
    fn moving_keeps_the_active_tab() {
        let mut items = vec!['a', 'b', 'c', 'd'];
        let mut active = 1; // b
        move_tab(&mut items, &mut active, 0, 2);
        assert_eq!(items, ['b', 'c', 'a', 'd']);
        assert_eq!(items[active], 'b');
        move_tab(&mut items, &mut active, 3, 0);
        assert_eq!(items, ['d', 'b', 'c', 'a']);
        assert_eq!(items[active], 'b');
        move_tab(&mut items, &mut active, 1, 3);
        assert_eq!(items, ['d', 'c', 'a', 'b']);
        assert_eq!((items[active], active), ('b', 3));
        move_tab(&mut items, &mut active, 9, 0);
        assert_eq!(items, ['d', 'c', 'a', 'b']);
    }
}
