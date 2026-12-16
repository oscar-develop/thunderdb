//! Suggestion list under the cursor: ↑/↓ to choose, Enter or Tab to accept and Esc to
//! close. Keys are read before the field is drawn, so it doesn't receive them.

use eframe::egui::{
    Align, Align2, Area, Color32, Frame, Id, Key, Label, Layout, Modifiers, Order, Pos2, RichText,
    Sense, Shape, Ui, vec2,
};

use crate::theme::{self, palette};

const ROWS: usize = 9;

pub struct Row<'a> {
    pub label: &'a str,
    pub tag: &'a str,
    pub color: Color32,
    pub detail: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    Accept,
    Close,
}

/// Reads the list's keys. Call only if it's open and the field has focus.
pub fn keys(ui: &Ui, selected: &mut usize, total: usize) -> Option<KeyAction> {
    if total == 0 {
        return None;
    }
    let (down, up, accept, close) = ui.input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::Enter) || i.consume_key(Modifiers::NONE, Key::Tab),
            i.consume_key(Modifiers::NONE, Key::Escape),
        )
    });
    if down {
        *selected = (*selected + 1) % total;
    }
    if up {
        *selected = (*selected + total - 1) % total;
    }
    if close {
        Some(KeyAction::Close)
    } else if accept {
        Some(KeyAction::Accept)
    } else {
        None
    }
}

/// Draws the list with its top left corner at `pos`. Returns the row clicked with the
/// mouse.
pub fn popup(
    ui: &Ui,
    id: Id,
    pos: Pos2,
    rows: &[Row<'_>],
    selected: usize,
    width: f32,
) -> Option<usize> {
    popup_at(ui, id, pos, Align2::LEFT_TOP, rows, selected, width)
}

/// Like `popup`, with `pos` at the corner `pivot` says (`LEFT_BOTTOM`: above a field).
pub fn popup_at(
    ui: &Ui,
    id: Id,
    pos: Pos2,
    pivot: Align2,
    rows: &[Row<'_>],
    selected: usize,
    width: f32,
) -> Option<usize> {
    let p = palette(ui);
    let mut chosen = None;
    Area::new(id)
        .order(Order::Foreground)
        .pivot(pivot)
        .fixed_pos(pos)
        .show(ui.ctx(), |ui| {
            Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(width);
                let total = rows.len();
                let first = selected
                    .saturating_sub(ROWS / 2)
                    .min(total.saturating_sub(ROWS));
                for (index, row) in rows.iter().enumerate().skip(first).take(ROWS) {
                    let is_selected = index == selected;
                    // The background is reserved first so it ends up under the text.
                    let background = ui.painter().add(Shape::Noop);
                    let response = ui
                        .horizontal(|ui| {
                            ui.add_sized(
                                vec2(52.0, 18.0),
                                Label::new(
                                    RichText::new(row.tag).color(row.color).font(theme::small()),
                                ),
                            );
                            let text = RichText::new(row.label).font(theme::mono());
                            ui.label(if is_selected { text.strong() } else { text });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add(
                                    Label::new(RichText::new(row.detail).weak().small()).truncate(),
                                );
                            });
                        })
                        .response
                        .interact(Sense::click());
                    if is_selected {
                        let shape = Shape::rect_filled(
                            response.rect.expand(2.0),
                            theme::RADIUS,
                            p.selection,
                        );
                        ui.painter().set(background, shape);
                    }
                    if response.clicked() {
                        chosen = Some(index);
                    }
                }
            });
        });
    chosen
}
