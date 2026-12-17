//! The visual filter of a collection: conditions `[field] [operator] [value]` that become the
//! JSON filter, for those who don't write MongoDB queries. The written filter stays one click
//! away, with the query of the conditions already in it.

use std::collections::HashMap;

use eframe::egui::{ComboBox, Key, Label, RichText, Role, ScrollArea, TextEdit, Ui, WidgetInfo};
use serde::{Deserialize, Serialize};
use thunderdb_mongo::bson::Bson;
use thunderdb_mongo::docs::{self, Page};
use thunderdb_mongo::filter::{self, Class, Condition, Filter, Op};

use crate::i18n::{self, tr};
use crate::widgets::confirm::Confirm;
use crate::widgets::icons;
use crate::widgets::wrap;

/// Width of the words in front of each row (`Filtro`, `y`, `o`), so the rows line up.
pub const PREFIX: f32 = 52.0;
const VALUE_WIDTH: f32 = 170.0;

/// An operator's name. Numbers and dates use the symbols.
pub fn op_label(op: Op, class: Class) -> &'static str {
    let ordered = matches!(class, Class::Number | Class::Date);
    match op {
        Op::Equals if ordered => "=",
        Op::NotEquals if ordered => "≠",
        Op::Equals => tr(i18n::OP_EQUALS),
        Op::NotEquals => tr(i18n::OP_NOT_EQUALS),
        Op::Contains => tr(i18n::OP_CONTAINS),
        Op::NotContains => tr(i18n::OP_NOT_CONTAINS),
        Op::StartsWith => tr(i18n::OP_STARTS),
        Op::EndsWith => tr(i18n::OP_ENDS),
        Op::Greater => ">",
        Op::GreaterOrEqual => "≥",
        Op::Less => "<",
        Op::LessOrEqual => "≤",
        Op::Between => tr(i18n::OP_BETWEEN),
        Op::IsTrue => tr(i18n::OP_TRUE),
        Op::IsFalse => tr(i18n::OP_FALSE),
        Op::InList => tr(i18n::OP_IN_LIST),
        Op::IsNull => tr(i18n::OP_NULL),
        Op::Exists => tr(i18n::OP_EXISTS),
        Op::NotExists => tr(i18n::OP_NOT_EXISTS),
    }
}

/// What is remembered of a collection's filter in the profile: the conditions, and the written
/// query if that was the one in use.
#[derive(Serialize, Deserialize)]
struct Saved {
    filter: Filter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    query: Option<String>,
}

/// What the bar asks of the tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Read the page again with the filter.
    Run,
    /// Switch to the written filter, with the conditions' query.
    ToQuery,
    /// Back to the conditions.
    ToVisual,
}

pub struct VisualFilter {
    pub draft: Filter,
    /// The conditions are showing; otherwise, the JSON field.
    pub on: bool,
    /// The query the conditions gave when switching to the written filter: if it is still the
    /// same, going back loses nothing.
    generated: String,
    pub leave: Option<Confirm>,
    /// What each field holds, from the documents seen.
    classes: HashMap<String, Class>,
}

impl Default for VisualFilter {
    fn default() -> Self {
        Self {
            draft: Filter::default(),
            on: true,
            generated: String::new(),
            leave: None,
            classes: HashMap::new(),
        }
    }
}

impl VisualFilter {
    pub fn copy(&self) -> Self {
        Self {
            draft: self.draft.clone(),
            on: self.on,
            generated: self.generated.clone(),
            leave: None,
            classes: self.classes.clone(),
        }
    }

    /// Learns what the page's fields hold. What was learnt before stays: a filtered page
    /// doesn't make the other fields be forgotten.
    pub fn learn(&mut self, page: &Page) {
        for (field, class) in page.fields.iter().zip(&page.classes) {
            if self.classes.len() >= 2_000 && !self.classes.contains_key(field) {
                continue;
            }
            self.classes.insert(field.clone(), *class);
        }
    }

    pub fn class(&self, field: &str) -> Class {
        self.classes.get(field).copied().unwrap_or_default()
    }

    /// The query of the conditions, as it would be typed.
    pub fn text(&self) -> String {
        self.draft.text()
    }

    /// Switches to the written filter: `filter` gets the conditions' query.
    pub fn write_query(&mut self, filter: &mut String) {
        self.on = false;
        *filter = self.text();
        self.generated.clone_from(filter);
    }

    /// Whether the written filter can be left without losing anything.
    pub fn untouched(&self, filter: &str) -> bool {
        let filter = filter.trim();
        filter.is_empty() || filter == "{}" || filter == self.generated.trim()
    }

    /// Adds a cell's condition. With conditions joined by "any", one more would change their
    /// meaning: then everything goes to the written filter, joined with `$and`.
    pub fn add(
        &mut self,
        condition: Condition,
        filter: &mut String,
    ) -> Result<(), thunderdb_core::UiError> {
        if self.on && !(self.draft.any && self.draft.conditions.len() > 1) {
            self.draft.conditions.push(condition);
            *filter = self.text();
            return Ok(());
        }
        let current = if self.on {
            self.draft.query()
        } else {
            docs::parse(filter)?
        };
        let added = condition.query().unwrap_or_default();
        let combined = if current.is_empty() {
            added
        } else {
            thunderdb_mongo::bson::doc! { "$and": [current, added] }
        };
        self.on = false;
        *filter = filter::to_text(&combined);
        self.generated.clear();
        Ok(())
    }

    /// The filter remembered for a collection, as JSON for the profile; `None` if there is
    /// nothing to remember.
    pub fn saved(&self, filter: &str) -> Option<String> {
        let query = (!self.on).then(|| filter.trim().to_owned());
        if self.draft.conditions.is_empty() && query.as_deref().is_none_or(str::is_empty) {
            return None;
        }
        serde_json::to_string(&Saved {
            filter: self.draft.clone(),
            query,
        })
        .ok()
    }

    /// Takes back a remembered filter; `filter` gets the query to run.
    pub fn restore(&mut self, saved: &str, filter: &mut String) {
        let Ok(saved) = serde_json::from_str::<Saved>(saved) else {
            return;
        };
        self.draft = saved.filter;
        match saved.query {
            Some(query) => {
                self.on = false;
                self.generated = self.text();
                *filter = query;
            }
            None => {
                self.on = true;
                *filter = self.text();
            }
        }
    }

    /// One row per condition. `Run` if Enter was pressed in a value, or the last condition was
    /// removed while something was filtered.
    pub fn rows(
        &mut self,
        ui: &mut Ui,
        tab: u64,
        fields: &[String],
        filtered: bool,
    ) -> Option<Action> {
        let mut action = None;
        let mut remove = None;
        let any = self.draft.any;
        for (i, condition) in self.draft.conditions.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let joiner = match (i, any) {
                    (0, _) => tr(i18n::MG_FILTER),
                    (_, true) => tr(i18n::OR_WORD),
                    (_, false) => tr(i18n::AND_WORD),
                };
                ui.add_sized([PREFIX, 20.0], Label::new(RichText::new(joiner).weak()));
                if condition_row(ui, tab, i, condition, fields, &self.classes) {
                    action = Some(Action::Run);
                }
                if icons::icon_button(ui, &icons::CLOSE, tr(i18n::REMOVE_CONDITION)).clicked() {
                    remove = Some(i);
                }
                if !condition.is_complete() {
                    ui.weak(RichText::new(tr(i18n::INCOMPLETE)).small());
                }
            });
        }
        if let Some(i) = remove {
            self.draft.conditions.remove(i);
            // Without conditions left, the collection goes back to showing everything.
            if self.draft.conditions.is_empty() && filtered {
                action = Some(Action::Run);
            }
        }
        action
    }

    /// `+ Add condition`, all or any, and the link to the written filter. `field` is the one a new
    /// condition starts on.
    pub fn controls(&mut self, ui: &mut Ui, field: Option<&str>) -> Option<Action> {
        let mut action = None;
        let label = if self.draft.conditions.is_empty() {
            tr(i18n::MG_FILTER)
        } else {
            ""
        };
        ui.add_sized([PREFIX, 20.0], Label::new(RichText::new(label).weak()));
        if ui
            .button(format!("+ {}", tr(i18n::ADD_CONDITION)))
            .clicked()
        {
            let field = field.unwrap_or_default();
            self.draft
                .conditions
                .push(Condition::new(field, self.class(field)));
        }
        if self.draft.conditions.len() > 1 {
            // One piece, so a row that wraps never splits it.
            wrap::together(ui, "match", |ui| {
                ui.label(tr(i18n::MATCH));
                ui.radio_value(&mut self.draft.any, false, tr(i18n::MATCH_ALL));
                ui.radio_value(&mut self.draft.any, true, tr(i18n::MATCH_ANY));
            });
        }
        if ui
            .link(tr(i18n::MG_WRITE_QUERY))
            .on_hover_text(tr(i18n::MG_WRITE_QUERY_HELP))
            .clicked()
        {
            action = Some(Action::ToQuery);
        }
        action
    }

    /// The link back to the conditions, next to the written filter.
    pub fn back_link(&self, ui: &mut Ui) -> Option<Action> {
        ui.link(tr(i18n::VISUAL_FILTER))
            .on_hover_text(tr(i18n::MG_VISUAL_HELP))
            .clicked()
            .then_some(Action::ToVisual)
    }
}

/// `[field] [operator] [value]`. `true` if Enter was pressed in a value.
fn condition_row(
    ui: &mut Ui,
    tab: u64,
    index: usize,
    condition: &mut Condition,
    fields: &[String],
    classes: &HashMap<String, Class>,
) -> bool {
    let shown = if condition.field.is_empty() {
        RichText::new(tr(i18n::MG_FIELD)).weak()
    } else {
        RichText::new(condition.field.as_str())
    };
    let combo = ComboBox::from_id_salt(("mg-filter-field", tab, index))
        .width(170.0)
        .height(320.0)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            if fields.is_empty() {
                ui.weak(tr(i18n::MG_NO_FIELDS));
            }
            ScrollArea::vertical().show(ui, |ui| {
                for field in fields {
                    if ui
                        .selectable_label(condition.field == *field, field)
                        .clicked()
                        && condition.field != *field
                    {
                        condition.field.clone_from(field);
                        condition.class = classes.get(field).copied().unwrap_or_default();
                    }
                }
            });
        });
    combo
        .response
        .widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, tr(i18n::MG_FIELD)));
    let class = condition.class;
    let ops = Op::for_class(class);
    if !ops.contains(&condition.op) {
        condition.op = ops[0];
    }
    ComboBox::from_id_salt(("mg-filter-op", tab, index))
        .width(130.0)
        .selected_text(op_label(condition.op, class))
        .show_ui(ui, |ui| {
            for op in ops {
                ui.selectable_value(&mut condition.op, *op, op_label(*op, class));
            }
        });
    let hint = match (condition.op, class) {
        (Op::InList, _) => tr(i18n::LIST_HINT),
        (_, Class::Date) => tr(i18n::MG_DATE_HINT),
        (_, Class::Other) => tr(i18n::MG_JSON_HINT),
        _ => tr(i18n::VALUE_HINT),
    };
    let mut enter = false;
    let mut value = |ui: &mut Ui, text: &mut String| {
        let field = ui.add(
            TextEdit::singleline(text)
                .hint_text(hint)
                .desired_width(VALUE_WIDTH),
        );
        field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, tr(i18n::VALUE_HINT)));
        enter |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    };
    match condition.op.values() {
        // The space of the value is kept, so the ✕ of every row lines up.
        0 => {
            ui.add_visible(
                false,
                TextEdit::singleline(&mut String::new()).desired_width(VALUE_WIDTH),
            );
        }
        2 => {
            value(ui, &mut condition.value);
            ui.label(tr(i18n::AND_WORD));
            value(ui, &mut condition.value2);
        }
        _ => value(ui, &mut condition.value),
    }
    enter
}

/// The condition of a cell's "filter by" or "exclude".
pub fn cell_condition(page: &Page, row: usize, column: usize, exclude: bool) -> Option<Condition> {
    let field = page.columns.get(column)?;
    let document = page.docs.get(row)?;
    let value: Option<&Bson> = document.get(field);
    Some(Condition::matching(field, value, exclude))
}
