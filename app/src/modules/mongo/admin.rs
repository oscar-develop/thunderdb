//! A collection's Schema, Indexes and Validation tabs. They run in their own slot of the
//! session (`ADMIN_TAB`), so as not to cancel the tab's search.

use std::time::Instant;

use eframe::egui::{
    Align, Align2, ComboBox, CornerRadius, Grid, Id, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, Spinner, Stroke, StrokeKind, Ui, pos2, vec2,
};
use thunderdb_core::UiError;
use thunderdb_mongo::admin::{
    self, AdminOp, AdminReply, DEFAULT_SAMPLE, IndexInfo, Schema, Validation,
};
use thunderdb_mongo::bson::Document;
use thunderdb_mongo::complete::Target;
use thunderdb_mongo::docs;
use thunderdb_mongo::session::{self, MongoCmd};

use super::Link;
use super::docview::kind_color;
use super::query_bar::{self, Assist};
use crate::i18n::{self, number, tr};
use crate::theme::{self, dialog, palette};
use crate::widgets::confirm::Confirm;
use crate::widgets::editor::{CodeEditor, highlight_json};
use crate::widgets::icons;

/// Added to the tab number for these commands' slot.
pub const ADMIN_TAB: u64 = 1 << 62;
const ROW: f32 = 68.0;
const INDENT: f32 = 18.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Schema,
    Indexes,
    Validation,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
    Load(Section),
    Write(Section),
}

/// Dialog to create an index.
#[derive(Default)]
struct NewIndex {
    keys: String,
    name: String,
    unique: bool,
    sparse: bool,
    hidden: bool,
    ttl: String,
    partial: String,
    error: Option<UiError>,
    /// The cursor has already been put in Keys.
    focused: bool,
}

impl NewIndex {
    fn op(&self) -> Result<AdminOp, UiError> {
        let keys = docs::parse(&self.keys).map_err(|mut e| {
            e.detail = format!("{}: {}", tr(i18n::MG_INDEX_KEYS), e.detail);
            e
        })?;
        if keys.is_empty() {
            return Err(UiError::new(i18n::MG_INDEX_NO_KEYS, ""));
        }
        let mut options = Document::new();
        if !self.name.trim().is_empty() {
            options.insert("name", self.name.trim());
        }
        for (flag, key) in [
            (self.unique, "unique"),
            (self.sparse, "sparse"),
            (self.hidden, "hidden"),
        ] {
            if flag {
                options.insert(key, true);
            }
        }
        if !self.ttl.trim().is_empty() {
            let seconds: i64 = self
                .ttl
                .trim()
                .parse()
                .map_err(|_| UiError::new(i18n::MG_NOT_A_NUMBER, "TTL"))?;
            options.insert("expireAfterSeconds", seconds);
        }
        if !self.partial.trim().is_empty() {
            let filter = docs::parse(&self.partial)?;
            options.insert("partialFilterExpression", filter);
        }
        Ok(AdminOp::CreateIndex { keys, options })
    }
}

pub struct AdminPanel {
    tab: u64,
    database: String,
    collection: String,
    view: bool,
    read_only: bool,
    next_run: u64,
    running: Option<(u64, Pending, Instant)>,
    /// Section to read again (after a change).
    reload: Option<Section>,
    error: Option<UiError>,
    notice: Option<String>,
    sample: String,
    schema: Option<Schema>,
    indexes: Option<Vec<IndexInfo>>,
    creating: Option<NewIndex>,
    dropping: Option<(Confirm, String)>,
    validation: Option<Validation>,
    editor: CodeEditor,
    level: String,
    action: String,
    assist: Assist,
}

impl AdminPanel {
    pub fn new(
        tab: u64,
        database: String,
        collection: String,
        view: bool,
        read_only: bool,
    ) -> Self {
        Self {
            tab: tab | ADMIN_TAB,
            database,
            collection,
            view,
            read_only,
            next_run: 0,
            running: None,
            reload: None,
            error: None,
            notice: None,
            sample: DEFAULT_SAMPLE.to_string(),
            schema: None,
            indexes: None,
            creating: None,
            dropping: None,
            validation: None,
            editor: CodeEditor::new(String::new(), highlight_json),
            level: "strict".into(),
            action: "error".into(),
            assist: Assist::default(),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    fn send(&mut self, link: &Link, pending: Pending, op: AdminOp) {
        let run = self.next_run;
        self.next_run += 1;
        self.error = None;
        self.running = Some((run, pending, Instant::now()));
        link.send(MongoCmd::Admin {
            tab: self.tab,
            run,
            database: self.database.clone(),
            collection: self.collection.clone(),
            op,
        });
    }

    fn load(&mut self, link: &Link, section: Section) {
        self.notice = None;
        let op = match section {
            Section::Schema => {
                let sample = self
                    .sample
                    .trim()
                    .parse()
                    .unwrap_or(DEFAULT_SAMPLE)
                    .clamp(1, 100_000);
                self.sample = sample.to_string();
                AdminOp::Schema { sample }
            }
            Section::Indexes => AdminOp::Indexes,
            Section::Validation => AdminOp::Validation,
        };
        self.send(link, Pending::Load(section), op);
    }

    pub fn reply(&mut self, run: u64, result: Result<AdminReply, UiError>) {
        let Some((current, pending, _)) = self.running else {
            return;
        };
        if current != run {
            return;
        }
        self.running = None;
        let reply = match result {
            Ok(reply) => reply,
            Err(e) => {
                if let Some(new) = &mut self.creating {
                    new.error = Some(e);
                } else {
                    self.error = Some(e);
                }
                return;
            }
        };
        match (pending, reply) {
            (_, AdminReply::Schema(schema)) => self.schema = Some(schema),
            (_, AdminReply::Indexes(list)) => self.indexes = Some(list),
            (_, AdminReply::Validation(v)) => {
                self.editor.text.clone_from(&v.validator);
                self.level.clone_from(&v.level);
                self.action.clone_from(&v.action);
                self.validation = Some(v);
            }
            (Pending::Write(section), AdminReply::Done) => {
                self.creating = None;
                self.notice = Some(
                    tr(match section {
                        Section::Validation => i18n::MG_VALIDATION_SAVED,
                        _ => i18n::MG_INDEXES_CHANGED,
                    })
                    .to_owned(),
                );
                self.reload = Some(section);
            }
            (Pending::Load(_), AdminReply::Done) => {}
        }
    }

    pub fn stopped(&mut self, run: u64, error: UiError) {
        if self.running.is_some_and(|(r, ..)| r == run) {
            self.running = None;
            self.error = Some(error);
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, link: &Link, section: Section, fields: &[String]) {
        if let Some(reload) = self.reload.take() {
            let notice = self.notice.take();
            self.load(link, reload);
            self.notice = notice;
        }
        let loaded = match section {
            Section::Schema => self.schema.is_some(),
            Section::Indexes => self.indexes.is_some(),
            Section::Validation => self.validation.is_some(),
        };
        if !loaded && self.running.is_none() && self.error.is_none() {
            self.load(link, section);
        }
        let p = palette(ui);
        eframe::egui::Frame::new()
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                match section {
                    Section::Schema => self.schema_bar(ui, link),
                    Section::Indexes => self.indexes_bar(ui, link),
                    Section::Validation => self.validation_bar(ui, link),
                }
                if let Some(e) = &self.error {
                    ui.add_space(4.0);
                    ui.colored_label(p.error, tr(e.title));
                    if !e.detail.is_empty() {
                        ui.label(RichText::new(&e.detail).font(theme::mono()).small());
                    }
                }
                if let Some(notice) = &self.notice {
                    ui.add_space(4.0);
                    ui.colored_label(p.ok, notice);
                }
            });
        ui.separator();
        match section {
            Section::Schema => self.schema_list(ui),
            Section::Indexes => self.index_list(ui),
            Section::Validation => self.validation_editor(ui, fields),
        }
        self.dialogs(ui, link, fields);
    }

    fn busy(&self, ui: &mut Ui) {
        if let Some((_, _, started)) = self.running {
            ui.add(Spinner::new().size(14.0));
            ui.weak(super::elapsed(started.elapsed()));
            ui.ctx().request_repaint();
        }
    }

    // --- Schema ---

    fn schema_bar(&mut self, ui: &mut Ui, link: &Link) {
        let idle = self.running.is_none();
        ui.horizontal(|ui| {
            ui.label(tr(i18n::MG_SAMPLE));
            let response = ui.add(
                eframe::egui::TextEdit::singleline(&mut self.sample)
                    .desired_width(70.0)
                    .font(theme::mono()),
            );
            ui.label(tr(i18n::MG_DOCUMENTS));
            query_bar::info(ui, tr(i18n::MG_SAMPLE_HELP));
            let enter =
                response.lost_focus() && ui.input(|i| i.key_pressed(eframe::egui::Key::Enter));
            if ui
                .add_enabled(idle, theme::primary_button(ui, tr(i18n::MG_ANALYZE)))
                .clicked()
                || enter && idle
            {
                self.load(link, Section::Schema);
            }
            self.busy(ui);
            if let Some(schema) = &self.schema {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut text = format!(
                        "{} · {}",
                        tr(i18n::MG_SCHEMA_SAMPLED)
                            .replace("{n}", &number(schema.sampled as usize)),
                        tr(i18n::MG_SCHEMA_FIELDS).replace("{n}", &number(schema.fields.len())),
                    );
                    if schema.truncated {
                        text.push_str(" · ");
                        text.push_str(tr(i18n::MG_SCHEMA_TRUNCATED));
                    }
                    ui.weak(text);
                });
            }
        });
    }

    fn schema_list(&mut self, ui: &mut Ui) {
        let Some(schema) = &self.schema else {
            return;
        };
        if schema.fields.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                ui.weak(tr(i18n::MG_SCHEMA_EMPTY));
            });
            return;
        }
        let p = palette(ui);
        ScrollArea::vertical()
            .id_salt(("mg-schema", self.tab))
            .auto_shrink(false)
            .show_rows(ui, ROW, schema.fields.len(), |ui, rows| {
                for field in &schema.fields[rows] {
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                    let painter = ui.painter_at(rect.with_max_x(rect.right() - 14.0));
                    if response.hovered() {
                        painter.rect_filled(rect.shrink2(vec2(4.0, 1.0)), theme::RADIUS, p.hover);
                    }
                    let x = rect.left() + 14.0 + field.depth as f32 * INDENT;
                    let top = rect.top() + 8.0;
                    // Name and, if it's nested, the whole path.
                    let name = painter.text(
                        pos2(x, top),
                        Align2::LEFT_TOP,
                        &field.name,
                        theme::mono(),
                        p.key,
                    );
                    if field.depth > 0 {
                        painter.text(
                            pos2(name.right() + 10.0, top + 2.0),
                            Align2::LEFT_TOP,
                            &field.path,
                            theme::small(),
                            p.muted,
                        );
                    }
                    let presence = field.presence();
                    let presence_text = format!(
                        "{presence:.0} % · {}/{}",
                        number(field.count as usize),
                        number(field.parent_count as usize)
                    );
                    painter.text(
                        pos2(rect.right() - 14.0, top),
                        Align2::RIGHT_TOP,
                        presence_text,
                        theme::small(),
                        if presence >= 99.95 { p.ok } else { p.muted },
                    );
                    // Bar of types, as in Compass.
                    let bar_width = (rect.width() * 0.35).clamp(140.0, 320.0);
                    let bar = Rect::from_min_size(pos2(x, top + 22.0), vec2(bar_width, 8.0));
                    painter.rect_filled(bar, CornerRadius::same(4), p.raised);
                    let total: u64 = field.types.iter().map(|t| t.2).sum();
                    let mut left = bar.left();
                    let mut legend = x + bar_width + 12.0;
                    for (kind, name, count) in &field.types {
                        let share = *count as f32 / total.max(1) as f32;
                        let segment = Rect::from_min_max(
                            pos2(left, bar.top()),
                            pos2(left + bar_width * share, bar.bottom()),
                        );
                        left = segment.right();
                        let color = kind_color(*kind, p);
                        painter.rect_filled(
                            segment.shrink2(vec2(0.5, 0.0)),
                            CornerRadius::same(4),
                            color,
                        );
                        let text = format!("{name} {:.0} %", share * 100.0);
                        let label = painter.text(
                            pos2(legend, bar.center().y),
                            Align2::LEFT_CENTER,
                            text,
                            theme::small(),
                            color,
                        );
                        legend = label.right() + 12.0;
                    }
                    // Examples, range and length of the arrays.
                    let mut details = Vec::new();
                    if let Some((lo, hi)) = &field.range {
                        details.push(format!("{lo} … {hi}"));
                    }
                    if let Some((lo, hi)) = field.array_len {
                        details.push(
                            tr(i18n::MG_SCHEMA_ARRAY)
                                .replace("{a}", &lo.to_string())
                                .replace("{b}", &hi.to_string()),
                        );
                    }
                    if !field.samples.is_empty() {
                        details.push(field.samples.join(", "));
                    }
                    let detail = truncate(&details.join("   ·   "), 180);
                    painter.text(
                        pos2(x, top + 38.0),
                        Align2::LEFT_TOP,
                        detail,
                        theme::small(),
                        p.muted,
                    );
                    painter.line_segment(
                        [
                            pos2(rect.left() + 8.0, rect.bottom() - 0.5),
                            pos2(rect.right() - 8.0, rect.bottom() - 0.5),
                        ],
                        Stroke::new(1.0, p.line),
                    );
                    if let Some(name) = field.types.first().map(|t| t.1) {
                        response.on_hover_text(format!("{} · {name}", field.path));
                    }
                }
            });
    }

    // --- Indexes ---

    fn indexes_bar(&mut self, ui: &mut Ui, link: &Link) {
        let idle = self.running.is_none();
        let can_write = !self.read_only && !self.view;
        ui.horizontal(|ui| {
            let create = ui
                .add_enabled(
                    idle && can_write,
                    theme::primary_button(ui, tr(i18n::MG_CREATE_INDEX)),
                )
                .on_disabled_hover_text(tr(if self.view {
                    i18n::MG_VIEW_NO_INDEXES
                } else {
                    i18n::MG_READ_ONLY_HINT
                }));
            if create.clicked() {
                self.creating = Some(NewIndex::default());
            }
            if ui
                .add_enabled(idle, eframe::egui::Button::new(tr(i18n::REFRESH)))
                .clicked()
            {
                self.load(link, Section::Indexes);
            }
            self.busy(ui);
            if let Some(list) = &self.indexes {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.weak(tr(i18n::MG_INDEX_COUNT).replace("{n}", &list.len().to_string()));
                });
            }
        });
    }

    fn index_list(&mut self, ui: &mut Ui) {
        let Some(list) = &self.indexes else {
            return;
        };
        if self.view {
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                ui.weak(tr(i18n::MG_VIEW_NO_INDEXES));
            });
            return;
        }
        let p = palette(ui);
        let can_write = !self.read_only && self.running.is_none();
        let mut drop = None;
        ScrollArea::both()
            .id_salt(("mg-indexes", self.tab))
            .auto_shrink(false)
            .show(ui, |ui| {
                eframe::egui::Frame::new()
                    .inner_margin(Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        Grid::new(("mg-index-grid", self.tab))
                            .striped(true)
                            .num_columns(6)
                            .spacing(vec2(22.0, 10.0))
                            .min_row_height(26.0)
                            .show(ui, |ui| {
                                for header in [
                                    i18n::NAME,
                                    i18n::MG_INDEX_KEYS,
                                    i18n::MG_INDEX_SIZE,
                                    i18n::MG_INDEX_USAGE,
                                    i18n::MG_INDEX_PROPERTIES,
                                ] {
                                    ui.label(RichText::new(tr(header)).small().color(p.muted));
                                }
                                ui.label("");
                                ui.end_row();
                                for index in list {
                                    ui.label(
                                        RichText::new(&index.name).font(theme::mono()).strong(),
                                    )
                                    .on_hover_ui(|ui| {
                                        ui.label(RichText::new(&index.spec).font(theme::mono()));
                                    });
                                    ui.label(
                                        RichText::new(&index.keys).font(theme::mono()).color(p.key),
                                    );
                                    ui.label(
                                        index.size.map(session::size).unwrap_or_else(|| "—".into()),
                                    );
                                    ui.label(match index.ops {
                                        Some(ops) => tr(i18n::MG_INDEX_OPS).replace(
                                            "{n}",
                                            &number(usize::try_from(ops).unwrap_or(0)),
                                        ),
                                        None => "—".into(),
                                    })
                                    .on_hover_text(tr(i18n::MG_INDEX_USAGE_HELP));
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        let mut chip = |text: String, help: String| {
                                            chip(ui, &text, p).on_hover_text(help);
                                        };
                                        if index.name == "_id_" {
                                            chip("_id".into(), tr(i18n::MG_INDEX_ID_HELP).into());
                                        }
                                        if index.unique {
                                            chip(
                                                "UNIQUE".into(),
                                                tr(i18n::MG_INDEX_UNIQUE_HELP).into(),
                                            );
                                        }
                                        if index.sparse {
                                            chip(
                                                "SPARSE".into(),
                                                tr(i18n::MG_INDEX_SPARSE_HELP).into(),
                                            );
                                        }
                                        if index.hidden {
                                            chip(
                                                "HIDDEN".into(),
                                                tr(i18n::MG_INDEX_HIDDEN_HELP).into(),
                                            );
                                        }
                                        if let Some(ttl) = index.ttl {
                                            chip(
                                                format!("TTL {ttl} s"),
                                                tr(i18n::MG_INDEX_TTL_HELP).into(),
                                            );
                                        }
                                        if let Some(filter) = &index.partial {
                                            chip("PARTIAL".into(), filter.clone());
                                        }
                                        if let Some(special) = &index.special {
                                            chip(special.to_uppercase(), index.keys.clone());
                                        }
                                    });
                                    if index.name == "_id_" {
                                        ui.label("");
                                    } else {
                                        let response = ui.add_enabled_ui(can_write, |ui| {
                                            icons::icon_button(
                                                ui,
                                                &icons::TRASH,
                                                tr(i18n::MG_DROP_INDEX),
                                            )
                                        });
                                        if response.inner.clicked() {
                                            drop = Some(index.name.clone());
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                    });
            });
        if let Some(name) = drop {
            let confirm = Confirm::new(
                tr(i18n::MG_DROP_INDEX),
                tr(i18n::MG_DROP_INDEX_BODY).replace("{name}", &name),
                tr(i18n::MG_DROP_INDEX),
            )
            .code(format!("db.{}.dropIndex(\"{name}\")", self.collection));
            self.dropping = Some((confirm, name));
        }
    }

    // --- Validation ---

    fn validation_bar(&mut self, ui: &mut Ui, link: &Link) {
        let idle = self.running.is_none();
        let can_write = !self.read_only && !self.view;
        let changed = self.validation.as_ref().is_some_and(|v| {
            v.validator.trim() != self.editor.text.trim()
                || v.level != self.level
                || v.action != self.action
        });
        ui.horizontal(|ui| {
            ui.label(tr(i18n::MG_VALIDATION_ACTION));
            ui.add_enabled_ui(can_write, |ui| {
                ComboBox::from_id_salt(("mg-val-action", self.tab))
                    .selected_text(&self.action)
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        for value in ["error", "warn"] {
                            ui.selectable_value(&mut self.action, value.to_owned(), value);
                        }
                    });
            });
            query_bar::info(ui, tr(i18n::MG_VALIDATION_ACTION_HELP));
            ui.add_space(10.0);
            ui.label(tr(i18n::MG_VALIDATION_LEVEL));
            ui.add_enabled_ui(can_write, |ui| {
                ComboBox::from_id_salt(("mg-val-level", self.tab))
                    .selected_text(&self.level)
                    .width(100.0)
                    .show_ui(ui, |ui| {
                        for value in ["strict", "moderate", "off"] {
                            ui.selectable_value(&mut self.level, value.to_owned(), value);
                        }
                    });
            });
            query_bar::info(ui, tr(i18n::MG_VALIDATION_LEVEL_HELP));
            self.busy(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let save = ui
                    .add_enabled(
                        idle && can_write && changed,
                        theme::primary_button(ui, tr(i18n::SAVE)),
                    )
                    .on_disabled_hover_text(tr(if self.view {
                        i18n::MG_VIEW_NO_VALIDATION
                    } else if self.read_only {
                        i18n::MG_READ_ONLY_HINT
                    } else {
                        i18n::MG_NO_CHANGES
                    }));
                if save.clicked() {
                    match docs::parse(&self.editor.text) {
                        Ok(validator) => {
                            let op = AdminOp::SetValidation {
                                validator,
                                level: self.level.clone(),
                                action: self.action.clone(),
                            };
                            self.send(link, Pending::Write(Section::Validation), op);
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                if ui
                    .add_enabled(changed, eframe::egui::Button::new(tr(i18n::MG_DISCARD)))
                    .clicked()
                    && let Some(v) = &self.validation
                {
                    self.editor.text.clone_from(&v.validator);
                    self.level.clone_from(&v.level);
                    self.action.clone_from(&v.action);
                    self.error = None;
                }
            });
        });
    }

    fn validation_editor(&mut self, ui: &mut Ui, fields: &[String]) {
        if self.view {
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                ui.weak(tr(i18n::MG_VIEW_NO_VALIDATION));
            });
            return;
        }
        if self.validation.is_none() {
            return;
        }
        let p = palette(ui);
        eframe::egui::Frame::new()
            .inner_margin(Margin::symmetric(12, 6))
            .show(ui, |ui| {
                let can_write = !self.read_only;
                ui.horizontal(|ui| {
                    if self.editor.text.trim().is_empty() {
                        ui.colored_label(p.muted, tr(i18n::MG_NO_VALIDATION));
                    } else {
                        ui.weak(tr(i18n::MG_VALIDATION_EDIT));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let generate = ui
                            .add_enabled(
                                can_write && self.schema.is_some(),
                                eframe::egui::Button::new(tr(i18n::MG_FROM_SCHEMA)),
                            )
                            .on_hover_text(tr(i18n::MG_FROM_SCHEMA_HELP))
                            .on_disabled_hover_text(tr(i18n::MG_FROM_SCHEMA_NEEDS));
                        if generate.clicked()
                            && let Some(schema) = &self.schema
                        {
                            self.editor.text = docs::pretty(&admin::json_schema(schema));
                        }
                    });
                });
                ui.add_space(4.0);
                let id = Id::unique(("mg-validator", self.tab));
                ScrollArea::vertical()
                    .id_salt(("mg-validator-scroll", self.tab))
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let out =
                            self.assist
                                .editor(ui, id, Target::Filter, &mut self.editor, fields);
                        out.response.widget_info(|| {
                            eframe::egui::WidgetInfo::labeled(
                                eframe::egui::Role::MultilineTextInput,
                                true,
                                tr(i18n::MG_VALIDATION),
                            )
                        });
                    });
            });
    }

    // --- Dialogs ---

    fn dialogs(&mut self, ui: &Ui, link: &Link, fields: &[String]) {
        if let Some((confirm, name)) = &mut self.dropping {
            match confirm.show(ui.ctx()) {
                Some(true) => {
                    let name = name.clone();
                    self.dropping = None;
                    self.send(
                        link,
                        Pending::Write(Section::Indexes),
                        AdminOp::DropIndex(name),
                    );
                }
                Some(false) => self.dropping = None,
                None => {}
            }
        }
        let busy = self.running.is_some();
        let Some(new) = &mut self.creating else {
            return;
        };
        let p = palette(ui);
        let mut answer = None;
        let assist = &mut self.assist;
        let modal = dialog(ui.ctx(), "mg-new-index").show(ui.ctx(), |ui| {
            ui.set_width(520.0);
            ui.heading(tr(i18n::MG_CREATE_INDEX));
            ui.add_space(6.0);
            let line = |ui: &mut Ui,
                        assist: &mut Assist,
                        label,
                        help,
                        text: &mut String,
                        hint,
                        target,
                        id: &str| {
                ui.horizontal(|ui| {
                    ui.label(tr(label));
                    query_bar::info(ui, tr(help));
                });
                assist.line(
                    ui,
                    Id::unique((id, 0)),
                    target,
                    text,
                    fields,
                    hint,
                    480.0,
                    tr(label),
                )
            };
            let (keys, mut enter) = line(
                ui,
                assist,
                i18n::MG_INDEX_KEYS,
                i18n::MG_INDEX_KEYS_HELP,
                &mut new.keys,
                "{ \"email\": 1 }",
                Target::Sort,
                "mg-new-index-keys",
            );
            if !new.focused {
                keys.request_focus();
                new.focused = true;
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.checkbox(&mut new.unique, "unique");
                query_bar::info(ui, tr(i18n::MG_INDEX_UNIQUE_HELP));
                ui.add_space(8.0);
                ui.checkbox(&mut new.sparse, "sparse");
                query_bar::info(ui, tr(i18n::MG_INDEX_SPARSE_HELP));
                ui.add_space(8.0);
                ui.checkbox(&mut new.hidden, "hidden");
                query_bar::info(ui, tr(i18n::MG_INDEX_HIDDEN_HELP));
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(tr(i18n::NAME));
                    ui.add(
                        eframe::egui::TextEdit::singleline(&mut new.name)
                            .hint_text(tr(i18n::MG_INDEX_NAME_HINT))
                            .desired_width(300.0),
                    );
                });
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label("TTL (s)");
                        query_bar::info(ui, tr(i18n::MG_INDEX_TTL_HELP));
                    });
                    ui.add(
                        eframe::egui::TextEdit::singleline(&mut new.ttl)
                            .font(theme::mono())
                            .desired_width(150.0),
                    );
                });
            });
            ui.add_space(4.0);
            enter |= line(
                ui,
                assist,
                i18n::MG_INDEX_PARTIAL,
                i18n::MG_INDEX_PARTIAL_HELP,
                &mut new.partial,
                "{ \"activo\": true }",
                Target::Filter,
                "mg-new-index-partial",
            )
            .1;
            if let Some(e) = &new.error {
                ui.add_space(4.0);
                ui.colored_label(p.error, tr(e.title));
                if !e.detail.is_empty() {
                    ui.label(RichText::new(&e.detail).small());
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!busy, theme::primary_button(ui, tr(i18n::MG_CREATE)))
                    .clicked()
                    || enter && !busy
                {
                    answer = Some(true);
                }
                if ui.button(tr(i18n::CANCEL)).clicked() {
                    answer = Some(false);
                }
                if busy {
                    ui.add(Spinner::new().size(14.0));
                }
            });
        });
        if answer.is_none() && modal.should_close() && !assist.is_open() {
            answer = Some(false);
        }
        match answer {
            Some(true) => match new.op() {
                Ok(op) => {
                    new.error = None;
                    self.send(link, Pending::Write(Section::Indexes), op);
                }
                Err(e) => new.error = Some(e),
            },
            Some(false) => self.creating = None,
            None => {}
        }
    }
}

/// Small bordered label, for an index's properties.
fn chip(ui: &mut Ui, text: &str, p: &theme::Palette) -> eframe::egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), theme::small(), p.accent_ink);
    let size = galley.size() + vec2(12.0, 6.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(5),
        p.accent.gamma_multiply(0.12),
        Stroke::new(0.75, p.accent_ink.gamma_multiply(0.6)),
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, p.accent_ink);
    response
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}
