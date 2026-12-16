//! Errors in the bottom right corner. They stay until they're closed.

use eframe::egui::{Align2, Area, Context, Frame, Id, Margin, RichText, Stroke, Ui, vec2};
use thunderdb_core::UiError;

use super::icons;
use crate::i18n::{self, tr};
use crate::theme::palette;

const MAX_SHOWN: usize = 4;

#[derive(Default)]
pub struct Notices {
    items: Vec<UiError>,
}

impl Notices {
    pub fn error(&mut self, error: UiError) {
        // The same failure repeated (e.g. a retry) doesn't fill the screen.
        if !self.items.contains(&error) {
            self.items.push(error);
        }
    }

    pub fn show(&mut self, ctx: &Context) {
        if self.items.is_empty() {
            return;
        }
        let mut dismissed = None;
        Area::new(Id::unique("notices"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -16.0))
            .show(ctx, |ui| {
                ui.set_width(380.0);
                let skip = self.items.len().saturating_sub(MAX_SHOWN);
                for (i, notice) in self.items.iter().enumerate().skip(skip) {
                    if card(ui, notice) {
                        dismissed = Some(i);
                    }
                }
            });
        if let Some(i) = dismissed {
            self.items.remove(i);
        }
    }
}

/// Draws a notice. `true` if it was closed.
fn card(ui: &mut Ui, e: &UiError) -> bool {
    let p = palette(ui);
    Frame::new()
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.error))
        .corner_radius(8.0)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width() - 34.0);

                    ui.label(RichText::new(tr(e.title)).strong());
                    ui.label(&e.detail);
                    if let Some(hint) = &e.hint {
                        ui.weak(hint);
                    }
                    if ui.small_button(tr(i18n::COPY_ERROR)).clicked() {
                        ui.ctx().copy_text(format!("{}: {}", tr(e.title), e.detail));
                    }
                });
                icons::icon_button(ui, &icons::CLOSE, tr(i18n::CLOSE)).clicked()
            })
            .inner
        })
        .inner
}
