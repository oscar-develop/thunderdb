//! A collection's tab: find with filter, projection and sort, or aggregation; pages of
//! documents in a table, document viewer and editing (insert, replace and delete).

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    Align, Button, Frame, Id, Key, Label, Layout, Margin, Modifiers, Panel, RichText, Role,
    ScrollArea, Spinner, Ui, WidgetInfo,
};
use thunderdb_core::UiError;
use thunderdb_core::value::ValueDoc;
use thunderdb_mongo::bson::{Bson, Document, doc};
use thunderdb_mongo::docs::{self, Page};
use thunderdb_mongo::filter::{self, Filter};
use thunderdb_mongo::session::{Find, MongoCmd, Source, Written};
use tokio::sync::oneshot;

use super::Link;
use super::admin::{AdminPanel, Section};
use super::docview::{CardAction, Cards, DocView};
use super::filter_bar::{self, Action, VisualFilter};
use super::query_bar::{self, Assist, Query};
use crate::chooser::{self, Answer, NoChooser};
use crate::i18n::{self, number, tr};
use crate::registry::AppCx;
use crate::theme::{self, dialog, palette};
use crate::widgets::confirm::Confirm;
use crate::widgets::controls;
use crate::widgets::editor::{CodeEditor, highlight_json};
use crate::widgets::icons;
use crate::widgets::saved::{self, Pick};
use crate::widgets::table::{
    Cell, CellKind, Column, MenuItem, Sort, TableEvent, TableSource, TableState,
};
use crate::widgets::value_view::ValueViewer;
use crate::widgets::wrap;
use thunderdb_core::layout::Layout as Prefs;
use thunderdb_mongo::complete::STAGES;
use thunderdb_mongo::complete::Target;

/// The buttons that turn the page.
const PAGER: eframe::egui::Vec2 = eframe::egui::vec2(28.0, theme::CONTROL);
const PAGE_SIZES: [usize; 5] = [20, 50, 100, 500, 1_000];

/// Entries of the menus of a cell and of a header.
mod menu {
    pub const FILTER: usize = 0;
    pub const EXCLUDE: usize = 1;
    pub const COPY: usize = 2;
    pub const SORT_ASC: usize = 10;
    pub const SORT_DESC: usize = 11;
    pub const SORT_NONE: usize = 12;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Find,
    Aggregate,
    Schema,
    Indexes,
    Validation,
}

impl Mode {
    /// The ones that show documents (with search, history and view).
    fn documents(self) -> bool {
        matches!(self, Mode::Find | Mode::Aggregate)
    }

    fn section(self) -> Option<Section> {
        match self {
            Mode::Schema => Some(Section::Schema),
            Mode::Indexes => Some(Section::Indexes),
            Mode::Validation => Some(Section::Validation),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Page,
    Count,
    Write,
    Export,
}

/// Document open in the panel on the right.
struct DocPanel {
    ticket: u64,
    row: usize,
    viewer: Option<ValueViewer>,
}

/// Dialog to insert (without an original) or edit a document.
struct Editing {
    original: Option<Arc<Document>>,
    editor: CodeEditor,
    error: Option<UiError>,
}

pub struct CollectionTab {
    pub id: u64,
    pub title: String,
    pub database: String,
    pub collection: String,
    view: bool,
    read_only: bool,
    mode: Mode,
    query: Query,
    /// The filter built with conditions, and whether it is the one showing.
    visual: VisualFilter,
    /// The search of the page showing, to count what matches it.
    applied: Option<Box<Find>>,
    /// The documents that match the filter are counted once the page arrives.
    want_count: bool,
    /// Something outside the bar (a cell's menu) asks to run the search.
    rerun: bool,
    /// The filter remembered in the profile has been taken back.
    restored: bool,
    options_open: bool,
    assist: Assist,
    /// The collection's fields seen in the last page, to suggest them.
    fields: Vec<String>,
    pipeline: CodeEditor,
    skip: u64,
    page_size: usize,
    page: Option<Page>,
    error: Option<UiError>,
    count: Option<u64>,
    running: Option<(u64, Work, Instant)>,
    exported: u64,
    next_run: u64,
    page_run: u64,
    started: bool,
    table: TableState,
    widths: Vec<Column>,
    widths_for: Option<u64>,
    panel: Option<DocPanel>,
    next_ticket: u64,
    editing: Option<Editing>,
    deleting: Option<(Confirm, Arc<Document>)>,
    notice: Option<(String, bool)>,
    choosing: Option<oneshot::Receiver<Answer>>,
    doc_view: DocView,
    /// The view chosen by hand, to remember it in the profile.
    view_changed: Option<DocView>,
    cards: Cards,
    admin: AdminPanel,
}

impl CollectionTab {
    pub fn new(
        id: u64,
        database: String,
        collection: String,
        view: bool,
        read_only: bool,
        page_size: usize,
    ) -> Self {
        Self {
            id,
            title: collection.clone(),
            admin: AdminPanel::new(id, database.clone(), collection.clone(), view, read_only),
            database,
            collection,
            view,
            read_only,
            mode: Mode::Find,
            query: Query::default(),
            visual: VisualFilter::default(),
            applied: None,
            want_count: false,
            rerun: false,
            restored: false,
            options_open: false,
            assist: Assist::default(),
            fields: Vec::new(),
            pipeline: CodeEditor::new(
                "[\n  { \"$match\": {} },\n  { \"$limit\": 100 }\n]".into(),
                highlight_json,
            ),
            skip: 0,
            page_size,
            page: None,
            error: None,
            count: None,
            running: None,
            exported: 0,
            next_run: 0,
            page_run: u64::MAX,
            started: false,
            table: TableState::default(),
            widths: Vec::new(),
            widths_for: None,
            panel: None,
            next_ticket: 1,
            editing: None,
            deleting: None,
            notice: None,
            choosing: None,
            doc_view: DocView::default(),
            view_changed: None,
            cards: Cards::default(),
        }
    }

    pub fn set_doc_view(&mut self, view: DocView) {
        self.doc_view = view;
    }

    pub fn take_view_change(&mut self) -> Option<DocView> {
        self.view_changed.take()
    }

    /// Another tab of the same collection with the same search, which reads again.
    pub fn duplicate(&self, id: u64) -> Self {
        let mut copy = Self::new(
            id,
            self.database.clone(),
            self.collection.clone(),
            self.view,
            self.read_only,
            self.page_size,
        );
        copy.mode = self.mode;
        copy.query = self.query.clone();
        copy.visual = self.visual.copy();
        copy.restored = true;
        copy.options_open = self.options_open;
        copy.fields.clone_from(&self.fields);
        copy.pipeline.text.clone_from(&self.pipeline.text);
        copy.skip = self.skip;
        copy.doc_view = self.doc_view;
        copy
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some() || self.admin.is_running()
    }

    pub fn admin(&mut self) -> &mut AdminPanel {
        &mut self.admin
    }

    fn editable(&self) -> bool {
        !self.view && !self.read_only
    }

    fn current(&self, run: u64) -> Option<Work> {
        self.running.filter(|r| r.0 == run).map(|r| r.1)
    }

    pub fn page_event(&mut self, run: u64, result: Result<Page, UiError>) {
        if self.current(run) != Some(Work::Page) {
            return;
        }
        self.running = None;
        match result {
            Ok(page) => {
                // The new fields are added: a filtered page doesn't make the others be forgotten.
                self.visual.learn(&page);
                self.want_count =
                    self.mode == Mode::Find && self.filtered() && self.count.is_none();
                for field in &page.fields {
                    if !self.fields.contains(field) && self.fields.len() < 2_000 {
                        self.fields.push(field.clone());
                    }
                }
                self.page = Some(page);
                self.page_run = run;
            }
            Err(e) => self.error = Some(e),
        }
    }

    pub fn counted(&mut self, run: u64, result: Result<u64, UiError>) {
        if self.current(run) != Some(Work::Count) {
            return;
        }
        self.running = None;
        match result {
            Ok(count) => self.count = Some(count),
            Err(e) => self.error = Some(e),
        }
    }

    /// `true` if the page has to be read again.
    pub fn written(&mut self, run: u64, result: Result<Written, UiError>) -> bool {
        if self.current(run) != Some(Work::Write) {
            return false;
        }
        self.running = None;
        match result {
            Ok(written) => {
                let text = match written {
                    Written::Inserted(id) => {
                        format!("{} · _id {}", tr(i18n::MG_INSERTED), docs::cell(&id))
                    }
                    Written::Replaced => tr(i18n::MG_REPLACED).to_owned(),
                    Written::Deleted => tr(i18n::MG_DELETED).to_owned(),
                };
                self.notice = Some((text, false));
                self.editing = None;
                self.panel = None;
                self.count = None;
                true
            }
            Err(e) => {
                // If the error belongs to the dialog, it stays open to be fixed.
                match &mut self.editing {
                    Some(editing) => editing.error = Some(e),
                    None => self.error = Some(e),
                }
                false
            }
        }
    }

    pub fn exporting(&mut self, run: u64, docs: u64) {
        if self.current(run) == Some(Work::Export) {
            self.exported = docs;
        }
    }

    pub fn exported(&mut self, run: u64, path: &std::path::Path, result: Result<u64, UiError>) {
        if self.current(run) != Some(Work::Export) {
            return;
        }
        self.running = None;
        self.notice = Some(match result {
            Ok(n) => (
                format!(
                    "{} {} · {}",
                    tr(i18n::EXPORTED),
                    i18n::count(n as usize, i18n::MG_DOC_ONE, i18n::MG_DOCS),
                    path.display()
                ),
                false,
            ),
            Err(e) => (format!("{}. {}", tr(e.title), e.detail), true),
        });
    }

    pub fn stopped(&mut self, run: u64, error: UiError) {
        if self.current(run).is_some() {
            self.running = None;
            self.error = Some(error);
        }
    }

    pub fn inspected(&mut self, ticket: u64, document: Arc<ValueDoc>) {
        if let Some(panel) = &mut self.panel
            && panel.ticket == ticket
        {
            let mut viewer = ValueViewer::default();
            viewer.set(document);
            panel.viewer = Some(viewer);
        }
    }

    fn send(&mut self, link: &Link, work: Work, cmd: impl FnOnce(u64, u64) -> MongoCmd) {
        let run = self.next_run;
        self.next_run += 1;
        self.error = None;
        self.running = Some((run, work, Instant::now()));
        link.send(cmd(self.id, run));
    }

    /// What was typed, already converted. The errors say which field they're in.
    fn find(&self, skip: u64, limit: usize) -> Result<Find, UiError> {
        let field = |name: &str, text: &str| {
            docs::parse(text).map_err(|mut e| {
                e.detail = format!("{name}: {}", e.detail);
                e
            })
        };
        Ok(Find {
            database: self.database.clone(),
            collection: self.collection.clone(),
            filter: field(tr(i18n::MG_FILTER), &self.query.filter)?,
            projection: field(tr(i18n::MG_PROJECTION), &self.query.project)?,
            sort: field(tr(i18n::MG_SORT), &self.query.sort)?,
            skip,
            limit,
            options: self.query.options()?,
        })
    }

    fn source(&self, skip: u64, limit: usize) -> Result<Source, UiError> {
        Ok(match self.mode {
            Mode::Find => Source::Find(Box::new(self.find(skip, limit)?)),
            _ => Source::Aggregate {
                database: self.database.clone(),
                collection: self.collection.clone(),
                pipeline: docs::parse_pipeline(&self.pipeline.text)?,
                skip,
                limit,
            },
        })
    }

    fn load(&mut self, link: &Link) {
        self.started = true;
        self.notice = None;
        self.panel = None;
        match self.source(self.skip, self.page_size) {
            Ok(source) => {
                self.applied = match &source {
                    Source::Find(find) => Some(find.clone()),
                    Source::Aggregate { .. } => None,
                };
                self.send(link, Work::Page, |tab, run| MongoCmd::Page {
                    tab,
                    run,
                    source,
                });
            }
            Err(e) => self.error = Some(e),
        }
    }

    pub fn reload(&mut self, link: &Link) {
        self.load(link);
    }

    /// Nothing is running, or only a count that a new page can interrupt.
    fn interruptible(&self) -> bool {
        matches!(self.running, None | Some((_, Work::Count, _)))
    }

    /// The page showing comes from a search with a filter.
    fn filtered(&self) -> bool {
        self.applied.as_ref().is_some_and(|f| !f.filter.is_empty())
    }

    /// Where the collection's last filter is remembered in the profile.
    fn filter_key(&self) -> String {
        format!("mongo.{}.{}", self.database, self.collection)
    }

    /// Counts the documents that match the filter of the page showing.
    fn count_matching(&mut self, link: &Link) {
        let Some(mut find) = self.applied.clone() else {
            return;
        };
        find.skip = 0;
        find.limit = 0;
        self.send(link, Work::Count, |tab, run| MongoCmd::Count {
            tab,
            run,
            find,
        });
    }

    /// Back to the conditions from the written filter. `true` if the search has to run again
    /// because the filter changes.
    fn back_to_visual(&mut self) -> bool {
        self.visual.on = true;
        self.query.filter = self.visual.text();
        let filter = docs::parse(&self.query.filter).unwrap_or_default();
        self.applied.as_ref().map(|f| &f.filter) != Some(&filter)
    }

    /// How many documents there are, or match the filter, once counted.
    fn count_label(&self, ui: &mut Ui) {
        match self.count {
            Some(count) if self.filtered() => {
                ui.label(i18n::count(
                    count as usize,
                    i18n::MG_MATCHING_ONE,
                    i18n::MG_MATCHING,
                ));
            }
            Some(count) => {
                ui.label(i18n::count(count as usize, i18n::MG_DOC_ONE, i18n::MG_DOCS));
            }
            None => {
                ui.weak(tr(i18n::COUNTING));
            }
        }
    }

    /// What the filter bar asked for, and the question of going back to the conditions. `true` if
    /// the search has to run.
    fn filter_action(&mut self, ui: &Ui, action: Option<Action>) -> bool {
        let mut run = false;
        match action {
            Some(Action::Run) => run = true,
            Some(Action::ToQuery) => self.visual.write_query(&mut self.query.filter),
            Some(Action::ToVisual) if self.visual.untouched(&self.query.filter) => {
                run = self.back_to_visual();
            }
            Some(Action::ToVisual) => {
                self.visual.leave = Some(Confirm::new(
                    tr(i18n::LEAVE_SQL_TITLE),
                    tr(i18n::MG_LEAVE_QUERY_BODY),
                    tr(i18n::LEAVE_SQL),
                ));
            }
            None => {}
        }
        if let Some(confirm) = &mut self.visual.leave {
            match confirm.show(ui.ctx()) {
                Some(true) => {
                    self.visual.leave = None;
                    run = self.back_to_visual();
                }
                Some(false) => self.visual.leave = None,
                None => {}
            }
        }
        run
    }

    /// The field a new condition starts on: the column selected in the table, which is likely
    /// the one of interest.
    fn first_field(&self) -> Option<String> {
        let page = self.page.as_ref();
        page.and_then(|p| p.columns.get(self.table.column))
            .or_else(|| self.fields.first())
            .cloned()
    }

    /// `layout` is the profile's preferences (history and pinned); `changed` is set to
    /// `true` if they have to be saved.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        link: &Link,
        cx: &AppCx,
        layout: &mut Prefs,
        changed: &mut bool,
    ) {
        let margin = Margin::symmetric(10, 6);
        let mut run = false;
        if !std::mem::replace(&mut self.restored, true)
            && let Some(saved) = layout.filters.get(&self.filter_key())
        {
            self.visual.restore(saved, &mut self.query.filter);
        }
        Panel::top("mg-collection-tools")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| run = self.tools(ui, link, layout, changed));
        if let Some(section) = self.mode.section() {
            self.admin.ui(ui, link, section, &self.fields);
            return;
        }
        if !self.started {
            self.load(link);
        }
        if run && self.interruptible() {
            self.skip = 0;
            self.count = None;
            self.want_count = false;
            self.load(link);
        }
        if self.want_count && self.running.is_none() {
            self.want_count = false;
            if self.mode == Mode::Find && self.filtered() && self.count.is_none() {
                self.count_matching(link);
            }
        }
        Panel::bottom("mg-collection-status")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| self.status(ui, link, cx));
        if let Some(error) = &self.error {
            let error = error.clone();
            let p = palette(ui);
            Panel::bottom("mg-collection-error")
                .frame(Frame::new().inner_margin(Margin::same(10)))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(tr(error.title))
                            .font(crate::theme::semibold(13.5))
                            .color(p.error),
                    );
                    ui.label(RichText::new(&error.detail).font(theme::mono()));
                });
        }
        self.panel_ui(ui, link);
        self.grid(ui, link);
        self.dialogs(ui, link);
        self.poll_export(link);
    }

    /// Top bar. `true` if a run is requested.
    fn tools(&mut self, ui: &mut Ui, link: &Link, layout: &mut Prefs, changed: &mut bool) -> bool {
        let mut run = std::mem::take(&mut self.rerun);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{}.", self.database)).weak());
            ui.add_space(-ui.spacing().item_spacing.x);
            ui.label(RichText::new(&self.collection).font(crate::theme::semibold(13.5)));
            if self.view {
                ui.weak(tr(i18n::MG_VIEW_READONLY));
            }
            ui.separator();
            ui.spacing_mut().item_spacing.x = 4.0;
            let modes = [
                (Mode::Find, tr(i18n::MG_FIND)),
                (Mode::Aggregate, tr(i18n::MG_AGGREGATE)),
                (Mode::Schema, tr(i18n::MG_SCHEMA)),
                (Mode::Indexes, tr(i18n::MG_INDEXES)),
                (Mode::Validation, tr(i18n::MG_VALIDATION)),
            ];
            let help = tr(i18n::MG_SECTION_HELP);
            controls::segmented_with(ui, "mg-mode", &mut self.mode, &modes, help);
            ui.spacing_mut().item_spacing.x = 8.0;
            if !self.mode.documents() {
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let views = DocView::ALL.map(|view| (view, view.label()));
                let help = tr(i18n::MG_VIEW_HELP);
                if controls::segmented_with(ui, "mg-view", &mut self.doc_view, &views, help) {
                    self.view_changed = Some(self.doc_view);
                }
            });
        });
        let fields = self.fields.clone();
        match self.mode {
            Mode::Find => {
                let mut action = None;
                if self.visual.on {
                    action = self.visual.rows(ui, self.id, &fields, self.filtered());
                }
                ui.horizontal(|ui| {
                    if self.visual.on {
                        // The buttons on the right go first, so the conditions' controls take the
                        // rest and wrap instead of running under them.
                        let first = self.first_field();
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            run |= self.run_buttons(ui, link, layout, changed);
                            run |= self.reset_button(ui);
                            self.options_button(ui);
                            ui.separator();
                            wrap::row(ui, |ui| {
                                action = action.or(self.visual.controls(ui, first.as_deref()));
                            });
                        });
                    } else {
                        ui.add_sized(
                            [filter_bar::PREFIX, 20.0],
                            Label::new(RichText::new(tr(i18n::MG_FILTER)).weak()),
                        );
                        // What's on the right is measured first so the filter takes the rest.
                        let right = 470.0;
                        let width = (ui.available_width() - right).max(200.0);
                        let id = Id::unique(("mg-filter", self.id));
                        let (_, enter) = self.assist.line(
                            ui,
                            id,
                            Target::Filter,
                            &mut self.query.filter,
                            &fields,
                            "{ \"edad\": { \"$gte\": 30 } }",
                            width,
                            tr(i18n::MG_FILTER),
                        );
                        run |= enter;
                        query_bar::info(ui, tr(i18n::MG_HELP_FILTER));
                        action = action.or(self.visual.back_link(ui));
                        ui.separator();
                        self.options_button(ui);
                        run |= self.reset_button(ui);
                        run |= self.run_buttons(ui, link, layout, changed);
                    }
                });
                if self.options_open {
                    ui.add_space(2.0);
                    // Project and Sort on one row; Collation and Hint on another; the numbers on the
                    // last. The labels have the same width so they line up.
                    for row in [&[0usize, 1][..], &[2, 3], &[4, 5, 6]] {
                        ui.horizontal(|ui| {
                            for &index in row {
                                let spec = &query_bar::OPTIONS[index];
                                let label_width = if index == 0 || index == 2 || index == 4 {
                                    112.0
                                } else {
                                    92.0
                                };
                                ui.allocate_ui_with_layout(
                                    eframe::egui::vec2(label_width, 22.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.set_min_width(label_width);
                                        ui.label(spec.label);
                                        query_bar::info(ui, tr(spec.help));
                                    },
                                );
                                let id = Id::unique(("mg-option", self.id, index));
                                let text = self.query.option_mut(index);
                                let (target, known): (Target, &[String]) = match spec.target {
                                    Some(target) => (target, &fields),
                                    None => (Target::Projection, &[]),
                                };
                                // The JSON fields share the width; the numbers are short.
                                let width = match (row.len(), row.first() == Some(&index)) {
                                    (2, true) => ((ui.available_width() - 92.0 - 30.0) / 2.0)
                                        .clamp(140.0, 380.0),
                                    (2, false) => (ui.available_width() - 12.0).clamp(140.0, 380.0),
                                    _ => spec.width,
                                };
                                let (_, enter) = self.assist.line(
                                    ui, id, target, text, known, spec.hint, width, spec.label,
                                );
                                run |= enter;
                                ui.add_space(10.0);
                            }
                        });
                    }
                }
                run |= self.filter_action(ui, action);
            }
            Mode::Aggregate => {
                ui.horizontal(|ui| {
                    controls::menu_button(ui, tr(i18n::MG_ADD_STAGE), |ui| {
                        ui.set_min_width(420.0);
                        ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                            for (stage, template, help) in STAGES {
                                // The whole row is the button; the background goes under the text.
                                let background = ui.painter().add(eframe::egui::Shape::Noop);
                                let response = ui
                                    .horizontal(|ui| {
                                        let key = palette(ui).key;
                                        ui.allocate_ui_with_layout(
                                            eframe::egui::vec2(110.0, 22.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.set_min_width(110.0);
                                                ui.add(
                                                    eframe::egui::Label::new(
                                                        RichText::new(*stage)
                                                            .font(theme::mono())
                                                            .color(key),
                                                    )
                                                    .selectable(false),
                                                );
                                            },
                                        );
                                        ui.weak(tr(*help));
                                    })
                                    .response
                                    .interact(eframe::egui::Sense::click());
                                if response.hovered() {
                                    let shape = eframe::egui::Shape::rect_filled(
                                        response.rect.expand(2.0),
                                        theme::RADIUS,
                                        palette(ui).hover,
                                    );
                                    ui.painter().set(background, shape);
                                }
                                if response.clicked() {
                                    self.pipeline.text =
                                        add_stage(&self.pipeline.text, stage, template);
                                    ui.close();
                                }
                            }
                        });
                    })
                    .on_hover_text(tr(i18n::MG_ADD_STAGE_HELP));
                    run |= self.run_buttons(ui, link, layout, changed);
                });
                let id = Id::unique(("mg-pipeline", self.id, ui.scope_id()));
                let size = eframe::egui::vec2(ui.available_width(), 230.0);
                ui.allocate_ui(size, |ui| {
                    ui.set_min_height(size.y);
                    let out =
                        self.assist
                            .editor(ui, id, Target::Pipeline, &mut self.pipeline, &fields);
                    out.response.widget_info(|| {
                        WidgetInfo::labeled(Role::MultilineTextInput, true, tr(i18n::MG_AGGREGATE))
                    });
                    if out.response.has_focus() {
                        run |= ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
                    }
                });
            }
            _ => {}
        }
        if run && self.mode == Mode::Find {
            if self.visual.on {
                self.query.filter = self.visual.text();
            }
            match self.visual.saved(&self.query.filter) {
                Some(saved) => {
                    layout.filters.insert(self.filter_key(), saved);
                }
                None => {
                    layout.filters.remove(&self.filter_key());
                }
            }
        }
        if run {
            let (key, text) = (self.saved_key(), self.saved_text());
            layout.remember(&key, &text);
            *changed = true;
        }
        run
    }

    /// Opens and closes the find options; it says how many are set.
    fn options_button(&mut self, ui: &mut Ui) {
        let set = self.query.options_set();
        let options = if set > 0 {
            format!("{} ({set})", tr(i18n::MG_OPTIONS))
        } else {
            tr(i18n::MG_OPTIONS).to_owned()
        };
        if controls::open_button(ui, &icons::SLIDERS, &options, self.options_open)
            .on_hover_text(tr(i18n::MG_OPTIONS_HELP))
            .clicked()
        {
            self.options_open = !self.options_open;
        }
    }

    /// Clears the filter and the options. `true` if a run is requested.
    fn reset_button(&mut self, ui: &mut Ui) -> bool {
        let clicked = ui
            .button(tr(i18n::MG_RESET))
            .on_hover_text(tr(i18n::MG_RESET_HELP))
            .clicked();
        if clicked {
            self.query = Query::default();
            self.visual.draft = Filter::default();
        }
        clicked
    }

    /// History and Run, to the right of the filter row or the stages. `true` if
    /// a run is requested.
    fn run_buttons(
        &mut self,
        ui: &mut Ui,
        link: &Link,
        layout: &mut Prefs,
        changed: &mut bool,
    ) -> bool {
        let mut run = false;
        let idle = self.interruptible();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if self.running.is_some() && ui.button(tr(i18n::CANCEL)).clicked() {
                link.send(MongoCmd::Cancel(self.id));
            }
            if ui
                .add_enabled_ui(idle, |ui| {
                    controls::icon_text_button(ui, &icons::PLAY, tr(i18n::MG_RUN), true)
                })
                .inner
                .on_hover_text("Ctrl+Intro")
                .clicked()
            {
                run = true;
            }
            // This collection's history and pinned searches, depending on the mode.
            let key = self.saved_key();
            let current = self.saved_text();
            let pick = saved::menu(ui, layout, &key, &current, changed, |text| {
                match self.mode {
                    Mode::Find => Query::from_text(text).summary(),
                    _ => text.split_whitespace().collect::<Vec<_>>().join(" "),
                }
            });
            if let Some(Pick::Load(text)) = pick {
                match self.mode {
                    Mode::Find => {
                        self.query = Query::from_text(&text);
                        // A filter the conditions don't give is shown written.
                        if self.visual.on && self.query.filter.trim() != self.visual.text() {
                            self.visual.on = false;
                        }
                        self.options_open |= self.query.options_set() > 0;
                    }
                    _ => self.pipeline.text = text,
                }
                run = true;
            }
            ui.separator();
        });
        run
    }

    /// Where this collection's history is kept.
    fn saved_key(&self) -> String {
        let mode = match self.mode {
            Mode::Find => "find",
            _ => "aggregate",
        };
        format!("mongo.{mode}/{}.{}", self.database, self.collection)
    }

    /// What is kept in the history: the whole search or the aggregation.
    fn saved_text(&self) -> String {
        match self.mode {
            Mode::Find if self.query == Query::default() => String::new(),
            Mode::Find => self.query.to_text(),
            Mode::Aggregate => self.pipeline.text.clone(),
            _ => String::new(),
        }
    }

    fn status(&mut self, ui: &mut Ui, link: &Link, cx: &AppCx) {
        let idle = self.running.is_none();
        // Moving through the pages interrupts the count.
        let paging = self.interruptible();
        let p = palette(ui);
        ui.horizontal(|ui| {
            let shown = self.page.as_ref().map_or(0, |pg| pg.docs.len());
            let more = self.page.as_ref().is_some_and(|pg| pg.more);
            if ui
                .add_enabled(paging && self.skip > 0, Button::new("<").min_size(PAGER))
                .on_hover_text(tr(i18n::PREVIOUS_PAGE))
                .clicked()
            {
                self.skip = self.skip.saturating_sub(self.page_size as u64);
                self.load(link);
            }
            let first = self.skip as usize;
            ui.label(format!(
                "{}-{}",
                number(first + usize::from(shown > 0)),
                number(first + shown)
            ));
            if ui
                .add_enabled(paging && more, Button::new(">").min_size(PAGER))
                .on_hover_text(tr(i18n::NEXT_PAGE))
                .clicked()
            {
                self.skip += self.page_size as u64;
                self.load(link);
            }
            let mut size = self.page_size;
            let sizes = PAGE_SIZES.map(|n| (n, format!("{} / {}", number(n), tr(i18n::PAGE))));
            controls::select(ui, "mg-page-size", None, &mut size, &sizes);
            if size != self.page_size && paging {
                self.page_size = size;
                self.skip = 0;
                self.load(link);
            }
            ui.separator();
            if self.count.is_some() || self.running.is_some_and(|r| r.1 == Work::Count) {
                self.count_label(ui);
            } else if self.mode == Mode::Find
                && ui
                    .add_enabled(idle, Button::new(tr(i18n::COUNT_ROWS)))
                    .on_hover_text(tr(i18n::MG_COUNT_HELP))
                    .clicked()
            {
                match self.find(0, 0) {
                    Ok(find) => {
                        let find = Box::new(find);
                        self.send(link, Work::Count, |tab, run| MongoCmd::Count {
                            tab,
                            run,
                            find,
                        });
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            if let Some(page) = &self.page {
                ui.weak(super::elapsed(page.elapsed));
            }
            if let Some((_, work, since)) = self.running {
                ui.add(Spinner::new().size(14.0));
                ui.weak(format!("{:.1} s", since.elapsed().as_secs_f32()));
                if work == Work::Export {
                    ui.weak(format!(
                        "{} {}",
                        tr(i18n::EXPORTING),
                        number(self.exported as usize)
                    ));
                }
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
            if let Some((text, error)) = &self.notice {
                ui.colored_label(if *error { p.error } else { p.ok }, text);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let exportable = idle && self.choosing.is_none();
                if ui
                    .add_enabled(exportable, Button::new(tr(i18n::EXPORT)))
                    .on_hover_text(tr(i18n::MG_EXPORT_HELP))
                    .clicked()
                {
                    self.choosing = Some(choose_file(cx, &self.collection));
                }
                if self.editable()
                    && ui
                        .add_enabled(idle, Button::new(tr(i18n::MG_NEW_DOC)))
                        .clicked()
                {
                    self.editing = Some(Editing {
                        original: None,
                        editor: CodeEditor::new("{\n  \n}".into(), highlight_json),
                        error: None,
                    });
                }
            });
        });
    }

    fn grid(&mut self, ui: &mut Ui, link: &Link) {
        let Some(page) = &self.page else {
            if self.running.is_some() {
                ui.vertical_centered(|ui| {
                    ui.add_space(20.0);
                    ui.add(Spinner::new());
                });
            }
            return;
        };
        if page.docs.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(20.0);
                ui.weak(tr(i18n::MG_NO_DOCS));
            });
            return;
        }
        if self.doc_view != DocView::Table {
            let id = Id::unique(("mg-cards", self.id, ui.scope_id()));
            let editable = self.editable() && self.running.is_none();
            let action = self
                .cards
                .show(ui, id, page, self.page_run, self.doc_view, editable);
            if let Some(action) = action {
                self.card_action(ui, link, action);
            }
            return;
        }
        if self.widths_for != Some(self.page_run) {
            self.widths = widths(page, ui);
            self.widths_for = Some(self.page_run);
            self.table = TableState::default();
        }
        let id = Id::unique(("mg-docs", self.id, ui.scope_id()));
        let find = self.mode == Mode::Find;
        let order = if find {
            sort_of(&self.query.sort)
        } else {
            None
        };
        let sort = order.as_ref().and_then(|(field, descending)| {
            let column = page.columns.iter().position(|c| c == field)?;
            Some(Sort {
                column,
                descending: *descending,
            })
        });
        let source = DocRows {
            page,
            find,
            can: self.interruptible(),
            order: order.clone(),
        };
        let event = self.table.show(ui, id, &mut self.widths, sort, &source);
        match event {
            Some(TableEvent::Open { row, .. }) => self.open(link, row),
            Some(TableEvent::CellMenu { row, column, item }) => {
                self.cell_action(ui, row, column, item);
            }
            Some(TableEvent::HeaderMenu { column, item }) => self.sort_by(ui, column, item),
            Some(TableEvent::Sort(column)) if find && self.interruptible() => {
                let name = page_column(self.page.as_ref(), column);
                // Ascending, descending and without order, in turn.
                let item = match &order {
                    Some((field, false)) if Some(field) == name.as_ref() => menu::SORT_DESC,
                    Some((field, true)) if Some(field) == name.as_ref() => menu::SORT_NONE,
                    _ => menu::SORT_ASC,
                };
                self.sort_by(ui, column, item);
            }
            _ => {}
        }
    }

    /// "Filter by this value", "Exclude this value" and "Copy value" of a cell.
    fn cell_action(&mut self, ui: &Ui, row: usize, column: usize, item: usize) {
        let Some(page) = &self.page else {
            return;
        };
        if item == menu::COPY {
            ui.ctx().copy_text(copy_value(page, row, column));
            return;
        }
        let Some(condition) = filter_bar::cell_condition(page, row, column, item == menu::EXCLUDE)
        else {
            return;
        };
        match self.visual.add(condition, &mut self.query.filter) {
            Ok(()) => {
                self.rerun = true;
                ui.ctx().request_repaint();
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// The order of a header's menu, which goes in the search's sort.
    fn sort_by(&mut self, ui: &Ui, column: usize, item: usize) {
        let Some(name) = page_column(self.page.as_ref(), column) else {
            return;
        };
        self.query.sort = match item {
            menu::SORT_ASC => filter::to_text(&doc! { name: 1 }),
            menu::SORT_DESC => filter::to_text(&doc! { name: -1 }),
            _ => String::new(),
        };
        self.rerun = true;
        ui.ctx().request_repaint();
    }

    fn card_action(&mut self, ui: &Ui, link: &Link, action: CardAction) {
        let doc = |row: usize| self.page.as_ref().and_then(|p| p.docs.get(row)).cloned();
        match action {
            CardAction::Open(row) => self.open(link, row),
            CardAction::Copy(row) => {
                if let Some(document) = doc(row) {
                    ui.ctx().copy_text(docs::pretty(&document));
                    self.notice = Some((tr(i18n::MG_COPIED).to_owned(), false));
                }
            }
            CardAction::Edit(row) => {
                if let Some(document) = doc(row) {
                    self.edit(document);
                }
            }
            CardAction::Clone(row) => {
                if let Some(document) = doc(row) {
                    self.editing = Some(Editing {
                        original: None,
                        editor: CodeEditor::new(
                            super::docview::clone_text(&document),
                            highlight_json,
                        ),
                        error: None,
                    });
                }
            }
            CardAction::Delete(row) => {
                if let Some(document) = doc(row) {
                    self.ask_delete(document);
                }
            }
        }
    }

    fn edit(&mut self, document: Arc<Document>) {
        self.editing = Some(Editing {
            editor: CodeEditor::new(docs::pretty(&document), highlight_json),
            original: Some(document),
            error: None,
        });
    }

    fn ask_delete(&mut self, document: Arc<Document>) {
        let confirm = Confirm::new(
            tr(i18n::MG_DELETE_TITLE),
            tr(i18n::MG_DELETE_BODY),
            tr(i18n::MG_DELETE_DOC),
        )
        .code(docs::pretty(&document));
        self.deleting = Some((confirm, document));
    }

    /// Opens a document in the panel on the right.
    pub fn open(&mut self, link: &Link, row: usize) {
        let Some(document) = self.page.as_ref().and_then(|p| p.docs.get(row)) else {
            return;
        };
        let ticket = (self.id << 32) | self.next_ticket;
        self.next_ticket += 1;
        link.send(MongoCmd::Inspect {
            ticket,
            document: Arc::clone(document),
        });
        self.panel = Some(DocPanel {
            ticket,
            row,
            viewer: None,
        });
    }

    fn panel_ui(&mut self, ui: &mut Ui, link: &Link) {
        let Some(panel) = &mut self.panel else {
            return;
        };
        let document = self
            .page
            .as_ref()
            .and_then(|p| p.docs.get(panel.row))
            .cloned();
        let editable = !self.view && !self.read_only && self.running.is_none();
        let width = ui.available_width();
        let (mut close, mut edit, mut delete) = (false, false, false);
        Panel::right("mg-doc-panel")
            .resizable(true)
            .default_size(width * 0.4)
            .size_range(220.0..=(width - 200.0).max(220.0))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.horizontal(|ui| {
                    let id = document
                        .as_ref()
                        .and_then(|d| d.get("_id"))
                        .map(docs::cell)
                        .unwrap_or_default();
                    ui.label(RichText::new(format!("_id {id}")).font(crate::theme::semibold(13.5)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close = ui.button(tr(i18n::CLOSE)).clicked();
                        if editable && document.as_ref().is_some_and(|d| d.contains_key("_id")) {
                            delete = ui.button(tr(i18n::MG_DELETE_DOC)).clicked();
                            edit = ui.button(tr(i18n::MG_EDIT_DOC)).clicked();
                        }
                    });
                });
                match &mut panel.viewer {
                    Some(viewer) => viewer.show(ui, Id::unique(("mg-doc", panel.ticket))),
                    None => {
                        ui.centered_and_justified(|ui| ui.add(Spinner::new()));
                    }
                }
            });
        let _ = link;
        if close {
            self.panel = None;
        } else if let Some(document) = document {
            if edit {
                self.edit(document);
            } else if delete {
                self.ask_delete(document);
            }
        }
    }

    fn dialogs(&mut self, ui: &Ui, link: &Link) {
        if let Some((confirm, document)) = &mut self.deleting {
            match confirm.show(ui.ctx()) {
                Some(true) => {
                    let original = Arc::clone(document);
                    self.deleting = None;
                    let (database, collection) = (self.database.clone(), self.collection.clone());
                    self.send(link, Work::Write, |tab, run| MongoCmd::Delete {
                        tab,
                        run,
                        database,
                        collection,
                        original,
                    });
                }
                Some(false) => self.deleting = None,
                None => {}
            }
        }
        let busy = self.running.is_some();
        let Some(editing) = &mut self.editing else {
            return;
        };
        let p = palette(ui);
        let mut answer = None;
        let title = if editing.original.is_some() {
            tr(i18n::MG_EDIT_DOC)
        } else {
            tr(i18n::MG_NEW_DOC)
        };
        let modal = dialog(ui.ctx(), "mg-edit-doc").show(ui.ctx(), |ui| {
            ui.set_width(560.0);
            ui.heading(title);
            let height = theme::dialog_height(ui.ctx(), 220.0).min(420.0);
            ScrollArea::vertical().max_height(height).show(ui, |ui| {
                let out = editing
                    .editor
                    .show(ui, Id::unique(("mg-doc-editor", self.id)));
                out.response
                    .widget_info(|| WidgetInfo::labeled(Role::MultilineTextInput, true, title));
            });
            if let Some(e) = &editing.error {
                ui.colored_label(p.error, tr(e.title));
                if !e.detail.is_empty() {
                    ui.label(RichText::new(&e.detail).small());
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!busy, theme::primary_button(ui, tr(i18n::SAVE)))
                    .clicked()
                    || (!busy && theme::enter_submits(ui))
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
        if answer.is_none() && modal.should_close() {
            answer = Some(false);
        }
        match answer {
            Some(true) => match docs::parse(&editing.editor.text) {
                Ok(document) => {
                    let original = editing.original.clone();
                    editing.error = None;
                    let (database, collection) = (self.database.clone(), self.collection.clone());
                    self.send(link, Work::Write, |tab, run| match original {
                        Some(original) => MongoCmd::Replace {
                            tab,
                            run,
                            database,
                            collection,
                            original,
                            document,
                        },
                        None => MongoCmd::Insert {
                            tab,
                            run,
                            database,
                            collection,
                            document,
                        },
                    });
                    // The server's error, if there is one, goes back to the dialog.
                    self.error = None;
                }
                Err(e) => editing.error = Some(e),
            },
            Some(false) => self.editing = None,
            None => {}
        }
    }

    fn poll_export(&mut self, link: &Link) {
        let Some(answer) = &mut self.choosing else {
            return;
        };
        let path = match answer.try_recv() {
            Ok(path) => path,
            Err(oneshot::error::TryRecvError::Empty) => return,
            Err(_) => Ok(None),
        };
        self.choosing = None;
        let path = match path {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(NoChooser) => {
                self.notice = Some((tr(i18n::NO_FILE_CHOOSER).to_owned(), true));
                return;
            }
        };
        if self.running.is_some() {
            return;
        }
        match self.source(0, 0) {
            Ok(source) => {
                self.exported = 0;
                self.notice = None;
                self.send(link, Work::Export, |tab, run| MongoCmd::Export {
                    tab,
                    run,
                    source,
                    path,
                });
            }
            Err(e) => self.error = Some(e),
        }
    }

    #[cfg(test)]
    pub fn debug(&self) -> String {
        format!(
            "error {:?} notice {:?} dialog {:?} {:?} running {}",
            self.error,
            self.notice,
            self.editing.as_ref().map(|e| e.editor.text.clone()),
            self.editing.as_ref().map(|e| e.error.clone()),
            self.running.is_some()
        )
    }

    /// As typed in the written filter.
    #[cfg(test)]
    pub fn set_filter(&mut self, text: &str) {
        self.visual.on = false;
        self.query.filter = text.to_owned();
    }

    #[cfg(test)]
    pub fn filter_text(&self) -> &str {
        &self.query.filter
    }

    #[cfg(test)]
    pub fn sort_text(&self) -> &str {
        &self.query.sort
    }

    #[cfg(test)]
    pub fn visual(&self) -> &VisualFilter {
        &self.visual
    }

    #[cfg(test)]
    pub fn visual_mut(&mut self) -> &mut VisualFilter {
        &mut self.visual
    }

    #[cfg(test)]
    pub fn count(&self) -> Option<u64> {
        self.count
    }

    #[cfg(test)]
    pub fn page(&self) -> Option<&Page> {
        self.page.as_ref()
    }

    #[cfg(test)]
    pub fn edit_text(&mut self, text: &str) {
        if let Some(editing) = &mut self.editing {
            editing.editor.text = text.to_owned();
        }
    }
}

/// Save dialog in the background.
fn choose_file(cx: &AppCx, collection: &str) -> oneshot::Receiver<Answer> {
    let (tx, rx) = oneshot::channel();
    let waker = cx.waker.clone();
    let name = format!("{collection}.json");
    cx.runtime.spawn(async move {
        let file = chooser::dialog(None, &name)
            .await
            .add_filter("JSON", &["json"])
            .save_file()
            .await;
        let _ = tx.send(chooser::answer_to_save(file, &name).await);
        waker();
    });
    rx
}

fn widths(page: &Page, ui: &Ui) -> Vec<Column> {
    let char_width = ui
        .fonts_mut(|f| f.glyph_width(&theme::body(), '0'))
        .max(6.0);
    page.columns
        .iter()
        .enumerate()
        .map(|(c, name)| {
            let longest = page
                .cells
                .iter()
                .take(200)
                .filter_map(|r| r.get(c)?.as_deref())
                .map(|v| v.chars().take(60).count())
                .max()
                .unwrap_or(4)
                .max(name.chars().count() + 2);
            Column {
                title: name.clone(),
                detail: String::new(),
                width: (longest as f32 * char_width + 20.0).clamp(60.0, 420.0),
                align_right: page.numeric.get(c).copied().unwrap_or(false),
            }
        })
        .collect()
}

fn page_column(page: Option<&Page>, column: usize) -> Option<String> {
    page?.columns.get(column).cloned()
}

/// The field and direction of a sort by a single field: `{ "edad": -1 }`.
fn sort_of(text: &str) -> Option<(String, bool)> {
    let sort = docs::parse(text).ok()?;
    if sort.len() != 1 {
        return None;
    }
    let (field, direction) = sort.iter().next()?;
    let descending = match direction {
        Bson::Int32(n) => *n < 0,
        Bson::Int64(n) => *n < 0,
        Bson::Double(n) => *n < 0.0,
        _ => return None,
    };
    Some((field.clone(), descending))
}

/// A cell's value as it is copied: texts without quotes, the rest as JSON.
fn copy_value(page: &Page, row: usize, column: usize) -> String {
    let Some(doc) = page.docs.get(row) else {
        return String::new();
    };
    let Some(name) = page.columns.get(column) else {
        return String::new();
    };
    match doc.get(name) {
        Some(Bson::String(s)) => s.clone(),
        Some(value) => {
            serde_json::to_string(&value.clone().into_relaxed_extjson()).unwrap_or_default()
        }
        None => String::new(),
    }
}

struct DocRows<'a> {
    page: &'a Page,
    /// A search with filter and sort, not an aggregation.
    find: bool,
    /// A search can be started now.
    can: bool,
    order: Option<(String, bool)>,
}

impl TableSource for DocRows<'_> {
    fn rows(&self) -> usize {
        self.page.cells.len()
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let value = self.page.cells.get(row).and_then(|r| r.get(column));
        match value {
            Some(Some(text)) => Cell {
                text: crate::modules::postgres::one_line(text),
                kind: if self.page.numeric.get(column).copied().unwrap_or(false) {
                    CellKind::Number
                } else {
                    CellKind::Text
                },
            },
            // The field isn't in this document.
            _ => Cell {
                text: "".into(),
                kind: CellKind::Null,
            },
        }
    }

    fn copy_text(&self, row: usize, column: usize) -> String {
        copy_value(self.page, row, column)
    }

    fn cell_menu(&self, _row: usize, _column: usize) -> Vec<MenuItem> {
        let mut items = Vec::new();
        if self.find {
            items.push(MenuItem::new(menu::FILTER, tr(i18n::FILTER_BY_VALUE)).enabled(self.can));
            items.push(MenuItem::new(menu::EXCLUDE, tr(i18n::EXCLUDE_VALUE)).enabled(self.can));
        }
        let copy = MenuItem::new(menu::COPY, tr(i18n::COPY_VALUE));
        items.push(if self.find { copy.separated() } else { copy });
        items
    }

    fn header_menu(&self, column: usize) -> Vec<MenuItem> {
        if !self.find {
            return Vec::new();
        }
        let name = self.page.columns.get(column);
        let on = |descending: bool| {
            self.order
                .as_ref()
                .is_some_and(|(f, d)| Some(f) == name && *d == descending)
        };
        let sorted = self.order.as_ref().is_some_and(|(f, _)| Some(f) == name);
        vec![
            MenuItem::new(menu::SORT_ASC, tr(i18n::SORT_ASC)).enabled(self.can && !on(false)),
            MenuItem::new(menu::SORT_DESC, tr(i18n::SORT_DESC)).enabled(self.can && !on(true)),
            MenuItem::new(menu::SORT_NONE, tr(i18n::SORT_NONE)).enabled(self.can && sorted),
        ]
    }
}

/// Appends a stage at the end of the pipeline. `template` is the stage's value; `|` marks where
/// the cursor would go, and is removed.
fn add_stage(pipeline: &str, stage: &str, template: &str) -> String {
    let stage = format!("{{ \"{stage}\": {} }}", template.replace('|', ""));
    let trimmed = pipeline.trim_end();
    match trimmed.strip_suffix(']') {
        Some(body) => {
            let body = body.trim_end();
            let separator = if body.ends_with('[') { "" } else { "," };
            format!("{body}{separator}\n  {stage}\n]")
        }
        None if trimmed.is_empty() => format!("[\n  {stage}\n]"),
        None => format!("{trimmed},\n  {stage}"),
    }
}

#[cfg(test)]
mod tests {
    use super::add_stage;

    #[test]
    fn stages_are_appended_to_the_pipeline() {
        assert_eq!(add_stage("", "$limit", "|10"), "[\n  { \"$limit\": 10 }\n]");
        assert_eq!(
            add_stage("[]", "$limit", "10"),
            "[\n  { \"$limit\": 10 }\n]"
        );
        assert_eq!(
            add_stage("[\n  { \"$match\": {} }\n]\n", "$count", "\"total|\""),
            "[\n  { \"$match\": {} },\n  { \"$count\": \"total\" }\n]"
        );
    }
}
