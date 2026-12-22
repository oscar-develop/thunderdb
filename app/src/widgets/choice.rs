//! A drop-down list that can be searched. When it opens, the cursor is in a search field: typing
//! filters the options, closest first; the arrows move through them, Enter takes the one
//! highlighted (the closest match, until the arrows move) and Escape closes it.

use eframe::egui::{
    AsIdSalt, Id, IdSalt, Key, Modifiers, Popup, PopupCloseBehavior, Response, Role, ScrollArea,
    Ui, WidgetInfo,
};
use thunderdb_core::module::Icon;
use thunderdb_core::search::fold;

use super::controls;
use crate::i18n::{self, tr};
use crate::theme::{self, palette};

/// Margin and border of the open list, both sides.
const FRAME: f32 = 16.0;

/// What has been typed and which option is highlighted, while the list is open.
#[derive(Clone, Default)]
struct Search {
    query: String,
    /// Position in the filtered list.
    at: usize,
    /// It has already been shown: the field has the focus.
    focused: bool,
}

/// How close `label` is to `query`: lower is closer, `None` if it doesn't match. The same name,
/// then names that start with it, then a word that starts with it, then names that contain it,
/// and last the names that have its letters in order (`dcd` for `direccion.ciudad`).
pub fn rank(label: &str, query: &str) -> Option<u8> {
    let query = fold(query.trim());
    if query.is_empty() {
        return Some(0);
    }
    let label = fold(label);
    if label == query {
        Some(0)
    } else if label.starts_with(&query) {
        Some(1)
    } else if label
        .match_indices(&query)
        .any(|(at, _)| !label[..at].ends_with(char::is_alphanumeric))
    {
        Some(2)
    } else if label.contains(&query) {
        Some(3)
    } else {
        let mut letters = label.chars();
        query
            .chars()
            .filter(|c| !c.is_whitespace())
            .all(|c| letters.any(|l| l == c))
            .then_some(4)
    }
}

/// The positions of the options that match `query`, closest first; ties keep their order.
pub fn matches<S: AsRef<str>>(options: &[S], query: &str) -> Vec<usize> {
    let mut found: Vec<(u8, usize)> = options
        .iter()
        .enumerate()
        .filter_map(|(i, option)| rank(option.as_ref(), query).map(|r| (r, i)))
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, i)| i).collect()
}

/// A drop-down with a search field and a filtered list inside.
pub struct Choice<'a> {
    salt: IdSalt,
    shown: String,
    faint: bool,
    icon: Option<&'a Icon>,
    width: Option<f32>,
    search: bool,
    empty: Option<&'a str>,
}

impl<'a> Choice<'a> {
    /// `shown` is the text on the button, usually the option chosen.
    pub fn new(id_salt: impl AsIdSalt, shown: impl Into<String>) -> Self {
        Self {
            salt: IdSalt::new(id_salt),
            shown: shown.into(),
            faint: false,
            icon: None,
            width: None,
            search: true,
            empty: None,
        }
    }

    /// The text on the button is not an option but a hint.
    pub fn faint(mut self, faint: bool) -> Self {
        self.faint = faint;
        self
    }

    pub fn icon(mut self, icon: &'a Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Without it, as wide as the longest option.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Whether the list has a search field.
    pub fn search(mut self, search: bool) -> Self {
        self.search = search;
        self
    }

    /// What the list says when there are no options at all.
    pub fn empty(mut self, text: &'a str) -> Self {
        self.empty = Some(text);
        self
    }

    /// Shows the button, and the list when it is open. Returns the button's response and the
    /// position in `options` chosen in this frame, if any.
    pub fn show<S: AsRef<str>>(
        self,
        ui: &mut Ui,
        options: &[S],
        selected: Option<usize>,
    ) -> (Response, Option<usize>) {
        let id = ui.scope_id().with(self.salt);
        let (popup, key) = (id.with("popup"), id.with("search"));
        // The first few hundred are enough to know the width.
        let ink = palette(ui).ink;
        let longest = options
            .iter()
            .take(300)
            .map(|option| {
                let text = option.as_ref().to_owned();
                ui.painter()
                    .layout_no_wrap(text, theme::body(), ink)
                    .size()
                    .x
            })
            .fold(0.0, f32::max);
        let lead = if self.icon.is_some() { 22.0 } else { 0.0 };
        let width = self
            .width
            .unwrap_or_else(|| (longest + lead + 44.0).clamp(80.0, 340.0));
        let open = Popup::is_id_open(ui.ctx(), popup);
        let shown = (self.shown.as_str(), self.faint);
        let mut response = controls::drop_button(ui, id, shown, self.icon, width, open);
        // Named by what it shows, unless the caller names it.
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::labeled(Role::ComboBox, enabled, &self.shown));

        let mut picked = None;
        // Room to read what is typed in the search field.
        let least = if self.search { 190.0 } else { 0.0 };
        let list = Popup::menu(&response)
            .id(popup)
            .gap(5.0)
            .width(width.max((longest + controls::ROW_EXTRA + FRAME).clamp(least, 520.0)))
            // The search field is inside: a click there mustn't close the list.
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(ui.available_width());
                let mut search: Search = ui.data(|d| d.get_temp(key)).unwrap_or_default();
                picked = self.list(ui, options, selected, &mut search, id);
                if picked.is_some() {
                    ui.close();
                }
                ui.data_mut(|d| d.insert_temp(key, search));
            });
        if list.is_none() || picked.is_some() {
            // Closed: the next time it opens, it starts afresh.
            ui.data_mut(|d| d.remove::<Search>(key));
        }
        if picked.is_some_and(|i| Some(i) != selected) {
            response.mark_changed();
        }
        (response, picked)
    }

    /// The open list. Returns the option taken.
    fn list<S: AsRef<str>>(
        &self,
        ui: &mut Ui,
        options: &[S],
        selected: Option<usize>,
        search: &mut Search,
        button: Id,
    ) -> Option<usize> {
        // The keys are taken before anything sees them: Enter picks here, and must not also
        // accept the dialog underneath. Without a search, only if nothing else has them.
        let field = button.with("field");
        let ours = ui.memory(|m| match m.focused() {
            Some(focused) => focused == if self.search { field } else { button },
            None => !self.search,
        });
        let (down, up, enter) = if ours {
            ui.input_mut(|i| {
                (
                    i.consume_key(Modifiers::NONE, Key::ArrowDown),
                    i.consume_key(Modifiers::NONE, Key::ArrowUp),
                    i.consume_key(Modifiers::NONE, Key::Enter),
                )
            })
        } else {
            (false, false, false)
        };
        let mut changed = false;
        if self.search {
            let width = ui.available_width();
            let hint = tr(i18n::TYPE_TO_SEARCH);
            let edit = controls::search_with_id(ui, Some(field), &mut search.query, hint, width);
            edit.widget_info(|| WidgetInfo::labeled(Role::SearchInput, true, hint));
            changed = edit.changed();
            if !search.focused {
                edit.request_focus();
            }
            ui.add_space(2.0);
        }
        let list = matches(options, &search.query);
        let opened = !search.focused;
        if opened {
            // Just opened: on the option already chosen.
            search.focused = true;
            search.at = selected
                .and_then(|s| list.iter().position(|&i| i == s))
                .unwrap_or(0);
        }
        if changed {
            search.at = 0;
        }
        if down {
            search.at += 1;
        }
        if up {
            search.at = search.at.saturating_sub(1);
        }
        search.at = search.at.min(list.len().saturating_sub(1));
        let mut picked = list.get(search.at).copied().filter(|_| enter);

        if list.is_empty() {
            let text = match self.empty {
                Some(text) if options.is_empty() => text,
                _ => tr(i18n::NO_MATCHES),
            };
            ui.add_space(4.0);
            ui.weak(text);
            ui.add_space(4.0);
        }
        ui.spacing_mut().item_spacing.y = 2.0;
        ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for (at, &i) in list.iter().enumerate() {
                let here = at == search.at;
                let row = controls::drop_row(ui, options[i].as_ref(), selected == Some(i), here);
                if here && (opened || down || up) {
                    row.scroll_to_me(None);
                }
                if row.clicked() {
                    picked = Some(i);
                }
            }
        });
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The open list has room for its longest option, and for its search field.
    #[test]
    fn the_longest_option_is_not_cut() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        let options = ["GET", "CONNECT", "A much longer option"];
        for count in 1..=options.len() {
            let mut h = Harness::new_ui(move |ui| {
                crate::theme::install(ui.ctx());
                Choice::new("c", "GET").show(ui, &options[..count], Some(0));
            });
            h.get_by_role(Role::ComboBox).click();
            h.run_steps(4);
            let longest = options[count - 1];
            let row = h.get_by_role_and_label(Role::Button, longest).rect();
            let text = h
                .ctx
                .fonts_mut(|f| {
                    f.layout_no_wrap(longest.into(), theme::body(), eframe::egui::Color32::WHITE)
                })
                .size()
                .x;
            let room = row.width() - controls::ROW_EXTRA;
            assert!(room >= text, "{longest}: {room} for {text}");
        }
    }

    #[test]
    fn closest_matches_come_first() {
        let fields = [
            "_id",
            "nombre",
            "direccion",
            "direccion.ciudad",
            "ciudad_origen",
            "edad",
            "creado",
        ];
        let names = |query: &str| {
            matches(&fields, query)
                .into_iter()
                .map(|i| fields[i])
                .collect::<Vec<_>>()
        };
        assert_eq!(names("ciudad"), ["ciudad_origen", "direccion.ciudad"]);
        assert_eq!(names("DIR"), ["direccion", "direccion.ciudad"]);
        assert_eq!(
            names("ad"),
            ["direccion.ciudad", "ciudad_origen", "edad", "creado"]
        );
        assert_eq!(names("dcd"), ["direccion.ciudad"]);
        assert_eq!(names("zz"), Vec::<&str>::new());
        // Nothing typed: everything, in its order.
        assert_eq!(names("  ").len(), fields.len());
    }
}

#[cfg(test)]
mod ui_tests {
    use eframe::egui::{self, Role, vec2};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::Choice;
    use crate::i18n::{self, tr};

    const OPTIONS: [&str; 5] = ["_id", "nombre", "direccion.ciudad", "edad", "ciudad"];

    fn harness() -> Harness<'static, Option<usize>> {
        Harness::builder()
            .with_size(vec2(400.0, 400.0))
            .build_ui_state(
                |ui, chosen: &mut Option<usize>| {
                    crate::theme::install(ui.ctx());
                    let shown = chosen.map_or("none", |i| OPTIONS[i]);
                    let (_, picked) = Choice::new("choice-test", shown).show(ui, &OPTIONS, *chosen);
                    if picked.is_some() {
                        *chosen = picked;
                    }
                },
                None,
            )
    }

    /// Opens the list and types in its search field, which has the focus.
    fn search(h: &mut Harness<'static, Option<usize>>, shown: &str, text: &str) {
        h.get_by_label(shown).click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::SearchInput, tr(i18n::TYPE_TO_SEARCH))
            .type_text(text);
        h.run_steps(2);
    }

    #[test]
    fn enter_takes_the_closest_match_and_the_arrows_move() {
        let mut h = harness();
        h.run_steps(2);
        search(&mut h, "none", "ciu");
        // Only the matches are listed, the closest first.
        assert!(h.query_by_label("nombre").is_none());
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(*h.state(), Some(4), "the name that starts with it");
        assert!(
            h.query_by_role_and_label(Role::SearchInput, tr(i18n::TYPE_TO_SEARCH))
                .is_none()
        );

        search(&mut h, "ciudad", "ciu");
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(*h.state(), Some(2), "the next one, with the arrow");

        // Escape closes it without changing anything.
        search(&mut h, "direccion.ciudad", "eda");
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert_eq!(*h.state(), Some(2));
        assert!(
            h.query_by_role_and_label(Role::SearchInput, tr(i18n::TYPE_TO_SEARCH))
                .is_none()
        );
    }
}
