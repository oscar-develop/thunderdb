//! View of the Redis module.

mod detail;
mod forms;
mod key_filter;
mod keys;
mod pubsub;
mod server;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Frame, Id, Layout, Margin, Panel, RichText, Spinner, Ui};
use thunderdb_core::history::History;
use thunderdb_core::link::{Event, Poll, RequestId, UiLink};
use thunderdb_core::secrets::Secret;
use thunderdb_core::{Module, Profile, UiError};
use thunderdb_redis::command;
use thunderdb_redis::conn::{ServerInfo, Target};
use thunderdb_redis::session::{self, RedisCmd, RedisEvt, Reply, ReplyError, Session};

use self::keys::KeysView;
use self::pubsub::PubSubView;
use self::server::ServerView;
use crate::i18n::{self, tr};
use crate::registry::{AppCx, ConnStatus, ConnectionView, ModuleUi, Probe, spawn_probe};
use crate::theme::{palette, primary_button};
use crate::widgets::confirm::Confirm;
use crate::widgets::console::{Console, LineAssist, LineKind, Suggestion};
use crate::widgets::controls;

pub struct RedisUi;

impl ModuleUi for RedisUi {
    fn module(&self) -> &dyn Module {
        &thunderdb_redis::RedisModule
    }

    fn open(
        &self,
        profile: &Profile,
        secrets: HashMap<String, Secret>,
        cx: &AppCx,
    ) -> Box<dyn ConnectionView> {
        Box::new(RedisView::new(profile, &secrets, cx))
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Keys,
    Console,
    Server,
    PubSub,
}

struct Running {
    id: RequestId,
    since: Instant,
}

struct RedisView {
    name: String,
    read_only: bool,
    /// `None` if the profile's data isn't valid.
    link: Option<UiLink<RedisCmd, RedisEvt>>,
    state: State,
    section: Section,
    keys: KeysView,
    server: ServerView,
    pubsub: PubSubView,
    /// The profile's database, the one the explorer walks.
    home: i64,
    /// The console's, which changes with `SELECT`.
    database: i64,
    in_transaction: bool,
    running: Option<Running>,
    last_elapsed: Option<Duration>,
    confirm: Option<(String, Confirm)>,
    console: Console,
    history: History,
    history_limit: usize,
    history_changed: bool,
}

impl RedisView {
    fn new(profile: &Profile, secrets: &HashMap<String, Secret>, cx: &AppCx) -> Self {
        let read_only = profile.bool("read_only");
        let (link, viewpoint, state, database) = match Target::new(profile, secrets) {
            Ok(target) => {
                let database = target.database();
                let Session { link, viewpoint } =
                    session::start(&cx.runtime, target, cx.waker.clone());
                let state = State::Connecting(Instant::now());
                (Some(link), viewpoint, state, database)
            }
            Err(e) => (None, Arc::default(), State::Failed(e), 0),
        };
        Self {
            name: profile.name.clone(),
            read_only,
            link,
            state,
            section: Section::Keys,
            keys: KeysView::new(viewpoint, read_only),
            server: ServerView::default(),
            pubsub: PubSubView::new(read_only),
            home: database,
            database,
            in_transaction: false,
            running: None,
            last_elapsed: None,
            confirm: None,
            console: Console::default(),
            history: History::default(),
            history_limit: usize::MAX,
            history_changed: false,
        }
    }

    fn send(&self, cmd: RedisCmd) -> Option<RequestId> {
        self.link.as_ref().map(|l| l.send(cmd))
    }

    fn event(&mut self, event: Event<RedisEvt>) {
        match event.body {
            RedisEvt::Connected(info) => {
                self.state = State::Connected(info);
                self.console.focus();
                self.server.reset();
                if let Some(link) = &self.link {
                    self.keys.scan(link);
                }
            }
            RedisEvt::Failed(e) => self.state = State::Failed(e),
            RedisEvt::Scan(status) => self.keys.status_changed(status),
            RedisEvt::Keys(snapshot) => self.keys.keys_arrived(snapshot),
            RedisEvt::Meta(reply) => self.keys.metas_arrived(reply),
            RedisEvt::Detail(result) => self.keys.detail.opened(event.id, result),
            RedisEvt::Page(result) => self.keys.detail.page_arrived(event.id, result),
            RedisEvt::Full(result) => self.keys.detail.full_arrived(event.id, result),
            RedisEvt::Edited(result) => {
                if let Some(link) = &self.link {
                    self.keys.detail.saved(link, event.id, result);
                }
            }
            RedisEvt::Deleting(status) => self.keys.delete_progress(status),
            RedisEvt::Viewed(doc) => {
                self.keys.detail.value_ready(event.id, Arc::clone(&doc));
                self.pubsub.value_ready(event.id, doc);
            }
            RedisEvt::Info(result) => self.server.arrived(result),
            RedisEvt::Memory(result) => self.server.memory_arrived(result),
            RedisEvt::SlowLog(result) => self.server.slowlog_arrived(result),
            RedisEvt::Listening(state) => self.pubsub.state_changed(state),
            RedisEvt::Messages(batch) => self.pubsub.arrived(batch),
            RedisEvt::Published(result) => self.pubsub.published(result),
            RedisEvt::Reply(reply) => {
                if self.running.as_ref().is_some_and(|r| r.id == event.id) {
                    self.running = None;
                }
                self.reply(reply);
            }
            RedisEvt::NeedsConfirmation { line, reason } => {
                self.running = None;
                let confirm = Confirm::new(
                    tr(i18n::RUN_DANGEROUS),
                    format!("{} · db{}\n\n{}", self.name, self.database, tr(reason)),
                    tr(i18n::RUN),
                )
                .code(shown(&line));
                self.confirm = Some((line, confirm));
            }
        }
    }

    fn reply(&mut self, reply: Reply) {
        self.database = reply.database;
        self.in_transaction = reply.in_transaction;
        // What ThunderDB blocks doesn't reach the server: there's no time to show.
        let sent = !matches!(reply.result, Err(ReplyError::Client(..)));
        self.last_elapsed = sent.then_some(reply.elapsed);
        match reply.result {
            Ok(text) => self.console.push(LineKind::Output, &text),
            Err(ReplyError::Server(text)) => {
                self.console
                    .push(LineKind::Error, &format!("(error) {text}"));
            }
            Err(ReplyError::Client(title, detail)) => {
                self.console.push(LineKind::Error, tr(title));
                if !detail.is_empty() {
                    self.console.push(LineKind::Error, &detail);
                }
            }
        }
    }

    fn prompt(&self) -> String {
        let transaction = if self.in_transaction { " (TX)" } else { "" };
        format!("db{}{transaction}>", self.database)
    }

    fn submit(&mut self, line: String) {
        let echo = format!("{} {}", self.prompt(), shown(&line));
        self.console.push(LineKind::Input, &echo);
        // A password isn't saved: the history goes to disk as plain text.
        if !command::is_sensitive(&line) {
            self.history.push(&line, self.history_limit);
            self.history_changed = true;
        }
        self.exec(line, false);
    }

    fn exec(&mut self, line: String, confirmed: bool) {
        if let Some(id) = self.send(RedisCmd::Exec { line, confirmed }) {
            self.running = Some(Running {
                id,
                since: Instant::now(),
            });
        }
    }

    fn bar(&mut self, ui: &mut Ui, info: &ServerInfo) {
        let p = palette(ui);
        ui.horizontal(|ui| {
            ui.label(RichText::new(info.to_string()).font(crate::theme::semibold(13.5)));
            let database = match self.section {
                Section::Console => self.database,
                _ => self.home,
            };
            ui.label(RichText::new(format!("db{database}")).color(p.muted));
            if self.read_only {
                controls::pill(ui, tr(i18n::READ_ONLY), p.accent_ink);
            }
            ui.separator();
            let sections = [
                (Section::Keys, tr(i18n::KEYS_TAB)),
                (Section::Console, tr(i18n::CONSOLE)),
                (Section::Server, tr(i18n::SERVER)),
                (Section::PubSub, tr(i18n::PUBSUB)),
            ];
            if controls::segmented(ui, "redis-section", &mut self.section, &sections)
                && self.section == Section::Console
            {
                self.console.focus();
            }
            if self.in_transaction {
                controls::pill(ui, tr(i18n::TRANSACTION_OPEN), p.accent_ink);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(running) = &self.running {
                    let elapsed = running.since.elapsed();
                    // Almost everything ends instantly: without this wait the bar would flicker.
                    if elapsed > Duration::from_millis(250) {
                        if ui.button(tr(i18n::CANCEL)).clicked() {
                            self.send(RedisCmd::Cancel);
                        }
                        ui.weak(format!("{:.1} s", elapsed.as_secs_f32()));
                        ui.add(Spinner::new().size(14.0));
                    }
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                } else if let Some(elapsed) = self.last_elapsed
                    && self.section == Section::Console
                {
                    ui.weak(format!("{:.1} ms", elapsed.as_secs_f64() * 1000.0));
                }
            });
        });
    }

    fn console_ui(&mut self, ui: &mut Ui) {
        let prompt = self.prompt();
        let blocked = self.running.is_some() || self.confirm.is_some();
        let id = Id::unique(("redis-console", ui.scope_id()));
        let line = self
            .console
            .show_with(ui, id, &prompt, &self.history, blocked, Some(&Commands));
        if let Some(line) = line {
            self.submit(line);
        }
    }

    fn connecting(&mut self, ui: &mut Ui, since: Instant) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.35);
            ui.add(Spinner::new().size(24.0));
            ui.add_space(8.0);
            ui.label(tr(i18n::CONNECTING));
            ui.weak(format!("{} s", since.elapsed().as_secs()));
            ui.add_space(8.0);
            if ui.button(tr(i18n::CANCEL)).clicked() {
                self.send(RedisCmd::Cancel);
            }
        });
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

/// Line that can be shown: without passwords.
fn shown(line: &str) -> String {
    if command::is_sensitive(line) {
        let name = line.split_whitespace().next().unwrap_or_default();
        format!("{name} ***")
    } else {
        line.to_owned()
    }
}

impl ConnectionView for RedisView {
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
            self.running = None;
            self.state = State::Failed(UiError::new(i18n::SESSION_DIED, ""));
        }
        poll == Poll::More
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        // It's taken out for a moment so the view can be changed while drawing.
        let placeholder = State::Connecting(Instant::now());
        let state = std::mem::replace(&mut self.state, placeholder);
        match &state {
            State::Connecting(since) => self.connecting(ui, *since),
            State::Failed(error) => {
                if self.failed(ui, error) {
                    self.send(RedisCmd::Connect);
                    return;
                }
            }
            State::Connected(info) => {
                Panel::top("redis-bar")
                    .frame(Frame::new().inner_margin(Margin::symmetric(10, 6)))
                    .show(ui, |ui| self.bar(ui, info));
                if let Some(link) = &self.link {
                    match self.section {
                        Section::Keys => self.keys.ui(ui, link),
                        Section::Server => {
                            let read_only = self.read_only;
                            if let Some(key) = self.server.ui(ui, link, read_only) {
                                self.section = Section::Keys;
                                self.keys.detail.open(link, key.into());
                            }
                        }
                        Section::PubSub => self.pubsub.ui(ui, link),
                        Section::Console => {}
                    }
                    self.keys.dialogs(ui, link);
                }
                if self.section == Section::Console {
                    self.console_ui(ui);
                }
            }
        }
        self.state = state;
        if let Some((_, confirm)) = &mut self.confirm
            && let Some(accepted) = confirm.show(ui.ctx())
            && let Some((line, _)) = self.confirm.take()
        {
            if accepted {
                self.exec(line, true);
            } else {
                self.console.push(LineKind::Error, tr(i18n::NOT_RUN));
            }
            self.console.focus();
        }
    }

    fn status(&self) -> ConnStatus {
        match &self.state {
            State::Connecting(_) => ConnStatus::Busy,
            State::Failed(_) => ConnStatus::Idle,
            State::Connected(_) if self.running.is_some() || self.keys.detail.is_busy() => {
                ConnStatus::Busy
            }
            State::Connected(_) => ConnStatus::Connected,
        }
    }

    fn close_guard(&self) -> Option<String> {
        let reason = if self.in_transaction {
            i18n::TRANSACTION_WILL_BE_LOST
        } else if self.keys.detail.is_dirty() {
            i18n::EDIT_WILL_BE_LOST
        } else {
            return None;
        };
        Some(tr(reason).to_owned())
    }

    fn set_history(&mut self, mut saved: History, limit: usize) {
        // It may arrive when something has already been typed: the new text goes after it.
        for entry in self.history.iter() {
            saved.push(&entry.text, limit);
        }
        self.history = saved;
        self.history_limit = limit;
    }

    fn take_history(&mut self) -> Option<History> {
        std::mem::take(&mut self.history_changed).then(|| self.history.clone())
    }
}

/// Console suggestions: commands, subcommands and their syntax.
struct Commands;

impl LineAssist for Commands {
    fn complete(&self, line: &str, cursor: usize) -> (std::ops::Range<usize>, Vec<Suggestion>) {
        let completion = thunderdb_redis::complete::complete(line, cursor);
        let items = completion
            .items
            .into_iter()
            .map(|item| Suggestion {
                insert: item.insert,
                tag: item.group,
                detail: item.detail,
            })
            .collect();
        (completion.replace, items)
    }

    fn hint(&self, line: &str) -> Option<String> {
        thunderdb_redis::complete::syntax(line)
    }
}
