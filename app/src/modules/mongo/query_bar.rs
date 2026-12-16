//! A collection's search bar: filter with suggestions and automatic closing, and the
//! options dropdown (projection, sort, collation, hint, time limit, skip and limit),
//! each with its explanation.

use std::time::Duration;

use eframe::egui::{
    Align2, Color32, Id, Key, Modifiers, Response, RichText, Role, Sense, Stroke, TextEdit, Ui,
    WidgetInfo, text_edit::TextEditOutput, vec2,
};
use serde::{Deserialize, Serialize};
use thunderdb_core::UiError;
use thunderdb_mongo::bson::Bson;
use thunderdb_mongo::complete::{self, Completion, ItemKind, Target};
use thunderdb_mongo::docs;
use thunderdb_mongo::session::FindOptions;

use crate::i18n::{self, tr};
use crate::theme::{self, palette};
use crate::widgets::autoclose;
use crate::widgets::editor::{self, CodeEditor, byte_index};
use crate::widgets::suggest::{self, KeyAction, Row};

const MAX_SUGGESTIONS: usize = 60;

/// Suggestions open in a field.
struct Popup {
    id: Id,
    completion: Completion,
    selected: usize,
    explicit: bool,
}

/// Suggestions and automatic closing for a tab's JSON fields.
#[derive(Default)]
pub struct Assist {
    popup: Option<Popup>,
}

impl Assist {
    /// A suggestion list is open (Esc closes it, and not the dialog).
    pub fn is_open(&self) -> bool {
        self.popup.is_some()
    }

    /// The list's keys, before drawing the field. `true` if it was requested with Ctrl+Space.
    fn keys(&mut self, ui: &Ui, id: Id, text: &mut String) -> bool {
        if !ui.memory(|m| m.has_focus(id)) {
            if self.popup.as_ref().is_some_and(|p| p.id == id) {
                self.popup = None;
            }
            return false;
        }
        let explicit = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Space));
        let Some(popup) = self.popup.as_mut().filter(|p| p.id == id) else {
            return explicit;
        };
        match suggest::keys(ui, &mut popup.selected, popup.completion.items.len()) {
            Some(KeyAction::Close) => self.popup = None,
            Some(KeyAction::Accept) => {
                let chosen = popup.selected;
                self.accept(ui, id, text, chosen);
            }
            None => {}
        }
        explicit
    }

    fn accept(&mut self, ui: &Ui, id: Id, text: &mut String, chosen: usize) {
        let Some(popup) = self.popup.take() else {
            return;
        };
        let Some(item) = popup.completion.items.get(chosen) else {
            return;
        };
        let range = popup.completion.replace;
        if range.end > text.len()
            || !text.is_char_boundary(range.start)
            || !text.is_char_boundary(range.end)
        {
            return;
        }
        text.replace_range(range.clone(), &item.insert);
        let at = range.start + item.cursor;
        editor::select(ui.ctx(), id, text, at..at);
    }

    /// After drawing the field: automatic closing, suggestions and the list.
    #[allow(clippy::too_many_arguments)]
    fn after(
        &mut self,
        ui: &Ui,
        id: Id,
        target: Target,
        before: &str,
        text: &mut String,
        output: &TextEditOutput,
        fields: &[String],
        explicit: bool,
    ) {
        autoclose::apply(ui.ctx(), id, before, text, output, autoclose::JSON);
        let changed = before != text.as_str();
        let cursor = output
            .cursor_range
            .map(|r| byte_index(text, r.primary.index.0));
        if changed || explicit {
            let keep = self
                .popup
                .as_ref()
                .is_some_and(|p| p.id == id && p.explicit);
            let completion = cursor.and_then(|at| {
                complete::suggest(target, text, at, fields, explicit || keep, MAX_SUGGESTIONS)
            });
            self.popup = completion.map(|completion| Popup {
                id,
                completion,
                selected: 0,
                explicit: explicit || keep,
            });
        } else if output.response.clicked() {
            self.popup = None;
        }
        let Some(popup) = self.popup.as_ref().filter(|p| p.id == id) else {
            return;
        };
        let Some(range) = output.cursor_range else {
            return;
        };
        let at = output.galley.pos_from_cursor(range.primary);
        let pos = output.galley_pos + at.left_bottom().to_vec2() + vec2(-4.0, 4.0);
        let p = palette(ui);
        let rows: Vec<Row<'_>> = popup
            .completion
            .items
            .iter()
            .map(|item| {
                let (tag, color) = match item.kind {
                    ItemKind::Field => (tr(i18n::MG_TAG_FIELD), p.key),
                    ItemKind::Operator => (tr(i18n::MG_TAG_OPERATOR), p.accent_ink),
                    ItemKind::Stage => (tr(i18n::MG_TAG_STAGE), p.string),
                    ItemKind::Value => (tr(i18n::MG_TAG_VALUE), p.number),
                };
                Row {
                    label: &item.label,
                    tag,
                    color,
                    detail: item.detail.map(tr).unwrap_or_default(),
                }
            })
            .collect();
        let chosen = suggest::popup(ui, id.with("suggest"), pos, &rows, popup.selected, 460.0);
        if let Some(chosen) = chosen {
            self.accept(ui, id, text, chosen);
        }
    }

    /// Single-line field with helpers. Returns the response and whether Enter was pressed.
    #[allow(clippy::too_many_arguments)]
    pub fn line(
        &mut self,
        ui: &mut Ui,
        id: Id,
        target: Target,
        text: &mut String,
        fields: &[String],
        hint: &str,
        width: f32,
        label: &str,
    ) -> (Response, bool) {
        let explicit = self.keys(ui, id, text);
        let popup_open = self.popup.as_ref().is_some_and(|p| p.id == id);
        let before = text.clone();
        let output = TextEdit::singleline(text)
            .id(id)
            .font(theme::mono())
            .hint_text(hint)
            .desired_width(width)
            .show(ui);
        output
            .response
            .widget_info(|| WidgetInfo::labeled(Role::TextInput, true, label));
        let enter = !popup_open
            && (output.response.has_focus() || output.response.lost_focus())
            && ui.input(|i| i.key_pressed(Key::Enter));
        self.after(ui, id, target, &before, text, &output, fields, explicit);
        (output.response.response, enter)
    }

    /// Multi-line editor with helpers (the aggregation).
    pub fn editor(
        &mut self,
        ui: &mut Ui,
        id: Id,
        target: Target,
        editor: &mut CodeEditor,
        fields: &[String],
    ) -> TextEditOutput {
        let explicit = self.keys(ui, id, &mut editor.text);
        let before = editor.text.clone();
        let output = editor.show(ui, id);
        self.after(
            ui,
            id,
            target,
            &before,
            &mut editor.text,
            &output,
            fields,
            explicit,
        );
        output
    }
}

/// What is typed in the search bar. This is how it's saved in the history (only what isn't empty).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub filter: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sort: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub collation: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub max_time_ms: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub skip: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub limit: String,
}

impl Query {
    pub fn to_text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Reads a saved search. Anything not in this format is taken as a filter.
    pub fn from_text(text: &str) -> Self {
        serde_json::from_str(text).unwrap_or_else(|_| Self {
            filter: text.to_owned(),
            ..Self::default()
        })
    }

    /// A line for the history: the filter and the options that are set.
    pub fn summary(&self) -> String {
        let mut out = if self.filter.trim().is_empty() {
            "{}".to_owned()
        } else {
            one_line(&self.filter)
        };
        for (name, value) in [
            ("project", &self.project),
            ("sort", &self.sort),
            ("collation", &self.collation),
            ("hint", &self.hint),
            ("maxTimeMS", &self.max_time_ms),
            ("skip", &self.skip),
            ("limit", &self.limit),
        ] {
            if !value.trim().is_empty() {
                out.push_str(&format!(" · {name} {}", one_line(value)));
            }
        }
        out
    }

    /// Options already converted. The errors say which field they're in.
    pub fn options(&self) -> Result<FindOptions, UiError> {
        let number = |name: &str, text: &str| -> Result<u64, UiError> {
            let text = text.trim().replace(['.', ',', '_'], "");
            if text.is_empty() {
                return Ok(0);
            }
            text.parse()
                .map_err(|_| UiError::new(i18n::MG_NOT_A_NUMBER, name.to_owned()))
        };
        let collation = docs::parse(&self.collation).map_err(|mut e| {
            e.detail = format!("collation: {}", e.detail);
            e
        })?;
        if !collation.is_empty() {
            thunderdb_mongo::session::collation(&collation)?;
        }
        let hint = self.hint.trim();
        let hint = if hint.is_empty() {
            None
        } else if hint.starts_with('{') {
            Some(Bson::Document(docs::parse(hint).map_err(|mut e| {
                e.detail = format!("hint: {}", e.detail);
                e
            })?))
        } else {
            Some(Bson::String(hint.trim_matches('"').to_owned()))
        };
        let max_time = number("maxTimeMS", &self.max_time_ms)?;
        Ok(FindOptions {
            collation,
            hint,
            max_time: (max_time > 0).then(|| Duration::from_millis(max_time)),
            skip: number("skip", &self.skip)?,
            limit: number("limit", &self.limit)?,
        })
    }

    /// How many options are set (to show it on the button).
    pub fn options_set(&self) -> usize {
        [
            &self.project,
            &self.sort,
            &self.collation,
            &self.hint,
            &self.max_time_ms,
            &self.skip,
            &self.limit,
        ]
        .iter()
        .filter(|v| !v.trim().is_empty())
        .count()
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// An option of the dropdown: name, example, explanation and which field it goes to.
pub struct OptionSpec {
    pub label: &'static str,
    pub hint: &'static str,
    pub help: thunderdb_core::Text,
    pub target: Option<Target>,
    pub width: f32,
}

pub const OPTIONS: [OptionSpec; 7] = [
    OptionSpec {
        label: "Project",
        hint: "{ \"nombre\": 1, \"_id\": 0 }",
        help: i18n::MG_HELP_PROJECT,
        target: Some(Target::Projection),
        width: 300.0,
    },
    OptionSpec {
        label: "Sort",
        hint: "{ \"fecha\": -1 }",
        help: i18n::MG_HELP_SORT,
        target: Some(Target::Sort),
        width: 300.0,
    },
    OptionSpec {
        label: "Collation",
        hint: "{ \"locale\": \"es\", \"strength\": 2 }",
        help: i18n::MG_HELP_COLLATION,
        target: None,
        width: 300.0,
    },
    OptionSpec {
        label: "Index Hint",
        hint: "{ \"email\": 1 }",
        help: i18n::MG_HELP_HINT,
        target: None,
        width: 300.0,
    },
    OptionSpec {
        label: "Max Time MS",
        hint: "60000",
        help: i18n::MG_HELP_MAX_TIME,
        target: None,
        width: 90.0,
    },
    OptionSpec {
        label: "Skip",
        hint: "0",
        help: i18n::MG_HELP_SKIP,
        target: None,
        width: 90.0,
    },
    OptionSpec {
        label: "Limit",
        hint: "0",
        help: i18n::MG_HELP_LIMIT,
        target: None,
        width: 90.0,
    },
];

impl Query {
    pub fn option_mut(&mut self, index: usize) -> &mut String {
        match index {
            0 => &mut self.project,
            1 => &mut self.sort,
            2 => &mut self.collation,
            3 => &mut self.hint,
            4 => &mut self.max_time_ms,
            5 => &mut self.skip,
            _ => &mut self.limit,
        }
    }
}

/// Little circle with an "i": hovering explains the option.
pub fn info(ui: &mut Ui, help: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
    let p = palette(ui);
    let color: Color32 = if response.hovered() {
        p.accent_ink
    } else {
        p.muted
    };
    let painter = ui.painter();
    painter.circle_stroke(rect.center(), 6.5, Stroke::new(1.0, color));
    painter.text(
        rect.center() + vec2(0.0, 0.5),
        Align2::CENTER_CENTER,
        "i",
        theme::small(),
        color,
    );
    // Hovering shows the help; a click keeps it open until the next click.
    let pinned = eframe::egui::Popup::from_toggle_button_response(&response)
        .close_behavior(eframe::egui::PopupCloseBehavior::CloseOnClick)
        .show(|ui| {
            ui.set_max_width(380.0);
            ui.label(RichText::new(help));
        })
        .is_some();
    if pinned {
        response
    } else {
        response.on_hover_ui(|ui| {
            ui.set_max_width(380.0);
            ui.label(RichText::new(help));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_queries_and_options() {
        let q = Query {
            filter: "{ \"a\":\n 1 }".into(),
            limit: "1.000".into(),
            hint: "email_1".into(),
            ..Query::default()
        };
        let text = q.to_text();
        assert_eq!(Query::from_text(&text), q);
        assert_eq!(q.summary(), "{ \"a\": 1 } · hint email_1 · limit 1.000");
        let o = q.options().unwrap();
        assert_eq!(o.limit, 1000);
        assert_eq!(o.hint, Some(Bson::String("email_1".into())));
        assert_eq!(Query::from_text("{\"x\":1}").filter, "{\"x\":1}");
        let bad = Query {
            skip: "diez".into(),
            ..Query::default()
        };
        assert_eq!(bad.options().unwrap_err().detail, "skip");
        let bad = Query {
            collation: "{ \"strength\": 2 }".into(),
            ..Query::default()
        };
        assert!(bad.options().is_err());
    }
}
