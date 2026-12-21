//! Profile form generated from the module's schema.

use std::collections::BTreeMap;

use eframe::egui::{
    Align, Button, Color32, ComboBox, Context, DragValue, Grid, Id, Key, Layout, Popup, RichText,
    ScrollArea, TextEdit, Ui,
};
use serde_json::Value;
use thunderdb_core::module::{Field, FieldError, FieldKind, Module, ProfileSchema, Section};
use thunderdb_core::secrets::Secret;
use thunderdb_core::{Profile, UiError};

use crate::i18n::{self, tr};
use crate::theme::{dialog, palette, primary_button};

const NAME: &str = "name";
const WIDTH: f32 = 290.0;

pub struct ProfileForm {
    profile: Profile,
    schema: &'static ProfileSchema,
    is_new: bool,
    /// Secrets typed now. The saved ones aren't fetched from the keyring: it's only known that they exist.
    secrets: BTreeMap<&'static str, Secret>,
    errors: Vec<FieldError>,
    focus_name: bool,
    test: Test,
}

/// State of the "Test connection" button.
#[derive(Default)]
enum Test {
    #[default]
    None,
    Running,
    Done(Result<String, UiError>),
}

pub enum FormAction {
    Save {
        profile: Profile,
        secrets: BTreeMap<String, Option<Secret>>,
    },
    /// Test the data without saving it. Same contents as `Save`.
    Test {
        profile: Profile,
        secrets: BTreeMap<String, Option<Secret>>,
    },
    Cancel,
}

impl ProfileForm {
    pub fn create(module: &dyn Module) -> Self {
        Self::new(Profile::new(module), module, true)
    }

    pub fn edit(profile: Profile, module: &dyn Module) -> Self {
        Self::new(profile, module, false)
    }

    fn new(mut profile: Profile, module: &dyn Module, is_new: bool) -> Self {
        let schema = module.profile_schema();
        schema.normalize(&mut profile.config);
        Self {
            profile,
            schema,
            is_new,
            secrets: BTreeMap::new(),
            errors: Vec::new(),
            focus_name: true,
            test: Test::None,
        }
    }

    pub fn start_test(&mut self) {
        self.test = Test::Running;
    }

    /// Ignored if the data changed since the test started.
    pub fn finish_test(&mut self, result: Result<String, UiError>) {
        if matches!(self.test, Test::Running) {
            self.test = Test::Done(result);
        }
    }

    pub fn show(&mut self, ctx: &Context) -> Option<FormAction> {
        let mut action = None;
        let before = (self.profile.config.clone(), self.secrets.clone());
        // Escape first closes an open dropdown, not the form.
        let popup_open = Popup::is_any_open(ctx);
        dialog(ctx, "profile-form").show(ctx, |ui| {
            ui.set_width(480.0);
            ui.heading(tr(if self.is_new {
                i18n::NEW_CONNECTION
            } else {
                i18n::EDIT_CONNECTION
            }));
            ui.add_space(6.0);
            let max_height = ctx.content_rect().height() - 190.0;
            ScrollArea::vertical()
                .max_height(max_height.max(120.0))
                .show(ui, |ui| self.fields(ui));
            self.test_result(ui);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(primary_button(ui, tr(i18n::SAVE))).clicked()
                    || (!popup_open && crate::theme::enter_submits(ui))
                {
                    action = self.submit();
                }
                if ui.button(tr(i18n::CANCEL)).clicked() {
                    action = Some(FormAction::Cancel);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let idle = !matches!(self.test, Test::Running);
                    let button = Button::new(tr(i18n::TEST_CONNECTION));
                    if ui.add_enabled(idle, button).clicked() && self.validate(false) {
                        let (profile, secrets) = self.data();
                        action = Some(FormAction::Test { profile, secrets });
                    }
                });
            });
        });
        // A result is only valid for the data that was tested.
        if before != (self.profile.config.clone(), self.secrets.clone()) {
            self.test = Test::None;
        }
        // A click outside doesn't close: what was typed would be lost.
        if action.is_none() && !popup_open && ctx.input(|i| i.key_pressed(Key::Escape)) {
            action = Some(FormAction::Cancel);
        }
        action
    }

    fn fields(&mut self, ui: &mut Ui) {
        self.section(ui, Section::Main);
        let has_advanced = self
            .schema
            .fields
            .iter()
            .any(|f| f.section == Section::Advanced);
        if has_advanced {
            ui.add_space(4.0);
            ui.collapsing(tr(i18n::ADVANCED), |ui| self.section(ui, Section::Advanced));
        }
    }

    fn section(&mut self, ui: &mut Ui, section: Section) {
        let schema = self.schema;
        Grid::new(("profile", section == Section::Main))
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                if section == Section::Main {
                    let label = ui.label(tr(i18n::NAME)).id;
                    ui.vertical(|ui| {
                        let edit = ui
                            .add(TextEdit::singleline(&mut self.profile.name).desired_width(WIDTH))
                            .labelled_by(label);
                        if std::mem::take(&mut self.focus_name) {
                            edit.request_focus();
                        }
                        self.error(ui, NAME);
                    });
                    ui.end_row();
                }
                for field in schema.fields.iter().filter(|f| f.section == section) {
                    if schema.is_visible(field, &self.profile.config) {
                        self.field(ui, field);
                        ui.end_row();
                    }
                }
            });
    }

    fn field(&mut self, ui: &mut Ui, field: &'static Field) {
        let is_bool = matches!(field.kind, FieldKind::Bool { .. });
        let label = ui.label(if is_bool { "" } else { tr(field.label) }).id;
        ui.vertical(|ui| {
            if field.is_secret() {
                self.secret(ui, field, label);
            } else if let Some(value) = self.profile.config.get_mut(field.key) {
                plain_field(ui, field, value, label);
            }
            if let Some(help) = field.help {
                note(ui, tr(help), palette(ui).muted);
            }
            self.error(ui, field.key);
        });
    }

    fn secret(&mut self, ui: &mut Ui, field: &'static Field, label: Id) {
        let saved = self.profile.secrets.contains(field.key);
        ui.horizontal(|ui| {
            let secret = self.secrets.entry(field.key).or_default();
            let hint = if saved { tr(i18n::SECRET_SAVED) } else { "" };
            let width = if saved { WIDTH - 80.0 } else { WIDTH };
            ui.add(
                TextEdit::singleline(secret.expose_mut())
                    .password(true)
                    .hint_text(hint)
                    .desired_width(width),
            )
            .labelled_by(label);
            if saved && ui.button(tr(i18n::FORGET_SECRET)).clicked() {
                self.profile.secrets.remove(field.key);
            }
        });
    }

    fn error(&self, ui: &mut Ui, key: &str) {
        for e in self.errors.iter().filter(|e| e.key == key) {
            note(ui, tr(e.message), palette(ui).error);
        }
    }

    fn test_result(&self, ui: &mut Ui) {
        let p = palette(ui);
        match &self.test {
            Test::None => return,
            Test::Running => note(ui, tr(i18n::TESTING), p.muted),
            Test::Done(Ok(server)) => {
                note(ui, &format!("{}: {server}", tr(i18n::TEST_OK)), p.ok);
            }
            Test::Done(Err(e)) => {
                note(ui, tr(e.title), p.error);
                note(ui, &e.detail, p.muted);
            }
        }
        ui.add_space(2.0);
    }

    fn submit(&mut self) -> Option<FormAction> {
        self.profile.name = self.profile.name.trim().to_owned();
        self.validate(true).then(|| {
            let (profile, secrets) = self.data();
            FormAction::Save { profile, secrets }
        })
    }

    /// Testing the connection doesn't need a name.
    fn validate(&mut self, needs_name: bool) -> bool {
        let typed = |key: &str| self.secrets.get(key).is_some_and(|s| !s.is_empty());
        let saved = &self.profile.secrets;
        self.errors = self.schema.validate(&self.profile.config, |key| {
            typed(key) || saved.contains(key)
        });
        if needs_name && self.profile.name.is_empty() {
            self.errors.push(FieldError {
                key: NAME,
                message: i18n::REQUIRED_NAME,
            });
        }
        self.errors.is_empty()
    }

    /// Profile and secrets that change compared with the saved ones.
    fn data(&self) -> (Profile, BTreeMap<String, Option<Secret>>) {
        let typed = |key: &str| self.secrets.get(key).is_some_and(|s| !s.is_empty());
        let saved = &self.profile.secrets;
        let mut secrets = BTreeMap::new();
        for field in self.schema.fields.iter().filter(|f| f.is_secret()) {
            let visible = self.schema.is_visible(field, &self.profile.config);
            if visible && typed(field.key) {
                secrets.insert(field.key.to_owned(), self.secrets.get(field.key).cloned());
            } else if !visible || !saved.contains(field.key) {
                // Hidden or forgotten: no orphan secret is left in the keyring.
                secrets.insert(field.key.to_owned(), None);
            }
        }
        (self.profile.clone(), secrets)
    }
}

fn note(ui: &mut Ui, text: &str, color: Color32) {
    ui.add(eframe::egui::Label::new(RichText::new(text).small().color(color)).wrap());
}

fn plain_field(ui: &mut Ui, field: &'static Field, value: &mut Value, label: Id) {
    match &field.kind {
        FieldKind::Text { .. } => {
            if let Value::String(text) = value {
                ui.add(TextEdit::singleline(text).desired_width(WIDTH))
                    .labelled_by(label);
            }
        }
        FieldKind::Number { min, max, .. } => {
            let mut number = value.as_i64().unwrap_or(*min);
            let edit = ui
                .add(DragValue::new(&mut number).range(*min..=*max).speed(0.2))
                .labelled_by(label);
            if edit.changed() {
                *value = number.into();
            }
        }
        FieldKind::Bool { .. } => {
            if let Value::Bool(on) = value {
                ui.checkbox(on, tr(field.label));
            }
        }
        FieldKind::Choice { options, .. } => {
            let current = value.as_str().unwrap_or_default().to_owned();
            let name = options
                .iter()
                .find(|(id, _)| *id == current)
                .map_or("", |(_, text)| tr(*text));
            let combo = ComboBox::from_id_salt(field.key)
                .width(WIDTH)
                .selected_text(name)
                .show_ui(ui, |ui| {
                    for (id, text) in *options {
                        if ui.selectable_label(current == *id, tr(*text)).clicked() {
                            *value = (*id).into();
                        }
                    }
                });
            combo.response.labelled_by(label);
        }
        FieldKind::Secret => {}
    }
}
