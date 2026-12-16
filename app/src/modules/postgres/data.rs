//! A table's data tab: pages with filter and sort, and editing of rows with a primary
//! key. Changes stay pending until "Apply", which shows the SQL and runs it in
//! a transaction.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{
    Align, Button, ComboBox, Frame, Id, Key, Layout, Margin, Panel, RichText, Role, Spinner,
    TextEdit, Ui, WidgetInfo,
};
use thunderdb_core::UiError;
use thunderdb_core::layout::Layout as SavedLayout;
use thunderdb_postgres::edit::{self, Changes, NewValue, PageQuery, RowEdit, TableMeta};
use thunderdb_postgres::export::{ColumnInfo, ValueKind};
use thunderdb_postgres::query::{Cells, Statement, TabEvent, TxState};
use thunderdb_postgres::session::PgCmd;

use super::explorer::Link;
use super::query::{Choosing, Conn, error_box, export_menu, export_notice, viewer_panel};
use super::results::{CellViewer, table_columns, value_cell};
use crate::i18n::{self, number, tr};
use crate::registry::AppCx;
use crate::theme::{self, dialog, palette};
use crate::widgets::confirm::Confirm;
use crate::widgets::table::{Cell, CellKind, Column, Sort, TableEvent, TableSource, TableState};

const PAGE_SIZES: [usize; 4] = [100, 500, 1_000, 5_000];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Page,
    Count,
    Apply,
    Export,
}

enum Meta {
    Loading,
    Ready(TableMeta),
    Failed(UiError),
}

/// Cell being edited.
struct CellEdit {
    row: usize,
    column: usize,
    text: String,
    /// Chosen value: text, NULL or (in new rows) the default value.
    choice: Choice,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Text,
    Null,
    Default,
}

pub struct DataTab {
    pub id: u64,
    pub title: String,
    pub database: String,
    pub conn: Conn,
    meta: Meta,
    read_only: bool,
    row_limit: usize,
    query: PageQuery,
    filter: String,
    columns: Vec<ColumnInfo>,
    rows: Vec<Cells>,
    big: HashMap<(usize, usize), PathBuf>,
    has_next: bool,
    count: Option<u64>,
    elapsed: Option<Duration>,
    error: Option<UiError>,
    running: Option<(u64, Work, Instant)>,
    next_run: u64,
    /// Run of the visible page.
    page_run: u64,
    loaded_once: bool,
    table: TableState,
    widths: Vec<Column>,
    widths_for: Option<(u64, usize)>,
    viewer: Option<CellViewer>,
    next_ticket: u64,
    /// Pending changes: cell of a read row and its new value.
    edits: BTreeMap<(usize, usize), Option<String>>,
    deleted: BTreeSet<usize>,
    inserted: Vec<Vec<NewValue>>,
    editing: Option<CellEdit>,
    preview: Option<(Confirm, Vec<String>)>,
    notice: Option<(String, bool)>,
    choosing: Option<Choosing>,
    pub tx: TxState,
    /// Pinned columns as they were saved, waiting for the columns to be known.
    saved_pins: Option<Vec<String>>,
    pins_seen: BTreeSet<usize>,
    /// Read the page again on the next frame (after applying changes).
    reload: bool,
}

/// What changed and has to be saved in the profile's preferences.
pub struct DataOutput {
    pub pinned: Option<(String, Vec<String>)>,
}

impl DataTab {
    pub fn new(
        id: u64,
        database: String,
        title: String,
        read_only: bool,
        row_limit: usize,
        layout: &SavedLayout,
    ) -> Self {
        // The largest page that fits in the profile's limit (one extra row is needed).
        let page_size = if row_limit > 500 {
            500
        } else {
            row_limit.saturating_sub(1).max(1)
        };
        let key = format!("{database}.{title}");
        Self {
            id,
            saved_pins: layout.pinned.get(&key).cloned(),
            title,
            database,
            conn: Conn::Connecting,
            meta: Meta::Loading,
            read_only,
            row_limit,
            query: PageQuery {
                page_size,
                ..PageQuery::default()
            },
            filter: String::new(),
            columns: Vec::new(),
            rows: Vec::new(),
            big: HashMap::new(),
            has_next: false,
            count: None,
            elapsed: None,
            error: None,
            running: None,
            next_run: 0,
            page_run: u64::MAX,
            loaded_once: false,
            table: TableState::default(),
            widths: Vec::new(),
            widths_for: None,
            viewer: None,
            next_ticket: 1,
            edits: BTreeMap::new(),
            deleted: BTreeSet::new(),
            inserted: Vec::new(),
            editing: None,
            preview: None,
            notice: None,
            choosing: None,
            tx: TxState::Idle,
            pins_seen: BTreeSet::new(),
            reload: false,
        }
    }

    fn key(&self) -> String {
        format!("{}.{}", self.database, self.title)
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    pub fn is_connecting(&self) -> bool {
        matches!(self.conn, Conn::Connecting) || matches!(self.meta, Meta::Loading)
    }

    #[cfg(test)]
    pub fn cell(&self, row: usize, column: usize) -> Option<String> {
        self.value(row, column)
    }

    #[cfg(test)]
    pub fn select_row(&mut self, row: usize) {
        self.table.list.selected = Some(row);
    }

    #[cfg(test)]
    pub fn rows_len(&self) -> usize {
        self.rows.len()
    }

    #[cfg(test)]
    pub fn edit_text(&mut self, text: &str) {
        if let Some(editing) = &mut self.editing {
            editing.text = text.to_owned();
        }
    }

    pub fn has_changes(&self) -> bool {
        !self.edits.is_empty() || !self.deleted.is_empty() || !self.inserted.is_empty()
    }

    pub fn meta(&mut self, result: Result<TableMeta, UiError>) {
        self.meta = match result {
            Ok(meta) => Meta::Ready(meta),
            Err(e) => Meta::Failed(e),
        };
    }

    pub fn inspected(
        &mut self,
        ticket: u64,
        result: Result<std::sync::Arc<thunderdb_core::value::ValueDoc>, UiError>,
    ) {
        if let Some(viewer) = &mut self.viewer {
            viewer.inspected(ticket, result);
        }
    }

    fn current(&self, run: u64) -> Option<Work> {
        self.running.filter(|r| r.0 == run).map(|r| r.1)
    }

    pub fn event(&mut self, event: TabEvent) {
        match event {
            TabEvent::Connecting(_) => self.conn = Conn::Connecting,
            TabEvent::Connected(_) | TabEvent::Reconnected => self.conn = Conn::Ready,
            TabEvent::Failed(e) => self.conn = Conn::Failed(e),
            TabEvent::Columns { run, columns, .. } if self.current(run) == Some(Work::Page) => {
                self.columns = columns;
            }
            TabEvent::Rows { run, rows, big, .. } => match self.current(run) {
                Some(Work::Page) => {
                    self.rows.extend(rows);
                    for cell in big {
                        self.big.insert((cell.row, cell.column), cell.path);
                    }
                }
                Some(Work::Count) => {
                    self.count = rows
                        .first()
                        .and_then(|r| r.first())
                        .and_then(|v| v.as_deref())
                        .and_then(|v| v.parse().ok());
                }
                _ => {}
            },
            TabEvent::Done { run, elapsed, .. } if self.current(run) == Some(Work::Page) => {
                self.has_next = self.rows.len() > self.query.page_size;
                self.rows.truncate(self.query.page_size);
                self.elapsed = Some(elapsed);
            }
            TabEvent::Error { run, error, .. } if self.current(run).is_some() => {
                self.error = Some(error);
            }
            TabEvent::Tx(state) => self.tx = state,
            TabEvent::Exporting { .. } => {}
            TabEvent::Exported { run, path, result } if self.current(run).is_some() => {
                self.notice = Some(export_notice(&path, result));
            }
            TabEvent::Applied { run, result } if self.current(run).is_some() => match result {
                Ok(changed) => {
                    self.clear_changes();
                    self.notice = Some((
                        format!(
                            "{} {}",
                            tr(i18n::APPLIED),
                            i18n::count(changed as usize, i18n::AFFECTED_ONE, i18n::AFFECTED)
                        ),
                        false,
                    ));
                }
                Err(e) => self.error = Some(e),
            },
            TabEvent::Finished { run, .. } => {
                if let Some(work) = self.current(run) {
                    self.running = None;
                    if work == Work::Apply && self.error.is_none() {
                        self.reload = true;
                    }
                }
            }
            _ => {}
        }
    }

    fn clear_changes(&mut self) {
        self.edits.clear();
        self.deleted.clear();
        self.inserted.clear();
        self.editing = None;
    }

    fn start(&mut self, link: &Link, work: Work, sql: String) -> u64 {
        let run = self.next_run;
        self.next_run += 1;
        self.error = None;
        self.running = Some((run, work, Instant::now()));
        link.send(PgCmd::Run {
            tab: self.id,
            run,
            statements: vec![Statement::new(sql, 0)],
            manual: false,
        });
        run
    }

    fn load_page(&mut self, link: &Link) {
        let Meta::Ready(meta) = &self.meta else {
            return;
        };
        let sql = edit::page_sql(meta, &self.query);
        self.rows.clear();
        self.big.clear();
        self.columns.clear();
        self.has_next = false;
        self.viewer = None;
        self.notice = None;
        self.table.list = Default::default();
        self.clear_changes();
        self.page_run = self.start(link, Work::Page, sql);
        self.loaded_once = true;
    }

    pub fn ui(&mut self, ui: &mut Ui, link: &Link, cx: &AppCx) -> DataOutput {
        let mut out = DataOutput { pinned: None };
        if std::mem::take(&mut self.reload) {
            self.load_page(link);
        }
        let ready = matches!(self.conn, Conn::Ready) && matches!(self.meta, Meta::Ready(_));
        if ready && !self.loaded_once && self.running.is_none() {
            self.load_page(link);
        }
        let p = palette(ui);
        let margin = Margin::symmetric(10, 6);
        let mut reload = false;
        Panel::top("pg-data-tools")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| reload = self.tools(ui, link, cx));
        if reload {
            self.load_page(link);
        }
        match (&self.conn, &self.meta) {
            (Conn::Failed(e), _) | (_, Meta::Failed(e)) => {
                let e = e.clone();
                ui.vertical_centered(|ui| {
                    ui.add_space(30.0);
                    ui.set_max_width(520.0);
                    ui.colored_label(p.error, tr(e.title));
                    ui.label(&e.detail);
                });
                return out;
            }
            _ if !ready => {
                ui.vertical_centered(|ui| {
                    ui.add_space(30.0);
                    ui.add(Spinner::new());
                });
                return out;
            }
            _ => {}
        }
        Panel::bottom("pg-data-status")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| self.status(ui, link));
        if let Some(error) = &self.error {
            let error = error.clone();
            Panel::bottom("pg-data-error")
                .resizable(true)
                .frame(Frame::new())
                .show(ui, |ui| error_box(ui, &error, false));
        }
        if let Some(viewer) = &mut self.viewer
            && viewer_panel(ui, ("pg-data-viewer", self.id), viewer)
        {
            self.viewer = None;
        }
        self.grid(ui, link);
        self.dialogs(ui, link);
        self.poll_export(link);
        out.pinned = self.pins_changed();
        out
    }

    /// Pinned columns: the saved ones are applied when the columns are known, and it reports if they change.
    fn pins_changed(&mut self) -> Option<(String, Vec<String>)> {
        if self.columns.is_empty() {
            return None;
        }
        if let Some(saved) = self.saved_pins.take() {
            self.table.pinned = saved
                .iter()
                .filter_map(|name| self.columns.iter().position(|c| c.name == *name))
                .collect();
            self.pins_seen = self.table.pinned.clone();
            return None;
        }
        if self.table.pinned == self.pins_seen {
            return None;
        }
        self.pins_seen = self.table.pinned.clone();
        let names = self
            .table
            .pinned
            .iter()
            .filter_map(|c| self.columns.get(*c).map(|c| c.name.clone()))
            .collect();
        Some((self.key(), names))
    }

    /// Top bar. `true` if the page has to be read again.
    fn tools(&mut self, ui: &mut Ui, link: &Link, cx: &AppCx) -> bool {
        let mut reload = false;
        let p = palette(ui);
        let idle = self.running.is_none() && matches!(self.conn, Conn::Ready);
        ui.horizontal(|ui| {
            ui.label(RichText::new(&self.title).strong());
            ui.weak(&self.database);
            ui.separator();
            ui.label("WHERE");
            let field = ui.add(
                TextEdit::singleline(&mut self.filter)
                    .font(theme::mono())
                    .hint_text(tr(i18n::FILTER_HINT))
                    .desired_width(320.0),
            );
            field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "WHERE"));
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if (ui
                .add_enabled(idle, Button::new(tr(i18n::APPLY_FILTER)))
                .clicked()
                || enter)
                && idle
            {
                self.query.filter = self.filter.clone();
                self.query.page = 0;
                self.count = None;
                reload = true;
            }
            if ui
                .add_enabled(idle, Button::new(tr(i18n::REFRESH)))
                .clicked()
            {
                reload = true;
            }
            if self.running.is_some() && ui.button(tr(i18n::CANCEL)).clicked() {
                link.send(PgCmd::Cancel(self.id));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let exportable = idle && self.choosing.is_none();
                if let Some(format) = export_menu(ui, exportable)
                    && let Meta::Ready(meta) = &self.meta
                {
                    // All the rows that pass the filter, in the chosen order, without pages.
                    let all = PageQuery {
                        page_size: 0,
                        ..self.query.clone()
                    };
                    let sql = edit::page_sql(meta, &all);
                    let sql = sql
                        .rsplit_once(" LIMIT ")
                        .map_or(sql.clone(), |(head, _)| head.to_owned());
                    self.choosing = Some(Choosing::start(cx, format, sql));
                }
                if let Some((_, _, since)) = self.running {
                    ui.add(Spinner::new().size(14.0));
                    ui.weak(format!("{:.1} s", since.elapsed().as_secs_f32()));
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                }
            });
        });
        // Editing.
        let Meta::Ready(meta) = &self.meta else {
            return reload;
        };
        let meta = meta.clone();
        let editable = meta.can_edit() && !self.read_only;
        ui.horizontal(|ui| {
            if !editable {
                let why = if self.read_only {
                    tr(i18n::READ_ONLY)
                } else if !meta.editable {
                    tr(i18n::NOT_A_TABLE)
                } else {
                    tr(i18n::NO_PRIMARY_KEY)
                };
                ui.weak(why);
                return;
            }
            if ui
                .add_enabled(idle, Button::new(tr(i18n::ADD_ROW)))
                .clicked()
            {
                self.inserted
                    .push(vec![NewValue::Default; meta.columns.len()]);
                let row = self.rows.len() + self.inserted.len() - 1;
                self.table.list.selected = Some(row);
                self.table.list.scroll.reveal(row);
            }
            let selected = self.table.list.selected;
            let can_delete = selected.is_some_and(|r| r < self.rows.len() + self.inserted.len());
            if ui
                .add_enabled(idle && can_delete, Button::new(tr(i18n::DELETE_ROW)))
                .on_hover_text(tr(i18n::DELETE_ROW_HELP))
                .clicked()
                && let Some(row) = selected
            {
                if row < self.rows.len() {
                    if !self.deleted.remove(&row) {
                        self.deleted.insert(row);
                    }
                } else if row - self.rows.len() < self.inserted.len() {
                    self.inserted.remove(row - self.rows.len());
                }
            }
            let pending = self.edits.len() + self.deleted.len() + self.inserted.len();
            if pending > 0 {
                ui.separator();
                ui.colored_label(
                    p.accent_ink,
                    format!("{} {}", number(pending), tr(i18n::PENDING_CHANGES)),
                );
                if ui
                    .add_enabled(idle, theme::primary_button(ui, tr(i18n::APPLY)))
                    .clicked()
                {
                    let statements = edit::statements(&meta, &self.changes(&meta));
                    let confirm =
                        Confirm::new(tr(i18n::APPLY_TITLE), tr(i18n::APPLY_BODY), tr(i18n::APPLY))
                            .code(statements.join(";\n"));
                    self.preview = Some((confirm, statements));
                }
                if ui
                    .add_enabled(idle, Button::new(tr(i18n::DISCARD)))
                    .clicked()
                {
                    self.clear_changes();
                }
            }
        });
        reload
    }

    /// Pending changes with the read values of each row.
    fn changes(&self, meta: &TableMeta) -> Changes {
        let original = |row: usize| -> Vec<Option<String>> {
            (0..meta.columns.len())
                .map(|c| {
                    self.rows
                        .get(row)
                        .and_then(|r| r.get(c))
                        .and_then(|v| v.as_deref())
                        .map(str::to_owned)
                })
                .collect()
        };
        let mut updates: BTreeMap<usize, Vec<(usize, Option<String>)>> = BTreeMap::new();
        for ((row, column), value) in &self.edits {
            if !self.deleted.contains(row) {
                updates
                    .entry(*row)
                    .or_default()
                    .push((*column, value.clone()));
            }
        }
        Changes {
            updates: updates
                .into_iter()
                .map(|(row, changes)| RowEdit {
                    original: original(row),
                    changes,
                })
                .collect(),
            deletes: self.deleted.iter().map(|r| original(*r)).collect(),
            inserts: self.inserted.clone(),
        }
    }

    fn status(&mut self, ui: &mut Ui, link: &Link) {
        let idle = self.running.is_none();
        let p = palette(ui);
        ui.horizontal(|ui| {
            let first = self.query.page * self.query.page_size;
            if ui
                .add_enabled(idle && self.query.page > 0, Button::new("<"))
                .on_hover_text(tr(i18n::PREVIOUS_PAGE))
                .clicked()
            {
                self.query.page -= 1;
                self.load_page(link);
            }
            ui.label(format!(
                "{}-{}",
                number(first + usize::from(!self.rows.is_empty())),
                number(first + self.rows.len())
            ));
            if ui
                .add_enabled(idle && self.has_next, Button::new(">"))
                .on_hover_text(tr(i18n::NEXT_PAGE))
                .clicked()
            {
                self.query.page += 1;
                self.load_page(link);
            }
            let mut size = self.query.page_size;
            ComboBox::from_id_salt(("pg-page-size", self.id))
                .selected_text(format!("{} / {}", number(size), tr(i18n::PAGE)))
                .show_ui(ui, |ui| {
                    for option in PAGE_SIZES.iter().copied().filter(|s| *s < self.row_limit) {
                        ui.selectable_value(&mut size, option, number(option));
                    }
                });
            if size != self.query.page_size && idle {
                self.query.page_size = size;
                self.query.page = 0;
                self.load_page(link);
            }
            ui.separator();
            match (self.count, &self.meta) {
                (Some(count), _) => {
                    ui.label(i18n::count(
                        count as usize,
                        i18n::AFFECTED_ONE,
                        i18n::AFFECTED,
                    ));
                }
                (None, Meta::Ready(meta)) => {
                    if meta.estimate >= 0 && self.query.filter.trim().is_empty() {
                        ui.weak(format!(
                            "≈ {}",
                            i18n::count(meta.estimate as usize, i18n::AFFECTED_ONE, i18n::AFFECTED)
                        ));
                    }
                    if ui
                        .add_enabled(idle, Button::new(tr(i18n::COUNT_ROWS)))
                        .on_hover_text(tr(i18n::COUNT_ROWS_HELP))
                        .clicked()
                    {
                        let sql = edit::count_sql(meta, &self.query.filter);
                        self.start(link, Work::Count, sql);
                    }
                }
                _ => {}
            }
            if let Some(elapsed) = self.elapsed {
                ui.weak(super::query::elapsed_label(elapsed));
            }
            if let Some((text, error)) = &self.notice {
                ui.colored_label(if *error { p.error } else { p.ok }, text);
            }
        });
    }

    fn grid(&mut self, ui: &mut Ui, link: &Link) {
        let Meta::Ready(meta) = &self.meta else {
            return;
        };
        if self.columns.is_empty() {
            // Before the first page the table's columns are used.
            if self.running.is_some() {
                ui.vertical_centered(|ui| {
                    ui.add_space(20.0);
                    ui.add(Spinner::new());
                });
            }
            return;
        }
        let key = (self.page_run, self.columns.len());
        if self.widths_for != Some(key) {
            let mut widths = table_columns(&self.columns, &self.rows, ui);
            // The table's full type (`varchar(20)`), and the key marked.
            for (c, column) in widths.iter_mut().enumerate() {
                if let Some(info) = meta.columns.get(c) {
                    column.detail = if meta.primary_key.contains(&c) {
                        format!("{} · PK", info.type_name)
                    } else {
                        info.type_name.clone()
                    };
                }
            }
            self.widths = widths;
            self.widths_for = Some(key);
        }
        let sort = self
            .query
            .order
            .map(|(column, descending)| Sort { column, descending });
        let id = Id::unique(("pg-data", self.id, ui.scope_id()));
        let mut widths = std::mem::take(&mut self.widths);
        let mut table = std::mem::take(&mut self.table);
        let source = DataRows { tab: self, meta };
        let event = table.show(ui, id, &mut widths, sort, &source);
        self.widths = widths;
        self.table = table;
        match event {
            Some(TableEvent::Sort(column)) if self.running.is_none() => {
                self.query.order = match self.query.order {
                    Some((c, false)) if c == column => Some((column, true)),
                    Some((c, true)) if c == column => None,
                    _ => Some((column, false)),
                };
                self.query.page = 0;
                self.load_page(link);
            }
            Some(TableEvent::Open { row, column }) => self.open_cell(link, row, column),
            _ => {}
        }
    }

    /// Double click: edit if possible, otherwise view the value.
    pub fn open_cell(&mut self, link: &Link, row: usize, column: usize) {
        let Meta::Ready(meta) = &self.meta else {
            return;
        };
        let editable = meta.can_edit()
            && !self.read_only
            && self.running.is_none()
            && meta.columns.get(column).is_some_and(|c| !c.generated)
            && !self.deleted.contains(&row);
        let current = self.value(row, column);
        let cut =
            current.as_deref().is_some_and(edit::is_cut) || self.big.contains_key(&(row, column));
        if editable && !cut {
            let new_row = row >= self.rows.len();
            let choice = match (&current, new_row) {
                (_, true)
                    if matches!(
                        self.inserted
                            .get(row - self.rows.len())
                            .and_then(|r| r.get(column)),
                        Some(NewValue::Default)
                    ) =>
                {
                    Choice::Default
                }
                (None, _) => Choice::Null,
                _ => Choice::Text,
            };
            self.editing = Some(CellEdit {
                row,
                column,
                text: current.unwrap_or_default(),
                choice,
            });
            return;
        }
        if row >= self.rows.len() {
            return;
        }
        let ticket = (self.id << 32) | self.next_ticket;
        self.next_ticket += 1;
        let info = &self.columns[column];
        let bytea = info.kind == ValueKind::Bytea;
        let value = match self.big.get(&(row, column)) {
            Some(path) => Some(thunderdb_postgres::session::Inspect::File {
                path: path.clone(),
                bytea,
            }),
            None => current.map(|text| thunderdb_postgres::session::Inspect::Text { text, bytea }),
        };
        self.viewer = Some(CellViewer::open(
            link,
            ticket,
            &info.name,
            &info.type_name,
            value,
        ));
    }

    /// Current value of a cell, with the pending changes.
    fn value(&self, row: usize, column: usize) -> Option<String> {
        if row >= self.rows.len() {
            return match self.inserted.get(row - self.rows.len())?.get(column)? {
                NewValue::Text(text) => Some(text.clone()),
                NewValue::Null | NewValue::Default => None,
            };
        }
        if let Some(value) = self.edits.get(&(row, column)) {
            return value.clone();
        }
        self.rows
            .get(row)?
            .get(column)?
            .as_deref()
            .map(str::to_owned)
    }

    fn dialogs(&mut self, ui: &Ui, link: &Link) {
        if let Some((confirm, statements)) = &mut self.preview {
            match confirm.show(ui.ctx()) {
                Some(true) => {
                    let statements = std::mem::take(statements);
                    self.preview = None;
                    let run = self.next_run;
                    self.next_run += 1;
                    self.error = None;
                    self.running = Some((run, Work::Apply, Instant::now()));
                    link.send(PgCmd::Apply {
                        tab: self.id,
                        run,
                        statements,
                    });
                }
                Some(false) => self.preview = None,
                None => {}
            }
        }
        let Some(editing) = &mut self.editing else {
            return;
        };
        let new_row = editing.row >= self.rows.len();
        let name = self
            .columns
            .get(editing.column)
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let mut answer = None;
        let modal = dialog(ui.ctx(), "pg-edit-cell").show(ui.ctx(), |ui| {
            ui.set_width(460.0);
            ui.heading(&name);
            ui.horizontal(|ui| {
                ui.radio_value(&mut editing.choice, Choice::Text, tr(i18n::TEXT));
                ui.radio_value(&mut editing.choice, Choice::Null, "NULL");
                if new_row {
                    ui.radio_value(
                        &mut editing.choice,
                        Choice::Default,
                        tr(i18n::DEFAULT_VALUE),
                    );
                }
            });
            ui.add_enabled(
                editing.choice == Choice::Text,
                TextEdit::multiline(&mut editing.text)
                    .font(theme::mono())
                    .desired_rows(6)
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add(theme::primary_button(ui, tr(i18n::SAVE))).clicked() {
                    answer = Some(true);
                }
                if ui.button(tr(i18n::CANCEL)).clicked() {
                    answer = Some(false);
                }
            });
        });
        if answer.is_none() && modal.should_close() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                if let Some(editing) = self.editing.take() {
                    self.save_cell(editing);
                }
            }
            Some(false) => self.editing = None,
            None => {}
        }
    }

    fn save_cell(&mut self, editing: CellEdit) {
        let CellEdit {
            row,
            column,
            text,
            choice,
        } = editing;
        if row >= self.rows.len() {
            if let Some(cell) = self
                .inserted
                .get_mut(row - self.rows.len())
                .and_then(|r| r.get_mut(column))
            {
                *cell = match choice {
                    Choice::Text => NewValue::Text(text),
                    Choice::Null => NewValue::Null,
                    Choice::Default => NewValue::Default,
                };
            }
            return;
        }
        let value = (choice == Choice::Text).then_some(text);
        let original = self
            .rows
            .get(row)
            .and_then(|r| r.get(column))
            .map(|v| v.as_deref().map(str::to_owned));
        // Going back to the read value removes the change.
        if original.as_ref() == Some(&value) {
            self.edits.remove(&(row, column));
        } else {
            self.edits.insert((row, column), value);
        }
    }

    fn poll_export(&mut self, link: &Link) {
        let Some(choosing) = &mut self.choosing else {
            return;
        };
        let Some(answer) = choosing.poll() else {
            return;
        };
        self.choosing = None;
        let Some((path, format, sql)) = answer else {
            return;
        };
        if self.running.is_some() {
            return;
        }
        let run = self.next_run;
        self.next_run += 1;
        self.notice = None;
        self.running = Some((run, Work::Export, Instant::now()));
        link.send(PgCmd::Export {
            tab: self.id,
            run,
            sql,
            path,
            format,
        });
    }
}

/// Read rows with the pending changes on top, and the new ones at the end.
struct DataRows<'a> {
    tab: &'a DataTab,
    meta: &'a TableMeta,
}

impl TableSource for DataRows<'_> {
    fn rows(&self) -> usize {
        self.tab.rows.len() + self.tab.inserted.len()
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let tab = self.tab;
        let kind = tab.columns.get(column).map(|c| c.kind).unwrap_or_default();
        if row >= tab.rows.len() {
            let value = tab
                .inserted
                .get(row - tab.rows.len())
                .and_then(|r| r.get(column));
            let text = match value {
                Some(NewValue::Text(text)) => super::results::one_line(text),
                Some(NewValue::Null) => "NULL".into(),
                _ => {
                    let default = self
                        .meta
                        .columns
                        .get(column)
                        .and_then(|c| c.default.as_deref());
                    match default {
                        Some(expr) => format!("DEFAULT {expr}").into(),
                        None => "DEFAULT".into(),
                    }
                }
            };
            return Cell {
                text,
                kind: CellKind::Added,
            };
        }
        if tab.deleted.contains(&row) {
            let value = tab.rows[row].get(column).and_then(|v| v.as_deref());
            return Cell {
                text: super::results::one_line(value.unwrap_or("NULL")),
                kind: CellKind::Removed,
            };
        }
        if let Some(value) = tab.edits.get(&(row, column)) {
            return Cell {
                text: value
                    .as_deref()
                    .map_or("NULL".into(), super::results::one_line),
                kind: CellKind::Changed,
            };
        }
        value_cell(tab.rows[row].get(column).and_then(|v| v.as_deref()), kind)
    }

    fn copy_text(&self, row: usize, column: usize) -> String {
        self.tab.value(row, column).unwrap_or_default()
    }
}
