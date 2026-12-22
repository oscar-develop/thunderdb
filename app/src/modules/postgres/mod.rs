//! View of the PostgreSQL module: schema explorer on the left, and query tabs
//! and table data tabs.

mod data;
mod explorer;
mod query;
mod results;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Frame, Margin, Panel, RichText, Spinner, Ui};
use thunderdb_core::history::History;
use thunderdb_core::layout::Layout;
use thunderdb_core::link::{Event, Poll};
use thunderdb_core::secrets::Secret;
use thunderdb_core::value::ValueDoc;
use thunderdb_core::{Module, Profile, UiError};
use thunderdb_postgres::complete::Catalog;
use thunderdb_postgres::conn::{ServerInfo, Target};
use thunderdb_postgres::query::{TabEvent as Worker, TxState};
use thunderdb_postgres::session::{self, PgCmd, PgEvt};

use self::data::DataTab;
use self::explorer::{Explorer, ExplorerAction, Link};
pub use self::query::elapsed_label;
use self::query::{QueryTab, TabContext};
pub use self::results::one_line;
use crate::i18n::{self, tr};
use crate::registry::{AppCx, ConnStatus, ConnectionView, ModuleUi, Probe, spawn_probe};
use crate::theme::{palette, primary_button};
use crate::widgets::confirm::Confirm;
use crate::widgets::controls;
use crate::widgets::icons;
use crate::widgets::tabs::{Tab, TabEvent, move_tab, tabs};

pub struct PostgresUi;

impl ModuleUi for PostgresUi {
    fn module(&self) -> &dyn Module {
        &thunderdb_postgres::PostgresModule
    }

    fn open(
        &self,
        profile: &Profile,
        secrets: HashMap<String, Secret>,
        cx: &AppCx,
    ) -> Box<dyn ConnectionView> {
        Box::new(PostgresView::new(profile, &secrets, cx))
    }

    fn probe(&self, profile: &Profile, secrets: HashMap<String, Secret>, cx: &AppCx) -> Probe {
        let target = Target::new(profile, &secrets);
        spawn_probe(cx, async move { Ok(target?.probe().await?.to_string()) })
    }
}

enum State {
    Connecting(Instant),
    Connected(ServerInfo),
    Failed(UiError),
}

/// A tab: of queries or of a table's data. Both have their own connection.
enum Pane {
    Query(Box<QueryTab>),
    Data(Box<DataTab>),
}

impl Pane {
    fn id(&self) -> u64 {
        match self {
            Pane::Query(t) => t.id,
            Pane::Data(t) => t.id,
        }
    }

    fn title(&self) -> &str {
        match self {
            Pane::Query(t) => &t.title,
            Pane::Data(t) => &t.title,
        }
    }

    fn database(&self) -> &str {
        match self {
            Pane::Query(t) => &t.database,
            Pane::Data(t) => &t.database,
        }
    }

    fn is_running(&self) -> bool {
        match self {
            Pane::Query(t) => t.is_running(),
            Pane::Data(t) => t.is_running(),
        }
    }

    fn is_connecting(&self) -> bool {
        match self {
            Pane::Query(t) => t.is_connecting(),
            Pane::Data(t) => t.is_connecting(),
        }
    }

    /// Reason to confirm before closing it.
    fn guard(&self) -> Option<thunderdb_core::Text> {
        match self {
            Pane::Query(t) if t.tx != TxState::Idle => Some(i18n::TX_CLOSE),
            Pane::Data(t) if t.has_changes() => Some(i18n::DATA_CLOSE),
            _ => None,
        }
    }

    fn event(&mut self, event: Worker) {
        match self {
            Pane::Query(t) => t.event(event),
            Pane::Data(t) => t.event(event),
        }
    }

    /// Changes the text of the cell being edited.
    #[cfg(test)]
    fn edit_text(&mut self, text: &str) {
        if let Pane::Data(t) = self {
            t.edit_text(text);
        }
    }

    fn inspected(&mut self, ticket: u64, result: Result<Arc<ValueDoc>, UiError>) {
        match self {
            Pane::Query(t) => t.inspected(ticket, result),
            Pane::Data(t) => t.inspected(ticket, result),
        }
    }
}

struct PostgresView {
    cx: AppCx,
    read_only: bool,
    row_limit: usize,
    /// `None` if the profile's data isn't valid or the session has ended.
    link: Option<Link>,
    state: State,
    /// The profile's database.
    home: String,
    explorer: Explorer,
    tabs: Vec<Pane>,
    active: usize,
    next_tab: u64,
    /// Number of the next query tab, for its title.
    next_query: usize,
    /// Schema summary of each database, for autocomplete. `None`: requested.
    catalogs: HashMap<String, Option<Arc<Catalog>>>,
    history: History,
    history_limit: usize,
    history_changed: bool,
    layout: Layout,
    layout_changed: bool,
    /// Requested DDLs: the database of each one, to open the tab on it.
    ddl_pending: HashMap<u64, String>,
    next_ddl: u64,
    /// Closing a tab with unfinished work: it must be confirmed.
    closing: Option<(u64, Confirm)>,
}

impl PostgresView {
    fn new(profile: &Profile, secrets: &HashMap<String, Secret>, cx: &AppCx) -> Self {
        let (link, state, home) = match Target::new(profile, secrets) {
            Ok(target) => {
                let home = target.database().to_owned();
                let link = session::start(&cx.runtime, target, cx.waker.clone());
                (Some(link), State::Connecting(Instant::now()), home)
            }
            Err(e) => (None, State::Failed(e), String::new()),
        };
        Self {
            cx: cx.clone(),
            read_only: profile.bool("read_only"),
            row_limit: usize::try_from(profile.int("row_limit"))
                .unwrap_or(10_000)
                .max(2),
            link,
            state,
            explorer: Explorer::new(home.clone()),
            home,
            tabs: Vec::new(),
            active: 0,
            next_tab: 0,
            next_query: 1,
            catalogs: HashMap::new(),
            history: History::default(),
            history_limit: usize::MAX,
            history_changed: false,
            layout: Layout::default(),
            layout_changed: false,
            ddl_pending: HashMap::new(),
            next_ddl: 0,
            closing: None,
        }
    }

    fn find(&mut self, id: u64) -> Option<&mut Pane> {
        self.tabs.iter_mut().find(|t| t.id() == id)
    }

    fn event(&mut self, event: Event<PgEvt>) {
        let Some(link) = &self.link else { return };
        match event.body {
            PgEvt::Connected(info) => {
                self.state = State::Connected(info);
                self.explorer.reset(link);
                // The tabs already open keep their own connection.
                if self.tabs.is_empty() {
                    let home = self.home.clone();
                    self.open_query(home);
                }
                self.catalogs.clear();
                let databases: Vec<String> =
                    self.tabs.iter().map(|t| t.database().to_owned()).collect();
                for database in databases {
                    self.want_catalog(&database);
                }
            }
            PgEvt::Failed(e) => self.state = State::Failed(e),
            PgEvt::Loaded { ticket, result } => self.explorer.loaded(link, ticket, result),
            PgEvt::Catalog { database, result } => {
                // Without a summary, keywords are still autocompleted.
                if let Err(e) = &result {
                    log::warn!("no schema summary for {database}: {}", e.detail);
                }
                self.catalogs.insert(database, result.ok());
            }
            PgEvt::Tab { tab, event } => {
                if let Some(t) = self.find(tab) {
                    t.event(event);
                }
            }
            // The ticket number carries the tab's in front.
            PgEvt::Inspected { ticket, result } => {
                if let Some(t) = self.find(ticket >> 32) {
                    t.inspected(ticket, result);
                }
            }
            PgEvt::Meta { ticket, result } => {
                if let Some(Pane::Data(t)) = self.find(ticket >> 32) {
                    t.meta(result);
                }
            }
            PgEvt::Ddl { ticket, result } => {
                let Some(database) = self.ddl_pending.remove(&ticket) else {
                    return;
                };
                match result {
                    Ok(text) => {
                        self.open_query(database);
                        if let Some(Pane::Query(tab)) = self.tabs.last_mut() {
                            tab.set_text(&text);
                        }
                    }
                    Err(e) => self.explorer.set_error(e),
                }
            }
        }
    }

    fn new_tab_id(&mut self, database: &str) -> Option<u64> {
        let link = self.link.as_ref()?;
        let id = self.next_tab;
        self.next_tab += 1;
        link.send(PgCmd::OpenTab {
            tab: id,
            database: database.to_owned(),
        });
        Some(id)
    }

    fn open_query(&mut self, database: String) {
        let Some(id) = self.new_tab_id(&database) else {
            return;
        };
        // Numbered from 1, without repeats even if they're closed.
        let number = self.next_query;
        self.next_query += 1;
        self.tabs.push(Pane::Query(Box::new(QueryTab::new(
            id,
            number,
            database.clone(),
        ))));
        self.active = self.tabs.len() - 1;
        self.want_catalog(&database);
    }

    fn open_data(&mut self, database: String, oid: u32, title: String) {
        // If it's already open, go to it.
        if let Some(index) = self.tabs.iter().position(|t| {
            matches!(t, Pane::Data(_)) && t.title() == title && t.database() == database
        }) {
            self.active = index;
            return;
        }
        let Some(id) = self.new_tab_id(&database) else {
            return;
        };
        if let Some(link) = &self.link {
            link.send(PgCmd::Meta {
                ticket: id << 32,
                database: database.clone(),
                oid,
            });
        }
        let tab = DataTab::new(
            id,
            database,
            title,
            self.read_only,
            self.row_limit,
            &self.layout,
        );
        self.tabs.push(Pane::Data(Box::new(tab)));
        self.active = self.tabs.len() - 1;
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(index);
        if let Some(link) = &self.link {
            link.send(PgCmd::CloseTab(tab.id()));
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
    }

    fn want_catalog(&mut self, database: &str) {
        if self.catalogs.contains_key(database) {
            return;
        }
        if let Some(link) = &self.link {
            link.send(PgCmd::Catalog(database.to_owned()));
            self.catalogs.insert(database.to_owned(), None);
        }
    }

    fn bar(&self, ui: &mut Ui, info: &ServerInfo) {
        let p = palette(ui);
        ui.horizontal(|ui| {
            ui.label(RichText::new(info.to_string()).font(crate::theme::semibold(13.5)));
            ui.label(RichText::new(format!("{}@{}", info.user, self.home)).color(p.muted));
            if self.read_only {
                controls::pill(ui, tr(i18n::READ_ONLY), p.accent_ink);
            }
        });
    }

    fn connected(&mut self, ui: &mut Ui, info: &ServerInfo) {
        Panel::top("pg-bar")
            .frame(Frame::new().inner_margin(Margin::symmetric(10, 6)))
            .show(ui, |ui| self.bar(ui, info));
        let Some(link) = &self.link else { return };
        let width = ui.available_width();
        let mut action = None;
        Panel::left("pg-explorer")
            .resizable(true)
            .default_size(320.0)
            .size_range(180.0..=(width - 320.0).max(180.0))
            .frame(Frame::new())
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                action = self.explorer.ui(ui, link);
            });
        match action {
            Some(ExplorerAction::Insert(text)) => {
                // In the active query tab, or in the last one used.
                let mut target = match self.tabs.get(self.active) {
                    Some(Pane::Query(_)) => Some(self.active),
                    _ => self.tabs.iter().rposition(|t| matches!(t, Pane::Query(_))),
                };
                // Without any query tab, a new one on the profile's database.
                if target.is_none() {
                    self.open_query(self.home.clone());
                    target = Some(self.tabs.len() - 1);
                }
                if let Some(index) = target
                    && let Some(Pane::Query(tab)) = self.tabs.get_mut(index)
                {
                    tab.insert(&text);
                    self.active = index;
                }
            }
            Some(ExplorerAction::Data {
                database,
                oid,
                title,
            }) => self.open_data(database, oid, title),
            Some(ExplorerAction::Ddl(object)) => {
                let ticket = self.next_ddl;
                self.next_ddl += 1;
                self.ddl_pending.insert(ticket, object.database.clone());
                link.send(PgCmd::Ddl { ticket, object });
            }
            None => {}
        }
        self.tab_area(ui);
    }

    fn tab_area(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let items: Vec<Tab<'_>> = self
            .tabs
            .iter()
            .map(|t| Tab {
                subtitle: Some(t.database()),
                dot: (t.is_running() || t.is_connecting()).then_some(p.accent),
                ..Tab::new(t.title())
            })
            .collect();
        let mut new_tab = false;
        let event = Panel::top("pg-tabs")
            .frame(Frame::new())
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    new_tab = icons::icon_button(ui, &icons::PLUS, tr(i18n::NEW_QUERY)).clicked();
                    tabs(ui, "pg-query-tabs", &items, self.active)
                })
                .inner
            })
            .inner;
        match event {
            Some(TabEvent::Select(i)) => self.active = i,
            Some(TabEvent::Close(i)) => match self.tabs.get(i) {
                Some(tab) if tab.guard().is_some() => {
                    let reason = tab.guard().map(tr).unwrap_or_default();
                    let confirm = Confirm::new(tab.title(), reason, tr(i18n::CLOSE));
                    self.closing = Some((tab.id(), confirm));
                }
                _ => self.close_tab(i),
            },
            Some(TabEvent::Move { from, to }) => {
                move_tab(&mut self.tabs, &mut self.active, from, to)
            }
            Some(TabEvent::Duplicate(_)) | None => {}
        }
        if new_tab {
            let database = self
                .tabs
                .get(self.active)
                .map_or_else(|| self.home.clone(), |t| t.database().to_owned());
            self.open_query(database);
        }
        self.closing_dialog(ui);
        if self.tabs.get(self.active).is_none() {
            let (title, hint) = (tr(i18n::NO_QUERY_TABS), tr(i18n::OPEN_DATA_HINT));
            controls::empty_state(ui, &icons::TERMINAL, title, hint);
            ui.vertical_centered(|ui| {
                ui.add_space(8.0);
                if ui.add(primary_button(ui, tr(i18n::NEW_QUERY))).clicked() {
                    new_tab = true;
                }
            });
            if new_tab {
                self.open_query(self.home.clone());
            }
            return;
        }
        // The link is taken out while drawing the tab, which needs it along with the view.
        let Some(link) = self.link.take() else {
            return;
        };
        self.active_tab(ui, &link);
        self.link = Some(link);
    }

    fn active_tab(&mut self, ui: &mut Ui, link: &Link) {
        let databases = self.explorer.databases();
        let active = self.active;
        match &mut self.tabs[active] {
            Pane::Query(tab) => {
                let databases = if databases.is_empty() {
                    vec![tab.database.clone()]
                } else {
                    databases
                };
                let catalog = self.catalogs.get(&tab.database).and_then(|c| c.as_deref());
                let cx = TabContext {
                    catalog,
                    databases: &databases,
                    history: &self.history,
                    read_only: self.read_only,
                    cx: &self.cx,
                };
                let out = tab.ui(ui, link, &cx, &mut self.layout, &mut self.layout_changed);
                if let Some(ran) = out.ran {
                    self.history.push(&ran, self.history_limit);
                    self.history_changed = true;
                }
                if let Some(database) = out.database {
                    self.want_catalog(&database);
                }
            }
            Pane::Data(tab) => {
                let out = tab.ui(ui, link, &self.cx);
                if let Some((key, pinned)) = out.pinned {
                    if pinned.is_empty() {
                        self.layout.pinned.remove(&key);
                    } else {
                        self.layout.pinned.insert(key, pinned);
                    }
                    self.layout_changed = true;
                }
                if let Some((key, hidden)) = out.hidden {
                    if hidden.is_empty() {
                        self.layout.hidden.remove(&key);
                    } else {
                        self.layout.hidden.insert(key, hidden);
                    }
                    self.layout_changed = true;
                }
                if let Some((key, filter)) = out.filter {
                    match filter {
                        Some(text) => self.layout.filters.insert(key, text),
                        None => self.layout.filters.remove(&key),
                    };
                    self.layout_changed = true;
                }
            }
        }
    }

    fn closing_dialog(&mut self, ui: &Ui) {
        let Some((tab, confirm)) = &mut self.closing else {
            return;
        };
        let tab = *tab;
        match confirm.show(ui.ctx()) {
            Some(true) => {
                self.closing = None;
                if let Some(index) = self.tabs.iter().position(|t| t.id() == tab) {
                    self.close_tab(index);
                }
            }
            Some(false) => self.closing = None,
            None => {}
        }
    }

    fn connecting(&self, ui: &mut Ui, since: Instant) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.35);
            ui.add(Spinner::new().size(24.0));
            ui.add_space(8.0);
            ui.label(tr(i18n::CONNECTING));
            ui.weak(format!("{} s", since.elapsed().as_secs()));
            ui.add_space(8.0);
            if ui.button(tr(i18n::CANCEL)).clicked()
                && let Some(link) = &self.link
            {
                link.send(PgCmd::StopConnecting);
            }
        });
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }

    /// `true` if a reconnect is requested.
    fn failed(&self, ui: &mut Ui, error: &UiError) -> bool {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.set_max_width(520.0);
            ui.heading(tr(error.title));
            ui.label(&error.detail);
            ui.add_space(10.0);
            self.link.is_some() && ui.add(primary_button(ui, tr(i18n::RETRY))).clicked()
        })
        .inner
    }
}

impl ConnectionView for PostgresView {
    #[cfg(test)]
    fn settled(&self) -> bool {
        !self.tabs.is_empty()
            && self
                .tabs
                .iter()
                .all(|t| !t.is_running() && !t.is_connecting())
    }

    fn poll(&mut self, budget: Duration) -> bool {
        let Some(link) = &mut self.link else {
            return false;
        };
        let mut events = Vec::new();
        let poll = link.poll(budget, |e| events.push(e));
        for event in events {
            self.event(event);
        }
        if poll == Poll::Closed {
            self.link = None;
            self.state = State::Failed(UiError::new(i18n::SESSION_DIED, ""));
        }
        poll == Poll::More
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        // It's taken out for a moment so the view can be changed while drawing.
        let state = std::mem::replace(&mut self.state, State::Connecting(Instant::now()));
        match &state {
            State::Connecting(since) => self.connecting(ui, *since),
            State::Failed(error) => {
                if self.failed(ui, error)
                    && let Some(link) = &self.link
                {
                    link.send(PgCmd::Connect);
                    self.state = State::Connecting(Instant::now());
                    return;
                }
            }
            State::Connected(info) => self.connected(ui, info),
        }
        self.state = state;
    }

    fn status(&self) -> ConnStatus {
        match &self.state {
            State::Connecting(_) => ConnStatus::Busy,
            State::Failed(_) => ConnStatus::Idle,
            State::Connected(_) if self.tabs.iter().any(Pane::is_running) => ConnStatus::Busy,
            State::Connected(_) => ConnStatus::Connected,
        }
    }

    fn close_guard(&self) -> Option<String> {
        let pending: Vec<String> = self
            .tabs
            .iter()
            .filter_map(|t| Some(format!("{}: {}", t.title(), tr(t.guard()?))))
            .collect();
        (!pending.is_empty()).then(|| pending.join("\n"))
    }

    fn set_history(&mut self, mut saved: History, limit: usize) {
        // It may arrive when something has already run: the new one goes after it.
        for entry in self.history.iter() {
            saved.push(&entry.text, limit);
        }
        self.history = saved;
        self.history_limit = limit;
    }

    fn take_history(&mut self) -> Option<History> {
        std::mem::take(&mut self.history_changed).then(|| self.history.clone())
    }

    fn set_layout(&mut self, saved: Layout) {
        self.layout = saved;
    }

    fn take_layout(&mut self) -> Option<Layout> {
        std::mem::take(&mut self.layout_changed).then(|| self.layout.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Key, Modifiers, vec2};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use thunderdb_postgres::filter::{Condition, Filter, Op};

    type H = Harness<'static, PostgresView>;

    fn until(h: &mut H, what: &str, ready: impl Fn(&PostgresView) -> bool) {
        let limit = Instant::now() + Duration::from_secs(20);
        while !ready(h.state()) {
            assert!(Instant::now() < limit, "never arrived: {what}");
            h.step();
            std::thread::sleep(Duration::from_millis(2));
        }
        h.run_steps(2);
    }

    fn query(view: &PostgresView) -> &QueryTab {
        match view.tabs.first() {
            Some(Pane::Query(t)) => t,
            _ => panic!("query tab missing"),
        }
    }

    impl PostgresView {
        fn open_cell(&mut self, row: usize, column: usize) {
            let Some(link) = self.link.take() else { return };
            if let Some(Pane::Data(t)) = self.tabs.get_mut(1) {
                t.open_cell(&link, row, column);
            }
            self.link = Some(link);
        }

        fn select_row(&mut self, row: usize) {
            if let Some(Pane::Data(t)) = self.tabs.get_mut(1) {
                t.select_row(row);
            }
        }
    }

    fn data(view: &PostgresView) -> &DataTab {
        match view.tabs.get(1) {
            Some(Pane::Data(t)) => t,
            _ => panic!("data tab missing"),
        }
    }

    /// Writes the SQL and runs all of it.
    fn run(h: &mut H, sql: &str) {
        if let Some(Pane::Query(t)) = h.state_mut().tabs.first_mut() {
            t.set_text(sql);
        }
        h.state_mut().active = 0;
        h.run_steps(2);
        h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Enter);
        h.run_steps(2);
    }

    fn idle(view: &PostgresView) -> bool {
        view.tabs
            .iter()
            .all(|t| !t.is_running() && !t.is_connecting())
    }

    fn data_mut(view: &mut PostgresView) -> &mut DataTab {
        match view.tabs.get_mut(1) {
            Some(Pane::Data(t)) => t,
            _ => panic!("data tab missing"),
        }
    }

    /// Connects to the test server as "invitado", with an empty query tab open.
    fn connect() -> (tokio::runtime::Runtime, H) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let cx = AppCx {
            runtime: runtime.handle().clone(),
            waker: Arc::new(|| {}),
        };
        let module = thunderdb_postgres::PostgresModule;
        let mut profile = Profile::new(&module);
        profile.config.insert("port".into(), 5440.into());
        profile.config.insert("username".into(), "invitado".into());
        module.profile_schema().normalize(&mut profile.config);
        let view = PostgresView::new(&profile, &HashMap::new(), &cx);
        let mut h = Harness::builder()
            .with_size(vec2(1280.0, 900.0))
            .build_ui_state(
                |ui, v: &mut PostgresView| {
                    crate::theme::install(ui.ctx());
                    while v.poll(Duration::from_millis(5)) {}
                    ConnectionView::ui(v, ui);
                },
                view,
            );
        until(&mut h, "conectar", |v| {
            v.status() == ConnStatus::Connected && !v.tabs.is_empty() && idle(v)
        });
        (runtime, h)
    }

    /// Creates `name` with five rows that have quotes, `%`, `_`, a backslash and NULL, and
    /// opens its data. The table survives a failed run: each test uses its own.
    fn filter_table(h: &mut H, name: &str) {
        run(
            h,
            &format!(
                "create table if not exists {name} (\"Nombre\" text, id int primary key, edad int, activo boolean, datos jsonb);\n\
                 delete from {name} where id is not null;\n\
                 insert into {name} values ('50%', 1, 20, true, '{{\"a\": 1}}'), ('a_b', 2, 30, false, null), \
                 ('O''Neil', 3, 40, null, '[1, 2]'), ('c:\\x', 4, 50, true, null), (null, 5, 60, false, null);\n\
                 select '{name}'::regclass::oid::int8"
            ),
        );
        until(h, "crear", |v| idle(v) && query(v).results.len() == 4);
        let results = &query(h.state()).results;
        assert!(
            results.iter().all(|o| o.error.is_none()),
            "{:?}",
            results[0].error
        );
        let oid: u32 = results[3].rows[0][0].as_deref().unwrap().parse().unwrap();
        h.state_mut()
            .open_data("postgres".into(), oid, format!("public.{name}"));
        until(h, "datos", |v| idle(v) && data(v).rows_len() == 5);
    }

    /// Applies a visual filter with the button and waits for the page and the count.
    fn filter(h: &mut H, any: bool, conditions: Vec<Condition>) -> usize {
        *data_mut(h.state_mut()).draft_mut() = Filter { any, conditions };
        h.run_steps(2);
        h.get_by_label(tr(i18n::APPLY_FILTER)).click();
        h.run_steps(2);
        until(h, "filtrar", |v| idle(v) && data(v).count().is_some());
        let tab = data(h.state());
        assert_eq!(tab.count(), Some(tab.rows_len() as u64));
        tab.rows_len()
    }

    fn condition(column: &str, op: Op, value: &str) -> Condition {
        Condition {
            column: column.into(),
            op,
            value: value.into(),
            value2: String::new(),
        }
    }

    #[test]
    #[ignore = "needs the PostgreSQL from dev/compose.yaml"]
    fn visual_filter_from_the_interface() {
        let (runtime, mut h) = connect();
        filter_table(&mut h, "ui_filtro");
        let key = "postgres.public.ui_filtro";

        // A condition on the selected column, with the value typed and Enter: `%` is not a wildcard.
        h.get_by_label(&format!("+ {}", tr(i18n::ADD_CONDITION)))
            .click();
        h.run_steps(2);
        assert_eq!(data(h.state()).draft().conditions.len(), 1);
        data_mut(h.state_mut()).draft_mut().conditions[0] = condition("Nombre", Op::Contains, "");
        h.run_steps(2);
        h.get_by_label(tr(i18n::INCOMPLETE));
        let value = h.get_by_label(tr(i18n::VALUE_HINT));
        value.focus();
        value.type_text("%");
        h.run_steps(2);
        h.key_press(Key::Enter);
        h.run_steps(2);
        until(&mut h, "contiene %", |v| {
            idle(v) && data(v).count() == Some(1)
        });
        assert_eq!(data(h.state()).cell(0, 0).as_deref(), Some("50%"));
        assert!(h.query_by_label_contains(tr(i18n::MATCHING_ONE)).is_some());

        // `_`, a backslash and a quote match themselves.
        assert_eq!(
            filter(
                &mut h,
                false,
                vec![condition("Nombre", Op::StartsWith, "a_")]
            ),
            1
        );
        assert_eq!(
            filter(
                &mut h,
                false,
                vec![condition("Nombre", Op::EndsWith, ":\\x")]
            ),
            1
        );
        assert_eq!(
            filter(
                &mut h,
                false,
                vec![condition("Nombre", Op::InList, "O'Neil, 50%")]
            ),
            2
        );
        // NULL is "not equal" too.
        assert_eq!(
            filter(
                &mut h,
                false,
                vec![condition("Nombre", Op::NotEquals, "a_b")]
            ),
            4
        );
        // Any of them: numbers, booleans and json.
        let between = Condition {
            value2: "45".into(),
            ..condition("edad", Op::Between, "35")
        };
        let any = vec![
            between,
            condition("activo", Op::IsTrue, ""),
            condition("datos", Op::Contains, "[1"),
        ];
        assert_eq!(filter(&mut h, true, any.clone()), 3);
        assert_eq!(filter(&mut h, false, any), 0);
        let all = vec![
            condition("edad", Op::GreaterOrEqual, "30"),
            condition("activo", Op::IsFalse, ""),
        ];
        assert_eq!(filter(&mut h, false, all), 2);
        assert!(h.state().layout.filters[key].contains("greater_or_equal"));

        // To SQL and back without touching it: nothing is asked.
        let generated = data(h.state()).page_filter().to_owned();
        h.get_by_label(tr(i18n::WRITE_SQL)).click();
        h.run_steps(2);
        assert_eq!(data(h.state()).sql_text(), Some(generated.as_str()));
        h.get_by_label(tr(i18n::VISUAL_FILTER)).click();
        h.run_steps(2);
        assert!(data(h.state()).sql_text().is_none());

        // Written by hand, going back asks first.
        h.get_by_label(tr(i18n::WRITE_SQL)).click();
        h.run_steps(2);
        data_mut(h.state_mut()).set_sql_text("id = 5");
        h.get_by_label(tr(i18n::APPLY_FILTER)).click();
        h.run_steps(2);
        until(&mut h, "sql", |v| idle(v) && data(v).count() == Some(1));
        h.get_by_label(tr(i18n::VISUAL_FILTER)).click();
        h.run_steps(2);
        h.get_by_label(tr(i18n::LEAVE_SQL_TITLE));
        h.query_all_by_label(tr(i18n::LEAVE_SQL))
            .last()
            .unwrap()
            .click();
        h.run_steps(2);
        until(&mut h, "visual", |v| idle(v) && data(v).count() == Some(2));
        assert!(data(h.state()).sql_text().is_none());

        // The filter is remembered when the table is opened again.
        let oid = {
            let close = h.state().tabs.len() - 1;
            h.state_mut().close_tab(close);
            h.run_steps(2);
            run(&mut h, "select 'ui_filtro'::regclass::oid::int8");
            until(&mut h, "oid", |v| idle(v) && query(v).results.len() == 1);
            query(h.state()).results[0].rows[0][0]
                .as_deref()
                .unwrap()
                .parse::<u32>()
                .unwrap()
        };
        h.state_mut()
            .open_data("postgres".into(), oid, "public.ui_filtro".into());
        until(&mut h, "reabrir", |v| idle(v) && data(v).count() == Some(2));
        assert_eq!(data(h.state()).rows_len(), 2);

        h.get_by_label(tr(i18n::CLEAR_FILTER)).click();
        h.run_steps(2);
        until(&mut h, "sin filtro", |v| {
            idle(v) && data(v).rows_len() == 5 && data(v).page_filter().is_empty()
        });
        assert!(!h.state().layout.filters.contains_key(key));
        drop(h);
        drop(runtime);
    }

    /// Right click at a point of the window, and waits for the menu.
    fn right_click(h: &mut H, at: egui::Pos2) {
        h.hover_at(at);
        h.run_steps(1);
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        h.run_steps(3);
    }

    /// Centre of the cell of the first row `row` rows below the header `column`. The header is
    /// the lowest node with its name: a filter's column selector shows it too.
    fn cell_at(h: &H, column: &str, row: usize) -> egui::Pos2 {
        let header = h
            .query_all_by_label(column)
            .map(|n| n.rect())
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .unwrap();
        egui::pos2(
            header.center().x,
            header.bottom() + 24.0 * row as f32 + 12.0,
        )
    }

    fn choose(h: &mut H, entry: thunderdb_core::Text) {
        h.get_by_label(tr(entry)).click();
        h.run_steps(2);
    }

    #[test]
    #[ignore = "needs the PostgreSQL from dev/compose.yaml"]
    fn text_search_from_the_data() {
        let (runtime, mut h) = connect();
        filter_table(&mut h, "ui_busqueda");
        let searched = |h: &mut H, what: &str, rows: usize| {
            until(h, what, |v| {
                idle(v) && data(v).rows_len() == rows && data(v).count() == Some(rows as u64)
            });
        };

        // Without regard to case, and a quote is just a quote.
        let search = h.get_by_label(tr(i18n::SEARCH_TEXT_HINT));
        search.focus();
        search.type_text("o'n");
        searched(&mut h, "o'n", 1);
        assert_eq!(data(h.state()).cell(0, 0).as_deref(), Some("O'Neil"));

        // Nor to accents, written or stored.
        for text in ["o'nEÍl", "Ó'neil"] {
            h.get_by_label(tr(i18n::CLEAR_SEARCH)).click();
            h.run_steps(2);
            let search = h.get_by_label(tr(i18n::SEARCH_TEXT_HINT));
            search.focus();
            search.type_text(text);
            searched(&mut h, text, 1);
        }

        // `_` is not a wildcard.
        h.get_by_label(tr(i18n::CLEAR_SEARCH)).click();
        h.run_steps(2);
        let search = h.get_by_label(tr(i18n::SEARCH_TEXT_HINT));
        search.focus();
        search.type_text("_");
        searched(&mut h, "_", 1);
        assert_eq!(data(h.state()).cell(0, 0).as_deref(), Some("a_b"));

        // Together with the visual filter, both must hold.
        assert_eq!(
            filter(&mut h, false, vec![condition("edad", Op::Greater, "20")]),
            1
        );
        assert_eq!(
            filter(&mut h, false, vec![condition("edad", Op::Greater, "30")]),
            0
        );
        h.get_by_label(tr(i18n::CLEAR_SEARCH)).click();
        h.run_steps(2);
        searched(&mut h, "sin búsqueda", 3);
        drop(runtime);
    }

    #[test]
    #[ignore = "needs the PostgreSQL from dev/compose.yaml"]
    fn filter_and_sort_from_the_data() {
        let (runtime, mut h) = connect();
        filter_table(&mut h, "ui_celdas");
        let key = "postgres.public.ui_celdas";

        // The header's menu sorts (NULL goes first when descending) and stops sorting.
        let nombre = h.get_by_label("Nombre").rect().center();
        right_click(&mut h, nombre);
        choose(&mut h, i18n::SORT_DESC);
        until(&mut h, "descendente", |v| {
            idle(v) && data(v).rows_len() == 5 && data(v).cell(0, 1).as_deref() == Some("5")
        });
        right_click(&mut h, nombre);
        choose(&mut h, i18n::SORT_NONE);
        until(&mut h, "sin orden", |v| {
            idle(v) && data(v).rows_len() == 5 && data(v).cell(0, 1).as_deref() == Some("1")
        });

        // A hidden column is remembered, and shown again from the status bar or the menu.
        let edad = h.get_by_label("edad").rect().center();
        right_click(&mut h, edad);
        choose(&mut h, i18n::HIDE_COLUMN);
        assert!(h.query_by_label("edad").is_none());
        assert_eq!(h.state().layout.hidden[key], ["edad"]);
        h.get_by_label(&i18n::count(1, i18n::HIDDEN_COLUMN, i18n::HIDDEN_COLUMNS))
            .click();
        h.run_steps(2);
        h.get_by_label("edad");
        assert!(!h.state().layout.hidden.contains_key(key));
        right_click(&mut h, edad);
        choose(&mut h, i18n::HIDE_COLUMN);
        right_click(&mut h, nombre);
        choose(&mut h, i18n::SHOW_ALL_COLUMNS);
        h.get_by_label("edad");

        // From a cell: exclude a value (NULL stays), then keep only NULL.
        let first = cell_at(&h, "Nombre", 0);
        right_click(&mut h, first);
        choose(&mut h, i18n::EXCLUDE_VALUE);
        until(&mut h, "excluir", |v| idle(v) && data(v).count() == Some(4));
        let null = cell_at(&h, "Nombre", 3);
        right_click(&mut h, null);
        assert!(h.query_by_label(tr(i18n::FILTER_BY_VALUE)).is_none());
        choose(&mut h, i18n::MENU_IS_NULL);
        until(&mut h, "es nulo", |v| idle(v) && data(v).count() == Some(1));
        assert_eq!(data(h.state()).cell(0, 1).as_deref(), Some("5"));
        let conditions = &data(h.state()).draft().conditions;
        assert_eq!(conditions.len(), 2);
        assert_eq!(conditions[1].op, Op::IsNull);

        // Filter by a value in a fresh filter, and copy it.
        h.get_by_label(tr(i18n::CLEAR_FILTER)).click();
        h.run_steps(2);
        until(&mut h, "sin filtro", |v| idle(v) && data(v).rows_len() == 5);
        let quote = cell_at(&h, "Nombre", 2);
        right_click(&mut h, quote);
        choose(&mut h, i18n::FILTER_BY_VALUE);
        until(&mut h, "filtrar", |v| idle(v) && data(v).count() == Some(1));
        assert_eq!(data(h.state()).cell(0, 0).as_deref(), Some("O'Neil"));
        let only = cell_at(&h, "Nombre", 0);
        right_click(&mut h, only);
        // The copy goes out in the frame of the click.
        h.get_by_label(tr(i18n::COPY_VALUE)).click();
        h.step();
        let copied = h
            .output()
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text == "O'Neil"));
        assert!(copied);
        drop(h);
        drop(runtime);
    }

    #[test]
    #[ignore = "needs the PostgreSQL from dev/compose.yaml"]
    fn data_tab_from_the_interface() {
        let (runtime, mut h) = connect();

        // A dangerous statement asks for confirmation.
        run(&mut h, "drop table if exists ui_datos");
        h.get_by_label(tr(i18n::DANGER_TITLE));
        h.query_all_by_label(tr(i18n::RUN_ANYWAY))
            .last()
            .unwrap()
            .click();
        h.run_steps(2);
        until(&mut h, "drop", |v| idle(v) && !query(v).results.is_empty());
        assert!(query(h.state()).results[0].error.is_none());

        run(
            &mut h,
            "create table ui_datos (id int generated by default as identity (start with 100) primary key, nombre text not null default 'x');\n\
             insert into ui_datos values (1, 'uno'), (2, 'dos');\n\
             select 'ui_datos'::regclass::oid::int8",
        );
        until(&mut h, "crear", |v| idle(v) && query(v).results.len() == 3);
        let results = &query(h.state()).results;
        assert!(results.iter().all(|o| o.error.is_none()));
        let oid: u32 = results[2].rows[0][0].as_deref().unwrap().parse().unwrap();

        // An open transaction is visible and can be rolled back.
        run(&mut h, "begin");
        until(&mut h, "begin", |v| query(v).tx == TxState::Open);
        assert!(h.query_by_label_contains(tr(i18n::TX_OPEN)).is_some());
        h.get_by_label(tr(i18n::ROLLBACK)).click();
        h.run_steps(2);
        until(&mut h, "rollback", |v| {
            idle(v) && query(v).tx == TxState::Idle
        });

        // A query's plan.
        if let Some(Pane::Query(t)) = h.state_mut().tabs.first_mut() {
            t.set_text("select * from ui_datos where id = 1");
        }
        h.run_steps(2);
        h.key_press_modifiers(Modifiers::COMMAND, Key::E);
        h.run_steps(2);
        until(&mut h, "explain", |v| {
            idle(v) && query(v).results.first().is_some_and(|o| o.plan.is_some())
        });

        // Data tab: a cell is edited, a row is added and another is deleted.
        h.state_mut()
            .open_data("postgres".into(), oid, "public.ui_datos".into());
        until(&mut h, "datos", |v| idle(v) && data(v).rows_len() == 2);
        h.state_mut().open_cell(0, 1);
        h.run_steps(2);
        h.state_mut().tabs[1].edit_text("primero");
        h.get_by_label(tr(i18n::SAVE)).click();
        h.run_steps(2);
        assert_eq!(data(h.state()).cell(0, 1).as_deref(), Some("primero"));
        h.state_mut().select_row(1);
        h.run_steps(2);
        h.get_by_label(tr(i18n::DELETE_ROW)).click();
        h.run_steps(2);
        h.get_by_label(tr(i18n::ADD_ROW)).click();
        h.run_steps(2);
        assert!(data(h.state()).has_changes());
        h.get_by_label(tr(i18n::APPLY)).click();
        h.run_steps(2);
        h.get_by_label(tr(i18n::APPLY_TITLE));
        // The dialog's button is the last one with that name.
        h.query_all_by_label(tr(i18n::APPLY))
            .last()
            .unwrap()
            .click();
        h.run_steps(2);
        until(&mut h, "aplicar", |v| {
            idle(v) && !data(v).has_changes() && data(v).rows_len() == 2
        });
        // The new row has the default values.
        let tab = data(h.state());
        assert_eq!(tab.cell(0, 1).as_deref(), Some("primero"));
        assert_eq!(tab.cell(1, 0).as_deref(), Some("100"));
        assert_eq!(tab.cell(1, 1).as_deref(), Some("x"));
        drop(h);
        drop(runtime);
    }
}
