//! Query tab: SQL editor with autocomplete and the results of the last run.

use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{
    Align, Area, Button, Frame, Id, Key, Layout, Margin, Modifiers, Order, Panel, RichText, Role,
    ScrollArea, Sense, Spinner, Ui, WidgetInfo, vec2,
};
use thunderdb_core::UiError;
use thunderdb_core::history::History;
use thunderdb_core::layout::Layout as Prefs;
use thunderdb_postgres::analyze::{self, Danger};
use thunderdb_postgres::complete::{self, Catalog, Completion, SuggestionKind};
use thunderdb_postgres::explain;
use thunderdb_postgres::export::Format;
use thunderdb_postgres::query::{Statement, TabEvent, TxState};
use thunderdb_postgres::session::PgCmd;
use thunderdb_postgres::sql::{self, Highlight};
use tokio::sync::oneshot;

use super::explorer::Link;
use super::results::{CellViewer, Output, ResultRows, plan_ui, table_columns};
use crate::chooser::{self, Answer, NoChooser};
use crate::i18n::{self, number, tr};
use crate::registry::AppCx;
use crate::theme::{self, palette};
use crate::widgets::autoclose;
use crate::widgets::choice::Choice;
use crate::widgets::confirm::Confirm;
use crate::widgets::controls;
use crate::widgets::editor::{self, CodeEditor, Style, byte_index};
use crate::widgets::icons;
use crate::widgets::saved::{self, Pick};
use crate::widgets::table::{Column, TableEvent, TableState};

/// Suggestions computed; a few are shown and the rest with the wheel.
/// Key of the pinned queries in the profile's preferences.
const PG_SAVED: &str = "pg.sql";
const MAX_SUGGESTIONS: usize = 200;
const POPUP_ROWS: usize = 10;
const SAVEPOINT: &str = "thunderdb_explain";

pub enum Conn {
    Connecting,
    Ready,
    Failed(UiError),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Query,
    More,
    Export,
}

struct Running {
    run: u64,
    since: Instant,
    work: Work,
    /// Rows written, when exporting.
    exported: u64,
}

struct Popup {
    completion: Completion,
    selected: usize,
    explicit: bool,
}

/// Run waiting for confirmation.
struct Pending {
    confirm: Confirm,
    statements: Vec<Statement>,
    ran: Option<String>,
}

/// Export waiting for the file to be chosen.
pub struct Choosing {
    answer: oneshot::Receiver<Answer>,
    format: Format,
    sql: String,
}

/// The file chosen for an export, with its format and its query.
type Chosen = (PathBuf, Format, String);

impl Choosing {
    /// Opens the save dialog in the background.
    pub fn start(cx: &AppCx, format: Format, sql: String) -> Self {
        let (tx, rx) = oneshot::channel();
        let waker = cx.waker.clone();
        let name = format!("{}.{}", tr(i18n::RESULT_FILE), format.extension());
        cx.runtime.spawn(async move {
            let file = chooser::dialog(None, &name)
                .await
                .add_filter(format.extension().to_uppercase(), &[format.extension()])
                .save_file()
                .await;
            let _ = tx.send(chooser::answer_to_save(file, &name).await);
            waker();
        });
        Self {
            answer: rx,
            format,
            sql,
        }
    }

    /// `Some(Ok(Some(…)))` with the chosen file; `Some(Ok(None))` if it was cancelled.
    pub fn poll(&mut self) -> Option<Result<Option<Chosen>, NoChooser>> {
        match self.answer.try_recv() {
            Ok(Ok(Some(path))) => {
                Some(Ok(Some((path, self.format, std::mem::take(&mut self.sql)))))
            }
            Ok(Err(e)) => Some(Err(e)),
            Err(oneshot::error::TryRecvError::Empty) => None,
            Ok(Ok(None)) | Err(_) => Some(Ok(None)),
        }
    }
}

pub struct QueryTab {
    pub id: u64,
    pub title: String,
    pub database: String,
    editor: CodeEditor,
    pub conn: Conn,
    running: Option<Running>,
    next_run: u64,
    /// Run the visible results belong to.
    results_run: u64,
    /// Statements of the last run, in order.
    sent: Vec<Statement>,
    pub results: Vec<Output>,
    shown: usize,
    total: Option<Duration>,
    reconnected: bool,
    popup: Option<Popup>,
    /// Cursor position and selection, in bytes, from the last frame.
    cursor: usize,
    selection: Range<usize>,
    /// Selection to apply on the next frame (an error, an inserted text).
    pending_select: Option<Range<usize>>,
    pub table: TableState,
    columns: Vec<Column>,
    /// Which result the columns were computed for.
    columns_for: Option<(u64, usize, usize, bool)>,
    pub tx: TxState,
    autocommit: bool,
    viewer: Option<CellViewer>,
    next_ticket: u64,
    pending: Option<Pending>,
    choosing: Option<Choosing>,
    /// Last notice (export finished…) and whether it's an error.
    notice: Option<(String, bool)>,
    /// With a plan in view: show the rows instead of the tree.
    plan_as_rows: bool,
}

/// What the tab needs from the rest of the connection to draw itself.
pub struct TabContext<'a> {
    pub catalog: Option<&'a Catalog>,
    pub databases: &'a [String],
    pub history: &'a History,
    pub read_only: bool,
    pub cx: &'a AppCx,
}

/// What happened in the tab and affects the rest of the connection.
#[derive(Default)]
pub struct TabOutput {
    /// Text that was run, for the history.
    pub ran: Option<String>,
    /// Chosen database.
    pub database: Option<String>,
}

impl QueryTab {
    pub fn new(id: u64, number: usize, database: String) -> Self {
        Self {
            id,
            title: format!("{} {number}", tr(i18n::QUERY)),
            database,
            editor: CodeEditor::new(String::new(), highlight_sql),
            conn: Conn::Connecting,
            running: None,
            next_run: 0,
            results_run: u64::MAX,
            sent: Vec::new(),
            results: Vec::new(),
            shown: 0,
            total: None,
            reconnected: false,
            popup: None,
            cursor: 0,
            selection: 0..0,
            // The editor gets focus when the tab opens.
            pending_select: Some(0..0),
            table: TableState::default(),
            columns: Vec::new(),
            columns_for: None,
            tx: TxState::Idle,
            autocommit: true,
            viewer: None,
            next_ticket: 0,
            pending: None,
            choosing: None,
            notice: None,
            plan_as_rows: false,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    pub fn is_connecting(&self) -> bool {
        matches!(self.conn, Conn::Connecting)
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

    pub fn event(&mut self, event: TabEvent) {
        let current = |run: u64, this: &Self| this.running.as_ref().is_some_and(|r| r.run == run);
        match event {
            TabEvent::Connecting(database) => {
                self.database = database;
                self.conn = Conn::Connecting;
            }
            TabEvent::Connected(database) => {
                self.database = database;
                self.conn = Conn::Ready;
            }
            TabEvent::Failed(e) => self.conn = Conn::Failed(e),
            TabEvent::Reconnected => {
                self.conn = Conn::Ready;
                self.reconnected = true;
            }
            TabEvent::Columns {
                run,
                statement,
                columns,
            } if current(run, self) => {
                self.output(statement).columns = columns;
                self.shown = statement;
            }
            TabEvent::Rows {
                run,
                statement,
                rows,
                big,
            } if current(run, self) => {
                let output = self.output(statement);
                output.rows.extend(rows);
                for cell in big {
                    output.big.insert((cell.row, cell.column), cell.path);
                }
            }
            TabEvent::Done {
                run,
                statement,
                count,
                kept,
                more,
                elapsed,
            } if current(run, self) => {
                let output = self.output(statement);
                output.count = count;
                output.kept = kept;
                output.more = more;
                output.elapsed = Some(elapsed);
            }
            TabEvent::Plan {
                run,
                statement,
                plan,
            } if current(run, self) => self.output(statement).plan = Some(plan),
            TabEvent::Error {
                run,
                statement,
                error,
            } if current(run, self) => {
                let in_editor = self.running.as_ref().is_some_and(|r| r.work == Work::Query);
                if in_editor && let Some(at) = error.position {
                    self.pending_select = Some(at..token_end(&self.editor.text, at));
                }
                self.output(statement).error = Some(error);
                self.shown = statement;
            }
            TabEvent::Unpaused { run } if run == self.results_run => {
                for output in &mut self.results {
                    output.more = false;
                }
            }
            TabEvent::Tx(state) => self.tx = state,
            TabEvent::Exporting { run, rows } if current(run, self) => {
                if let Some(running) = &mut self.running {
                    running.exported = rows;
                }
            }
            TabEvent::Exported { run, path, result } if current(run, self) => {
                self.notice = Some(export_notice(&path, result));
            }
            TabEvent::Finished { run, elapsed } if current(run, self) => {
                let work = self.running.take().map(|r| r.work);
                if work == Some(Work::Query) {
                    self.total = Some(elapsed);
                    // What matters most: the error, or the last result with rows.
                    if !self.results.iter().any(|o| o.error.is_some())
                        && let Some(last) = self.results.iter().rposition(|o| !o.columns.is_empty())
                    {
                        self.shown = last;
                    }
                }
            }
            _ => {}
        }
    }

    fn output(&mut self, statement: usize) -> &mut Output {
        while self.results.len() <= statement {
            let sql = self
                .sent
                .get(self.results.len())
                .map(|s| s.sql[s.prefix..].to_owned())
                .unwrap_or_default();
            self.results.push(Output {
                verb: analyze::verb(&sql),
                sql,
                ..Output::default()
            });
        }
        &mut self.results[statement]
    }

    /// Replaces all the editor's text and leaves the cursor at the end.
    pub fn set_text(&mut self, text: &str) {
        self.editor.text = text.to_owned();
        self.selection = 0..0;
        self.cursor = text.len();
        self.pending_select = Some(text.len()..text.len());
    }

    /// Writes a text at the cursor.
    pub fn insert(&mut self, text: &str) {
        let at = self.cursor.min(self.editor.text.len());
        self.editor.text.insert_str(at, text);
        self.pending_select = Some(at + text.len()..at + text.len());
    }

    /// `prefs` are the profile's preferences (pinned queries); `changed` is set to `true`
    /// if they have to be saved.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        link: &Link,
        cx: &TabContext<'_>,
        prefs: &mut Prefs,
        changed: &mut bool,
    ) -> TabOutput {
        let mut out = TabOutput::default();
        let id = Id::unique(("pg-sql", self.id, ui.scope_id()));
        let margin = Margin::symmetric(10, 6);
        let mut action = None;
        Panel::top("pg-query-tools")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| {
                action = self.tools(ui, link, cx, &mut out, (prefs, changed))
            });
        let height = ui.available_height();
        Panel::bottom("pg-results")
            .resizable(true)
            .default_size(height * 0.45)
            .size_range(80.0..=(height - 100.0).max(80.0))
            .frame(Frame::new())
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                self.results_ui(ui, link, cx);
            });

        // Keys the editor must not receive.
        let focused = ui.memory(|m| m.has_focus(id));
        let mut explicit = false;
        if focused {
            let keys = ui.input_mut(|i| {
                let all = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Enter);
                let one = i.consume_key(Modifiers::COMMAND, Key::Enter);
                let suggest = i.consume_key(Modifiers::COMMAND, Key::Space);
                let explain = i.consume_key(Modifiers::COMMAND, Key::E);
                let format = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::F);
                (all, one, suggest, explain, format)
            });
            if keys.4 {
                action = Some(Action::Format);
            }
            if keys.0 {
                action = Some(Action::Run(true));
            } else if keys.1 {
                action = Some(Action::Run(false));
            } else if keys.3 {
                action = Some(Action::Explain(false));
            }
            explicit = keys.2;
            if self.popup.is_some() {
                self.popup_keys(ui, id);
            }
        } else {
            self.popup = None;
        }
        if let Some(range) = self.pending_select.take() {
            editor::select(ui.ctx(), id, &self.editor.text, range);
        }

        let before = self.editor.text.clone();
        let output = self.editor.show(ui, id);
        autoclose::apply(
            ui.ctx(),
            id,
            &before,
            &mut self.editor.text,
            &output,
            autoclose::SQL,
        );
        // Name for screen readers (and to find it in the tests).
        output
            .response
            .widget_info(|| WidgetInfo::labeled(Role::MultilineTextInput, true, &self.title));
        let cursor_range = eframe::egui::text_edit::TextEditState::load(ui.ctx(), id)
            .and_then(|s| s.cursor.char_range())
            .or(output.cursor_range);
        if let Some(range) = &cursor_range {
            self.cursor = byte_index(&self.editor.text, range.primary.index.0);
            self.selection = editor::selection(&self.editor.text, &output).unwrap_or(0..0);
        }
        if output.response.changed() || explicit {
            let keep = self.popup.as_ref().is_some_and(|p| p.explicit);
            self.suggest(cx.catalog, explicit || keep);
        } else if output.response.clicked() {
            self.popup = None;
        }
        if self.popup.is_some()
            && let Some(range) = &output.cursor_range
        {
            let at = output.galley.pos_from_cursor(range.primary);
            let pos = output.galley_pos + at.left_bottom().to_vec2() + vec2(0.0, 2.0);
            if let Some(chosen) = self.popup_ui(ui, pos) {
                self.accept(ui, id, chosen);
            }
        }

        let idle = matches!(self.conn, Conn::Ready) && self.running.is_none();
        match action {
            Some(Action::Run(all)) if idle => out.ran = self.run(link, all),
            Some(Action::Explain(analyze)) if idle => self.explain(link, analyze),
            Some(Action::Format) => self.format(),
            Some(Action::Finish(commit)) if idle => {
                let sql = if commit { "COMMIT" } else { "ROLLBACK" };
                self.send(link, vec![Statement::new(sql, 0)], Work::Query);
            }
            _ => {}
        }
        self.dialogs(ui, link, &mut out);
        self.poll_export(link);
        out
    }

    fn dialogs(&mut self, ui: &Ui, link: &Link, out: &mut TabOutput) {
        let Some(pending) = &mut self.pending else {
            return;
        };
        match pending.confirm.show(ui.ctx()) {
            Some(true) => {
                if let Some(pending) = self.pending.take() {
                    if pending.ran.is_some() {
                        out.ran = pending.ran;
                    }
                    self.send(link, pending.statements, Work::Query);
                }
            }
            Some(false) => self.pending = None,
            None => {}
        }
    }

    /// Toolbar. Returns what is asked to be done.
    fn tools(
        &mut self,
        ui: &mut Ui,
        link: &Link,
        cx: &TabContext<'_>,
        out: &mut TabOutput,
        (prefs, changed): (&mut Prefs, &mut bool),
    ) -> Option<Action> {
        let mut action = None;
        let p = palette(ui);
        ui.horizontal_wrapped(|ui| {
            let ready = matches!(self.conn, Conn::Ready) && self.running.is_none();
            let run = ui.add_enabled_ui(ready, |ui| {
                controls::icon_text_button(ui, &icons::PLAY, tr(i18n::RUN_STATEMENT), true)
            });
            if run.inner.on_hover_text("Ctrl+Intro").clicked() {
                action = Some(Action::Run(false));
            }
            if ui
                .add_enabled(ready, Button::new(tr(i18n::RUN_ALL)))
                .on_hover_text(tr(i18n::PG_RUN_ALL_KEYS))
                .clicked()
            {
                action = Some(Action::Run(true));
            }
            ui.add_enabled_ui(ready, |ui| {
                controls::menu_button(ui, tr(i18n::EXPLAIN), |ui| {
                    if ui
                        .button(tr(i18n::EXPLAIN_PLAN))
                        .on_hover_text("Ctrl+E")
                        .clicked()
                    {
                        action = Some(Action::Explain(false));
                        ui.close();
                    }
                    if ui
                        .button(tr(i18n::EXPLAIN_ANALYZE))
                        .on_hover_text(tr(i18n::EXPLAIN_ANALYZE_HELP))
                        .clicked()
                    {
                        action = Some(Action::Explain(true));
                        ui.close();
                    }
                });
            });
            if self.running.is_some() && ui.button(tr(i18n::CANCEL)).clicked() {
                link.send(PgCmd::Cancel(self.id));
            }
            ui.separator();
            let current = cx.databases.iter().position(|d| *d == self.database);
            let (combo, picked) = Choice::new("pg-database", self.database.as_str())
                .icon(&icons::DATABASE)
                .width(180.0)
                .show(ui, cx.databases, current);
            combo.on_hover_text(tr(i18n::DATABASE));
            if let Some(database) = picked.and_then(|i| cx.databases.get(i)).cloned()
                && database != self.database
                && self.running.is_none()
            {
                link.send(PgCmd::UseDatabase {
                    tab: self.id,
                    database: database.clone(),
                });
                out.database = Some(database);
            }
            // Pinned ones in the profile's preferences; recent ones, the connection's history.
            let current = self
                .scope(false)
                .map(|(_, t)| t.trim().to_owned())
                .unwrap_or_default();
            let recent = cx
                .history
                .iter()
                .rev()
                .take(200)
                .map(|e| e.text.clone())
                .collect();
            let pick = saved::menu_with(
                ui,
                prefs,
                PG_SAVED,
                &current,
                changed,
                |text| first_line(text, 90),
                Some(recent),
            );
            if let Some(Pick::Load(text)) = pick {
                self.append(&text);
            }
            if ui
                .button(tr(i18n::PG_FORMAT))
                .on_hover_text(tr(i18n::PG_FORMAT_HELP))
                .clicked()
            {
                action = Some(Action::Format);
            }
            ui.separator();
            controls::toggle(ui, &mut self.autocommit, "Autocommit")
                .on_hover_text(tr(i18n::AUTOCOMMIT_HELP));
            if self.tx != TxState::Idle {
                let (text, color) = if self.tx == TxState::Open {
                    (tr(i18n::TX_OPEN), p.accent)
                } else {
                    (tr(i18n::TX_FAILED), p.error)
                };
                ui.label(
                    RichText::new(format!(" {text} "))
                        .color(p.on_accent)
                        .background_color(color),
                );
                if self.tx == TxState::Open
                    && ui
                        .add_enabled(ready, Button::new(tr(i18n::COMMIT)))
                        .on_hover_text("COMMIT")
                        .clicked()
                {
                    action = Some(Action::Finish(true));
                }
                if ui
                    .add_enabled(ready, Button::new(tr(i18n::ROLLBACK)))
                    .on_hover_text("ROLLBACK")
                    .clicked()
                {
                    action = Some(Action::Finish(false));
                }
            }
            if cx.read_only {
                controls::pill(ui, tr(i18n::READ_ONLY), p.accent_ink);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                match (&self.conn, &self.running) {
                    (Conn::Connecting, _) => {
                        ui.add(Spinner::new().size(14.0));
                    }
                    (_, Some(running)) => {
                        ui.weak(format!("{:.1} s", running.since.elapsed().as_secs_f32()));
                        if running.work == Work::Export {
                            ui.weak(format!(
                                "{} {}",
                                tr(i18n::EXPORTING),
                                number(running.exported as usize)
                            ));
                        }
                        ui.add(Spinner::new().size(14.0));
                        ui.ctx().request_repaint_after(Duration::from_millis(100));
                    }
                    // If the window is narrow there's no room: the time also shows in the
                    // results.
                    (_, None) if ui.available_width() > 60.0 => {
                        if let Some(total) = self.total {
                            ui.weak(elapsed_label(total));
                        }
                    }
                    (_, None) => {}
                }
            });
        });
        action
    }

    /// Formats the selection or, if there's nothing, the whole text.
    fn format(&mut self) {
        let text = &self.editor.text;
        let range = if self.selection.is_empty() || self.selection.end > text.len() {
            0..text.len()
        } else {
            self.selection.clone()
        };
        let formatted = thunderdb_postgres::format::format(&text[range.clone()]);
        if formatted == text[range.clone()] {
            return;
        }
        self.editor.text.replace_range(range.clone(), &formatted);
        let end = range.start + formatted.len();
        self.cursor = end;
        self.pending_select = Some(range.start..end);
    }

    /// Appends a text at the end, separated by a blank line, and selects it.
    fn append(&mut self, text: &str) {
        let editor = &mut self.editor.text;
        let trimmed = editor.trim_end().len();
        editor.truncate(trimmed);
        if !editor.is_empty() {
            editor.push_str("\n\n");
        }
        let start = editor.len();
        editor.push_str(text);
        self.pending_select = Some(start..editor.len());
    }

    /// Text to run: everything, the selection or the statement at the cursor, with its position.
    fn scope(&self, all: bool) -> Option<(usize, &str)> {
        let text = &self.editor.text;
        if all {
            Some((0, text.as_str()))
        } else if !self.selection.is_empty() && self.selection.end <= text.len() {
            Some((self.selection.start, &text[self.selection.clone()]))
        } else {
            let range = sql::statement_at(text, self.cursor)?;
            Some((range.start, &text[range]))
        }
    }

    fn statements(&self, all: bool) -> Vec<Statement> {
        let Some((base, scope)) = self.scope(all) else {
            return Vec::new();
        };
        sql::split(scope)
            .into_iter()
            .map(|s| Statement::new(&scope[s.range.clone()], base + s.range.start))
            .collect()
    }

    /// Sends the statements, or asks for confirmation if any is dangerous. Returns the text
    /// that was run, for the history.
    fn run(&mut self, link: &Link, all: bool) -> Option<String> {
        let statements = self.statements(all);
        if statements.is_empty() {
            return None;
        }
        let ran = statements
            .iter()
            .map(|s| s.sql.as_str())
            .collect::<Vec<_>>()
            .join(";\n");
        let dangers: Vec<String> = statements
            .iter()
            .filter_map(|s| {
                let danger = analyze::danger(&s.sql)?;
                Some(format!(
                    "{}: {}",
                    tr(danger_text(danger)),
                    first_line(&s.sql, 80)
                ))
            })
            .collect();
        if !dangers.is_empty() {
            let confirm = Confirm::new(
                tr(i18n::DANGER_TITLE),
                tr(i18n::DANGER_BODY),
                tr(i18n::RUN_ANYWAY),
            )
            .code(dangers.join("\n"));
            self.pending = Some(Pending {
                confirm,
                statements,
                ran: Some(ran),
            });
            return None;
        }
        self.send(link, statements, Work::Query);
        Some(ran)
    }

    /// `EXPLAIN` of the statement at the cursor (or of the first one selected).
    fn explain(&mut self, link: &Link, analyze: bool) {
        let Some(first) = self.statements(false).into_iter().next() else {
            return;
        };
        let prefix = explain::prefix(analyze);
        let statement = Statement {
            sql: format!("{prefix}{}", first.sql),
            offset: first.offset,
            prefix: prefix.len(),
            explain: true,
        };
        if !analyze || analyze::is_read_query(&first.sql) {
            self.send(link, vec![statement], Work::Query);
            return;
        }
        // ANALYZE really runs the statement: it's done inside something that is rolled back.
        let (open, close) = match self.tx {
            TxState::Idle => ("BEGIN".to_owned(), "ROLLBACK".to_owned()),
            _ => (
                format!("SAVEPOINT {SAVEPOINT}"),
                format!("ROLLBACK TO SAVEPOINT {SAVEPOINT}"),
            ),
        };
        let confirm = Confirm::new(
            tr(i18n::EXPLAIN_ANALYZE),
            tr(i18n::EXPLAIN_WRITES),
            tr(i18n::RUN_ANYWAY),
        )
        .code(first_line(&first.sql, 200));
        self.pending = Some(Pending {
            confirm,
            statements: vec![Statement::new(open, 0), statement, Statement::new(close, 0)],
            ran: None,
        });
    }

    fn send(&mut self, link: &Link, statements: Vec<Statement>, work: Work) {
        let run = self.next_run;
        self.next_run += 1;
        self.sent.clone_from(&statements);
        self.results.clear();
        self.results_run = run;
        self.shown = 0;
        self.total = None;
        self.reconnected = false;
        self.columns_for = None;
        self.viewer = None;
        self.notice = None;
        self.plan_as_rows = false;
        self.table = TableState::default();
        self.running = Some(Running {
            run,
            since: Instant::now(),
            work,
            exported: 0,
        });
        link.send(PgCmd::Run {
            tab: self.id,
            run,
            statements,
            manual: !self.autocommit,
        });
    }

    fn more(&mut self, link: &Link) {
        let run = self.results_run;
        self.running = Some(Running {
            run,
            since: Instant::now(),
            work: Work::More,
            exported: 0,
        });
        link.send(PgCmd::More { tab: self.id, run });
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
        self.running = Some(Running {
            run,
            since: Instant::now(),
            work: Work::Export,
            exported: 0,
        });
        link.send(PgCmd::Export {
            tab: self.id,
            run,
            sql,
            path,
            format,
        });
    }

    fn suggest(&mut self, catalog: Option<&Catalog>, explicit: bool) {
        let empty = Catalog::default();
        let catalog = catalog.unwrap_or(&empty);
        let completion = complete::suggest(
            catalog,
            &self.editor.text,
            self.cursor,
            explicit,
            MAX_SUGGESTIONS,
        );
        self.popup = completion.map(|completion| Popup {
            completion,
            selected: 0,
            explicit,
        });
    }

    fn popup_keys(&mut self, ui: &Ui, id: Id) {
        let (down, up, accept, close) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::Enter)
                    || i.consume_key(Modifiers::NONE, Key::Tab),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        let Some(popup) = &mut self.popup else {
            return;
        };
        let total = popup.completion.items.len();
        if down {
            popup.selected = (popup.selected + 1) % total;
        }
        if up {
            popup.selected = (popup.selected + total - 1) % total;
        }
        if close {
            self.popup = None;
        } else if accept {
            let chosen = popup.selected;
            self.accept(ui, id, chosen);
        }
    }

    fn accept(&mut self, ui: &Ui, id: Id, chosen: usize) {
        let Some(popup) = self.popup.take() else {
            return;
        };
        let Some(item) = popup.completion.items.get(chosen) else {
            return;
        };
        let range = popup.completion.replace;
        if range.end > self.editor.text.len() {
            return;
        }
        self.editor.text.replace_range(range.clone(), &item.insert);
        let mut at = range.start + item.insert.len();
        // Functions carry their parentheses: the cursor goes inside.
        if item.kind == SuggestionKind::Function {
            at -= 1;
        }
        self.cursor = at;
        editor::select(ui.ctx(), id, &self.editor.text, at..at);
    }

    /// Draws the suggestions. Returns the one chosen with the mouse.
    fn popup_ui(&mut self, ui: &Ui, pos: eframe::egui::Pos2) -> Option<usize> {
        let popup = self.popup.as_mut()?;
        let p = palette(ui);
        let mut chosen = None;
        Area::new(Id::unique(("pg-suggest", self.id, ui.scope_id())))
            .order(Order::Foreground)
            .fixed_pos(pos)
            .show(ui.ctx(), |ui| {
                Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(340.0);
                    let total = popup.completion.items.len();
                    // A window around the chosen one.
                    let first = popup
                        .selected
                        .saturating_sub(POPUP_ROWS / 2)
                        .min(total.saturating_sub(POPUP_ROWS));
                    for index in first..(first + POPUP_ROWS).min(total) {
                        let item = &popup.completion.items[index];
                        let selected = index == popup.selected;
                        let row = ui
                            .horizontal(|ui| {
                                let (tag, color) = match item.kind {
                                    SuggestionKind::Column => (i18n::TAG_COLUMN, p.muted),
                                    SuggestionKind::Function => (i18n::TAG_FUNCTION, p.number),
                                    SuggestionKind::Table => (i18n::TAG_TABLE, p.key),
                                    SuggestionKind::View => (i18n::TAG_VIEW, p.string),
                                    SuggestionKind::Schema => (i18n::TAG_SCHEMA, p.accent_ink),
                                    SuggestionKind::Keyword => (i18n::TAG_KEY, p.muted),
                                };
                                let tag = if item.kind == SuggestionKind::Keyword {
                                    "SQL"
                                } else {
                                    tr(tag)
                                };
                                ui.add_sized(
                                    vec2(44.0, 18.0),
                                    eframe::egui::Label::new(
                                        RichText::new(tag).color(color).font(theme::small()),
                                    ),
                                );
                                let text = RichText::new(&item.insert).font(theme::mono());
                                ui.label(if selected { text.strong() } else { text });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.weak(&item.detail);
                                });
                            })
                            .response
                            .interact(Sense::click());
                        if selected {
                            ui.painter().rect_filled(
                                row.rect,
                                3.0,
                                p.selection.gamma_multiply(0.5),
                            );
                        }
                        if row.clicked() {
                            chosen = Some(index);
                        }
                    }
                });
            });
        chosen
    }

    fn results_ui(&mut self, ui: &mut Ui, link: &Link, cx: &TabContext<'_>) {
        let p = palette(ui);
        let margin = Margin::symmetric(10, 6);
        if let Conn::Failed(e) = &self.conn {
            let e = e.clone();
            ui.vertical_centered(|ui| {
                ui.add_space(20.0);
                ui.set_max_width(520.0);
                ui.label(RichText::new(tr(e.title)).color(p.error));
                ui.label(&e.detail);
                if ui.button(tr(i18n::RETRY)).clicked() {
                    link.send(PgCmd::UseDatabase {
                        tab: self.id,
                        database: self.database.clone(),
                    });
                }
            });
            return;
        }
        if let Some((text, error)) = &self.notice {
            let color = if *error { p.error } else { p.ok };
            let text = text.clone();
            Panel::bottom("pg-notice")
                .frame(Frame::new().inner_margin(margin))
                .show(ui, |ui| ui.colored_label(color, text));
        }
        if self.results.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(20.0);
                if self.running.is_some() {
                    ui.add(Spinner::new());
                } else {
                    // A tab without anything yet: the quickest way to see data.
                    if self.editor.text.trim().is_empty() {
                        ui.label(tr(i18n::OPEN_DATA_HINT));
                        ui.add_space(4.0);
                    }
                    ui.weak(tr(i18n::RUN_HINT));
                }
            });
            return;
        }
        Panel::top("pg-results-bar")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (index, output) in self.results.iter().enumerate() {
                        let mut label = format!("{} {}", index + 1, output.verb);
                        if let Some(count) = output.count {
                            label.push_str(&format!(" · {}", number(count as usize)));
                        } else if output.more {
                            label.push_str(&format!(" · {}+", number(output.kept)));
                        }
                        let text = if output.error.is_some() {
                            RichText::new(format!("{label} ×")).color(p.error)
                        } else {
                            RichText::new(label)
                        };
                        if ui.selectable_label(self.shown == index, text).clicked() {
                            self.shown = index;
                            self.viewer = None;
                        }
                    }
                });
            });
        if self.reconnected {
            Panel::bottom("pg-reconnected")
                .frame(Frame::new().inner_margin(margin))
                .show(ui, |ui| {
                    ui.colored_label(p.accent_ink, tr(i18n::RECONNECTED))
                });
        }
        let shown = self.shown.min(self.results.len() - 1);
        let idle = self.running.is_none();
        let mut more = false;
        let mut export = None;
        Panel::bottom("pg-result-status")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| {
                let output = &self.results[shown];
                ui.horizontal_wrapped(|ui| {
                    status_line(ui, output);
                    if output.more
                        && ui
                            .add_enabled(idle, Button::new(tr(i18n::LOAD_MORE)))
                            .on_hover_text(tr(i18n::LOAD_MORE_HELP))
                            .clicked()
                    {
                        more = true;
                    }
                    if output.plan.is_some() {
                        ui.separator();
                        let kinds = [(false, tr(i18n::PLAN)), (true, "JSON")];
                        controls::segmented(ui, "plan", &mut self.plan_as_rows, &kinds);
                    }
                    if !output.columns.is_empty() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let exportable = idle
                                && self.choosing.is_none()
                                && analyze::is_read_query(&output.sql);
                            export = export_menu(ui, exportable);
                        });
                    }
                });
            });
        if more {
            self.more(link);
        }
        if let Some(format) = export {
            let sql = self.results[shown].sql.clone();
            self.choosing = Some(Choosing::start(cx.cx, format, sql));
        }
        let output = &self.results[shown];
        if let Some(error) = &output.error {
            let not_run = shown + 1 < self.sent.len();
            error_box(ui, error, not_run);
            return;
        }
        if let Some(plan) = &output.plan
            && !self.plan_as_rows
        {
            let plan = plan.clone();
            plan_ui(
                ui,
                Id::unique(("pg-plan", self.id, self.results_run)),
                &plan,
            );
            return;
        }
        if output.columns.is_empty() {
            return;
        }
        if let Some(viewer) = &mut self.viewer
            && viewer_panel(ui, ("pg-viewer", self.id), viewer)
        {
            self.viewer = None;
        }
        let output = &self.results[shown];
        let key = (
            self.results_run,
            shown,
            output.columns.len(),
            output.rows.is_empty(),
        );
        if self.columns_for != Some(key) {
            self.columns = table_columns(&output.columns, &output.rows, ui);
            self.columns_for = Some(key);
        }
        let id = Id::unique(("pg-result", self.id, ui.scope_id()));
        let source = ResultRows {
            columns: &output.columns,
            rows: &output.rows,
        };
        if let Some(TableEvent::Open { row, column }) =
            self.table.show(ui, id, &mut self.columns, None, &source)
        {
            let ticket = (self.id << 32) | self.next_ticket;
            self.next_ticket += 1;
            let info = &output.columns[column];
            self.viewer = Some(CellViewer::open(
                link,
                ticket,
                &info.name,
                &info.type_name,
                output.inspect(row, column),
            ));
        }
    }
}

enum Action {
    Format,
    /// Run everything (`true`) or the statement at the cursor.
    Run(bool),
    /// `EXPLAIN`, with `ANALYZE` if `true`.
    Explain(bool),
    /// `COMMIT` (`true`) or `ROLLBACK`.
    Finish(bool),
}

/// Rows, time and limit notice of a result.
pub fn status_line(ui: &mut Ui, output: &Output) {
    let p = palette(ui);
    if let Some(count) = output.count {
        let rows = i18n::count(count as usize, i18n::AFFECTED_ONE, i18n::AFFECTED);
        ui.label(format!("{} · {rows}", output.verb));
        if (output.kept as u64) < count && !output.columns.is_empty() {
            ui.colored_label(
                p.accent_ink,
                format!(
                    "{} {} {} {}. {}",
                    tr(i18n::SHOWING_FIRST),
                    number(output.kept),
                    tr(i18n::SHOWING_OF),
                    number(count as usize),
                    tr(i18n::SHOWING_LIMIT)
                ),
            );
        }
    } else if !output.rows.is_empty() {
        ui.label(format!(
            "{} · {}",
            output.verb,
            i18n::count(output.rows.len(), i18n::AFFECTED_ONE, i18n::AFFECTED)
        ));
    }
    if output.more {
        ui.colored_label(p.accent_ink, tr(i18n::MORE_ROWS));
    }
    if let Some(elapsed) = output.elapsed {
        ui.weak(elapsed_label(elapsed));
    }
}

/// Export menu. Returns the chosen format.
pub fn export_menu(ui: &mut Ui, enabled: bool) -> Option<Format> {
    let mut chosen = None;
    ui.add_enabled_ui(enabled, |ui| {
        controls::menu_button(ui, tr(i18n::EXPORT), |ui| {
            for format in Format::ALL {
                if ui.button(format.label()).clicked() {
                    chosen = Some(format);
                    ui.close();
                }
            }
        })
        .on_hover_text(tr(i18n::EXPORT_HELP))
        .on_disabled_hover_text(tr(i18n::EXPORT_ONLY_READS));
    });
    chosen
}

pub fn export_notice(path: &std::path::Path, result: Result<u64, UiError>) -> (String, bool) {
    match result {
        Ok(rows) => (
            format!(
                "{} {} · {}",
                tr(i18n::EXPORTED),
                i18n::count(rows as usize, i18n::AFFECTED_ONE, i18n::AFFECTED),
                path.display()
            ),
            false,
        ),
        Err(e) if e.detail.is_empty() => (tr(e.title).to_owned(), true),
        Err(e) => (format!("{}. {}", tr(e.title), e.detail), true),
    }
}

pub fn error_box(ui: &mut Ui, error: &UiError, not_run: bool) {
    let p = palette(ui);
    Frame::new().inner_margin(Margin::same(12)).show(ui, |ui| {
        ScrollArea::vertical().show(ui, |ui| {
            ui.label(
                RichText::new(tr(error.title))
                    .font(crate::theme::semibold(13.5))
                    .color(p.error),
            );
            ui.label(RichText::new(&error.detail).font(theme::mono()));
            if let Some(hint) = &error.hint {
                ui.label(format!("{}: {hint}", tr(i18n::HINT)));
            }
            if not_run {
                ui.weak(tr(i18n::STATEMENTS_NOT_RUN));
            }
        });
    });
}

/// Cell viewer on the right. `true` if it closes.
pub fn viewer_panel(ui: &mut Ui, salt: (&str, u64), viewer: &mut CellViewer) -> bool {
    let width = ui.available_width();
    let mut close = false;
    Panel::right("pg-cell-viewer")
        .resizable(true)
        .default_size(width * 0.4)
        .size_range(200.0..=(width - 200.0).max(200.0))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let id = Id::unique((salt, ui.scope_id()));
            close = viewer.show(ui, id);
        });
    close
}

fn danger_text(danger: Danger) -> thunderdb_core::Text {
    match danger {
        Danger::Drop => i18n::DANGER_DROP,
        Danger::Truncate => i18n::DANGER_TRUNCATE,
        Danger::Alter => i18n::DANGER_ALTER,
        Danger::UpdateWithoutWhere => i18n::DANGER_UPDATE,
        Danger::DeleteWithoutWhere => i18n::DANGER_DELETE,
    }
}

/// End of the identifier that starts at `at`, to mark where an error is.
fn token_end(text: &str, at: usize) -> usize {
    let at = at.min(text.len());
    let rest = &text[at..];
    let len = rest
        .char_indices()
        .find(|(_, c)| !(c.is_alphanumeric() || *c == '_' || *c == '$'))
        .map_or(rest.len(), |(i, _)| i);
    at + len.max(rest.chars().next().map_or(0, char::len_utf8))
}

pub fn first_line(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default()
        .trim();
    let more = text.trim().lines().count() > 1;
    match line.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None if more => format!("{line} …"),
        None => line.to_owned(),
    }
}

pub fn elapsed_label(elapsed: Duration) -> String {
    if elapsed < Duration::from_secs(1) {
        format!("{:.1} ms", elapsed.as_secs_f64() * 1000.0)
    } else {
        format!("{:.2} s", elapsed.as_secs_f64())
    }
}

/// SQL highlighting for the editor.
pub fn highlight_sql(text: &str) -> Vec<(Range<usize>, Style)> {
    sql::highlight(text)
        .into_iter()
        .map(|(range, kind)| {
            let style = match kind {
                Highlight::Keyword => Style::Key,
                Highlight::String => Style::String,
                Highlight::Number => Style::Number,
                Highlight::Comment => Style::Muted,
            };
            (range, style)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(token_end("select nada from t", 7), 11);
        assert_eq!(token_end("select (", 7), 8);
        assert_eq!(first_line("\n  select 1\nfrom t", 90), "select 1 …");
        assert_eq!(first_line("abcdef", 3), "abc…");
    }
}

#[cfg(test)]
mod glyphs {
    #[test]
    fn special_characters_exist_in_the_default_font() {
        let ctx = eframe::egui::Context::default();
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        // Without the system font (as in the tests) only these are available.
        for c in ['≈', '·', '…', '¶', '×'] {
            assert!(
                ctx.fonts_mut(|f| f.has_glyph(&crate::theme::body(), c)),
                "{c}"
            );
        }
    }
}

#[cfg(test)]
mod timing {
    use super::*;
    use eframe::egui::{Event, vec2};
    use egui_kittest::Harness;
    use std::sync::Arc;
    use thunderdb_core::link::link;
    use thunderdb_postgres::complete::{RelKind, Relation};
    use thunderdb_postgres::export::ColumnInfo;
    use thunderdb_postgres::query::Cells;

    struct Bench {
        tab: QueryTab,
        link: Link,
        catalog: Catalog,
        history: History,
        cx: AppCx,
        _runtime: tokio::runtime::Runtime,
    }

    fn harness(tab: QueryTab) -> Harness<'static, Bench> {
        let (link, worker) = link(8, Arc::new(|| {}));
        std::mem::forget(worker);
        // 300 tables of 12 columns, as in the server measurement.
        let catalog = Catalog {
            relations: (0..300)
                .map(|i| Relation {
                    schema: "public".into(),
                    name: format!("tabla_{i}"),
                    kind: RelKind::Table,
                    columns: (0..12).map(|c| format!("columna_{c}")).collect(),
                })
                .collect(),
            schemas: vec!["public".into()],
            search_path: vec!["public".into()],
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let cx = AppCx {
            runtime: runtime.handle().clone(),
            waker: Arc::new(|| {}),
        };
        let bench = Bench {
            tab,
            link,
            catalog,
            history: History::default(),
            cx,
            _runtime: runtime,
        };
        Harness::builder()
            .with_size(vec2(1280.0, 800.0))
            .build_ui_state(
                |ui, b: &mut Bench| {
                    crate::theme::install(ui.ctx());
                    let databases = vec!["postgres".to_owned()];
                    let cx = TabContext {
                        catalog: Some(&b.catalog),
                        databases: &databases,
                        history: &b.history,
                        read_only: false,
                        cx: &b.cx,
                    };
                    b.tab
                        .ui(ui, &b.link, &cx, &mut Prefs::default(), &mut false);
                },
                bench,
            )
    }

    fn measure(
        h: &mut Harness<'static, Bench>,
        frames: usize,
        mut each: impl FnMut(&mut Harness<'static, Bench>, usize),
    ) -> (f64, f64) {
        let (mut total, mut worst) = (0.0, 0.0f64);
        for i in 0..frames {
            let start = Instant::now();
            each(h, i);
            h.step();
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            total += ms;
            worst = worst.max(ms);
        }
        (total / frames as f64, worst)
    }

    /// Measurement: `cargo test --release -p thunderdb -- --ignored --nocapture timing`.
    #[test]
    #[ignore = "measurement"]
    fn timing_of_the_sql_tab() {
        // Result of 10,000 rows × 12 columns, jumping to another area every frame.
        let mut tab = QueryTab::new(0, 1, "postgres".into());
        tab.conn = Conn::Ready;
        let row = |r: usize| -> Cells {
            (0..12)
                .map(|c| (c != 3).then(|| format!("value {r}-{c}").into_boxed_str()))
                .collect()
        };
        tab.results.push(Output {
            verb: "SELECT".into(),
            columns: (0..12)
                .map(|c| ColumnInfo::untyped(&format!("columna_{c}")))
                .collect(),
            rows: (0..10_000).map(row).collect(),
            count: Some(10_000),
            kept: 10_000,
            elapsed: Some(Duration::from_millis(12)),
            ..Output::default()
        });
        tab.results_run = 0;
        let mut h = harness(tab);
        h.run_steps(5);
        let (mean, worst) = measure(&mut h, 200, |h, i| {
            h.state_mut()
                .tab
                .table
                .list
                .scroll
                .set_top(((i * 4_999) % 9_970) as f64);
        });
        println!("10,000 × 12 table, jumping: {mean:.2} ms mean, {worst:.2} max");

        // Typing in a script of about 150 KB: it's coloured and suggested again on every letter.
        let mut tab = QueryTab::new(1, 2, "postgres".into());
        tab.conn = Conn::Ready;
        let line = "select columna_1, columna_2 from tabla_7 t where t.columna_3 = 'x' and t.columna_4 > 10;\n";
        tab.editor.text = line.repeat(150_000 / line.len());
        let end = tab.editor.text.len();
        tab.pending_select = Some(end..end);
        let size = tab.editor.text.len();
        let mut h = harness(tab);
        h.run_steps(5);
        let (mean, worst) = measure(&mut h, 100, |h, i| {
            let text = if i % 10 == 0 { "\nselect t." } else { "c" };
            h.event(Event::Text(text.into()));
        });
        let shown = h.state().tab.popup.is_some();
        println!(
            "typing at the end of {} KB of SQL: {mean:.2} ms mean, {worst:.2} max (suggestions in view: {shown})",
            size / 1024
        );
    }
}
