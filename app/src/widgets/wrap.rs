//! Rows that wrap: bars whose controls go on to a new line when the window is narrow, the zoom
//! is large or a translation is long, instead of running under what is on their right.

use eframe::egui::{Align, AsIdSalt, InnerResponse, Layout, TextWrapMode, Ui, vec2};

/// A left-to-right row that wraps. Texts are never split: a label or link that doesn't fit moves
/// to the next line whole.
pub fn row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    // Like `horizontal_wrapped`, but always left to right, also inside a right-to-left row.
    let size = vec2(
        ui.available_size_before_wrap().x,
        ui.spacing().interact_size.y,
    );
    let layout = Layout::left_to_right(Align::Center).with_main_wrap(true);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
        add(ui)
    })
}

/// Widgets that stay together in a [`row`]: if they didn't fit in what is left of this line,
/// they start the next one. The width is the one they had in the previous frame; the first time
/// it is measured in a pass that isn't shown.
pub fn together<R>(ui: &mut Ui, salt: impl AsIdSalt, add: impl FnOnce(&mut Ui) -> R) -> R {
    let id = ui.scope_id().with(salt);
    let width = ui.data(|d| d.get_temp::<f32>(id));
    // At the start of a line a new one wouldn't give more room.
    let started = ui.cursor().min.x > ui.max_rect().min.x + 1.0;
    if started && width.is_some_and(|w| w > ui.available_size_before_wrap().x) {
        ui.end_row();
    }
    let response = ui.horizontal(add);
    let measured = response.response.rect.width();
    ui.data_mut(|d| d.insert_temp(id, measured));
    if width.is_none() {
        ui.ctx()
            .request_discard("measuring widgets that wrap together");
    }
    response.inner
}
