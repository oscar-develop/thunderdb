//! The controls of the interface, painted by us so they look the same everywhere: the drop-down
//! (its list and its search are in `choice`), the segmented selector, the switch, the check box, the
//! search field, and the pieces around them (cards, empty states).

use eframe::egui::{
    self, Color32, Frame, Galley, Id, Margin, Painter, Pos2, Rect, Response, RichText, Role, Sense,
    Stroke, StrokeKind, TextEdit, Ui, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;
use thunderdb_core::module::Icon;

use super::choice::Choice;
use super::icons;
use super::list::line_job;
use crate::i18n::{self, tr};
use crate::theme::{self, CONTROL, Palette, RADIUS, RADIUS_CARD, palette};

/// Seconds a control takes to move from one state to the other.
const MOVE: f32 = 0.12;
/// From this many choices on, a drop-down has a search field.
const SEARCH_FROM: usize = 9;
/// Height of a choice in a drop-down.
const CHOICE: f32 = 30.0;

/// Room a row of a drop-down leaves around its text, for the tick.
pub(super) const ROW_EXTRA: f32 = 39.0;

/// The colour halfway between two, for the animations.
fn mix(from: Color32, to: Color32, t: f32) -> Color32 {
    from.lerp_to_gamma(to, t.clamp(0.0, 1.0))
}

/// The ring around the control that has the keyboard.
fn focus_ring(ui: &Ui, rect: Rect, radius: f32, response: &Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.5, palette(ui).accent_ink),
            StrokeKind::Outside,
        );
    }
}

// --- Drop-down ---------------------------------------------------------------------------

/// The closed control of a drop-down: what is chosen and an arrow that turns over as it opens.
/// `faint` for a text that is not a value, like "Field".
pub(super) fn drop_button(
    ui: &mut Ui,
    id: Id,
    (text, faint): (&str, bool),
    icon: Option<&Icon>,
    width: f32,
    open: bool,
) -> Response {
    let p = palette(ui);
    let rect = ui
        .allocate_exact_size(vec2(width, CONTROL), Sense::hover())
        .0;
    let response = ui.interact(rect, id, Sense::click());
    let turn = ui.ctx().animate_bool_with_time(id.with("open"), open, MOVE);
    let hot = ui
        .ctx()
        .animate_bool_with_time(id.with("hot"), response.hovered() || open, MOVE);
    let painter = ui.painter();
    painter.rect(
        rect,
        RADIUS,
        mix(p.raised, p.hover, hot),
        Stroke::new(
            1.0,
            mix(mix(p.line, p.muted, hot * 0.5), p.accent_ink, turn),
        ),
        StrokeKind::Inside,
    );
    let mut x = rect.left() + 11.0;
    if let Some(icon) = icon {
        let at = Rect::from_center_size(pos2(x + 7.0, rect.center().y), vec2(15.0, 15.0));
        icons::paint(painter, at, icon, mix(p.muted, p.accent_ink, turn));
        x += 22.0;
    }
    let ink = if faint { p.muted } else { p.ink };
    let galley = painter.layout_job(line_job(text, theme::body(), ink, rect.right() - 28.0 - x));
    painter.galley(
        pos2(x, rect.center().y - galley.size().y / 2.0),
        galley,
        ink,
    );
    let center = pos2(rect.right() - 16.0, rect.center().y);
    let tip = 2.2 - 4.4 * turn;
    painter.line(
        vec![
            center + vec2(-4.4, -tip),
            center + vec2(0.0, tip),
            center + vec2(4.4, -tip),
        ],
        Stroke::new(1.5, mix(p.muted, p.accent_ink, turn)),
    );
    focus_ring(ui, rect, f32::from(RADIUS), &response);
    response
}

/// A row of an open drop-down; the value in use has a tick, and `at` is where the arrows are.
pub(super) fn drop_row(ui: &mut Ui, text: &str, selected: bool, at: bool) -> Response {
    let p = palette(ui);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), CHOICE), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, selected, text));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter();
    if response.hovered() || response.has_focus() || at {
        painter.rect_filled(rect, 6.0, p.hover);
    } else if selected {
        painter.rect_filled(rect, 6.0, p.selection);
    }
    let ink = if selected { p.accent_ink } else { p.ink };
    let x = rect.left() + 9.0;
    let job = line_job(text, theme::body(), ink, rect.right() - 30.0 - x);
    let galley = painter.layout_job(job);
    painter.galley(
        pos2(x, rect.center().y - galley.size().y / 2.0),
        galley,
        ink,
    );
    if selected {
        let tick =
            Rect::from_center_size(pos2(rect.right() - 15.0, rect.center().y), vec2(14.0, 14.0));
        icons::paint(painter, tick, &icons::CHECK, p.accent_ink);
    }
    response
}

/// A drop-down with a few values; with many, it can also be searched. Without `width` it is as
/// wide as the longest one, so it doesn't change size with the value. The response is
/// `changed()` when the user has picked another.
pub fn select<T: PartialEq + Clone, S: AsRef<str>>(
    ui: &mut Ui,
    salt: impl egui::AsIdSalt,
    width: Option<f32>,
    value: &mut T,
    items: &[(T, S)],
) -> Response {
    let names: Vec<&str> = items.iter().map(|(_, name)| name.as_ref()).collect();
    let current = items.iter().position(|(v, _)| v == value);
    let shown = current.map_or("", |i| names[i]);
    let mut choice = Choice::new(salt, shown).search(items.len() >= SEARCH_FROM);
    if let Some(width) = width {
        choice = choice.width(width);
    }
    let (response, picked) = choice.show(ui, &names, current);
    if let Some((new, _)) = picked.and_then(|i| items.get(i)) {
        *value = new.clone();
    }
    response
}

// --- Segmented selector ------------------------------------------------------------------

/// A few values side by side, all in sight, with a thumb that slides to the one chosen. `true`
/// when the user has picked another value.
pub fn segmented<T: PartialEq + Clone>(
    ui: &mut Ui,
    salt: impl egui::AsIdSalt,
    value: &mut T,
    items: &[(T, &str)],
) -> bool {
    segmented_with(ui, salt, value, items, "")
}

/// Like [`segmented`], with a help text over it.
pub fn segmented_with<T: PartialEq + Clone>(
    ui: &mut Ui,
    salt: impl egui::AsIdSalt,
    value: &mut T,
    items: &[(T, &str)],
    help: &str,
) -> bool {
    const PAD: f32 = 13.0;
    const INSET: f32 = 3.0;
    let p = palette(ui);
    let id = ui.scope_id().with(salt);
    let galleys: Vec<Arc<Galley>> = items
        .iter()
        .map(|(v, text)| {
            let (font, color) = if v == value {
                (theme::semibold(13.0), p.accent_ink)
            } else {
                (theme::body(), p.muted)
            };
            ui.painter().layout_no_wrap((*text).to_owned(), font, color)
        })
        .collect();
    // Room for the wider of both weights, so the others don't move when the choice does.
    let widths: Vec<f32> = items
        .iter()
        .map(|(_, text)| {
            [theme::semibold(13.0), theme::body()]
                .into_iter()
                .map(|font| {
                    ui.painter()
                        .layout_no_wrap((*text).to_owned(), font, p.ink)
                        .size()
                        .x
                })
                .fold(0.0, f32::max)
                + PAD * 2.0
        })
        .collect();
    let total = widths.iter().sum::<f32>() + INSET * 2.0;
    let track = ui
        .allocate_exact_size(vec2(total, CONTROL), Sense::hover())
        .0;
    ui.painter().rect(
        track,
        RADIUS + 1,
        p.raised,
        Stroke::new(1.0, p.line),
        StrokeKind::Inside,
    );

    let mut rects = Vec::with_capacity(items.len());
    let mut x = track.left() + INSET;
    for w in &widths {
        rects.push(Rect::from_min_size(
            pos2(x, track.top() + INSET),
            vec2(*w, track.height() - INSET * 2.0),
        ));
        x += w;
    }
    if let Some(at) = items.iter().position(|(v, _)| v == value) {
        // Relative to the track: scrolling or resizing must not make the thumb chase it.
        let left =
            ui.ctx()
                .animate_value_with_time(id.with("x"), rects[at].left() - track.left(), MOVE);
        let width = ui
            .ctx()
            .animate_value_with_time(id.with("w"), widths[at], MOVE);
        let thumb = Rect::from_min_size(
            pos2(track.left() + left, rects[at].top()),
            vec2(width, rects[at].height()),
        );
        ui.painter().rect(
            thumb,
            RADIUS - 1,
            p.selection,
            Stroke::new(1.0, p.accent.gamma_multiply(0.45)),
            StrokeKind::Inside,
        );
    }
    let mut picked = None;
    for (i, ((v, text), galley)) in items.iter().zip(galleys).enumerate() {
        let response = ui.interact(rects[i], id.with(i), Sense::click());
        let selected = v == value;
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, selected, *text));
        if !selected && response.hovered() {
            ui.painter().rect_filled(rects[i], RADIUS - 1, p.hover);
        }
        let color = if selected {
            p.accent_ink
        } else if response.hovered() {
            p.ink
        } else {
            p.muted
        };
        ui.painter().galley_with_override_text_color(
            rects[i].center() - galley.size() / 2.0,
            galley,
            color,
        );
        focus_ring(ui, rects[i], f32::from(RADIUS) - 1.0, &response);
        if response.clicked() && !selected {
            picked = Some(v.clone());
        }
        if !help.is_empty() {
            response.on_hover_text(help);
        }
    }
    match picked {
        Some(new) => {
            *value = new;
            true
        }
        None => false,
    }
}

// --- Switch and check box --------------------------------------------------

/// Allocates a mark of `mark` points with its text after it, both clickable.
fn marked(ui: &mut Ui, mark: egui::Vec2, text: String) -> (Rect, Response, Pos2, Arc<Galley>) {
    let p = palette(ui);
    let gap = if text.is_empty() { 0.0 } else { 8.0 };
    let wrap = (ui.available_width() - mark.x - gap).max(40.0);
    let galley = ui.painter().layout(text, theme::body(), p.ink, wrap);
    let height = galley.size().y.max(mark.y).max(24.0);
    let (rect, response) =
        ui.allocate_exact_size(vec2(mark.x + gap + galley.size().x, height), Sense::click());
    let at = Rect::from_min_size(pos2(rect.left(), rect.center().y - mark.y / 2.0), mark);
    let text_at = pos2(at.right() + gap, rect.center().y - galley.size().y / 2.0);
    (at, response, text_at, galley)
}

/// Paints a check box; `t` goes from empty (0) to ticked (1).
pub fn paint_check(painter: &Painter, rect: Rect, t: f32, hovered: bool, p: &Palette) {
    let radius = rect.width() * 0.3;
    let border = if hovered { p.accent_ink } else { p.muted };
    painter.rect(
        rect,
        radius,
        p.accent.gamma_multiply(t),
        Stroke::new(1.2, mix(border, p.accent, t)),
        StrokeKind::Inside,
    );
    if t > 0.3 {
        icons::paint(
            painter,
            rect.shrink(rect.width() * 0.12),
            &icons::CHECK,
            p.on_accent.gamma_multiply(t),
        );
    }
}

/// A check box: something that will be done with the rest of a form.
pub fn check(ui: &mut Ui, value: &mut bool, text: impl Into<String>) -> Response {
    let text = text.into();
    let (at, mut response, text_at, galley) = marked(ui, vec2(16.0, 16.0), text.clone());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    let (on, enabled) = (*value, ui.is_enabled());
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, on, &text));
    let t = ui.ctx().animate_bool_with_time(response.id, on, MOVE);
    let p = palette(ui);
    paint_check(ui.painter(), at, t, response.hovered(), p);
    ui.painter().galley(text_at, galley, p.ink);
    focus_ring(ui, at.expand(1.5), 6.0, &response);
    response
}

/// A switch: a setting that takes effect at once.
pub fn toggle(ui: &mut Ui, value: &mut bool, text: impl Into<String>) -> Response {
    let text = text.into();
    let (at, mut response, text_at, galley) = marked(ui, vec2(34.0, 20.0), text.clone());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    let (on, enabled) = (*value, ui.is_enabled());
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, on, &text));
    let t = ui.ctx().animate_bool_with_time(response.id, on, MOVE);
    let p = palette(ui);
    let off = if response.hovered() {
        p.hover
    } else {
        p.raised
    };
    ui.painter().rect(
        at,
        10.0,
        mix(off, p.accent, t),
        Stroke::new(1.0, mix(p.muted.gamma_multiply(0.7), p.accent, t)),
        StrokeKind::Inside,
    );
    let knob = pos2(
        egui::lerp((at.left() + 10.0)..=(at.right() - 10.0), t),
        at.center().y,
    );
    ui.painter()
        .circle_filled(knob, 6.5, mix(p.muted, p.on_accent, t));
    ui.painter().galley(text_at, galley, p.ink);
    focus_ring(ui, at.expand(1.5), 11.0, &response);
    response
}

// --- Fields and buttons ------------------------------------------------------------------

/// A one-line field with a magnifying glass, and a cross to empty it once it has text.
pub fn search_field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    search_with_id(ui, None, text, hint, width)
}

pub(super) fn search_with_id(
    ui: &mut Ui,
    id: Option<Id>,
    text: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    let p = palette(ui);
    let margin = Margin {
        left: 30,
        right: 26,
        top: 5,
        bottom: 5,
    };
    let mut edit = TextEdit::singleline(text)
        .hint_text(hint)
        .margin(margin)
        .min_size(vec2(0.0, CONTROL))
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(width);
    if let Some(id) = id {
        edit = edit.id(id);
    }
    let mut response = ui.add(edit);
    let rect = response.rect;
    let glass = Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), vec2(14.0, 14.0));
    let color = if response.has_focus() {
        p.accent_ink
    } else {
        p.muted
    };
    icons::paint(ui.painter(), glass, &icons::SEARCH, color);
    if !text.is_empty() {
        let at =
            Rect::from_center_size(pos2(rect.right() - 15.0, rect.center().y), vec2(18.0, 18.0));
        let clear = ui
            .interact(at, response.id.with("clear"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::Default);
        clear.widget_info(|| WidgetInfo::labeled(Role::Button, true, tr(i18n::CLEAR_SEARCH)));
        if clear.hovered() {
            ui.painter().circle_filled(at.center(), 9.0, p.hover);
        }
        icons::paint(ui.painter(), at.shrink(4.0), &icons::CLOSE, p.muted);
        if clear.clicked() {
            text.clear();
            response.request_focus();
            response.mark_changed();
        }
    }
    response
}

/// A button with an icon before its text; `primary` for the main action.
pub fn icon_text_button(ui: &mut Ui, icon: &Icon, text: &str, primary: bool) -> Response {
    iconed(ui, icon, text, primary, false)
}

/// A button that opens and closes something in the view: lit while it is open.
pub fn open_button(ui: &mut Ui, icon: &Icon, text: &str, open: bool) -> Response {
    iconed(ui, icon, text, false, open)
}

fn iconed(ui: &mut Ui, icon: &Icon, text: &str, primary: bool, on: bool) -> Response {
    let p = palette(ui);
    let (font, ink) = if primary {
        (theme::semibold(13.5), p.on_accent)
    } else {
        (theme::body(), p.ink)
    };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, ink);
    let (rect, response) =
        ui.allocate_exact_size(vec2(galley.size().x + 44.0, CONTROL), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text));
    let hot = ui
        .ctx()
        .animate_bool_with_time(response.id, response.hovered(), MOVE);
    let painter = ui.painter();
    if primary {
        painter.rect_filled(rect, RADIUS, mix(p.accent, Color32::WHITE, hot * 0.22));
    } else {
        let (fill, border) = if on {
            (p.selection, p.accent.gamma_multiply(0.45))
        } else {
            (mix(p.raised, p.hover, hot), mix(p.line, p.muted, hot * 0.6))
        };
        painter.rect(
            rect,
            RADIUS,
            fill,
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
    }
    let at = Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), vec2(15.0, 15.0));
    let tint = if primary {
        ink
    } else if on {
        p.accent_ink
    } else {
        mix(p.muted, p.ink, hot)
    };
    icons::paint(painter, at, icon, tint);
    painter.galley(
        pos2(rect.left() + 31.0, rect.center().y - galley.size().y / 2.0),
        galley,
        ink,
    );
    focus_ring(ui, rect, f32::from(RADIUS), &response);
    response
}

/// A smaller button, for what goes with a title or a line of text.
pub fn small_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).font(theme::small()))
        .min_size(vec2(0.0, 22.0))
        .corner_radius(6)
}

// --- Menus -------------------------------------------------------------------------------

/// Room around the text of a menu's rows: egui's own leaves the highlight touching it.
fn menu_spacing(ui: &mut Ui) {
    let spacing = ui.spacing_mut();
    spacing.button_padding = vec2(10.0, 3.0);
    spacing.item_spacing.y = 2.0;
}

/// The menu of the right button.
pub fn context_menu(
    response: &Response,
    add: impl FnOnce(&mut Ui),
) -> Option<egui::InnerResponse<()>> {
    response.context_menu(|ui| {
        menu_spacing(ui);
        add(ui)
    })
}

/// A button that opens a menu.
pub fn menu_button(ui: &mut Ui, text: &str, add: impl FnOnce(&mut Ui)) -> Response {
    ui.menu_button(text, |ui| {
        menu_spacing(ui);
        add(ui);
    })
    .response
}

/// A row of a side navigation: an icon and a name, with the bar of what is selected.
pub fn nav_item(ui: &mut Ui, icon: &Icon, text: &str, selected: bool) -> Response {
    let p = palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Tab, true, selected, text));
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 8.0, p.selection);
        let bar = Rect::from_min_size(rect.min + vec2(0.0, 9.0), vec2(3.0, 16.0));
        painter.rect_filled(bar, 1.5, p.accent);
    } else if response.hovered() {
        painter.rect_filled(rect, 8.0, p.hover);
    }
    let (font, ink, tint) = if selected {
        (theme::semibold(13.5), p.ink, p.accent_ink)
    } else {
        (theme::body(), p.ink, p.muted)
    };
    let at = Rect::from_center_size(pos2(rect.left() + 21.0, rect.center().y), vec2(16.0, 16.0));
    icons::paint(painter, at, icon, tint);
    let galley = painter.layout_job(line_job(text, font, ink, rect.width() - 46.0));
    painter.galley(
        pos2(rect.left() + 38.0, rect.center().y - galley.size().y / 2.0),
        galley,
        ink,
    );
    focus_ring(ui, rect, 8.0, &response);
    response
}

// --- Around the controls -----------------------------------------------------------------

/// A framed group of controls.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui);
    let out = Frame::new()
        .fill(p.panel)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(RADIUS_CARD)
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner;
    ui.add_space(4.0);
    out
}

/// A short text in a rounded box, for a state: read only, a transaction left open…
pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), theme::small(), color);
    let size = galley.size() + vec2(16.0, 6.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    ui.painter()
        .rect_filled(rect, rect.height() / 2.0, color.gamma_multiply(0.16));
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    response
}

/// What a view shows when it has nothing: an icon, a title and what to do about it.
pub fn empty_state(ui: &mut Ui, icon: &Icon, title: &str, hint: &str) {
    let p = palette(ui);
    ui.vertical_centered(|ui| {
        // Above the middle, and without the icon where there is little room.
        let height = ui.available_height();
        ui.add_space(((height - 120.0) * 0.38).clamp(8.0, 220.0));
        if height > 120.0 {
            let (rect, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
            ui.painter()
                .circle_filled(rect.center(), 28.0, p.raised.gamma_multiply(0.8));
            icons::paint(ui.painter(), rect.shrink(16.0), icon, p.muted);
            ui.add_space(6.0);
        }
        if hint.is_empty() {
            ui.label(RichText::new(title).color(p.muted));
        } else {
            ui.label(RichText::new(title).font(theme::semibold(16.0)));
            ui.label(RichText::new(hint).color(p.muted));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Key;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    #[test]
    fn a_segment_and_a_check_change_their_value() {
        let mut h = Harness::builder()
            .with_size(vec2(400.0, 300.0))
            .build_ui_state(
                |ui, (tab, on): &mut (u8, bool)| {
                    theme::install(ui.ctx());
                    segmented(ui, "tab", tab, &[(0, "One"), (1, "Two")]);
                    check(ui, on, "Box");
                },
                (0, false),
            );
        h.run_steps(2);
        for label in ["Two", "Box"] {
            h.get_by_label(label).click();
            h.run_steps(2);
        }
        assert_eq!(*h.state(), (1, true));
    }

    fn drop_down(count: usize) -> Harness<'static, (usize, bool)> {
        Harness::builder()
            .with_size(vec2(400.0, 500.0))
            .build_ui_state(
                move |ui, (value, submitted): &mut (usize, bool)| {
                    theme::install(ui.ctx());
                    let items: Vec<(usize, String)> =
                        (0..count).map(|i| (i, format!("base-{i}"))).collect();
                    select(ui, "s", None, value, &items);
                    // What a dialog does with Enter.
                    *submitted |= theme::enter_submits(ui);
                },
                (0, false),
            )
    }

    #[test]
    fn a_drop_down_picks_with_the_mouse() {
        let mut h = drop_down(3);
        h.run_steps(2);
        h.get_by_role(Role::ComboBox).click();
        h.run_steps(4);
        h.get_by_label("base-2").click();
        h.run_steps(4);
        assert_eq!(h.state().0, 2);
        assert!(h.query_by_label("base-1").is_none(), "it closes");
    }

    #[test]
    fn a_long_drop_down_is_searched_and_enter_does_not_reach_the_dialog() {
        let mut h = drop_down(40);
        h.run_steps(2);
        h.get_by_role(Role::ComboBox).click();
        h.run_steps(4);
        h.event(egui::Event::Text("37".into()));
        h.run_steps(2);
        assert!(h.query_by_label("base-1").is_none(), "filtered out");
        h.key_press(Key::Enter);
        h.run_steps(4);
        assert_eq!(*h.state(), (37, false));
    }
}
