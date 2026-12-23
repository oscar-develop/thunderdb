//! A table's data tab: pages with filter and sort, and editing of rows with a primary
//! key. Changes stay pending until "Apply", which shows the SQL and runs it in
//! a transaction.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{
    Align, Button, Frame, Id, Key, Label, Layout, Margin, Panel, RichText, Role, Spinner, TextEdit,
    Ui, WidgetInfo,
};
use serde::{Deserialize, Serialize};
use thunderdb_core::UiError;
use thunderdb_core::layout::Layout as SavedLayout;
use thunderdb_postgres::edit::{self, Changes, NewValue, PageQuery, RowEdit, TableMeta};
use thunderdb_postgres::export::{ColumnInfo, ValueKind};
use thunderdb_postgres::filter::{self, Condition, Filter, Op, TypeClass};
use thunderdb_postgres::query::{Cells, Statement, TabEvent, TxState};
use thunderdb_postgres::session::PgCmd;

use super::explorer::Link;
use super::query::{Choosing, Conn, error_box, export_menu, export_notice, viewer_panel};
use super::results::{CellViewer, table_columns, value_cell};
use crate::chooser::NoChooser;
use crate::i18n::{self, number, tr};
use crate::registry::AppCx;
use crate::theme::{self, dialog, palette};
use crate::widgets::choice;
use crate::widgets::confirm::Confirm;
use crate::widgets::controls;
use crate::widgets::icons;
use crate::widgets::table::{
    Cell, CellKind, Column, MenuItem, Sort, TableEvent, TableSource, TableState,
};
use crate::widgets::wrap;

/// The buttons that turn the page.
const PAGER: eframe::egui::Vec2 = eframe::egui::vec2(28.0, theme::CONTROL);
const PAGE_SIZES: [usize; 4] = [100, 500, 1_000, 5_000];
/// How long typing must stop before the search runs.
const SEARCH_DELAY: Duration = Duration::from_millis(300);
/// Width of `WHERE` / `AND` / `OR` in front of each condition, so the rows line up.
const CONDITION_PREFIX: f32 = 44.0;

/// An operator's name. Numbers, dates and times use the symbols.
fn op_label(op: Op, class: TypeClass) -> &'static str {
    let ordered = matches!(class, TypeClass::Number | TypeClass::Time);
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
        Op::IsNull => tr(i18n::OP_NULL),
        Op::IsNotNull => tr(i18n::OP_NOT_NULL),
        Op::InList => tr(i18n::OP_IN_LIST),
    }
}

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
    /// Visual filter as it is being edited.
    draft: Filter,
    /// The filter written as SQL, when it's in that mode.
    sql: Option<SqlFilter>,
    /// `WHERE` of the applied filter (visual or SQL), without the search.
    applied: String,
    /// The saved filter is applied before the first page.
    restore: bool,
    /// Filter to save in the profile, pending to be reported (`None` inside: none).
    save_filter: Option<Option<String>>,
    /// Going back to the visual filter loses the written SQL: it must be confirmed.
    leave_sql: Option<Confirm>,
    /// Read the page again as soon as the query being cancelled finishes.
    queued: bool,
    /// Quick search as it's typed, the one in the page, and when the typed one is due.
    search: String,
    searched: String,
    search_due: Option<Instant>,
    /// Count the rows that match the filter once the page has arrived.
    want_count: bool,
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
    /// Pinned and hidden columns, saved by name in the profile.
    pins: Remembered,
    hidden: Remembered,
    /// Read the page again on the next frame (after applying changes).
    reload: bool,
}

/// The filter written by hand, and the SQL it started from: if it hasn't been touched,
/// going back to the visual filter loses nothing.
struct SqlFilter {
    text: String,
    generated: String,
}

/// A table's filter as it's saved in the profile.
#[derive(Default, Serialize, Deserialize)]
struct SavedFilter {
    #[serde(default)]
    filter: Filter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sql: Option<String>,
}

/// A set of columns remembered by name in the profile (pinned, hidden): the saved ones are
/// applied when the columns are known, and changes are reported to be saved.
struct Remembered {
    /// As they were saved, waiting for the columns.
    saved: Option<Vec<String>>,
    seen: BTreeSet<usize>,
}

impl Remembered {
    fn new(saved: Option<&Vec<String>>) -> Self {
        Self {
            saved: saved.cloned(),
            seen: BTreeSet::new(),
        }
    }

    /// The names to save if `current` changed since the last call.
    fn changed(
        &mut self,
        current: &mut BTreeSet<usize>,
        columns: &[ColumnInfo],
    ) -> Option<Vec<String>> {
        if let Some(saved) = self.saved.take() {
            *current = saved
                .iter()
                .filter_map(|name| columns.iter().position(|c| c.name == *name))
                .collect();
            self.seen = current.clone();
            return None;
        }
        if *current == self.seen {
            return None;
        }
        self.seen = current.clone();
        Some(
            current
                .iter()
                .filter_map(|c| columns.get(*c).map(|c| c.name.clone()))
                .collect(),
        )
    }
}

/// Entries of the cell and header menus.
mod menu {
    pub const FILTER: usize = 0;
    pub const EXCLUDE: usize = 1;
    pub const IS_NULL: usize = 2;
    pub const NOT_NULL: usize = 3;
    pub const COPY: usize = 4;
    pub const SORT_ASC: usize = 10;
    pub const SORT_DESC: usize = 11;
    pub const SORT_NONE: usize = 12;
    pub const HIDE: usize = 13;
    pub const SHOW_ALL: usize = 14;
}

/// What the filter bar asks for.
enum FilterAction {
    Apply,
    Clear,
    ToSql,
    ToVisual,
}

/// What changed and has to be saved in the profile's preferences.
pub struct DataOutput {
    pub pinned: Option<(String, Vec<String>)>,
    /// Table and its filter (`None`: without a filter).
    pub filter: Option<(String, Option<String>)>,
    /// Table and its hidden columns.
    pub hidden: Option<(String, Vec<String>)>,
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
        let saved: SavedFilter = layout
            .filters
            .get(&key)
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default();
        Self {
            id,
            pins: Remembered::new(layout.pinned.get(&key)),
            hidden: Remembered::new(layout.hidden.get(&key)),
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
            draft: saved.filter,
            // What was written by hand is kept as it is: going back to the visual filter asks first.
            sql: saved.sql.map(|text| SqlFilter {
                text,
                generated: String::new(),
            }),
            applied: String::new(),
            restore: true,
            save_filter: None,
            leave_sql: None,
            queued: false,
            want_count: false,
            search: String::new(),
            searched: String::new(),
            search_due: None,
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

    #[cfg(test)]
    pub fn draft(&self) -> &Filter {
        &self.draft
    }

    #[cfg(test)]
    pub fn draft_mut(&mut self) -> &mut Filter {
        &mut self.draft
    }

    #[cfg(test)]
    pub fn sql_text(&self) -> Option<&str> {
        self.sql.as_ref().map(|s| s.text.as_str())
    }

    #[cfg(test)]
    pub fn set_sql_text(&mut self, text: &str) {
        if let Some(sql) = &mut self.sql {
            text.clone_into(&mut sql.text);
        }
    }

    #[cfg(test)]
    pub fn count(&self) -> Option<u64> {
        self.count
    }

    #[cfg(test)]
    pub fn page_filter(&self) -> &str {
        &self.query.filter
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
                    let ok = self.error.is_none();
                    if std::mem::take(&mut self.queued) || (work == Work::Apply && ok) {
                        self.reload = true;
                    } else if work == Work::Page
                        && ok
                        && self.count.is_none()
                        && !self.query.filter.trim().is_empty()
                    {
                        self.want_count = true;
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
        self.want_count = false;
        self.viewer = None;
        self.notice = None;
        self.table.list = Default::default();
        self.clear_changes();
        self.page_run = self.start(link, Work::Page, sql);
        self.loaded_once = true;
    }

    /// Reads the page again. If a page or a count is running, it's cancelled first: the
    /// session ignores a new query while another one runs.
    fn request_page(&mut self, link: &Link) {
        match self.running.map(|r| r.1) {
            None => self.load_page(link),
            Some(Work::Page | Work::Count) => {
                if !self.queued {
                    link.send(PgCmd::Cancel(self.id));
                }
                self.queued = true;
            }
            Some(Work::Apply | Work::Export) => {}
        }
    }

    /// Whether a page can be asked for: connected, and neither applying changes nor exporting.
    fn can_query(&self) -> bool {
        matches!(self.conn, Conn::Ready)
            && !matches!(self.running, Some((_, Work::Apply | Work::Export, _)))
    }

    /// Takes the filter as it is now (visual or SQL) as the applied one.
    fn take_filter(&mut self) {
        let Meta::Ready(meta) = &self.meta else {
            return;
        };
        self.applied = match &self.sql {
            Some(sql) => sql.text.trim().to_owned(),
            None => self.draft.sql(meta),
        };
        self.compose();
    }

    /// The page's `WHERE`: the applied filter and the search, both. It goes back to the first
    /// page and forgets the count.
    fn compose(&mut self) {
        let Meta::Ready(meta) = &self.meta else {
            return;
        };
        let search = filter::search_sql(meta, &self.searched);
        self.query.filter = filter::all_of(&[&self.applied, &search]);
        self.query.page = 0;
        self.count = None;
    }

    /// The search, once its delay has passed: the query still running is cancelled.
    fn search_if_due(&mut self, ui: &Ui, link: &Link) {
        let Some(due) = self.search_due else {
            return;
        };
        let now = Instant::now();
        if now < due {
            ui.ctx().request_repaint_after(due - now);
            return;
        }
        self.search_due = None;
        let text = self.search.trim();
        if text != self.searched {
            self.searched = text.to_owned();
            self.compose();
            self.request_page(link);
        }
    }

    fn apply_filter(&mut self, link: &Link) {
        self.take_filter();
        let empty = self.sql.is_none() && self.draft.conditions.is_empty();
        let saved = SavedFilter {
            filter: self.draft.clone(),
            sql: self.sql.as_ref().map(|s| s.text.clone()),
        };
        self.save_filter = Some(if empty {
            None
        } else {
            serde_json::to_string(&saved).ok()
        });
        self.request_page(link);
    }

    pub fn ui(&mut self, ui: &mut Ui, link: &Link, cx: &AppCx) -> DataOutput {
        let mut out = DataOutput {
            pinned: None,
            filter: None,
            hidden: None,
        };
        if std::mem::take(&mut self.reload) {
            self.load_page(link);
        }
        let ready = matches!(self.conn, Conn::Ready) && matches!(self.meta, Meta::Ready(_));
        if ready && !self.loaded_once && self.running.is_none() {
            if std::mem::take(&mut self.restore) {
                self.take_filter();
            }
            self.load_page(link);
        }
        if ready {
            self.search_if_due(ui, link);
        }
        if self.want_count
            && self.running.is_none()
            && let Meta::Ready(meta) = &self.meta
        {
            self.want_count = false;
            let sql = edit::count_sql(meta, &self.query.filter);
            self.start(link, Work::Count, sql);
        }
        let p = palette(ui);
        let margin = Margin::symmetric(10, 6);
        Panel::top("pg-data-tools")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| self.tools(ui, link, cx));
        out.filter = self.save_filter.take().map(|f| (self.key(), f));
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
        if !self.columns.is_empty() {
            let key = self.key();
            out.pinned = self
                .pins
                .changed(&mut self.table.pinned, &self.columns)
                .map(|names| (key.clone(), names));
            out.hidden = self
                .hidden
                .changed(&mut self.table.hidden, &self.columns)
                .map(|names| (key, names));
        }
        out
    }

    /// Top bar: the table, the filter and the editing buttons.
    fn tools(&mut self, ui: &mut Ui, link: &Link, cx: &AppCx) {
        let p = palette(ui);
        let idle = self.running.is_none() && matches!(self.conn, Conn::Ready);
        let can_query = self.can_query();
        ui.horizontal(|ui| {
            ui.label(RichText::new(&self.title).font(crate::theme::semibold(13.5)));
            ui.weak(&self.database);
            ui.separator();
            self.search_box(ui);
            if ui
                .add_enabled(can_query, Button::new(tr(i18n::REFRESH)))
                .clicked()
            {
                self.request_page(link);
            }
            if self.running.is_some() && ui.button(tr(i18n::CANCEL)).clicked() {
                self.queued = false;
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
        let Meta::Ready(meta) = &self.meta else {
            return;
        };
        let meta = meta.clone();
        self.filter_bar(ui, link, &meta);
        // Editing.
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
    }

    /// Quick search in the text columns. It runs a moment after typing stops, or with Enter.
    fn search_box(&mut self, ui: &mut Ui) {
        let searchable = match &self.meta {
            Meta::Ready(meta) => !filter::search_columns(meta).is_empty(),
            _ => false,
        };
        let field = ui
            .add_enabled_ui(searchable, |ui| {
                let hint = tr(i18n::SEARCH_TEXT_HINT);
                controls::search_field(ui, &mut self.search, hint, 250.0)
            })
            .inner;
        field.widget_info(|| {
            WidgetInfo::labeled(Role::TextInput, searchable, tr(i18n::SEARCH_TEXT_HINT))
        });
        let field = if searchable {
            field.on_hover_text(tr(i18n::SEARCH_TEXT_HELP))
        } else {
            field.on_disabled_hover_text(tr(i18n::NO_TEXT_COLUMNS))
        };
        if field.changed() {
            // Emptied, everything is back at once.
            let wait = if self.search.is_empty() {
                Duration::ZERO
            } else {
                SEARCH_DELAY
            };
            self.search_due = Some(Instant::now() + wait);
        }
        if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            self.search_due = Some(Instant::now());
        }
    }

    /// The filter: rows of conditions, or a `WHERE` written by hand.
    fn filter_bar(&mut self, ui: &mut Ui, link: &Link, meta: &TableMeta) {
        // Taken out while drawing so the rest of the tab can be read.
        let mut draft = std::mem::take(&mut self.draft);
        let mut sql = self.sql.take();
        let action = match &mut sql {
            Some(sql) => self.sql_filter(ui, sql),
            None => self.visual_filter(ui, meta, &mut draft),
        };
        self.draft = draft;
        self.sql = sql;
        match action {
            Some(FilterAction::Apply) => self.apply_filter(link),
            Some(FilterAction::Clear) => {
                self.draft = Filter::default();
                self.sql = None;
                self.apply_filter(link);
            }
            Some(FilterAction::ToSql) => {
                let generated = self.draft.sql(meta);
                self.sql = Some(SqlFilter {
                    text: generated.clone(),
                    generated,
                });
            }
            Some(FilterAction::ToVisual) => {
                let untouched = self
                    .sql
                    .as_ref()
                    .is_none_or(|s| s.text.trim() == s.generated.trim());
                if untouched {
                    self.leave_sql(link);
                } else {
                    self.leave_sql = Some(Confirm::new(
                        tr(i18n::LEAVE_SQL_TITLE),
                        tr(i18n::LEAVE_SQL_BODY),
                        tr(i18n::LEAVE_SQL),
                    ));
                }
            }
            None => {}
        }
    }

    /// Back to the visual filter. The page is read again only if the filter changes.
    fn leave_sql(&mut self, link: &Link) {
        self.sql = None;
        if let Meta::Ready(meta) = &self.meta
            && self.draft.sql(meta) != self.applied
        {
            self.apply_filter(link);
        }
    }

    fn sql_filter(&self, ui: &mut Ui, sql: &mut SqlFilter) -> Option<FilterAction> {
        let mut action = None;
        let can_query = self.can_query();
        ui.horizontal(|ui| {
            ui.add_sized(
                [CONDITION_PREFIX, 20.0],
                Label::new(RichText::new("WHERE").monospace().weak()),
            );
            let field = ui.add(
                TextEdit::singleline(&mut sql.text)
                    .font(theme::mono())
                    .align(eframe::egui::Align2::LEFT_CENTER)
                    .hint_text(tr(i18n::FILTER_HINT))
                    .desired_width(420.0),
            );
            field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "WHERE"));
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let pending = sql.text.trim() != self.applied;
            let button = if pending {
                theme::primary_button(ui, tr(i18n::APPLY_FILTER))
            } else {
                Button::new(tr(i18n::APPLY_FILTER))
            };
            if (ui.add_enabled(can_query, button).clicked() || enter) && can_query {
                action = Some(FilterAction::Apply);
            }
            if (!sql.text.trim().is_empty() || !self.applied.is_empty())
                && ui
                    .add_enabled(can_query, Button::new(tr(i18n::CLEAR_FILTER)))
                    .clicked()
            {
                action = Some(FilterAction::Clear);
            }
            if ui.link(tr(i18n::VISUAL_FILTER)).clicked() {
                action = Some(FilterAction::ToVisual);
            }
            self.count_label(ui);
        });
        action
    }

    fn visual_filter(
        &self,
        ui: &mut Ui,
        meta: &TableMeta,
        draft: &mut Filter,
    ) -> Option<FilterAction> {
        let mut action = None;
        let can_query = self.can_query();
        let any = draft.any;
        let mut remove = None;
        for (i, condition) in draft.conditions.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let joiner = match (i, any) {
                    (0, _) => "WHERE",
                    (_, true) => "OR",
                    (_, false) => "AND",
                };
                ui.add_sized(
                    [CONDITION_PREFIX, 20.0],
                    Label::new(RichText::new(joiner).monospace().weak()),
                );
                if self.condition_row(ui, meta, i, condition) {
                    action = Some(FilterAction::Apply);
                }
                if icons::icon_button(ui, &icons::CLOSE, tr(i18n::REMOVE_CONDITION)).clicked() {
                    remove = Some(i);
                }
                if !condition.is_complete(meta) {
                    ui.weak(RichText::new(tr(i18n::INCOMPLETE)).small());
                }
            });
        }
        if let Some(i) = remove {
            draft.conditions.remove(i);
            // Without conditions left, the table goes back to showing everything.
            if draft.conditions.is_empty() && !self.applied.is_empty() {
                action = Some(FilterAction::Apply);
            }
        }
        // The row wraps when it is too long, as with a large zoom or a long translation.
        wrap::row(ui, |ui| {
            if ui
                .button(format!("+ {}", tr(i18n::ADD_CONDITION)))
                .clicked()
            {
                // On the column selected in the table, which is likely the one of interest.
                let column = self.table.column.min(meta.columns.len().saturating_sub(1));
                draft.conditions.push(Condition::new(meta, column));
            }
            if draft.conditions.len() > 1 {
                wrap::together(ui, "match", |ui| {
                    ui.label(tr(i18n::MATCH));
                    let kinds = [(false, tr(i18n::MATCH_ALL)), (true, tr(i18n::MATCH_ANY))];
                    controls::segmented(ui, "any", &mut draft.any, &kinds);
                });
            }
            if !draft.conditions.is_empty() {
                let pending = draft.sql(meta) != self.applied;
                let button = if pending {
                    theme::primary_button(ui, tr(i18n::APPLY_FILTER))
                } else {
                    Button::new(tr(i18n::APPLY_FILTER))
                };
                if ui.add_enabled(can_query, button).clicked() {
                    action = Some(FilterAction::Apply);
                }
            }
            if (!draft.conditions.is_empty() || !self.applied.is_empty())
                && ui
                    .add_enabled(can_query, Button::new(tr(i18n::CLEAR_FILTER)))
                    .clicked()
            {
                action = Some(FilterAction::Clear);
            }
            if ui
                .link(tr(i18n::WRITE_SQL))
                .on_hover_text(tr(i18n::WRITE_SQL_HELP))
                .clicked()
            {
                action = Some(FilterAction::ToSql);
            }
            self.count_label(ui);
        });
        // Enter in a value applies, if nothing is running that can't be interrupted.
        action.filter(|a| !matches!(a, FilterAction::Apply) || can_query)
    }

    /// `[column] [operator] [value]`. `true` if Enter was pressed in a value.
    fn condition_row(
        &self,
        ui: &mut Ui,
        meta: &TableMeta,
        index: usize,
        condition: &mut Condition,
    ) -> bool {
        let names: Vec<&str> = meta.columns.iter().map(|c| c.name.as_str()).collect();
        let current = names.iter().position(|name| *name == condition.column);
        let (_, picked) = choice::Choice::new(
            ("pg-filter-column", self.id, index),
            condition.column.as_str(),
        )
        .width(150.0)
        .show(ui, &names, current);
        if let Some(i) = picked {
            condition.column.clone_from(&meta.columns[i].name);
        }
        let class = filter::column_class(meta, &condition.column);
        let ops = Op::for_class(class);
        if !ops.contains(&condition.op) {
            condition.op = ops[0];
        }
        let labels: Vec<&str> = ops.iter().map(|op| op_label(*op, class)).collect();
        let current = ops.iter().position(|op| *op == condition.op);
        let (_, picked) = choice::Choice::new(
            ("pg-filter-op", self.id, index),
            op_label(condition.op, class),
        )
        .width(130.0)
        .show(ui, &labels, current);
        if let Some(i) = picked {
            condition.op = ops[i];
        }
        let mut enter = false;
        let mut value = |ui: &mut Ui, text: &mut String, hint: &str| {
            let field = ui.add(
                TextEdit::singleline(text)
                    .hint_text(hint)
                    .desired_width(170.0),
            );
            field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, tr(i18n::VALUE_HINT)));
            enter |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        };
        match condition.op.values() {
            // The space of the value is kept, so the cross of every row lines up.
            0 => {
                ui.add_visible(
                    false,
                    TextEdit::singleline(&mut String::new()).desired_width(170.0),
                );
            }
            2 => {
                value(ui, &mut condition.value, tr(i18n::VALUE_HINT));
                ui.label(tr(i18n::AND_WORD));
                value(ui, &mut condition.value2, tr(i18n::VALUE_HINT));
            }
            _ if condition.op == Op::InList => {
                value(ui, &mut condition.value, tr(i18n::LIST_HINT));
            }
            _ => value(ui, &mut condition.value, tr(i18n::VALUE_HINT)),
        }
        enter
    }

    /// How many rows match the filter, once counted.
    fn count_label(&self, ui: &mut Ui) {
        if self.query.filter.trim().is_empty() {
            return;
        }
        ui.separator();
        match (self.count, self.running) {
            (Some(count), _) => {
                ui.label(i18n::count(
                    count as usize,
                    i18n::MATCHING_ONE,
                    i18n::MATCHING,
                ));
            }
            (None, Some((_, Work::Count, _))) => {
                ui.add(Spinner::new().size(12.0));
                ui.weak(tr(i18n::COUNTING));
            }
            _ => {}
        }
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
        // A count running in the background doesn't stop moving through the pages: it's cancelled.
        let idle = matches!(self.running.map(|r| r.1), None | Some(Work::Count));
        let p = palette(ui);
        ui.horizontal(|ui| {
            let first = self.query.page * self.query.page_size;
            if ui
                .add_enabled(
                    idle && self.query.page > 0,
                    Button::new("<").min_size(PAGER),
                )
                .on_hover_text(tr(i18n::PREVIOUS_PAGE))
                .clicked()
            {
                self.query.page -= 1;
                self.request_page(link);
            }
            ui.label(format!(
                "{}-{}",
                number(first + usize::from(!self.rows.is_empty())),
                number(first + self.rows.len())
            ));
            if ui
                .add_enabled(idle && self.has_next, Button::new(">").min_size(PAGER))
                .on_hover_text(tr(i18n::NEXT_PAGE))
                .clicked()
            {
                self.query.page += 1;
                self.request_page(link);
            }
            let mut size = self.query.page_size;
            let sizes: Vec<(usize, String)> = PAGE_SIZES
                .iter()
                .copied()
                .filter(|s| *s < self.row_limit || *s == size)
                .map(|n| (n, format!("{} / {}", number(n), tr(i18n::PAGE))))
                .collect();
            controls::select(ui, "pg-page-size", None, &mut size, &sizes);
            if size != self.query.page_size && idle {
                self.query.page_size = size;
                self.query.page = 0;
                self.request_page(link);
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
                        .add_enabled(self.running.is_none(), Button::new(tr(i18n::COUNT_ROWS)))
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
            let hidden = self.table.hidden.len();
            if hidden > 0
                && ui
                    .link(i18n::count(
                        hidden,
                        i18n::HIDDEN_COLUMN,
                        i18n::HIDDEN_COLUMNS,
                    ))
                    .on_hover_text(tr(i18n::SHOW_ALL_COLUMNS))
                    .clicked()
            {
                self.table.hidden.clear();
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
        let source = DataRows {
            tab: self,
            meta,
            hidden: table.hidden.len(),
        };
        let event = table.show(ui, id, &mut widths, sort, &source);
        self.widths = widths;
        self.table = table;
        match event {
            Some(TableEvent::Sort(column))
                if matches!(self.running.map(|r| r.1), None | Some(Work::Count)) =>
            {
                self.query.order = match self.query.order {
                    Some((c, false)) if c == column => Some((column, true)),
                    Some((c, true)) if c == column => None,
                    _ => Some((column, false)),
                };
                self.query.page = 0;
                self.request_page(link);
            }
            Some(TableEvent::Open { row, column }) => self.open_cell(link, row, column),
            Some(TableEvent::CellMenu { row, column, item }) => {
                if item == menu::COPY {
                    ui.ctx()
                        .copy_text(self.value(row, column).unwrap_or_default());
                } else {
                    self.filter_by_cell(link, row, column, item);
                }
            }
            Some(TableEvent::HeaderMenu { column, item }) => self.header_action(link, column, item),
            _ => {}
        }
    }

    /// "Filter by this value" and the like: one more condition, applied at once.
    pub fn filter_by_cell(&mut self, link: &Link, row: usize, column: usize, item: usize) {
        let Meta::Ready(meta) = &self.meta else {
            return;
        };
        let Some(read) = self
            .rows
            .get(row)
            .map(|r| r.get(column).and_then(|v| v.as_deref()))
        else {
            return;
        };
        let (value, exclude) = match item {
            menu::FILTER => (read, false),
            menu::EXCLUDE => (read, true),
            menu::IS_NULL => (None, false),
            menu::NOT_NULL => (None, true),
            _ => return,
        };
        let Some(condition) = Condition::matching(meta, column, value, exclude) else {
            return;
        };
        let Some(sql) = condition.sql(meta) else {
            return;
        };
        match &mut self.sql {
            // What was written by hand is kept: the condition is added to it.
            Some(written) if written.text.trim() != written.generated.trim() => {
                written.text = filter::all_of(&[&written.text, &sql]);
            }
            _ => {
                self.sql = None;
                if self.draft.any && self.draft.conditions.len() > 1 {
                    // With OR one more condition would show more rows, not fewer: the ones
                    // shown AND the new one, which only SQL can say.
                    let generated = self.draft.sql(meta);
                    self.sql = Some(SqlFilter {
                        text: filter::all_of(&[&generated, &sql]),
                        generated,
                    });
                } else {
                    self.draft.any = false;
                    if !self.draft.conditions.contains(&condition) {
                        self.draft.conditions.push(condition);
                    }
                }
            }
        }
        self.apply_filter(link);
    }

    fn header_action(&mut self, link: &Link, column: usize, item: usize) {
        let order = match item {
            menu::SORT_ASC => Some((column, false)),
            menu::SORT_DESC => Some((column, true)),
            menu::SORT_NONE => None,
            menu::HIDE => {
                self.table.hidden.insert(column);
                return;
            }
            menu::SHOW_ALL => {
                self.table.hidden.clear();
                return;
            }
            _ => return,
        };
        self.query.order = order;
        self.query.page = 0;
        self.request_page(link);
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
        if let Some(confirm) = &mut self.leave_sql {
            match confirm.show(ui.ctx()) {
                Some(true) => {
                    self.leave_sql = None;
                    self.leave_sql(link);
                }
                Some(false) => self.leave_sql = None,
                None => {}
            }
        }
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
                let choices = [
                    (Choice::Text, tr(i18n::TEXT)),
                    (Choice::Null, "NULL"),
                    (Choice::Default, tr(i18n::DEFAULT_VALUE)),
                ];
                let shown = if new_row { &choices[..] } else { &choices[..2] };
                controls::segmented(ui, "kind", &mut editing.choice, shown);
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
                if ui.add(theme::primary_button(ui, tr(i18n::SAVE))).clicked()
                    || theme::enter_submits(ui)
                {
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
        let (path, format, sql) = match answer {
            Ok(Some(chosen)) => chosen,
            Ok(None) => return,
            Err(NoChooser) => {
                self.notice = Some((tr(i18n::NO_FILE_CHOOSER).to_owned(), true));
                return;
            }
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
    /// Hidden columns: the table state is out of the tab while it is drawn.
    hidden: usize,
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

    /// Filter by the value as it was read. New rows and cut values can't be filtered by.
    fn cell_menu(&self, row: usize, column: usize) -> Vec<MenuItem> {
        let tab = self.tab;
        let read = tab
            .rows
            .get(row)
            .map(|r| r.get(column).and_then(|v| v.as_deref()));
        let usable = |value: &str| !edit::is_cut(value) && !tab.big.contains_key(&(row, column));
        let mut items = match read {
            Some(None) => vec![
                MenuItem::new(menu::IS_NULL, tr(i18n::MENU_IS_NULL)),
                MenuItem::new(menu::NOT_NULL, tr(i18n::MENU_NOT_NULL)),
            ],
            Some(Some(value)) => {
                let can = usable(value);
                vec![
                    MenuItem::new(menu::FILTER, tr(i18n::FILTER_BY_VALUE)).enabled(can),
                    MenuItem::new(menu::EXCLUDE, tr(i18n::EXCLUDE_VALUE)).enabled(can),
                ]
            }
            None => vec![
                MenuItem::new(menu::FILTER, tr(i18n::FILTER_BY_VALUE)).enabled(false),
                MenuItem::new(menu::EXCLUDE, tr(i18n::EXCLUDE_VALUE)).enabled(false),
            ],
        };
        let can_query = tab.can_query();
        for item in &mut items {
            item.enabled &= can_query;
        }
        items.push(MenuItem::new(menu::COPY, tr(i18n::COPY_VALUE)).separated());
        items
    }

    fn header_menu(&self, column: usize) -> Vec<MenuItem> {
        let tab = self.tab;
        let can = matches!(tab.running.map(|r| r.1), None | Some(Work::Count));
        let order = tab.query.order;
        let shown = tab.columns.len().saturating_sub(self.hidden);
        let mut items = vec![
            MenuItem::new(menu::SORT_ASC, tr(i18n::SORT_ASC))
                .enabled(can && order != Some((column, false))),
            MenuItem::new(menu::SORT_DESC, tr(i18n::SORT_DESC))
                .enabled(can && order != Some((column, true))),
            MenuItem::new(menu::SORT_NONE, tr(i18n::SORT_NONE))
                .enabled(can && order.is_some_and(|(c, _)| c == column)),
            // The last visible column stays: a table without columns explains nothing.
            MenuItem::new(menu::HIDE, tr(i18n::HIDE_COLUMN))
                .enabled(shown > 1)
                .separated(),
        ];
        if self.hidden > 0 {
            items.push(MenuItem::new(menu::SHOW_ALL, tr(i18n::SHOW_ALL_COLUMNS)));
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::sync::Arc;
    use thunderdb_core::link::{WorkerLink, link};
    use thunderdb_postgres::edit::MetaColumn;
    use thunderdb_postgres::session::PgEvt;

    type State = (DataTab, Link, AppCx);

    fn meta() -> TableMeta {
        let column = |name: &str, type_name: &str| MetaColumn {
            name: name.into(),
            type_name: type_name.into(),
            nullable: true,
            ..MetaColumn::default()
        };
        TableMeta {
            schema: "public".into(),
            name: "t".into(),
            columns: vec![column("id", "integer"), column("nombre", "text")],
            primary_key: vec![0],
            editable: true,
            estimate: 10,
        }
    }

    /// What the tab has asked of the session so far: the SQL of each run, and `cancel`.
    fn sent(worker: &mut WorkerLink<PgCmd, PgEvt>) -> Vec<(u64, String)> {
        std::iter::from_fn(|| worker.try_recv())
            .filter_map(|r| match r.cmd {
                PgCmd::Run {
                    run, statements, ..
                } => Some((run, statements[0].sql.clone())),
                PgCmd::Cancel(_) => Some((u64::MAX, "cancel".to_owned())),
                _ => None,
            })
            .collect()
    }

    fn finish(h: &mut Harness<'_, State>, run: u64) {
        h.state_mut().0.event(TabEvent::Finished {
            run,
            elapsed: Duration::ZERO,
        });
        h.run_steps(2);
    }

    /// Finishes a filtered page, and the count of its rows that follows it.
    fn finish_counting(
        h: &mut Harness<'_, State>,
        worker: &mut WorkerLink<PgCmd, PgEvt>,
        run: u64,
    ) {
        finish(h, run);
        let count = sent(worker);
        assert_eq!(count.len(), 1, "{count:?}");
        assert!(count[0].1.starts_with("SELECT count(*)"), "{count:?}");
        finish(h, count[0].0);
    }

    /// Steps until the tab sends something, for at most 20 s.
    fn wait_for(
        h: &mut Harness<'_, State>,
        worker: &mut WorkerLink<PgCmd, PgEvt>,
    ) -> Vec<(u64, String)> {
        let limit = Instant::now() + Duration::from_secs(20);
        loop {
            h.step();
            let sent = sent(worker);
            if !sent.is_empty() {
                return sent;
            }
            assert!(Instant::now() < limit, "nothing was sent");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_search_waits_for_typing_to_stop_and_cancels_the_page_running() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let cx = AppCx {
            runtime: runtime.handle().clone(),
            waker: Arc::new(|| {}),
        };
        let (ui_link, mut worker) = link(64, Arc::new(|| {}));
        let mut tab = DataTab::new(
            1,
            "db".into(),
            "public.t".into(),
            false,
            10_000,
            &SavedLayout::default(),
        );
        tab.event(TabEvent::Connected("db".into()));
        tab.meta(Ok(meta()));
        let mut h = Harness::builder()
            .with_size(eframe::egui::vec2(1000.0, 500.0))
            .build_ui_state(
                |ui, (tab, link, cx): &mut State| {
                    crate::theme::install(ui.ctx());
                    tab.ui(ui, link, cx);
                },
                (tab, ui_link, cx),
            );
        h.run_steps(2);
        let first = sent(&mut worker);
        assert_eq!(first.len(), 1);
        assert!(!first[0].1.contains("WHERE"), "{first:?}");

        // Typed while the first page is still running: nothing until typing stops,
        // then the page running is cancelled, and the search only goes once it has finished.
        let search = h.get_by_label(tr(i18n::SEARCH_TEXT_HINT));
        search.focus();
        search.type_text("an");
        h.run_steps(2);
        assert!(sent(&mut worker).is_empty());
        assert_eq!(wait_for(&mut h, &mut worker), [(u64::MAX, "cancel".into())]);
        finish(&mut h, first[0].0);
        let searched = sent(&mut worker);
        assert_eq!(searched.len(), 1);
        assert!(
            searched[0].1.contains(r"WHERE nombre ~* E'[a\\u00e0"),
            "{searched:?}"
        );
        finish_counting(&mut h, &mut worker, searched[0].0);

        // Several keys in a row make a single search, with all of them.
        h.get_by_label(tr(i18n::SEARCH_TEXT_HINT)).type_text("_");
        h.step();
        h.get_by_label(tr(i18n::SEARCH_TEXT_HINT)).type_text("x");
        h.step();
        let last = wait_for(&mut h, &mut worker);
        assert_eq!(last.len(), 1, "{last:?}");
        assert!(last[0].1.contains("_x'"), "{last:?}");
        finish_counting(&mut h, &mut worker, last[0].0);
        h.run_steps(30);
        assert!(sent(&mut worker).is_empty());

        // Clearing it shows every row again.
        h.get_by_label(tr(i18n::CLEAR_SEARCH)).click();
        let cleared = wait_for(&mut h, &mut worker);
        assert!(!cleared[0].1.contains("WHERE"), "{cleared:?}");
    }
}
