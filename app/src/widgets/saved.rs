//! Menu of a place's pinned and recent searches (a collection, an SQL tab, the
//! key explorer…). They're kept in the profile's preferences.

use eframe::egui::{Button, RichText, ScrollArea, TextEdit, Ui};
use thunderdb_core::layout::Layout;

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
    ui.menu_button(label, |ui| {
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
                    star(ui, pinned, text).clicked()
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
                    .strong()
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
            ui.label(RichText::new(tr(i18n::RECENT)).strong());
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
                    if star(ui, pinned, label).clicked() {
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

/// Star to pin: filled with amber if pinned.
fn star(ui: &mut Ui, pinned: bool, label: &str) -> eframe::egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(eframe::egui::vec2(20.0, 20.0), eframe::egui::Sense::click());
    response.widget_info(|| {
        eframe::egui::WidgetInfo::labeled(eframe::egui::Role::Button, ui.is_enabled(), label)
    });
    let p = palette(ui);
    let color = if pinned {
        p.accent_ink
    } else if response.hovered() {
        p.ink
    } else {
        p.muted
    };
    let points: Vec<eframe::egui::Pos2> = (0..10)
        .map(|i| {
            let angle = std::f32::consts::PI * (i as f32 / 5.0) - std::f32::consts::FRAC_PI_2;
            let radius = if i % 2 == 0 { 7.0 } else { 3.0 };
            rect.center() + eframe::egui::vec2(angle.cos(), angle.sin()) * radius
        })
        .collect();
    let fill = if pinned {
        color
    } else {
        eframe::egui::Color32::TRANSPARENT
    };
    // The star isn't convex: it's filled with a triangle per point and the central pentagon.
    if pinned {
        let inner: Vec<_> = points.iter().copied().skip(1).step_by(2).collect();
        ui.painter().add(eframe::egui::Shape::convex_polygon(
            inner.clone(),
            fill,
            eframe::egui::Stroke::NONE,
        ));
        for i in 0..5 {
            let tip = points[i * 2];
            let left = points[(i * 2 + 9) % 10];
            let right = points[i * 2 + 1];
            ui.painter().add(eframe::egui::Shape::convex_polygon(
                vec![tip, right, left],
                fill,
                eframe::egui::Stroke::NONE,
            ));
        }
    }
    let mut outline = points;
    outline.push(outline[0]);
    ui.painter().add(eframe::egui::Shape::line(
        outline,
        eframe::egui::Stroke::new(1.2, color),
    ));
    response.on_hover_text(label)
}
