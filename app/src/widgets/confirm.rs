//! Confirmation of dangerous actions.

use eframe::egui::{Button, Context, Frame, RichText, ScrollArea, TextEdit};

use crate::i18n::{self, tr};
use crate::theme::{self, dialog, palette};

pub struct Confirm {
    title: String,
    body: String,
    code: Option<String>,
    action: String,
    expected: Option<String>,
    typed: String,
}

impl Confirm {
    pub fn new(
        title: impl Into<String>,
        body: impl Into<String>,
        action: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            code: None,
            action: action.into(),
            expected: None,
            typed: String::new(),
        }
    }

    /// Shows what is going to run, as is.
    pub fn code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    /// For what is truly irreversible: this text has to be typed.
    pub fn type_to_confirm(mut self, text: impl Into<String>) -> Self {
        self.expected = Some(text.into());
        self
    }

    /// `Some(true)` if accepted, `Some(false)` if cancelled.
    pub fn show(&mut self, ctx: &Context) -> Option<bool> {
        let mut answer = None;
        let modal = dialog(ctx, "confirm").show(ctx, |ui| {
            ui.set_width(420.0);
            let p = palette(ui);
            ui.heading(&self.title);
            ui.label(&self.body);
            if let Some(code) = &self.code {
                Frame::new()
                    .fill(p.bg)
                    .corner_radius(6.0)
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(code).monospace());
                        });
                    });
            }
            let mut ready = true;
            if let Some(expected) = &self.expected {
                ui.horizontal(|ui| {
                    ui.label(tr(i18n::TYPE_TO_CONFIRM));
                    ui.label(
                        RichText::new(expected)
                            .font(theme::mono())
                            .color(p.accent_ink),
                    );
                });
                ui.add(
                    TextEdit::singleline(&mut self.typed)
                        .font(theme::mono())
                        .align(eframe::egui::Align2::LEFT_CENTER),
                );
                ready = self.typed == *expected;
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let accept = Button::new(
                    RichText::new(&self.action)
                        .font(theme::semibold(13.5))
                        .color(p.bg),
                )
                .fill(p.error);
                if ui.add_enabled(ready, accept).clicked() {
                    answer = Some(true);
                }
                let cancel = ui.button(tr(i18n::CANCEL));
                if cancel.clicked() {
                    answer = Some(false);
                }
                // Focus starts on Cancel: an Enter out of habit runs nothing.
                if self.expected.is_none() && ui.memory(|m| m.focused().is_none()) {
                    cancel.request_focus();
                }
            });
        });
        if answer.is_none() && modal.should_close() {
            answer = Some(false);
        }
        answer
    }
}
