//! Pub/Sub: subscriptions, received messages and publishing.

use std::collections::VecDeque;
use std::sync::Arc;

use eframe::egui::{Align, Button, Frame, Id, Key, Layout, Margin, Panel, RichText, TextEdit, Ui};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use thunderdb_core::UiError;
use thunderdb_core::link::RequestId;
use thunderdb_core::value::ValueDoc;
use thunderdb_redis::explorer::is_glob;
use thunderdb_redis::keys::display;
use thunderdb_redis::pubsub::{Batch, Listening, Message, Topic};
use thunderdb_redis::session::RedisCmd;

use super::keys::Link;
use crate::i18n::{self, number, tr};
use crate::theme::palette;
use crate::widgets::controls;
use crate::widgets::icons;
use crate::widgets::table::{Cell, CellKind, Column, TableSource, TableState};
use crate::widgets::value_view::ValueViewer;

/// Messages kept. Past this, the oldest are forgotten.
const MAX_MESSAGES: usize = 50_000;
const MAX_BYTES: usize = 64 * 1024 * 1024;
/// Bytes of a message looked at to paint its cell.
const PREVIEW: usize = 1000;

pub struct PubSubView {
    read_only: bool,
    listening: Listening,
    topic: String,
    waiting: bool,
    log: Log,
    dropped: u64,
    /// Scrolls down by itself to new messages.
    follow: bool,
    table: TableState,
    columns: Vec<Column>,
    viewer: ValueViewer,
    viewed: Option<(u64, RequestId)>,
    channel: String,
    message: String,
    published: Option<Result<u64, UiError>>,
}

struct Log {
    messages: VecDeque<Message>,
    bytes: usize,
    /// How many have been forgotten: with this each message has a number that doesn't change.
    forgotten: u64,
    zone: TimeZone,
}

impl Log {
    /// Returns how many were forgotten to make room.
    fn extend(&mut self, messages: Vec<Message>) -> usize {
        self.bytes += messages.iter().map(|m| m.payload.len()).sum::<usize>();
        self.messages.extend(messages);
        let mut removed = 0;
        while self.messages.len() > MAX_MESSAGES
            || self.bytes > MAX_BYTES && self.messages.len() > 1
        {
            if let Some(old) = self.messages.pop_front() {
                self.bytes -= old.payload.len();
                removed += 1;
            }
        }
        self.forgotten += removed as u64;
        removed
    }
}

impl PubSubView {
    pub fn new(read_only: bool) -> Self {
        let column = |width| Column {
            title: String::new(),
            detail: String::new(),
            width,
            align_right: false,
        };
        Self {
            read_only,
            listening: Listening::default(),
            topic: String::new(),
            waiting: false,
            log: Log {
                messages: VecDeque::new(),
                bytes: 0,
                forgotten: 0,
                zone: TimeZone::system(),
            },
            dropped: 0,
            follow: true,
            table: TableState::default(),
            columns: vec![column(110.0), column(180.0), column(640.0)],
            viewer: ValueViewer::default(),
            viewed: None,
            channel: String::new(),
            message: String::new(),
            published: None,
        }
    }

    pub fn state_changed(&mut self, state: Listening) {
        self.waiting = false;
        self.listening = state;
    }

    pub fn arrived(&mut self, batch: Batch) {
        self.dropped += batch.dropped;
        let removed = self.log.extend(batch.messages);
        // What is being looked at doesn't move even if rows disappear above.
        let list = &mut self.table.list;
        list.selected = list.selected.and_then(|s| s.checked_sub(removed));
        if self.follow {
            list.scroll.scroll_to_end();
        } else {
            let top = list.scroll.top() - removed as f64;
            list.scroll.set_top(top.max(0.0));
        }
    }

    pub fn published(&mut self, result: Result<u64, UiError>) {
        if result.is_ok() {
            self.message.clear();
        }
        self.published = Some(result);
    }

    pub fn value_ready(&mut self, id: RequestId, doc: Arc<ValueDoc>) {
        if self.viewed.is_some_and(|(_, wanted)| wanted == id) {
            self.viewer.set(doc);
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, link: &Link) {
        let margin = Margin::symmetric(10, 6);
        Panel::top("redis-pubsub")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| self.topics(ui, link));
        if !self.read_only {
            Panel::bottom("redis-publish")
                .frame(Frame::new().inner_margin(margin))
                .show(ui, |ui| self.publish(ui, link));
        }
        if self.log.messages.is_empty() {
            let text = if self.listening.topics.is_empty() {
                i18n::NOT_SUBSCRIBED
            } else {
                i18n::NO_MESSAGES
            };
            ui.centered_and_justified(|ui| ui.weak(tr(text)));
            return;
        }
        self.messages(ui, link);
    }

    fn topics(&mut self, ui: &mut Ui, link: &Link) {
        let p = palette(ui);
        ui.horizontal(|ui| {
            let topic = ui
                .add(
                    TextEdit::singleline(&mut self.topic)
                        .hint_text(tr(i18n::CHANNEL_OR_PATTERN))
                        .desired_width(230.0),
                )
                .on_hover_text(tr(i18n::CHANNEL_HELP));
            let enter = topic.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let name = self.topic.trim();
            let ready = !name.is_empty() && !self.waiting;
            let button = ui.add_enabled(ready, Button::new(tr(i18n::SUBSCRIBE)));
            if ready && (button.clicked() || enter) {
                link.send(RedisCmd::Subscribe(Topic {
                    name: name.to_owned(),
                    pattern: is_glob(name),
                }));
                self.topic.clear();
                self.waiting = true;
                topic.request_focus();
            }
            if self.waiting {
                ui.spinner();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(tr(i18n::CLEAR)).clicked() {
                    self.log.forgotten += self.log.messages.len() as u64;
                    self.log.messages.clear();
                    self.log.bytes = 0;
                    self.dropped = 0;
                    self.table.list.selected = None;
                }
                controls::toggle(ui, &mut self.follow, tr(i18n::FOLLOW));
                ui.weak(number(self.log.messages.len()));
                if self.dropped > 0 {
                    let text = format!("{} {}", number(self.dropped as usize), tr(i18n::DROPPED));
                    ui.label(RichText::new(text).color(p.accent_ink))
                        .on_hover_text(tr(i18n::DROPPED_HELP));
                }
            });
        });
        if !self.listening.topics.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for topic in &self.listening.topics {
                    ui.label(RichText::new(&topic.name).monospace());
                    let label = format!("{} {}", tr(i18n::UNSUBSCRIBE), topic.name);
                    if icons::icon_button(ui, &icons::CLOSE, &label).clicked() {
                        link.send(RedisCmd::Unsubscribe(topic.clone()));
                    }
                    ui.add_space(6.0);
                }
                if !self.listening.connected {
                    ui.spinner();
                    ui.colored_label(p.accent_ink, tr(i18n::RECONNECTING));
                }
            });
        }
        if let Some(e) = &self.listening.error {
            ui.colored_label(p.error, format!("{} {}", tr(e.title), e.detail));
        }
    }

    fn messages(&mut self, ui: &mut Ui, link: &Link) {
        let selected = self
            .table
            .list
            .selected
            .and_then(|row| Some((row, self.log.messages.get(row)?)));
        if let Some((row, message)) = selected {
            let number = self.log.forgotten + row as u64;
            if self.viewed.is_none_or(|(shown, _)| shown != number) {
                let id = link.send(RedisCmd::View(message.payload.clone()));
                self.viewed = Some((number, id));
            }
            let height = ui.available_height();
            Panel::bottom("redis-message")
                .resizable(true)
                .default_size(height * 0.35)
                .size_range(90.0..=(height - 120.0).max(90.0))
                .frame(Frame::new().inner_margin(Margin {
                    top: 6,
                    ..Margin::ZERO
                }))
                .show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    let id = Id::unique(("redis-message", ui.scope_id()));
                    self.viewer.show(ui, id);
                });
        }
        for (column, title) in
            self.columns
                .iter_mut()
                .zip([i18n::TIME, i18n::CHANNEL, i18n::MESSAGE])
        {
            column.title = tr(title).to_owned();
        }
        let id = Id::unique(("redis-messages", ui.scope_id()));
        let before = self.table.list.selected;
        self.table.show(ui, id, &mut self.columns, None, &self.log);
        // To read one calmly, the others can't push it.
        if self.table.list.selected != before {
            self.follow = false;
        }
    }

    fn publish(&mut self, ui: &mut Ui, link: &Link) {
        let p = palette(ui);
        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(&mut self.channel)
                    .hint_text(tr(i18n::CHANNEL))
                    .desired_width(160.0),
            );
            let width = (ui.available_width() - 280.0).max(160.0);
            let message = ui.add(
                TextEdit::singleline(&mut self.message)
                    .hint_text(tr(i18n::MESSAGE))
                    .desired_width(width),
            );
            let enter = message.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let ready = !self.channel.trim().is_empty();
            let button = ui.add_enabled(ready, Button::new(tr(i18n::PUBLISH)));
            if ready && (button.clicked() || enter) {
                self.published = None;
                link.send(RedisCmd::Publish {
                    channel: self.channel.trim().to_owned(),
                    message: self.message.clone(),
                });
                message.request_focus();
            }
            match &self.published {
                Some(Ok(n)) => {
                    ui.weak(format!("{} {}", tr(i18n::RECEIVED_BY), number(*n as usize)));
                }
                Some(Err(e)) => {
                    ui.colored_label(p.error, format!("{} {}", tr(e.title), e.detail));
                }
                None => {}
            }
        });
    }
}

impl TableSource for Log {
    fn rows(&self) -> usize {
        self.messages.len()
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let message = &self.messages[row];
        let (kind, text) = match column {
            0 => (CellKind::Null, self.time(message).into()),
            1 => (CellKind::Text, display(&message.channel)),
            _ => {
                let end = message.payload.len().min(PREVIEW);
                (CellKind::Text, display(&message.payload[..end]))
            }
        };
        Cell { text, kind }
    }

    fn copy_text(&self, row: usize, column: usize) -> String {
        match column {
            2 => display(&self.messages[row].payload).into_owned(),
            _ => self.cell(row, column).text.into_owned(),
        }
    }
}

impl Log {
    fn time(&self, message: &Message) -> String {
        Timestamp::try_from(message.at)
            .map(|at| at.to_zoned_datetime(self.zone.clone()))
            .map(|at| at.strftime("%H:%M:%S%.3f").to_string())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;
    use egui_kittest::Harness;
    use std::time::{Instant, SystemTime};
    use thunderdb_core::link::link;

    fn batch(count: usize) -> Batch {
        let message = |n: usize| Message {
            at: SystemTime::now(),
            channel: b"c"[..].into(),
            payload: n.to_string().into_bytes().into(),
        };
        Batch {
            messages: (0..count).map(message).collect(),
            dropped: 0,
        }
    }

    /// Measurement: `cargo test --release -p thunderdb -- --ignored --nocapture timing`.
    #[test]
    #[ignore = "measurement"]
    fn timing_of_a_flood_of_messages() {
        let (link, worker) = link(8, Arc::new(|| {}));
        std::mem::forget(worker);
        let mut view = PubSubView::new(false);
        view.arrived(batch(MAX_MESSAGES));
        let mut h = Harness::builder()
            .with_size(vec2(1000.0, 800.0))
            .build_ui_state(
                |ui, (view, link): &mut (PubSubView, Link)| {
                    crate::theme::install(ui.ctx());
                    view.ui(ui, link)
                },
                (view, link),
            );
        h.run_steps(5);
        // The worst case: a full batch, the most gathered between two sends, every frame.
        let (mut total, mut worst) = (0.0, 0.0f64);
        for _ in 0..200 {
            let batch = batch(10_000);
            let start = Instant::now();
            h.state_mut().0.arrived(batch);
            h.step();
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            total += ms;
            worst = worst.max(ms);
        }
        println!(
            "10,000 messages per frame: {:.2} ms mean, {worst:.2} max",
            total / 200.0
        );
    }

    #[test]
    fn old_messages_are_forgotten_without_moving_the_selection() {
        let mut view = PubSubView::new(false);
        view.follow = false;
        view.arrived(batch(MAX_MESSAGES));
        view.table.list.selected = Some(15);
        view.table.list.scroll.set_top(12.0);
        view.arrived(batch(10));
        assert_eq!(view.log.messages.len(), MAX_MESSAGES);
        assert_eq!(view.table.list.selected, Some(5));
        assert_eq!(&*view.log.messages[5].payload, b"15");
        assert!((view.table.list.scroll.top() - 2.0).abs() < f64::EPSILON);
        view.arrived(batch(10));
        assert_eq!(view.table.list.selected, None);
    }
}
