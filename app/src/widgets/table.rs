//! Table virtualized in rows and columns, with resizable widths and pinned columns.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Range;

use eframe::egui::{
    CursorIcon, Id, Key, Modifiers, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2,
    vec2,
};

use super::controls;
use super::icons;
use super::list::{ListSpec, ListState, paint_line};
use crate::i18n::{self, tr};
use crate::theme::{self, palette};

const ROW: f32 = 24.0;
const HEADER: f32 = 40.0;
/// Header of a table without types.
const SHORT_HEADER: f32 = 28.0;
const PAD: f32 = 8.0;
const MIN_WIDTH: f32 = 36.0;
const MAX_WIDTH: f32 = 2000.0;
/// Space the pinned columns always leave free so the others can be seen.
const MIN_FREE: f32 = 120.0;

pub struct Column {
    pub title: String,
    /// Second line of the header, usually the type.
    pub detail: String,
    pub width: f32,
    pub align_right: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    Text,
    Number,
    /// Painted dimmed to tell NULL from a string with that text.
    Null,
    /// Change pending to be applied.
    Changed,
    /// Cell of a new row, pending to be applied.
    Added,
    /// Cell of a row that is going to be deleted.
    Removed,
}

pub struct Cell<'a> {
    pub text: Cow<'a, str>,
    pub kind: CellKind,
}

pub trait TableSource {
    fn rows(&self) -> usize;
    fn cell(&self, row: usize, column: usize) -> Cell<'_>;

    /// Whole value, to copy: `cell` may return only the beginning.
    fn copy_text(&self, row: usize, column: usize) -> String {
        self.cell(row, column).text.into_owned()
    }

    /// Entries of a cell's right-click menu. Without any, there's no menu.
    fn cell_menu(&self, _row: usize, _column: usize) -> Vec<MenuItem> {
        Vec::new()
    }

    /// Entries added to a header's right-click menu, after pinning.
    fn header_menu(&self, _column: usize) -> Vec<MenuItem> {
        Vec::new()
    }
}

/// An entry of a menu given by the source. The table returns its `id` when it's chosen.
pub struct MenuItem {
    pub id: usize,
    pub label: String,
    pub enabled: bool,
    /// A line above it, to separate groups.
    pub separator: bool,
}

impl MenuItem {
    pub fn new(id: usize, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            enabled: true,
            separator: false,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn separated(mut self) -> Self {
        self.separator = true;
        self
    }
}

/// Draws the entries; the chosen one closes the menu.
fn menu_items(ui: &mut Ui, items: &[MenuItem]) -> Option<usize> {
    let mut chosen = None;
    for item in items {
        if item.separator {
            ui.separator();
        }
        if ui
            .add_enabled(item.enabled, eframe::egui::Button::new(&item.label))
            .clicked()
        {
            chosen = Some(item.id);
            ui.close();
        }
    }
    chosen
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: usize,
    pub descending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableEvent {
    /// Double click or Enter on a cell.
    Open { row: usize, column: usize },
    /// Click on a header.
    Sort(usize),
    /// An entry of a cell's menu (`TableSource::cell_menu`).
    CellMenu {
        row: usize,
        column: usize,
        item: usize,
    },
    /// An entry of a header's menu (`TableSource::header_menu`).
    HeaderMenu { column: usize, item: usize },
}

#[derive(Default)]
pub struct TableState {
    pub list: ListState,
    pub column: usize,
    /// Columns pinned to the left: they don't move with horizontal scrolling.
    pub pinned: BTreeSet<usize>,
    /// Columns not shown.
    pub hidden: BTreeSet<usize>,
    /// Cell of the last right click, for its menu.
    menu_cell: Option<(usize, usize)>,
}

/// Order and position of the columns on screen, with the pinned ones in front.
struct Layout {
    /// Column at each position.
    order: Vec<usize>,
    /// Left edge of each position, not counting the scroll.
    edges: Vec<f32>,
    /// How many positions, from the first, are pinned.
    fixed: usize,
}

impl Layout {
    fn new(
        columns: &[Column],
        pinned: &BTreeSet<usize>,
        hidden: &BTreeSet<usize>,
        width: f32,
    ) -> Self {
        // The ones that don't fit behave as normal ones: otherwise they'd cover the rest for good.
        let mut used = 0.0;
        let mut order: Vec<usize> = pinned
            .iter()
            .copied()
            .filter(|c| *c < columns.len() && !hidden.contains(c))
            .take_while(|c| {
                used += columns[*c].width;
                used <= width - MIN_FREE
            })
            .collect();
        let fixed = order.len();
        let rest =
            (0..columns.len()).filter(|c| !order[..fixed].contains(c) && !hidden.contains(c));
        let rest: Vec<usize> = rest.collect();
        order.extend(rest);

        let mut edges = Vec::with_capacity(order.len() + 1);
        let mut edge = 0.0;
        edges.push(edge);
        for c in &order {
            edge += columns[*c].width;
            edges.push(edge);
        }
        Self {
            order,
            edges,
            fixed,
        }
    }

    fn content_width(&self) -> f32 {
        self.edges[self.order.len()]
    }

    fn fixed_width(&self) -> f32 {
        self.edges[self.fixed]
    }

    /// Visible positions. The pinned ones go last so they end up above the others.
    fn shown(&self, x: f32, width: f32) -> Vec<usize> {
        let fixed = self.fixed_width();
        visible(&self.edges, x + fixed, width - fixed)
            .chain(0..self.fixed)
            .collect()
    }

    fn is_fixed(&self, slot: usize) -> bool {
        slot < self.fixed
    }

    /// Rectangle of a position inside `line`, which starts where the first column does.
    fn rect(&self, slot: usize, line: Rect, x: f32) -> Rect {
        let x = line.left() - if self.is_fixed(slot) { 0.0 } else { x };
        Rect::from_min_max(
            pos2(x + self.edges[slot], line.top()),
            pos2(x + self.edges[slot + 1], line.bottom()),
        )
    }

    /// Area where a position can be drawn: the moving ones don't overlap the pinned ones.
    fn clip(&self, slot: usize, area: Rect) -> Rect {
        if self.is_fixed(slot) {
            area
        } else {
            area.with_min_x(area.left() + self.fixed_width())
        }
    }

    /// Column at `offset` points from the visible left edge.
    fn column_at(&self, offset: f32, x: f32) -> Option<usize> {
        let at = if offset < self.fixed_width() {
            offset
        } else {
            offset + x
        };
        let slot = self
            .edges
            .windows(2)
            .position(|e| e[0] <= at && at < e[1])?;
        self.order.get(slot).copied()
    }
}

impl TableState {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        id: Id,
        columns: &mut [Column],
        sort: Option<Sort>,
        source: &dyn TableSource,
    ) -> Option<TableEvent> {
        let p = palette(ui);
        let area = ui.available_rect_before_wrap();
        let total = source.rows();
        let gutter = 18.0 + 7.5 * total.max(1).ilog10() as f32 + 7.5;
        let height = if columns.iter().all(|c| c.detail.is_empty()) {
            SHORT_HEADER
        } else {
            HEADER
        };
        let header = Rect::from_min_size(area.min, vec2(area.width(), height));
        let body = Rect::from_min_max(pos2(area.left() + gutter, header.bottom()), area.max);
        self.column = self.column.min(columns.len().saturating_sub(1));

        let layout = Layout::new(columns, &self.pinned, &self.hidden, body.width());

        let selected_before = self.list.selected;
        let column = self.column;
        let spec = ListSpec {
            rect: body,
            row_height: ROW,
            total,
            content_width: layout.content_width(),
            highlight: true,
            drag: false,
        };
        let mut shown_slots: Option<Vec<usize>> = None;
        let out = self.list.show(ui, id, &spec, |painter, view, row| {
            let slots = shown_slots.get_or_insert_with(|| layout.shown(view.x, view.rect.width()));
            let line = view.row_rect(row);
            for slot in slots.iter().copied() {
                let c = layout.order[slot];
                let rect = layout.rect(slot, line, view.x);
                let painter = painter.with_clip_rect(layout.clip(slot, view.rect));
                let cell = source.cell(row, c);
                let color = match cell.kind {
                    CellKind::Text => p.ink,
                    CellKind::Number => p.number,
                    CellKind::Null => p.muted,
                    CellKind::Changed => p.accent_ink,
                    CellKind::Added => p.ok,
                    CellKind::Removed => p.error,
                };
                if matches!(
                    cell.kind,
                    CellKind::Changed | CellKind::Added | CellKind::Removed
                ) {
                    painter.rect_filled(rect, 0.0, color.gamma_multiply(0.12));
                }
                if cell.kind == CellKind::Removed {
                    let y = rect.center().y;
                    painter.hline(
                        rect.x_range(),
                        y,
                        Stroke::new(1.0, color.gamma_multiply(0.6)),
                    );
                }
                let inner = rect.shrink2(vec2(PAD, 0.0));
                paint_line(
                    &painter,
                    inner,
                    &cell.text,
                    theme::mono(),
                    color,
                    columns[c].align_right,
                );
                if selected_before == Some(row) && c == column {
                    let stroke = Stroke::new(1.0, p.accent_ink);
                    painter.rect_stroke(rect, 2.0, stroke, StrokeKind::Inside);
                }
            }
        });
        let view = &out.viewport;

        if let Some((_, pos)) = out.clicked
            && let Some(c) = layout.column_at(pos.x - view.rect.left(), view.x)
        {
            self.column = c;
        }
        if out.response.has_focus() {
            self.move_column(ui, &layout, view.rect.width());
        }
        if let Some(row) = self.list.selected {
            let text = || source.cell(row, self.column).text.into_owned();
            out.response
                .widget_info(|| WidgetInfo::labeled(Role::Cell, true, text()));
            if out.copy {
                ui.ctx().copy_text(source.copy_text(row, self.column));
            }
        }
        let cell_event = self.cell_menu(&out, total, source);

        ui.painter().rect_filled(header, 0.0, p.panel);
        self.paint_gutter(ui, area, view, total);
        let mut event = self.header(
            ui,
            id,
            header.with_min_x(view.rect.left()),
            view.x,
            &layout,
            columns,
            sort,
            source,
        );

        // Vertical lines between columns.
        let lines = ui.painter_at(area);
        let bottom = view.row_rect(view.rows.end).top().min(view.rect.bottom());
        let grid = Rect::from_min_max(pos2(view.rect.left(), header.top()), view.rect.max);
        for slot in layout.shown(view.x, view.rect.width()) {
            let x = layout.rect(slot, view.rect, view.x).right();
            // The edge of the pinned area is marked more when there are columns hidden behind it.
            let last_fixed = slot + 1 == layout.fixed;
            let color = if last_fixed && view.x > 0.0 {
                p.accent_ink
            } else if last_fixed {
                p.muted
            } else {
                p.line
            };
            lines
                .with_clip_rect(layout.clip(slot, grid).expand2(vec2(1.0, 0.0)))
                .vline(x, header.top()..=bottom, Stroke::new(1.0, color));
        }
        lines.hline(header.x_range(), header.bottom(), Stroke::new(1.0, p.line));

        if let Some(row) = out.opened {
            event = Some(TableEvent::Open {
                row,
                column: self.column,
            });
        }
        event.or(cell_event)
    }

    /// The menu of the cell that got the right click, if the source gives one.
    fn cell_menu(
        &mut self,
        out: &super::list::ListOutput,
        total: usize,
        source: &dyn TableSource,
    ) -> Option<TableEvent> {
        if out.response.secondary_clicked() {
            self.menu_cell = out.clicked.map(|(row, _)| (row, self.column));
        }
        let (row, column) = self.menu_cell.filter(|(row, _)| *row < total)?;
        let items = source.cell_menu(row, column);
        if items.is_empty() {
            self.menu_cell = None;
            return None;
        }
        let mut chosen = None;
        let open = controls::context_menu(&out.response, |ui| chosen = menu_items(ui, &items));
        // Closed, the entries are no longer asked for on every frame.
        if open.is_none() {
            self.menu_cell = None;
        }
        chosen.map(|item| TableEvent::CellMenu { row, column, item })
    }

    /// ← and → go through the columns in the order they're shown.
    fn move_column(&mut self, ui: &Ui, layout: &Layout, width: f32) {
        let (left, right) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowLeft),
                i.consume_key(Modifiers::NONE, Key::ArrowRight),
            )
        });
        let Some(slot) = layout.order.iter().position(|c| *c == self.column) else {
            return;
        };
        let slot = match (left, right) {
            (true, false) => slot.saturating_sub(1),
            (false, true) => (slot + 1).min(layout.order.len() - 1),
            _ => return,
        };
        self.column = layout.order[slot];
        if !layout.is_fixed(slot) {
            self.list.scroll.reveal_x(
                layout.edges[slot],
                layout.edges[slot + 1],
                layout.fixed_width(),
                width,
            );
        }
    }

    fn paint_gutter(&self, ui: &Ui, area: Rect, view: &super::scroll::Viewport, total: usize) {
        let p = palette(ui);
        let rect = Rect::from_min_max(
            pos2(area.left(), view.rect.top()),
            pos2(view.rect.left(), view.rect.bottom()),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, p.panel);
        for row in view.rows.clone().take_while(|r| *r < total) {
            let line = view.row_rect(row);
            let cell = Rect::from_min_max(
                pos2(rect.left() + 4.0, line.top()),
                pos2(rect.right() - PAD, line.bottom()),
            );
            let color = if self.list.selected == Some(row) {
                p.accent_ink
            } else {
                p.muted
            };
            paint_line(
                &painter,
                cell,
                &(row + 1).to_string(),
                theme::small(),
                color,
                true,
            );
        }
    }

    #[expect(clippy::too_many_arguments, reason = "geometry shared with the body")]
    fn header(
        &mut self,
        ui: &mut Ui,
        id: Id,
        area: Rect,
        scroll_x: f32,
        layout: &Layout,
        columns: &mut [Column],
        sort: Option<Sort>,
        source: &dyn TableSource,
    ) -> Option<TableEvent> {
        let p = palette(ui);
        let mut event = None;
        for slot in layout.shown(scroll_x, area.width()) {
            let c = layout.order[slot];
            let rect = layout.rect(slot, area, scroll_x);
            let clip = layout.clip(slot, area);
            let painter = ui.painter_at(clip);
            let title = columns[c].title.clone();

            let click = ui.interact(rect.intersect(clip), id.with(("header", c)), Sense::click());
            click.widget_info(|| WidgetInfo::labeled(Role::Button, true, &title));
            let hovered = click.contains_pointer();
            if hovered {
                painter.rect_filled(rect, 0.0, p.raised);
            }
            if click.clicked() {
                event = Some(TableEvent::Sort(c));
            }

            let pinned = self.pinned.contains(&c);
            let action = tr(if pinned {
                i18n::UNPIN_COLUMN
            } else {
                i18n::PIN_COLUMN
            });
            let mut toggle = false;
            controls::context_menu(&click, |ui| {
                if ui.button(action).clicked() {
                    toggle = true;
                    ui.close();
                }
                let items = source.header_menu(c);
                if !items.is_empty() {
                    ui.separator();
                }
                if let Some(item) = menu_items(ui, &items) {
                    event = Some(TableEvent::HeaderMenu { column: c, item });
                }
            });

            let mut inner = rect.shrink2(vec2(PAD, 4.0));
            if pinned || hovered {
                let at = Rect::from_center_size(
                    pos2(inner.right() - 7.0, inner.center().y),
                    vec2(20.0, 20.0),
                );
                let button = ui
                    .interact(at.intersect(clip), id.with(("pin", c)), Sense::click())
                    .on_hover_text(action);
                button.widget_info(|| {
                    WidgetInfo::labeled(Role::Button, true, format!("{action} {title}"))
                });
                toggle |= button.clicked();
                if button.hovered() {
                    painter.rect_filled(at, 4.0, p.hover);
                }
                let color = if pinned { p.accent_ink } else { p.muted };
                icons::paint(&painter, at.shrink(3.0), &icons::PIN, color);
                inner.max.x -= 20.0;
            }
            if toggle && !self.pinned.remove(&c) {
                self.pinned.insert(c);
            }
            if let Some(s) = sort.filter(|s| s.column == c) {
                let at = Rect::from_min_size(
                    pos2(inner.right() - 12.0, inner.center().y - 6.0),
                    vec2(12.0, 12.0),
                );
                let icon = if s.descending {
                    &icons::SORT_DOWN
                } else {
                    &icons::SORT_UP
                };
                icons::paint(&painter, at, icon, p.accent_ink);
                inner.max.x -= 16.0;
            }
            let half = if columns[c].detail.is_empty() {
                1.0
            } else {
                0.54
            };
            let (top, bottom) = inner.split_top_bottom_at_fraction(half);
            paint_line(&painter, top, &title, theme::body(), p.ink, false);
            paint_line(
                &painter,
                bottom,
                &columns[c].detail,
                theme::small(),
                p.muted,
                false,
            );

            let grip = Rect::from_center_size(
                pos2(rect.right(), area.center().y),
                vec2(8.0, area.height()),
            );
            let drag = ui
                .interact(
                    grip.intersect(clip),
                    id.with(("grip", c)),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(CursorIcon::ResizeHorizontal);
            if drag.dragged() {
                let width = columns[c].width + drag.drag_delta().x;
                columns[c].width = width.clamp(MIN_WIDTH, MAX_WIDTH);
            }
        }
        event
    }
}

/// Columns that are visible, fully or partly.
fn visible(edges: &[f32], x: f32, width: f32) -> Range<usize> {
    let count = edges.len().saturating_sub(1);
    let start = edges.partition_point(|e| *e <= x).saturating_sub(1);
    let end = edges.partition_point(|e| *e < x + width).min(count);
    start.min(end)..end
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Pos2;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    struct Numbers;

    impl TableSource for Numbers {
        fn rows(&self) -> usize {
            100
        }

        fn cell(&self, row: usize, column: usize) -> Cell<'_> {
            Cell {
                text: format!("{row}/{column}").into(),
                kind: CellKind::Text,
            }
        }
    }

    fn columns(count: usize) -> Vec<Column> {
        (0..count)
            .map(|i| Column {
                title: format!("c{i}"),
                detail: String::new(),
                width: 100.0,
                align_right: false,
            })
            .collect()
    }

    #[test]
    fn pinned_columns_go_first_and_do_not_move() {
        let layout = Layout::new(
            &columns(10),
            &BTreeSet::from([4, 0, 99]),
            &BTreeSet::new(),
            500.0,
        );
        assert_eq!(layout.fixed, 2);
        assert_eq!(layout.order[..4], [0, 4, 1, 2]);
        // Scrolled 250: the pinned ones are still there and the moving ones show from halfway through the 3rd.
        assert_eq!(layout.shown(250.0, 500.0), [4, 5, 6, 7, 0, 1]);
        assert_eq!(layout.column_at(150.0, 250.0), Some(4));
        assert_eq!(layout.column_at(210.0, 250.0), Some(3));
    }

    #[test]
    fn pinned_columns_never_cover_the_whole_table() {
        let all = (0..10).collect();
        assert_eq!(
            Layout::new(&columns(10), &all, &BTreeSet::new(), 500.0).fixed,
            3
        );
        assert_eq!(
            Layout::new(&columns(10), &all, &BTreeSet::new(), 50.0).fixed,
            0
        );
    }

    #[test]
    fn pin_from_the_header_and_scroll_with_the_keyboard() {
        let id = Id::unique("table");
        let mut columns = columns(20);
        let mut h = Harness::builder()
            .with_size(vec2(600.0, 400.0))
            .build_ui_state(
                move |ui, state: &mut TableState| {
                    state.show(ui, id, &mut columns, None, &Numbers);
                },
                TableState::default(),
            );
        let click = |h: &mut Harness<'_, TableState>, x: f32, y: f32| {
            h.drag_at(Pos2::new(x, y));
            h.drop_at(Pos2::new(x, y));
            h.run_steps(3);
        };
        h.hover_at(Pos2::new(60.0, 20.0));
        h.run_steps(2);
        h.get_by_label(&format!("{} c0", tr(i18n::PIN_COLUMN)))
            .click();
        h.run_steps(3);
        assert_eq!(h.state().pinned, BTreeSet::from([0]));

        // Up to the last column: the view follows it.
        click(&mut h, 60.0, 100.0);
        assert_eq!(h.state().column, 0);
        for _ in 0..19 {
            h.key_press(Key::ArrowRight);
            h.run_steps(1);
        }
        h.run_steps(2);
        assert_eq!(h.state().column, 19);
        let x = h.state().list.scroll.x();
        assert!(x > 1000.0, "{x}");

        // Where the pinned column was, it's still there, not the one that passed under it.
        click(&mut h, 60.0, 100.0);
        assert_eq!(h.state().column, 0);
        assert_eq!(h.state().list.scroll.x(), x);
    }

    #[test]
    fn hidden_columns_take_no_place() {
        let layout = Layout::new(
            &columns(5),
            &BTreeSet::from([1, 3]),
            &BTreeSet::from([1, 2]),
            500.0,
        );
        assert_eq!(layout.order, [3, 0, 4]);
        assert_eq!(layout.fixed, 1);
        assert_eq!(layout.content_width(), 300.0);
        assert_eq!(layout.column_at(150.0, 0.0), Some(0));
    }

    /// A source with menus: the cell's offers its row and column, the header's its column.
    struct WithMenus;

    impl TableSource for WithMenus {
        fn rows(&self) -> usize {
            100
        }

        fn cell(&self, row: usize, column: usize) -> Cell<'_> {
            Numbers.cell(row, column)
        }

        fn cell_menu(&self, row: usize, column: usize) -> Vec<MenuItem> {
            vec![
                MenuItem::new(1, format!("cell {row}/{column}")),
                MenuItem::new(2, "off").enabled(false).separated(),
            ]
        }

        fn header_menu(&self, column: usize) -> Vec<MenuItem> {
            vec![MenuItem::new(3, format!("header {column}"))]
        }
    }

    type MenuState = (TableState, Vec<TableEvent>, bool);

    fn right_click(h: &mut Harness<'_, MenuState>, at: Pos2) {
        h.hover_at(at);
        h.run_steps(1);
        for pressed in [true, false] {
            h.event(eframe::egui::Event::PointerButton {
                pos: at,
                button: eframe::egui::PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        h.run_steps(3);
    }

    fn menu_harness(menus: bool) -> Harness<'static, MenuState> {
        let id = Id::unique(("table-menus", menus));
        let mut columns = columns(5);
        Harness::builder()
            .with_size(vec2(600.0, 400.0))
            .build_ui_state(
                move |ui, (state, events, menus): &mut MenuState| {
                    let source: &dyn TableSource = if *menus { &WithMenus } else { &Numbers };
                    if let Some(event) = state.show(ui, id, &mut columns, None, source) {
                        events.push(event);
                    }
                },
                (TableState::default(), Vec::new(), menus),
            )
    }

    #[test]
    fn cell_and_header_menus_come_from_the_source() {
        let mut h = menu_harness(true);
        h.run_steps(2);
        // Second row, second column: the gutter, a 100-point column and a 24-point row.
        let cell = Pos2::new(160.0, 80.0);
        right_click(&mut h, cell);
        let (row, column) = (h.state().0.list.selected.unwrap(), h.state().0.column);
        h.get_by_label(&format!("cell {row}/{column}")).click();
        h.run_steps(2);
        assert_eq!(
            h.state().1,
            [TableEvent::CellMenu {
                row,
                column,
                item: 1
            }]
        );
        // A disabled entry does nothing.
        right_click(&mut h, cell);
        h.get_by_label("off").click();
        h.run_steps(2);
        assert_eq!(h.state().1.len(), 1);
        h.key_press(Key::Escape);
        h.run_steps(2);

        // The header keeps pinning and adds the source's entries.
        h.state_mut().1.clear();
        let header = h.get_by_label("c2").rect().center();
        right_click(&mut h, header);
        h.get_by_label(tr(i18n::PIN_COLUMN));
        h.get_by_label("header 2").click();
        h.run_steps(2);
        assert_eq!(h.state().1, [TableEvent::HeaderMenu { column: 2, item: 3 }]);
    }

    #[test]
    fn without_entries_a_cell_has_no_menu() {
        let mut h = menu_harness(false);
        h.run_steps(2);
        let buttons = |h: &Harness<'_, MenuState>| {
            h.query_all_by_role(eframe::egui::accesskit::Role::Button)
                .count()
        };
        let before = buttons(&h);
        right_click(&mut h, Pos2::new(160.0, 80.0));
        assert_eq!(h.state().0.list.selected, Some(1));
        assert_eq!(buttons(&h), before);
        assert!(h.state().1.is_empty());
    }

    #[test]
    fn only_visible_columns() {
        let edges = [0.0, 100.0, 200.0, 300.0];
        assert_eq!(visible(&edges, 0.0, 100.0), 0..1);
        assert_eq!(visible(&edges, 50.0, 100.0), 0..2);
        assert_eq!(visible(&edges, 100.0, 500.0), 1..3);
        assert_eq!(visible(&[0.0], 0.0, 100.0), 0..0);
    }
}
