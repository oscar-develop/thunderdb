//! View of the MongoDB module: explorer on the left (databases, collections and indexes),
//! and collection and console tabs.

mod admin;
mod collection;
mod console;
mod docview;
mod filter_bar;
mod query_bar;

use std::borrow::Cow;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Frame, Id, Margin, Panel, RichText, Spinner, Ui};
use thunderdb_core::history::History;
use thunderdb_core::layout::Layout;
use thunderdb_core::link::{Event, Poll, UiLink};
use thunderdb_core::secrets::Secret;
use thunderdb_core::{Module, Profile, UiError};
use thunderdb_mongo::conn::{ServerInfo, Target};
use thunderdb_mongo::session::{self, MongoCmd, MongoEvt};
use thunderdb_mongo::tree::{ItemKind, LoadState, MongoTree, Request};

use self::collection::CollectionTab;
use self::console::ConsoleTab;
use self::docview::DocView;

/// Key of the document view in the profile's preferences.
const DOC_VIEW: &str = "mongo.docs";
use crate::i18n::{self, tr};
use crate::registry::{AppCx, ConnStatus, ConnectionView, ModuleUi, Probe, spawn_probe};
use crate::theme::{Palette, palette, primary_button};
use crate::widgets::controls;
use crate::widgets::icons;
use crate::widgets::list::ListState;
use crate::widgets::tabs::{Tab, TabEvent, move_tab, tabs};
use crate::widgets::tree_view::{TreeEvent, TreeRow, TreeSource, tree_view};

pub type Link = UiLink<MongoCmd, MongoEvt>;

pub struct MongoUi;

impl ModuleUi for MongoUi {
    fn module(&self) -> &dyn Module {
        &thunderdb_mongo::MongoModule
    }

    fn open(
        &self,
        profile: &Profile,
        secrets: HashMap<String, Secret>,
        cx: &AppCx,
    ) -> Box<dyn ConnectionView> {
        Box::new(MongoView::new(profile, &secrets, cx))
    }

    fn probe(&self, profile: &Profile, secrets: HashMap<String, Secret>, cx: &AppCx) -> Probe {
        let target = Target::new(profile, &secrets);
        spawn_probe(cx, async move { Ok(target?.probe().await?.to_string()) })
    }
}

/// `12.3 ms` or `1.20 s`.
pub fn elapsed(elapsed: Duration) -> String {
    crate::modules::postgres::elapsed_label(elapsed)
}

enum State {
    Connecting(Instant),
    Connected(ServerInfo),
    Failed(UiError),
}

enum Pane {
    Collection(Box<CollectionTab>),
    Console(Box<ConsoleTab>),
}

impl Pane {
    fn id(&self) -> u64 {
        match self {
            Pane::Collection(t) => t.id,
            Pane::Console(t) => t.id,
        }
    }

    fn title(&self) -> &str {
        match self {
            Pane::Collection(t) => &t.title,
            Pane::Console(t) => &t.title,
        }
    }

    fn database(&self) -> &str {
        match self {
            Pane::Collection(t) => &t.database,
            Pane::Console(t) => &t.database,
        }
    }

    fn is_running(&self) -> bool {
        match self {
            Pane::Collection(t) => t.is_running(),
            Pane::Console(t) => t.is_running(),
        }
    }
}

/// What is asked for from the explorer.
enum Action {
    Collection {
        database: String,
        name: String,
        view: bool,
    },
    Console(String),
}

struct MongoView {
    cx: AppCx,
    read_only: bool,
    page_size: usize,
    link: Option<Link>,
    state: State,
    home: String,
    tree: MongoTree,
    list: ListState,
    opened_home: bool,
    tabs: Vec<Pane>,
    active: usize,
    next_tab: u64,
    next_console: usize,
    history: History,
    history_limit: usize,
    history_changed: bool,
    layout: Layout,
    layout_changed: bool,
}

impl MongoView {
    fn doc_view(&self) -> DocView {
        self.layout
            .views
            .get(DOC_VIEW)
            .and_then(|v| DocView::from_key(v))
            .unwrap_or_default()
    }

    fn new(profile: &Profile, secrets: &HashMap<String, Secret>, cx: &AppCx) -> Self {
        let (link, state, home, page_size) = match Target::new(profile, secrets) {
            Ok(target) => {
                let home = if target.database.is_empty() {
                    target.url_database().unwrap_or_default()
                } else {
                    target.database.clone()
                };
                let page_size = target.page_size;
                let link = session::start(&cx.runtime, target, cx.waker.clone());
                (
                    Some(link),
                    State::Connecting(Instant::now()),
                    home,
                    page_size,
                )
            }
            Err(e) => (None, State::Failed(e), String::new(), 100),
        };
        Self {
            cx: cx.clone(),
            read_only: profile.bool("read_only"),
            page_size,
            link,
            state,
            home,
            tree: MongoTree::default(),
            list: ListState::default(),
            opened_home: false,
            tabs: Vec::new(),
            active: 0,
            next_tab: 1,
            next_console: 1,
            history: History::default(),
            history_limit: usize::MAX,
            history_changed: false,
            layout: Layout::default(),
            layout_changed: false,
        }
    }

    fn load(&self, request: Request) {
        if let Some(link) = &self.link {
            link.send(MongoCmd::Load {
                ticket: request.ticket,
                node: request.node,
            });
        }
    }

    fn find(&mut self, id: u64) -> Option<&mut Pane> {
        self.tabs.iter_mut().find(|t| t.id() == id)
    }

    fn collection(&mut self, id: u64) -> Option<&mut CollectionTab> {
        match self.find(id)? {
            Pane::Collection(t) => Some(t),
            Pane::Console(_) => None,
        }
    }

    fn event(&mut self, event: Event<MongoEvt>) {
        match event.body {
            MongoEvt::Connected(info) => {
                self.state = State::Connected(info);
                let request = self.tree.reset();
                self.opened_home = false;
                self.load(request);
            }
            MongoEvt::Failed(e) => self.state = State::Failed(e),
            MongoEvt::Loaded { ticket, result } => {
                self.tree.loaded(ticket, result);
                // The profile's database expands by itself.
                if !self.opened_home
                    && self.tree.root == LoadState::Loaded
                    && let Some(row) = self.tree.find_root(&self.home)
                {
                    self.opened_home = true;
                    if let Some(request) = self.tree.toggle(row) {
                        self.load(request);
                    }
                }
            }
            MongoEvt::Page { tab, run, result } => {
                if let Some(t) = self.collection(tab) {
                    t.page_event(run, result);
                }
            }
            MongoEvt::Counted { tab, run, result } => {
                if let Some(t) = self.collection(tab) {
                    t.counted(run, result);
                }
            }
            MongoEvt::Written { tab, run, result } => {
                let reload = self.collection(tab).is_some_and(|t| t.written(run, result));
                if reload && let Some(link) = self.link.take() {
                    if let Some(t) = self.collection(tab) {
                        t.reload(&link);
                    }
                    self.link = Some(link);
                }
            }
            MongoEvt::Exporting { tab, run, docs } => {
                if let Some(t) = self.collection(tab) {
                    t.exporting(run, docs);
                }
            }
            MongoEvt::Exported {
                tab,
                run,
                path,
                result,
            } => {
                if let Some(t) = self.collection(tab) {
                    t.exported(run, &path, result);
                }
            }
            MongoEvt::Reply { tab, run, result } => {
                if let Some(Pane::Console(t)) = self.find(tab) {
                    t.reply(run, result);
                }
            }
            MongoEvt::Inspected { ticket, document } => {
                if let Some(t) = self.collection(ticket >> 32) {
                    t.inspected(ticket, document);
                }
            }
            MongoEvt::Admin { tab, run, result } => {
                if let Some(t) = self.collection(tab & !admin::ADMIN_TAB) {
                    t.admin().reply(run, result);
                }
            }
            MongoEvt::Stopped { tab, run, error } if tab & admin::ADMIN_TAB != 0 => {
                if let Some(t) = self.collection(tab & !admin::ADMIN_TAB) {
                    t.admin().stopped(run, error);
                }
            }
            MongoEvt::Stopped { tab, run, error } => match self.find(tab) {
                Some(Pane::Collection(t)) => t.stopped(run, error),
                Some(Pane::Console(t)) => t.stopped(run, error),
                None => {}
            },
        }
    }

    fn open_collection(&mut self, database: String, name: String, view: bool) {
        // If it's already open, go to it; to have it twice there's "Duplicate".
        if let Some(index) = self.tabs.iter().position(
            |t| matches!(t, Pane::Collection(c) if c.database == database && c.collection == name),
        ) {
            self.active = index;
            return;
        }
        let id = self.next_tab;
        self.next_tab += 1;
        let mut tab = CollectionTab::new(id, database, name, view, self.read_only, self.page_size);
        tab.set_doc_view(self.doc_view());
        self.tabs.push(Pane::Collection(Box::new(tab)));
        self.active = self.tabs.len() - 1;
    }

    /// Opens another tab of the same collection, with the same search.
    fn duplicate_tab(&mut self, index: usize) {
        let Some(Pane::Collection(tab)) = self.tabs.get(index) else {
            return;
        };
        let id = self.next_tab;
        self.next_tab += 1;
        let copy = tab.duplicate(id);
        self.tabs
            .insert(index + 1, Pane::Collection(Box::new(copy)));
        self.active = index + 1;
    }

    fn open_console(&mut self, database: String) {
        let id = self.next_tab;
        self.next_tab += 1;
        let number = self.next_console;
        self.next_console += 1;
        let database = if database.is_empty() {
            "admin".to_owned()
        } else {
            database
        };
        let tab = ConsoleTab::new(id, number, database, self.read_only);
        self.tabs.push(Pane::Console(Box::new(tab)));
        self.active = self.tabs.len() - 1;
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(index);
        if let Some(link) = &self.link {
            link.send(MongoCmd::Cancel(tab.id()));
            link.send(MongoCmd::Cancel(tab.id() | admin::ADMIN_TAB));
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
    }

    fn explorer(&mut self, ui: &mut Ui) -> Option<Action> {
        let margin = Margin::symmetric(10, 6);
        let mut action = None;
        let selected = self
            .list
            .selected
            .and_then(|row| self.tree.row(row))
            .map(|r| r.item.clone());
        Panel::top("mg-explorer-bar")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr(i18n::EXPLORER)).font(crate::theme::semibold(13.5)));
                    if self.tree.is_loading() {
                        ui.add(Spinner::new().size(12.0));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icons::icon_button(ui, &icons::REFRESH, tr(i18n::REFRESH))
                            .on_hover_text(tr(i18n::REFRESH_HELP))
                            .clicked()
                        {
                            let request = self.tree.refresh(self.list.selected);
                            self.load(request);
                        }
                        let database = selected
                            .as_ref()
                            .and_then(|i| i.database().map(str::to_owned))
                            .unwrap_or_else(|| self.home.clone());
                        if icons::icon_button(ui, &icons::TERMINAL, tr(i18n::MG_CONSOLE))
                            .on_hover_text(tr(i18n::MG_CONSOLE_HELP))
                            .clicked()
                        {
                            action = Some(Action::Console(database));
                        }
                    });
                });
            });
        match &self.tree.root {
            LoadState::Loading if self.tree.is_empty() => {
                ui.vertical_centered(|ui| {
                    ui.add_space(20.0);
                    ui.add(Spinner::new());
                });
                return action;
            }
            LoadState::Failed(e) => {
                let e = e.clone();
                ui.vertical_centered(|ui| {
                    ui.add_space(20.0);
                    ui.set_max_width(260.0);
                    ui.label(tr(e.title));
                    ui.weak(&e.detail);
                    if ui.button(tr(i18n::RETRY)).clicked() {
                        let request = self.tree.reset();
                        self.load(request);
                    }
                });
                return action;
            }
            _ => {}
        }
        let id = Id::unique(("mg-tree", ui.scope_id()));
        let source = Rows {
            tree: &self.tree,
            p: palette(ui),
        };
        let out = tree_view(ui, id, &mut self.list, &source);
        match out.event {
            Some(TreeEvent::Toggle(row)) => {
                if let Some(request) = self.tree.toggle(row) {
                    self.load(request);
                }
            }
            Some(TreeEvent::Open(row)) => {
                if let Some(r) = self.tree.row(row) {
                    match (r.item.collection(), r.item.kind) {
                        (Some((database, name)), kind) => {
                            action = Some(Action::Collection {
                                database: database.to_owned(),
                                name: name.to_owned(),
                                view: kind == ItemKind::View,
                            });
                        }
                        (None, ItemKind::Database) => {
                            if let Some(request) = self.tree.toggle(row) {
                                self.load(request);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some(TreeEvent::Copy(row)) => {
                if let Some(r) = self.tree.row(row) {
                    let text = match r.item.collection() {
                        Some((database, name)) => format!("{database}.{name}"),
                        None => r.item.name.clone(),
                    };
                    ui.ctx().copy_text(text);
                }
            }
            Some(TreeEvent::Action(_)) | None => {}
        }
        action
    }

    fn connected(&mut self, ui: &mut Ui, info: &ServerInfo) {
        let p = palette(ui);
        Panel::top("mg-bar")
            .frame(Frame::new().inner_margin(Margin::symmetric(10, 6)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(info.to_string()).font(crate::theme::semibold(13.5)));
                    ui.label(RichText::new(&info.topology).color(p.muted));
                    if self.read_only {
                        controls::pill(ui, tr(i18n::READ_ONLY), p.accent_ink);
                    }
                });
            });
        let width = ui.available_width();
        let mut action = None;
        Panel::left("mg-explorer")
            .resizable(true)
            .default_size(280.0)
            .size_range(180.0..=(width - 320.0).max(180.0))
            .frame(Frame::new())
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                action = self.explorer(ui);
            });
        match action {
            Some(Action::Collection {
                database,
                name,
                view,
            }) => self.open_collection(database, name, view),
            Some(Action::Console(database)) => self.open_console(database),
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
                dot: t.is_running().then_some(p.accent),
                duplicable: matches!(t, Pane::Collection(_)),
                ..Tab::new(t.title())
            })
            .collect();
        let mut new_console = false;
        let event = Panel::top("mg-tabs")
            .frame(Frame::new())
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    new_console =
                        icons::icon_button(ui, &icons::PLUS, tr(i18n::MG_CONSOLE)).clicked();
                    tabs(ui, "mg-tabs-strip", &items, self.active)
                })
                .inner
            })
            .inner;
        match event {
            Some(TabEvent::Select(i)) => self.active = i,
            Some(TabEvent::Close(i)) => self.close_tab(i),
            Some(TabEvent::Move { from, to }) => {
                move_tab(&mut self.tabs, &mut self.active, from, to)
            }
            Some(TabEvent::Duplicate(i)) => self.duplicate_tab(i),
            None => {}
        }
        if new_console {
            self.open_console(self.home.clone());
        }
        let Some(link) = self.link.take() else {
            return;
        };
        let databases = self.tree.databases();
        match self.tabs.get_mut(self.active) {
            Some(Pane::Collection(tab)) => {
                tab.ui(
                    ui,
                    &link,
                    &self.cx,
                    &mut self.layout,
                    &mut self.layout_changed,
                );
                if let Some(view) = tab.take_view_change() {
                    self.layout
                        .views
                        .insert(DOC_VIEW.to_owned(), view.key().to_owned());
                    self.layout_changed = true;
                }
            }
            Some(Pane::Console(tab)) => {
                let databases = if databases.is_empty() {
                    vec![tab.database.clone()]
                } else {
                    databases
                };
                if let Some(ran) = tab.ui(ui, &link, &databases, &self.history) {
                    self.history.push(&ran, self.history_limit);
                    self.history_changed = true;
                }
            }
            None => {
                controls::empty_state(ui, &icons::DATABASE, tr(i18n::MG_NO_TABS), "");
            }
        }
        self.link = Some(link);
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
                link.send(MongoCmd::StopConnecting);
            }
        });
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }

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

impl ConnectionView for MongoView {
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
        let state = std::mem::replace(&mut self.state, State::Connecting(Instant::now()));
        match &state {
            State::Connecting(since) => self.connecting(ui, *since),
            State::Failed(error) => {
                if self.failed(ui, error)
                    && let Some(link) = &self.link
                {
                    link.send(MongoCmd::Connect);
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

    fn set_history(&mut self, mut saved: History, limit: usize) {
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
        // Tabs opened before it was read use the saved view.
        let view = self.doc_view();
        for tab in &mut self.tabs {
            if let Pane::Collection(t) = tab {
                t.set_doc_view(view);
            }
        }
    }

    fn take_layout(&mut self) -> Option<Layout> {
        std::mem::take(&mut self.layout_changed).then(|| self.layout.clone())
    }
}

struct Rows<'a> {
    tree: &'a MongoTree,
    p: &'a Palette,
}

impl TreeSource for Rows<'_> {
    fn len(&self) -> usize {
        self.tree.len()
    }

    /// Collections open with a double click; their indexes, with the arrow.
    fn opens(&self, index: usize) -> bool {
        self.tree
            .row(index)
            .is_some_and(|r| r.item.collection().is_some())
    }

    fn row(&self, index: usize) -> Option<TreeRow<'_>> {
        let r = self.tree.row(index)?;
        let detail: Cow<'_, str> = match r.state {
            LoadState::Loading => tr(i18n::LOADING).into(),
            LoadState::Failed(e) => format!("× {}", tr(e.title)).into(),
            // Database size or number of documents, with the language's separators.
            _ => match r.item.kind {
                ItemKind::Database => i18n::decimal(r.item.detail.clone()).into(),
                _ => match r.item.detail.parse::<usize>() {
                    Ok(count) => i18n::number(count).into(),
                    Err(_) => r.item.detail.as_str().into(),
                },
            },
        };
        let (tag, color): (&str, Color32) = match r.item.kind {
            ItemKind::Database => (tr(i18n::MG_TAG_DATABASE), self.p.accent_ink),
            ItemKind::Collection => (tr(i18n::MG_TAG_COLLECTION), self.p.key),
            ItemKind::View => (tr(i18n::TAG_VIEW), self.p.string),
            ItemKind::TimeSeries => (tr(i18n::MG_TAG_SERIES), self.p.number),
            ItemKind::Index => (tr(i18n::MG_TAG_INDEX), self.p.muted),
        };
        Some(TreeRow {
            label: r.item.name.as_str().into(),
            detail,
            tag: Some((tag.into(), color)),
            depth: r.depth,
            open: r.open,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::sync::Arc;
    use thunderdb_mongo::filter::{Class, Condition, Filter, Op};

    type H = Harness<'static, MongoView>;

    fn until(h: &mut H, what: &str, ready: impl Fn(&MongoView) -> bool) {
        let limit = Instant::now() + Duration::from_secs(20);
        while !ready(h.state()) {
            assert!(
                Instant::now() < limit,
                "no llega: {what}: {}",
                ready_debug(h.state()).unwrap_or_default()
            );
            h.step();
            std::thread::sleep(Duration::from_millis(2));
        }
        h.run_steps(2);
    }

    fn ready_debug(view: &MongoView) -> Option<String> {
        match view.tabs.get(view.active)? {
            Pane::Collection(t) => Some(t.debug()),
            Pane::Console(_) => None,
        }
    }

    fn collection(view: &MongoView) -> &CollectionTab {
        match view.tabs.get(view.active) {
            Some(Pane::Collection(t)) => t,
            _ => panic!("collection tab missing"),
        }
    }

    fn console(view: &MongoView) -> &ConsoleTab {
        match view.tabs.get(view.active) {
            Some(Pane::Console(t)) => t,
            _ => panic!("console missing"),
        }
    }

    /// Prepares the data with the driver, apart from the view.
    fn setup(runtime: &tokio::runtime::Runtime) {
        runtime.block_on(async {
            let mut profile = Profile::new(&thunderdb_mongo::MongoModule);
            profile.config.insert("port".into(), 27040.into());
            let target = Target::new(&profile, &HashMap::new()).unwrap();
            let client = target.client().await.unwrap();
            let db = client.database("thunderdb_interfaz");
            db.drop().await.unwrap();
            let docs: Vec<thunderdb_mongo::bson::Document> = (0..30)
                .map(|i| thunderdb_mongo::bson::doc! { "_id": i, "nombre": format!("n{i}"), "par": i % 2 == 0 })
                .collect();
            db.collection("cosas").insert_many(docs).await.unwrap();
        });
    }

    #[test]
    #[ignore = "needs the MongoDB from dev/compose.yaml"]
    fn mongo_from_the_interface() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        setup(&runtime);
        let cx = AppCx {
            runtime: runtime.handle().clone(),
            waker: Arc::new(|| {}),
        };
        let module = thunderdb_mongo::MongoModule;
        let mut profile = Profile::new(&module);
        profile.config.insert("port".into(), 27040.into());
        profile
            .config
            .insert("database".into(), "thunderdb_interfaz".into());
        module.profile_schema().normalize(&mut profile.config);
        let view = MongoView::new(&profile, &HashMap::new(), &cx);
        let mut h = Harness::builder()
            .with_size(vec2(1280.0, 900.0))
            .build_ui_state(
                |ui, v: &mut MongoView| {
                    crate::theme::install(ui.ctx());
                    while v.poll(Duration::from_millis(5)) {}
                    ConnectionView::ui(v, ui);
                },
                view,
            );
        // Connects and expands the profile's database by itself.
        until(&mut h, "conectar", |v| {
            v.tree.len() > 1 && !v.tree.is_loading() && v.status() == ConnStatus::Connected
        });
        h.state_mut()
            .open_collection("thunderdb_interfaz".into(), "cosas".into(), false);
        until(&mut h, "page", |v| {
            !collection(v).is_running() && collection(v).page().is_some()
        });
        assert_eq!(collection(h.state()).page().unwrap().docs.len(), 30);

        // Filter typed in the field and Run.
        if let Some(Pane::Collection(t)) = h.state_mut().tabs.last_mut() {
            t.set_filter(r#"{ "par": true }"#);
        }
        h.get_by_label(tr(i18n::MG_RUN)).click();
        h.run_steps(2);
        until(&mut h, "filtro", |v| {
            !collection(v).is_running() && collection(v).page().is_some_and(|p| p.docs.len() == 15)
        });

        // New document from the dialog.
        h.get_by_label(tr(i18n::MG_NEW_DOC)).click();
        h.run_steps(2);
        if let Some(Pane::Collection(t)) = h.state_mut().tabs.last_mut() {
            t.edit_text(r#"{ "_id": 100, "nombre": "nuevo", "par": true }"#);
        }
        h.run_steps(2);
        h.get_by_label(tr(i18n::SAVE)).click_accesskit();
        h.run_steps(2);
        until(&mut h, "insertar", |v| {
            !collection(v).is_running() && collection(v).page().is_some_and(|p| p.docs.len() == 16)
        });

        // Open the document, edit it and delete it.
        let link = h.state_mut().link.take().unwrap();
        if let Some(Pane::Collection(t)) = h.state_mut().tabs.last_mut() {
            t.open(&link, 15);
        }
        h.state_mut().link = Some(link);
        h.run_steps(2);
        until(&mut h, "visor", |_| true);
        h.get_by_label(tr(i18n::MG_EDIT_DOC)).click();
        h.run_steps(2);
        if let Some(Pane::Collection(t)) = h.state_mut().tabs.last_mut() {
            t.edit_text(r#"{ "nombre": "cambiado", "par": true }"#);
        }
        h.run_steps(2);
        h.get_by_label(tr(i18n::SAVE)).click_accesskit();
        h.run_steps(2);
        until(&mut h, "sustituir", |v| {
            !collection(v).is_running()
                && collection(v).page().is_some_and(|p| {
                    p.cells
                        .iter()
                        .any(|r| r.iter().any(|c| c.as_deref() == Some("cambiado")))
                })
        });

        // The console asks for confirmation to drop the collection.
        h.state_mut().open_console("thunderdb_interfaz".into());
        h.run_steps(2);
        if let Some(Pane::Console(t)) = h.state_mut().tabs.last_mut() {
            t.set_text(r#"{ "count": "cosas" }"#);
        }
        h.get_by_label(tr(i18n::MG_RUN)).click();
        h.run_steps(2);
        until(&mut h, "count", |v| {
            !console(v).is_running() && console(v).has_reply()
        });
        if let Some(Pane::Console(t)) = h.state_mut().tabs.last_mut() {
            t.set_text(r#"{ "drop": "cosas" }"#);
        }
        h.get_by_label(tr(i18n::MG_RUN)).click();
        h.run_steps(2);
        h.get_by_label(tr(i18n::DANGER_TITLE));
        h.query_all_by_label(tr(i18n::RUN_ANYWAY))
            .last()
            .unwrap()
            .click();
        h.run_steps(2);
        until(&mut h, "drop", |v| {
            !console(v).is_running() && console(v).has_reply()
        });
        drop(h);
        drop(runtime);
    }
    fn tab_mut(view: &mut MongoView) -> &mut CollectionTab {
        match view.tabs.get_mut(view.active) {
            Some(Pane::Collection(t)) => t,
            _ => panic!("collection tab missing"),
        }
    }

    /// Connected to the test server, with `database.name` open and its first page read.
    fn open(
        database: &str,
        name: &str,
        docs: Vec<thunderdb_mongo::bson::Document>,
    ) -> (tokio::runtime::Runtime, H) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let module = thunderdb_mongo::MongoModule;
        let mut profile = Profile::new(&module);
        profile.config.insert("port".into(), 27040.into());
        runtime.block_on(async {
            let target = Target::new(&profile, &HashMap::new()).unwrap();
            let client = target.client().await.unwrap();
            let db = client.database(database);
            db.drop().await.unwrap();
            db.collection(name).insert_many(docs).await.unwrap();
        });
        let cx = AppCx {
            runtime: runtime.handle().clone(),
            waker: Arc::new(|| {}),
        };
        profile.config.insert("database".into(), database.into());
        module.profile_schema().normalize(&mut profile.config);
        let view = MongoView::new(&profile, &HashMap::new(), &cx);
        let mut h = Harness::builder()
            .with_size(vec2(1400.0, 900.0))
            .build_ui_state(
                |ui, v: &mut MongoView| {
                    crate::theme::install(ui.ctx());
                    while v.poll(Duration::from_millis(5)) {}
                    ConnectionView::ui(v, ui);
                },
                view,
            );
        until(&mut h, "conectar", |v| {
            v.tree.len() > 1 && !v.tree.is_loading() && v.status() == ConnStatus::Connected
        });
        h.state_mut()
            .open_collection(database.into(), name.into(), false);
        until(&mut h, "page", |v| {
            !collection_running(v) && collection(v).page().is_some()
        });
        (runtime, h)
    }

    /// Only a page or a write counts: the count of what matches may go on.
    fn collection_running(view: &MongoView) -> bool {
        collection(view).is_running() && collection(view).count().is_none()
    }

    /// Waits for the page of the filter, and the count of what matches it.
    fn found(h: &mut H, what: &str) -> usize {
        until(h, what, |v| {
            let tab = collection(v);
            !tab.is_running() && tab.page().is_some()
        });
        let tab = collection(h.state());
        let docs = tab.page().unwrap().docs.len();
        if !tab.filter_text().trim().is_empty() {
            assert_eq!(tab.count(), Some(docs as u64), "{what}");
        }
        docs
    }

    fn apply(h: &mut H, any: bool, conditions: Vec<Condition>) -> usize {
        tab_mut(h.state_mut()).visual_mut().draft = Filter { any, conditions };
        h.run_steps(2);
        h.get_by_label(tr(i18n::MG_RUN)).click();
        h.run_steps(2);
        found(h, "filtro")
    }

    fn condition(field: &str, class: Class, op: Op, value: &str) -> Condition {
        Condition {
            field: field.into(),
            class,
            op,
            value: value.into(),
            value2: String::new(),
        }
    }

    fn right_click(h: &mut H, at: egui::Pos2) {
        h.hover_at(at);
        h.run_steps(1);
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run_steps(3);
    }

    /// The table's header of a field: the lowest node with its name, below the filter's.
    fn header(h: &H, field: &str) -> egui::Rect {
        h.query_all_by_label(field)
            .map(|n| n.rect())
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .unwrap()
    }

    /// Centre of the cell `row` rows below the header of `field`.
    fn cell_at(h: &H, field: &str, row: usize) -> egui::Pos2 {
        let header = header(h, field);
        egui::pos2(
            header.center().x,
            header.bottom() + 24.0 * row as f32 + 12.0,
        )
    }

    #[test]
    #[ignore = "needs the MongoDB from dev/compose.yaml"]
    fn visual_filter_from_the_interface() {
        use thunderdb_mongo::bson::{DateTime, doc};
        let day = |text: &str| DateTime::parse_rfc3339_str(text).unwrap();
        let docs = vec![
            doc! { "_id": 1, "nombre": "Ana", "edad": 30, "alta": day("2024-05-01T10:00:00Z"), "activo": true, "ciudad": "Lleida" },
            doc! { "_id": 2, "nombre": "a.b", "edad": 45, "alta": day("2024-05-02T00:00:00Z"), "activo": false, "ciudad": "Barcelona" },
            doc! { "_id": 3, "nombre": "O'Neil", "edad": 22, "alta": day("2023-12-31T23:00:00Z"), "activo": true },
            doc! { "_id": 4, "nombre": "50%", "edad": 61.5, "alta": day("2024-06-15T00:00:00Z"), "activo": null, "ciudad": null },
            doc! { "_id": 5, "nombre": "ana maría", "edad": 30, "alta": day("2024-05-01T23:59:00Z"), "activo": false, "ciudad": "Lleida" },
        ];
        let (runtime, mut h) = open("thunderdb_filtro_ui", "personas", docs);
        assert_eq!(collection(h.state()).page().unwrap().docs.len(), 5);

        // The conditions show by default. A new one, typed and with Enter: without case.
        h.get_by_label(&format!("+ {}", tr(i18n::ADD_CONDITION)))
            .click();
        h.run_steps(2);
        let visual = collection(h.state()).visual();
        assert!(visual.on);
        assert_eq!(visual.draft.conditions.len(), 1);
        assert_eq!(visual.class("nombre"), Class::Text);
        assert_eq!(visual.class("edad"), Class::Number);
        assert_eq!(visual.class("alta"), Class::Date);
        assert_eq!(visual.class("activo"), Class::Bool);
        tab_mut(h.state_mut()).visual_mut().draft.conditions[0] =
            Condition::new("nombre", Class::Text);
        h.run_steps(2);
        h.get_by_label(tr(i18n::INCOMPLETE));
        let value = h.get_by_label(tr(i18n::VALUE_HINT));
        value.focus();
        value.type_text("ANA");
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(found(&mut h, "contiene ana"), 2);
        assert!(h.query_by_label_contains(tr(i18n::MG_MATCHING)).is_some());

        // A dot or a % are not wildcards.
        let text = |op, value| condition("nombre", Class::Text, op, value);
        assert_eq!(apply(&mut h, false, vec![text(Op::Contains, ".")]), 1);
        assert_eq!(apply(&mut h, false, vec![text(Op::EndsWith, "%")]), 1);
        assert_eq!(
            apply(&mut h, false, vec![text(Op::InList, "Ana, O'Neil")]),
            2
        );
        // A day is the whole day; "after" it starts the next one.
        let date = |op, value| condition("alta", Class::Date, op, value);
        assert_eq!(
            apply(&mut h, false, vec![date(Op::Equals, "2024-05-01")]),
            2
        );
        assert_eq!(
            apply(&mut h, false, vec![date(Op::Greater, "2024-05-01")]),
            2
        );
        assert_eq!(
            apply(&mut h, false, vec![date(Op::LessOrEqual, "2023-12-31")]),
            1
        );
        let mut between = condition("edad", Class::Number, Op::Between, "25");
        between.value2 = "50".into();
        assert_eq!(apply(&mut h, false, vec![between.clone()]), 3);
        let number = |op, value| condition("edad", Class::Number, op, value);
        assert_eq!(apply(&mut h, false, vec![number(Op::Greater, "60")]), 1);
        assert_eq!(
            apply(
                &mut h,
                false,
                vec![condition("activo", Class::Bool, Op::IsTrue, "")]
            ),
            2
        );
        // Without the field, and with it null, are not the same.
        let city = |op, value| condition("ciudad", Class::Text, op, value);
        assert_eq!(apply(&mut h, false, vec![city(Op::NotExists, "")]), 1);
        assert_eq!(apply(&mut h, false, vec![city(Op::IsNull, "")]), 1);
        // "Not equal" takes the documents without the value too.
        assert_eq!(apply(&mut h, false, vec![city(Op::NotEquals, "Lleida")]), 3);
        // Any of them.
        let either = vec![city(Op::Equals, "Lleida"), number(Op::Less, "25")];
        assert_eq!(apply(&mut h, true, either.clone()), 3);
        assert_eq!(apply(&mut h, false, either), 0);

        // The last filter is remembered in the profile.
        let key = "mongo.thunderdb_filtro_ui.personas";
        assert!(h.state().layout.filters[key].contains("ciudad"));

        // To the written query, which has the conditions' filter.
        assert_eq!(apply(&mut h, false, vec![between]), 3);
        h.get_by_label(tr(i18n::MG_WRITE_QUERY)).click();
        h.run_steps(2);
        let tab = collection(h.state());
        assert!(!tab.visual().on);
        assert_eq!(
            tab.filter_text(),
            r#"{ "edad": { "$gte": 25, "$lte": 50 } }"#
        );
        // Changed by hand, going back asks first.
        tab_mut(h.state_mut()).set_filter(r#"{ "edad": { "$gte": 40 } }"#);
        h.get_by_label(tr(i18n::MG_RUN)).click();
        h.run_steps(2);
        assert_eq!(found(&mut h, "escrita"), 2);
        h.get_by_label(tr(i18n::VISUAL_FILTER)).click();
        h.run_steps(2);
        h.get_by_label(tr(i18n::LEAVE_SQL_TITLE));
        h.get_by_label(tr(i18n::LEAVE_SQL)).click();
        h.run_steps(2);
        assert!(collection(h.state()).visual().on);
        assert_eq!(found(&mut h, "volver"), 3);

        // From the cells: filter by a value, then exclude another.
        h.get_by_label(tr(i18n::MG_RESET)).click();
        h.run_steps(2);
        assert_eq!(found(&mut h, "todo"), 5);
        assert!(!h.state().layout.filters.contains_key(key));
        let at = cell_at(&h, "ciudad", 0);
        right_click(&mut h, at);
        h.get_by_label(tr(i18n::FILTER_BY_VALUE)).click();
        h.run_steps(2);
        assert_eq!(found(&mut h, "por valor"), 2);
        let at = cell_at(&h, "nombre", 0);
        right_click(&mut h, at);
        h.get_by_label(tr(i18n::EXCLUDE_VALUE)).click();
        h.run_steps(2);
        assert_eq!(found(&mut h, "excluir"), 1);
        let tab = collection(h.state());
        assert_eq!(tab.visual().draft.conditions.len(), 2);
        assert_eq!(tab.page().unwrap().docs[0].get_i32("_id"), Ok(5));

        // Sorted from a header's menu.
        h.get_by_label(tr(i18n::MG_RESET)).click();
        h.run_steps(2);
        assert_eq!(found(&mut h, "todo"), 5);
        let at = header(&h, "edad").center();
        right_click(&mut h, at);
        h.get_by_label(tr(i18n::SORT_DESC)).click();
        h.run_steps(2);
        assert_eq!(found(&mut h, "orden"), 5);
        let tab = collection(h.state());
        assert_eq!(tab.sort_text(), r#"{ "edad": -1 }"#);
        assert_eq!(tab.page().unwrap().docs[0].get_i32("_id"), Ok(4));
        drop(h);
        drop(runtime);
    }
}
