//! Menu of a place's pinned and recent searches (a collection, an SQL tab, the
//! key explorer…). They're kept in the profile's preferences.

use eframe::egui::{Button, RichText, ScrollArea, TextEdit, Ui};
use thunderdb_core::layout::Layout;

use super::controls;
use super::icons;
use crate::i18n::{self, tr};
use crate::theme::{self, palette};

/// What is asked for from the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Load this search.
    Load(String),
}

/// "History" button with its menu. `summary` sums up a text in one line for the list.
/// `current` is what is typed now: it can be pinned from the menu itself.
pub fn menu(
    ui: &mut Ui,
    layout: &mut Layout,
    key: &str,
    current: &str,
    changed: &mut bool,
    summary: impl Fn(&str) -> String,
) -> Option<Pick> {
    menu_with(ui, layout, key, current, changed, summary, None)
}

/// Like `menu`, but with another place's recent ones (the connection's own history, from
/// newest to oldest) instead of the preferences' ones.
pub fn menu_with(
    ui: &mut Ui,
    layout: &mut Layout,
    key: &str,
    current: &str,
    changed: &mut bool,
    summary: impl Fn(&str) -> String,
    recent: Option<Vec<String>>,
) -> Option<Pick> {
    let mut pick = None;
    let favorites = layout.favorites.get(key).cloned().unwrap_or_default();
    let label = if favorites.is_empty() {
        tr(i18n::HISTORY).to_owned()
    } else {
        format!("{} ({})", tr(i18n::HISTORY), favorites.len())
    };
    controls::menu_button(ui, &label, |ui| {
        let p = palette(ui);
        ui.set_max_width(560.0);
        ui.set_min_width(360.0);
        // Pin what is typed.
        let pinned = layout.is_favorite(key, current);
        let can_pin = !current.trim().is_empty();
        let text = if pinned {
            tr(i18n::UNPIN_CURRENT)
        } else {
            tr(i18n::PIN_CURRENT)
        };
        let clicked = ui
            .add_enabled_ui(can_pin, |ui| {
                ui.horizontal(|ui| {
                    icons::star(ui, pinned, text).clicked()
                        | ui.add(Button::new(text).frame(false)).clicked()
                })
                .inner
            })
            .inner;
        if clicked && can_pin {
            layout.toggle_favorite(key, current, "");
            *changed = true;
        }
        ui.separator();
        ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
            ui.label(
                RichText::new(tr(i18n::FAVORITES))
                    .font(theme::semibold(13.0))
                    .color(p.accent_ink),
            );
            if favorites.is_empty() {
                ui.weak(tr(i18n::NO_FAVORITES));
            }
            for saved in &favorites {
                ui.horizontal(|ui| {
                    if icons::icon_button(ui, &icons::CLOSE, tr(i18n::UNPIN)).clicked() {
                        layout.toggle_favorite(key, &saved.text, "");
                        *changed = true;
                    }
                    // Name editable in place.
                    let mut name = saved.name.clone();
                    let edit = ui.add(
                        TextEdit::singleline(&mut name)
                            .hint_text(summary(&saved.text))
                            .desired_width(150.0),
                    );
                    if edit.changed() {
                        layout.rename_favorite(key, &saved.text, &name);
                        *changed = true;
                    }
                    let line = RichText::new(summary(&saved.text)).font(theme::mono());
                    if ui
                        .add(Button::new(line).frame(false).truncate())
                        .on_hover_text(&saved.text)
                        .clicked()
                    {
                        pick = Some(Pick::Load(saved.text.clone()));
                        ui.close();
                    }
                });
            }
            ui.add_space(6.0);
            ui.label(RichText::new(tr(i18n::RECENT)).font(crate::theme::semibold(13.5)));
            let recent: Vec<String> = recent.unwrap_or_else(|| {
                layout
                    .recent
                    .get(key)
                    .map(|list| list.iter().map(|s| s.text.clone()).collect())
                    .unwrap_or_default()
            });
            if recent.is_empty() {
                ui.weak(tr(i18n::NO_HISTORY));
            }
            for text in &recent {
                ui.horizontal(|ui| {
                    let pinned = layout.is_favorite(key, text);
                    let label = tr(if pinned { i18n::UNPIN } else { i18n::PIN });
                    if icons::star(ui, pinned, label).clicked() {
                        layout.toggle_favorite(key, text, "");
                        *changed = true;
                    }
                    let line = RichText::new(summary(text)).font(theme::mono());
                    if ui
                        .add(Button::new(line).frame(false).truncate())
                        .on_hover_text(text)
                        .clicked()
                    {
                        pick = Some(Pick::Load(text.clone()));
                        ui.close();
                    }
                });
            }
        });
    });
    pick
}
