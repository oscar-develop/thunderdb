//! A drop-down list that can be searched. When it opens, the cursor is in a search field: typing
//! filters the options, closest first; the arrows move through them, Enter takes the one
//! highlighted (the closest match, until the arrows move) and Escape closes it.

use eframe::egui::{
    AsIdSalt, ComboBox, IdSalt, Key, PopupCloseBehavior, Response, Role, ScrollArea, TextEdit, Ui,
    WidgetInfo, WidgetText,
};

use crate::i18n::{self, tr};

/// What has been typed and which option is highlighted, while the list is open.
#[derive(Clone, Default)]
struct Search {
    query: String,
    /// Position in the filtered list.
    at: usize,
    /// The field has been given the focus.
    focused: bool,
}

/// How close `label` is to `query`: lower is closer, `None` if it doesn't match. The same name,
/// then names that start with it, then a word that starts with it, then names that contain it,
/// and last the names that have its letters in order (`dcd` for `direccion.ciudad`).
pub fn rank(label: &str, query: &str) -> Option<u8> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    let label = label.to_lowercase();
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

/// A searchable drop-down: `ComboBox`'s button with a search field and a filtered list inside.
pub struct Choice<'a> {
    salt: IdSalt,
    shown: WidgetText,
    width: f32,
    height: f32,
    empty: Option<&'a str>,
}

impl<'a> Choice<'a> {
    /// `shown` is the text on the button, usually the option chosen.
    pub fn new(id_salt: impl AsIdSalt, shown: impl Into<WidgetText>) -> Self {
        Self {
            salt: IdSalt::new(id_salt),
            shown: shown.into(),
            width: 120.0,
            height: 320.0,
            empty: None,
        }
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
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
        let key = ui.make_persistent_id(self.salt).with("search");
        let name = self.shown.text().to_owned();
        let mut picked = None;
        let combo = ComboBox::from_id_salt(self.salt)
            .width(self.width)
            .height(self.height)
            // The search field is inside: a click there mustn't close the list.
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .selected_text(self.shown)
            .show_ui(ui, |ui| {
                let mut search: Search = ui.data(|d| d.get_temp(key)).unwrap_or_default();
                let field = ui.add(
                    TextEdit::singleline(&mut search.query)
                        .hint_text(tr(i18n::TYPE_TO_SEARCH))
                        .desired_width(f32::INFINITY),
                );
                field.widget_info(|| {
                    WidgetInfo::labeled(Role::SearchInput, true, tr(i18n::TYPE_TO_SEARCH))
                });
                let list = matches(options, &search.query);
                if !search.focused {
                    // Just opened: the cursor goes to the field, on the option already chosen.
                    field.request_focus();
                    search.focused = true;
                    search.at = selected
                        .and_then(|s| list.iter().position(|&i| i == s))
                        .unwrap_or(0);
                }
                if field.changed() {
                    search.at = 0;
                }
                let (down, up, enter, escape) = ui.input(|i| {
                    (
                        i.key_pressed(Key::ArrowDown),
                        i.key_pressed(Key::ArrowUp),
                        i.key_pressed(Key::Enter),
                        i.key_pressed(Key::Escape),
                    )
                });
                let moved = down || up;
                if down {
                    search.at = (search.at + 1).min(list.len().saturating_sub(1));
                }
                if up {
                    search.at = search.at.saturating_sub(1);
                }
                search.at = search.at.min(list.len().saturating_sub(1));
                if moved || enter {
                    // The field keeps the keys: Enter would take the focus away from it.
                    field.request_focus();
                }
                if enter && let Some(&i) = list.get(search.at) {
                    picked = Some(i);
                }
                if options.is_empty() {
                    ui.weak(self.empty.unwrap_or(tr(i18n::NO_MATCHES)));
                } else if list.is_empty() {
                    ui.weak(tr(i18n::NO_MATCHES));
                }
                ScrollArea::vertical().show(ui, |ui| {
                    for (at, &i) in list.iter().enumerate() {
                        let mut item =
                            ui.selectable_label(selected == Some(i), options[i].as_ref());
                        if at == search.at {
                            item = item.highlight();
                            if moved {
                                item.scroll_to_me(None);
                            }
                        }
                        if item.clicked() {
                            picked = Some(i);
                        }
                    }
                });
                if picked.is_some() || escape {
                    ui.close();
                }
                ui.data_mut(|d| d.insert_temp(key, search));
            });
        if combo.inner.is_none() || picked.is_some() {
            // Closed: the next time it opens, it starts afresh.
            ui.data_mut(|d| d.remove::<Search>(key));
        }
        let mut response = combo.response;
        // Named by what it shows, unless the caller names it.
        response.widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, &name));
        if picked.is_some_and(|i| Some(i) != selected) {
            response.mark_changed();
        }
        (response, picked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
