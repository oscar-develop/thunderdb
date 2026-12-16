//! Dialogs to create and change keys. They all return a `Change`; nobody is talked to here.

use std::ops::Range;
use std::time::Duration;

use eframe::egui::{
    ComboBox, Context, DragValue, Grid, Id, Key, Label, Modifiers, RichText, TextEdit, Ui, vec2,
};
use thunderdb_core::{Text, UiError, json};
use thunderdb_redis::detail::{Bytes, Item};
use thunderdb_redis::edit::Change;
use thunderdb_redis::explorer::KeyType;
use thunderdb_redis::keys::display;

use crate::i18n::{self, tr};
use crate::theme::{self, dialog, palette, primary_button};
use crate::widgets::editor::{CodeEditor, Style, highlight_json};
use crate::widgets::icons;

/// With more, the editor doesn't reach 60 frames per second.
pub const MAX_EDIT: usize = 256 * 1024;

pub const TYPES: [(KeyType, &str); 6] = [
    (KeyType::String, "string"),
    (KeyType::Hash, "hash"),
    (KeyType::List, "list"),
    (KeyType::Set, "set"),
    (KeyType::SortedSet, "zset"),
    (KeyType::Stream, "stream"),
];

const UNITS: [(Text, u64); 4] = [
    (i18n::SECONDS, 1),
    (i18n::MINUTES, 60),
    (i18n::HOURS, 3600),
    (i18n::DAYS, 86_400),
];

enum Purpose {
    Create,
    /// New item in the open key.
    Add,
    EditText(Bytes),
    EditItem {
        row: usize,
        old: Item,
    },
    Rename,
    Expire,
}

pub struct Form {
    purpose: Purpose,
    key: String,
    kind: KeyType,
    /// Field of a hash or score of a zset.
    name: String,
    value: CodeEditor,
    /// Fields of a stream entry.
    fields: Vec<(String, String)>,
    front: bool,
    expires: bool,
    amount: u64,
    unit: usize,
    pub error: Option<UiError>,
    problem: Option<Text>,
    original: String,
}

pub enum FormAction {
    Cancel,
    /// `key` only if it's new; otherwise the change is on the open one.
    Submit {
        key: Option<Bytes>,
        change: Change,
    },
}

fn bytes(text: &str) -> Bytes {
    text.as_bytes().into()
}

/// Text that can be edited: binary data would get corrupted when saved.
pub fn editable(value: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(value).ok()?;
    (text.len() <= MAX_EDIT).then_some(text)
}

impl Form {
    fn new(purpose: Purpose, kind: KeyType) -> Self {
        Self {
            purpose,
            key: String::new(),
            kind,
            name: String::new(),
            value: CodeEditor::new(String::new(), highlight_value),
            fields: vec![Default::default()],
            front: false,
            expires: false,
            amount: 1,
            unit: 2,
            error: None,
            problem: None,
            original: String::new(),
        }
    }

    fn with(mut self, name: &str, value: &str) -> Self {
        self.name = name.to_owned();
        self.value.text = value.to_owned();
        self.original = self.fingerprint();
        self
    }

    pub fn create() -> Self {
        Self::new(Purpose::Create, KeyType::String).with("", "")
    }

    pub fn add(kind: KeyType) -> Self {
        Self::new(Purpose::Add, kind).with("", "")
    }

    /// `None` if the value can't be edited as text.
    pub fn edit_text(old: Bytes) -> Option<Self> {
        let text = editable(&old)?.to_owned();
        Some(Self::new(Purpose::EditText(old), KeyType::String).with("", &text))
    }

    pub fn edit_item(kind: KeyType, row: usize, old: Item) -> Option<Self> {
        let text = editable(&old.value)?.to_owned();
        let name = display(&old.name).into_owned();
        Some(Self::new(Purpose::EditItem { row, old }, kind).with(&name, &text))
    }

    pub fn rename(key: &[u8]) -> Self {
        let name = std::str::from_utf8(key).unwrap_or_default().to_owned();
        let mut form = Self::new(Purpose::Rename, KeyType::String);
        form.key = name;
        form.with("", "")
    }

    /// `left`: what it has left now, if it expires.
    pub fn expire(left: Option<Duration>) -> Self {
        let mut form = Self::new(Purpose::Expire, KeyType::String);
        if let Some(left) = left {
            form.expires = true;
            let seconds = left.as_secs().max(1);
            // The largest unit that gives a whole number.
            form.unit = (0..UNITS.len())
                .rev()
                .find(|u| seconds.is_multiple_of(UNITS[*u].1))
                .unwrap_or(0);
            form.amount = seconds / UNITS[form.unit].1;
        }
        form.with("", "")
    }

    fn fingerprint(&self) -> String {
        format!(
            "{}\n{}\n{}\n{:?}",
            self.key, self.name, self.value.text, self.fields
        )
    }

    /// Something is typed that would be lost on closing.
    pub fn is_dirty(&self) -> bool {
        self.original != self.fingerprint()
    }

    fn title(&self) -> Text {
        match &self.purpose {
            Purpose::Create => i18n::NEW_KEY,
            Purpose::Add => i18n::ADD_ITEM,
            Purpose::EditText(_) | Purpose::EditItem { .. } => i18n::EDIT_VALUE,
            Purpose::Rename => i18n::RENAME_KEY,
            Purpose::Expire => i18n::CHANGE_EXPIRY,
        }
    }

    /// `key` is the open key and `saving` whether it's waiting for the server.
    pub fn show(&mut self, ctx: &Context, key: &str, saving: bool) -> Option<FormAction> {
        let mut action = None;
        let screen = ctx.content_rect().size();
        let modal = dialog(ctx, "redis-form").show(ctx, |ui| {
            let small = matches!(self.purpose, Purpose::Rename | Purpose::Expire);
            let width: f32 = if small { 420.0 } else { 680.0 };
            ui.set_width(width.min(screen.x - 60.0));
            ui.heading(tr(self.title()));
            if !matches!(self.purpose, Purpose::Create) {
                ui.add(Label::new(RichText::new(key).weak()).truncate());
            }
            ui.add_enabled_ui(!saving, |ui| self.body(ui, screen.y - 330.0));
            let p = palette(ui);
            if let Some(problem) = self.problem {
                ui.colored_label(p.error, tr(problem));
            }
            if let Some(e) = &self.error {
                ui.colored_label(p.error, tr(e.title));
                if !e.detail.is_empty() {
                    ui.colored_label(p.error, &e.detail);
                }
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let save = ui.add_enabled(!saving, primary_button(ui, tr(i18n::SAVE)));
                let save = save.on_hover_text("Ctrl+S");
                let shortcut = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S));
                let enter = small && ui.input(|i| i.key_pressed(Key::Enter));
                if save.clicked() || !saving && (shortcut || enter) {
                    action = self.submit();
                }
                if ui.button(tr(i18n::CANCEL)).clicked() {
                    action = Some(FormAction::Cancel);
                }
                if saving {
                    ui.spinner();
                }
            });
        });
        // A click outside or Escape can't throw away what was typed.
        if action.is_none() && !saving && !self.is_dirty() && modal.should_close() {
            action = Some(FormAction::Cancel);
        }
        action
    }

    fn body(&mut self, ui: &mut Ui, height: f32) {
        match &self.purpose {
            Purpose::Create => {
                Grid::new("redis-new-key").num_columns(2).show(ui, |ui| {
                    let label = ui.label(tr(i18n::NAME)).id;
                    let width = ui.available_width();
                    let name = TextEdit::singleline(&mut self.key).desired_width(width);
                    let name = ui.add(name).labelled_by(label);
                    if ui.memory(|m| m.focused().is_none()) {
                        name.request_focus();
                    }
                    ui.end_row();
                    ui.label(tr(i18n::TYPE));
                    ui.horizontal(|ui| {
                        for (kind, name) in &TYPES {
                            ui.selectable_value(&mut self.kind, kind.clone(), *name);
                        }
                    });
                    ui.end_row();
                    ui.label(tr(i18n::EXPIRY));
                    self.expiry(ui);
                    ui.end_row();
                });
                self.contents(ui, height - 110.0);
            }
            Purpose::Rename => {
                let name = TextEdit::singleline(&mut self.key).desired_width(f32::INFINITY);
                ui.add(name).request_focus();
            }
            Purpose::Expire => self.expiry(ui),
            _ => self.contents(ui, height),
        }
    }

    fn expiry(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.expires, false, tr(i18n::NEVER_EXPIRES));
            ui.selectable_value(&mut self.expires, true, tr(i18n::EXPIRES_IN));
            ui.add_enabled_ui(self.expires, |ui| {
                // A hundred years: Redis doesn't accept just any number.
                let max = 36_500 * 86_400 / UNITS[self.unit].1;
                ui.add(DragValue::new(&mut self.amount).range(1..=max));
                ComboBox::from_id_salt("redis-ttl-unit")
                    .width(90.0)
                    .selected_text(tr(UNITS[self.unit].0))
                    .show_ui(ui, |ui| {
                        for (i, (name, _)) in UNITS.iter().enumerate() {
                            ui.selectable_value(&mut self.unit, i, tr(*name));
                        }
                    });
            });
        });
    }

    /// What each type asks for.
    fn contents(&mut self, ui: &mut Ui, height: f32) {
        let adding = matches!(self.purpose, Purpose::Add);
        let editing = matches!(self.purpose, Purpose::EditItem { .. });
        let label = match self.kind {
            KeyType::Stream => {
                self.stream_fields(ui);
                return;
            }
            KeyType::Hash => {
                let label = ui.label(tr(i18n::FIELD)).id;
                let name = TextEdit::singleline(&mut self.name)
                    .font(theme::mono())
                    .desired_width(f32::INFINITY);
                ui.add_enabled(!editing, name).labelled_by(label);
                i18n::VALUE
            }
            KeyType::SortedSet => {
                let label = ui.label(tr(i18n::SCORE)).id;
                let name = TextEdit::singleline(&mut self.name)
                    .font(theme::mono())
                    .desired_width(160.0);
                ui.add(name).labelled_by(label);
                i18n::MEMBER
            }
            KeyType::Set => i18n::MEMBER,
            KeyType::List if adding => {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.front, false, tr(i18n::AT_THE_END));
                    ui.selectable_value(&mut self.front, true, tr(i18n::AT_THE_START));
                });
                i18n::VALUE
            }
            _ => i18n::VALUE,
        };
        ui.horizontal(|ui| {
            ui.label(tr(label));
            if self.value.text.trim_start().starts_with(['{', '[']) {
                for (name, convert) in [
                    (
                        i18n::FORMAT_JSON,
                        json::pretty as fn(&str) -> Option<String>,
                    ),
                    (i18n::COMPACT_JSON, json::compact),
                ] {
                    if ui.small_button(tr(name)).clicked() {
                        match convert(&self.value.text) {
                            Some(text) => {
                                self.value.text = text;
                                self.problem = None;
                            }
                            None => self.problem = Some(i18n::BAD_JSON),
                        }
                    }
                }
            }
        });
        let size = vec2(ui.available_width(), height.clamp(80.0, 420.0));
        ui.allocate_ui(size, |ui| {
            let id = Id::unique("redis-form-value");
            let output = self.value.show(ui, id);
            let creating = matches!(self.purpose, Purpose::Create);
            if !creating && ui.memory(|m| m.focused().is_none()) {
                output.response.request_focus();
            }
        });
    }

    fn stream_fields(&mut self, ui: &mut Ui) {
        let mut remove = None;
        let several = self.fields.len() > 1;
        for (i, (name, value)) in self.fields.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let hint = tr(i18n::FIELD);
                ui.add(
                    TextEdit::singleline(name)
                        .hint_text(hint)
                        .desired_width(180.0),
                );
                let width = ui.available_width() - 40.0;
                let hint = tr(i18n::VALUE);
                ui.add(
                    TextEdit::singleline(value)
                        .hint_text(hint)
                        .desired_width(width),
                );
                if several && icons::icon_button(ui, &icons::CLOSE, tr(i18n::DELETE)).clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.fields.remove(i);
        }
        if ui.button(tr(i18n::ANOTHER_FIELD)).clicked() {
            self.fields.push(Default::default());
        }
    }

    fn ttl(&self) -> Option<Duration> {
        self.expires
            .then(|| Duration::from_secs(self.amount.max(1) * UNITS[self.unit].1))
    }

    fn submit(&mut self) -> Option<FormAction> {
        self.error = None;
        self.problem = self.missing();
        if self.problem.is_some() {
            return None;
        }
        let mut key = None;
        let change = match &self.purpose {
            Purpose::Create => {
                key = Some(bytes(&self.key));
                Change::Create {
                    first: Box::new(self.addition()),
                    ttl: self.ttl(),
                }
            }
            Purpose::Add => self.addition(),
            Purpose::EditText(old) => Change::Text {
                old: Some(old.clone()),
                new: bytes(&self.value.text),
            },
            Purpose::EditItem { row, old } => {
                let new = bytes(&self.value.text);
                edit_item(&self.kind, *row, old, bytes(self.name.trim()), new)
            }
            Purpose::Rename => Change::Rename(bytes(&self.key)),
            Purpose::Expire => Change::Expire(self.ttl()),
        };
        Some(FormAction::Submit { key, change })
    }

    fn missing(&self) -> Option<Text> {
        let names_key = matches!(self.purpose, Purpose::Create | Purpose::Rename);
        if names_key && self.key.is_empty() {
            return Some(i18n::REQUIRED_NAME);
        }
        let adds = matches!(self.purpose, Purpose::Create | Purpose::Add);
        let scored = self.kind == KeyType::SortedSet
            && !matches!(self.purpose, Purpose::Rename | Purpose::Expire);
        if scored && thunderdb_redis::edit::number(self.name.trim().as_bytes()).is_none() {
            return Some(thunderdb_redis::edit::BAD_SCORE);
        }
        let empty_field = self.fields.iter().any(|(name, _)| name.is_empty());
        if adds && self.kind == KeyType::Stream && empty_field {
            return Some(i18n::REQUIRED_FIELD);
        }
        None
    }

    fn addition(&self) -> Change {
        let value = bytes(&self.value.text);
        match self.kind {
            KeyType::Hash => Change::Field {
                name: bytes(&self.name),
                old: None,
                new: Some(value),
            },
            KeyType::List => Change::Push {
                value,
                front: self.front,
            },
            KeyType::Set => Change::Member {
                old: None,
                new: Some(value),
            },
            KeyType::SortedSet => Change::Scored {
                old: None,
                new: Some((value, bytes(self.name.trim()))),
            },
            KeyType::Stream => {
                let fields = self.fields.iter();
                Change::Append(fields.map(|(n, v)| (bytes(n), bytes(v))).collect())
            }
            _ => Change::Text {
                old: None,
                new: value,
            },
        }
    }
}

fn edit_item(kind: &KeyType, row: usize, old: &Item, name: Bytes, new: Bytes) -> Change {
    let value = old.value.clone();
    match kind {
        KeyType::Hash => Change::Field {
            name: old.name.clone(),
            old: Some(value),
            new: Some(new),
        },
        KeyType::List => Change::Element {
            index: row as u64,
            old: value,
            new: Some(new),
        },
        KeyType::SortedSet => Change::Scored {
            old: Some((value, old.name.clone())),
            new: Some((new, name)),
        },
        _ => Change::Member {
            old: Some(value),
            new: Some(new),
        },
    }
}

/// Delete an item of a collection.
pub fn remove_item(kind: &KeyType, row: usize, old: &Item) -> Change {
    let value = old.value.clone();
    match kind {
        KeyType::Hash => Change::Field {
            name: old.name.clone(),
            old: Some(value),
            new: None,
        },
        KeyType::List => Change::Element {
            index: row as u64,
            old: value,
            new: None,
        },
        KeyType::SortedSet => Change::Scored {
            old: Some((value, old.name.clone())),
            new: None,
        },
        KeyType::Stream => Change::DropEntry(old.name.clone()),
        _ => Change::Member {
            old: Some(value),
            new: None,
        },
    }
}

/// Only what looks like JSON is coloured.
fn highlight_value(text: &str) -> Vec<(Range<usize>, Style)> {
    if text.trim_start().starts_with(['{', '[']) {
        highlight_json(text)
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_uses_the_biggest_exact_unit() {
        let form = Form::expire(Some(Duration::from_secs(7200)));
        assert_eq!((form.amount, form.unit), (2, 2));
        let form = Form::expire(Some(Duration::from_secs(61)));
        assert_eq!((form.amount, form.unit), (61, 0));
        assert_eq!(form.ttl(), Some(Duration::from_secs(61)));
        assert_eq!(Form::expire(None).ttl(), None);
    }

    #[test]
    fn binary_and_huge_values_are_not_edited_as_text() {
        assert!(Form::edit_text(vec![0xff, 1].into()).is_none());
        assert!(Form::edit_text(vec![b'a'; MAX_EDIT + 1].into()).is_none());
        let mut form = Form::edit_text(bytes("hola")).unwrap();
        assert!(!form.is_dirty());
        form.value.text.push('!');
        assert!(form.is_dirty());
    }

    #[test]
    fn incomplete_forms_are_not_sent() {
        let mut form = Form::create();
        assert!(form.submit().is_none());
        form.key = "k".into();
        form.kind = KeyType::SortedSet;
        form.name = "uno".into();
        assert!(form.submit().is_none());
        form.name = " 1.5 ".into();
        assert!(form.submit().is_some());
    }
}
